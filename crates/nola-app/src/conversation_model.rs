// SPDX-License-Identifier: AGPL-3.0-only
//! The model a conversation uses belongs to its session row, as a connection
//! and a model name. Web, Bots, scheduled runs and context limits read it there.
//! Native clients name the same choice by profile (`modelSelectionID` in the
//! conversation settings). That name is derived here on read and turned back
//! into the row on write. Only a choice the row cannot hold is stored as given:
//! a device-local model, a model on another host, or a deleted profile.
use crate::json_args::{JsonValueExt, StorageErrExt};
use crate::web_api::session_meta_key;
use nola_modules::bots;
use nola_store::{Store, StoreError};
use nola_types::{ModelProtocol, ModelRouteConfig, Session};
use serde_json::{json, Map, Value};
use std::{borrow::Cow, collections::HashMap};

const SELECTION: &str = "modelSelectionID";
const CONFIGURED: &str = "configured:";
const SETTLED: &str = "conversation_models_in_session";
const LEVELS_SETTLED: &str = "conversation_levels_in_session";
const OVERRIDES: &str = "modelOverrides";
/// Both hold the thinking level of a chat: a level or a number of tokens, and a phone's name for one of three budgets.
const LEVEL_FIELDS: [&str; 2] = ["reasoningPreference", "reasoningTier"];

struct Profile { id: String, connection: String, model: String }

impl Profile {
    fn read(row: &Value) -> Option<Self> {
        if !row["deleted_at_ms"].is_null() { return None; }
        let source: Value = serde_json::from_str(row["source_json"].as_str()?).ok()?;
        Some(Self {
            id: row.str_non_empty(&["id"])?.to_owned(),
            connection: source.str_non_empty(&["connectionID"])?.to_owned(),
            model: row.str_non_empty(&["model_name"])?.to_owned(),
        })
    }
}

/// A single named request needs only one profile, even for a large catalog.
pub(crate) fn profile_route(store: &Store, name: &str) -> Option<(String, String)> {
    let id = name.strip_prefix(CONFIGURED).unwrap_or(name);
    let row = store.get_module_record::<Value>("model", id).ok()??;
    if row["enabled"] == false { return None; }
    let profile = Profile::read(&row)?;
    Some((profile.connection, profile.model))
}

/// Native clients may sort their pickers by recency. For automatic selection,
/// prefer the same configured account as the other transports. No credentials
/// or network discovery are needed to match the catalog.
pub(crate) fn automatic_profile(store: &Store) -> Option<String> {
    let raw = store.get_kv(crate::config::KV_APPLIED_CONFIG).ok()??;
    let cfg: crate::config::AppliedConfig = serde_json::from_value(raw).ok()?;
    let (connection, model) = cfg.default_selection()?;
    Selections::default().profiles(store, false).by_route.get(&(connection.id.clone(), model.to_owned())).cloned()
}

fn settings_value(settings: &Value) -> Cow<'_, Value> {
    settings.as_str().and_then(|s| serde_json::from_str(s).ok())
        .map_or(Cow::Borrowed(settings), Cow::Owned)
}

fn inherited_bot_id(meta: &Value) -> Option<&str> {
    bots::metadata_bot_id(meta).filter(|_| meta.bool_any(&["modelExplicit", "model_explicit"]) != Some(true))
}

/// Resolve inheritance at read time. The session row remains unchanged if the
/// Bot changes or the user later restores the account's default.
pub(crate) fn effective_session<'a>(
    store: &Store, session: &'a Session, meta: &Value, settings: Option<&Value>,
) -> Cow<'a, Session> {
    effective_session_with(session, meta, settings, |id| bot_model(store, id))
}

fn bot_model(store: &Store, id: &str) -> Option<String> {
    bots::get_bot(store, id)?.model_override.filter(|m| !m.trim().is_empty())
}

pub(crate) fn effective_session_with<'a>(
    session: &'a Session, meta: &Value, settings: Option<&Value>, lookup: impl FnOnce(&str) -> Option<String>,
) -> Cow<'a, Session> {
    let mut row = Cow::Borrowed(session);
    if let Some(bot) = inherited_bot_id(meta) {
        let current = row.to_mut();
        current.model_connection = None;
        current.model_id = lookup(bot);
    } else if session.model_id.is_none() {
        // A saved native-only selection (e.g. a removed profile) must not
        // accidentally become a request to the default cloud account.
        if let Some(raw) = settings {
            let fields = settings_value(raw);
            if let Some(name) = fields.str_non_empty(&[SELECTION]) {
                row.to_mut().model_id = Some(name.to_owned());
            }
        }
    }
    row
}

/// The configured profiles, read once per request.
#[derive(Default)]
pub(crate) struct Selections {
    profiles: Option<Profiles>,
    adopted: bool,
    config: Option<crate::config::AppliedConfig>,
    drafts: Option<Vec<Value>>,
    requested: HashMap<String, Option<(String, String)>>,
}

#[derive(Default)]
struct Profiles {
    by_id: HashMap<String, (String, String)>,
    by_route: HashMap<(String, String), String>,
}

impl Selections {
    fn profiles(&mut self, store: &Store, adopt: bool) -> &Profiles {
        if adopt && !self.adopted {
            self.adopted = true;
            self.profiles = None;
            self.requested.clear();
        }
        self.profiles.get_or_insert_with(|| {
            let rows = if adopt {
                crate::model_control::profiles::list(store, false).ok().and_then(|mut v| v["items"].as_array_mut().map(std::mem::take))
            } else { store.list_module_records::<Value>("model").ok() };
            let mut profiles = Profiles::default();
            for Profile { id, connection, model } in rows.unwrap_or_default().iter().filter_map(Profile::read) {
                let route = (connection, model);
                // Preserve the first matching row in both directions, including aliases.
                profiles.by_id.entry(id.clone()).or_insert_with(|| route.clone());
                profiles.by_route.entry(route).or_insert(id);
            }
            profiles
        })
    }

    /// The connection and model behind a native name.
    pub fn route(&mut self, store: &Store, name: &str) -> Option<(String, String)> {
        let id = name.strip_prefix(CONFIGURED).unwrap_or(name);
        self.profiles(store, false).by_id.get(id).cloned()
    }

    fn name(&mut self, store: &Store, connection: &str, model: &str) -> Option<String> {
        let route = (connection.to_owned(), model.to_owned());
        for adopt in [false, true] {
            if let Some(id) = self.profiles(store, adopt).by_route.get(&route) { return Some(format!("{CONFIGURED}{id}")); }
        }
        None
    }

    /// Apply what this conversation sets for the active profile, wherever the message comes from.
    /// Omitted fields follow the live catalog; settings for other models stay dormant on a switch.
    /// True if the chat leaves thinking to the model, whatever its Bot prefers.
    pub(crate) fn apply_overrides(&mut self, store: &Store, route: &mut ModelRouteConfig, settings: Option<&Value>) -> bool {
        self.apply_overrides_of(store, route, settings, None)
    }

    /// `profile` is the native name of the model, where the caller knows it.
    fn apply_overrides_of(&mut self, store: &Store, route: &mut ModelRouteConfig, settings: Option<&Value>, profile: Option<&str>) -> bool {
        let Some(settings) = settings else { return false };
        let settings = settings_value(settings);
        let Some(rows) = settings[OVERRIDES].as_object() else { return false };
        if !rows.values().any(|row| row.as_object().is_some_and(|row| !row.is_empty())) { return false; }
        let key = match profile {
            Some(id) => format!("{CONFIGURED}{id}"),
            None if route.connection_id.starts_with(CONFIGURED) && route.endpoint.is_empty() => route.connection_id.clone(),
            None => {
                let pair = (route.connection_id.clone(), route.model.clone());
                let Some(id) = self.profiles(store, false).by_route.get(&pair) else { return false };
                format!("{CONFIGURED}{id}")
            }
        };
        let Some(row) = rows.get(&key) else { return false };
        apply_values(route, row);
        let left_to_model = row[LEVEL_FIELDS[0]] == "automatic";
        if left_to_model { route.reasoning_effort = None; }
        left_to_model
    }

    /// Read-only projection. The native declaration must never enter stored_route,
    /// which authorizes actual turns on transports without access to Keychain.
    pub(crate) fn budget_route(
        &mut self, store: &Store, cfg: &crate::config::AppliedConfig, session: Option<&Session>, settings: Option<&Value>,
    ) -> Option<ModelRouteConfig> {
        use crate::product_settings::{chat_default_model, ChatDefaultModelSelection};
        let (source, model) = crate::model_control::routing::conversation_selection(session, &Value::Null);
        let mut route = crate::model_control::routing::chat_route(store, cfg, source, model).ok().or_else(|| {
            if source.is_some() { return None; }
            let default;
            let name = match model {
                Some(name) => name,
                None => {
                    let ChatDefaultModelSelection::Profile(id) = chat_default_model(store).ok()? else { return None };
                    default = id;
                    &default
                }
            };
            crate::model_control::remote::native_budget(store, name)
        })?;
        self.apply_overrides(store, &mut route, settings);
        Some(route)
    }

    /// A Bot, or a row without a connection, names its model the way a run would resolve it.
    fn requested_name(&mut self, store: &Store, raw: &str) -> Option<String> {
        if raw.starts_with("local:") { return Some(raw.to_owned()); }
        let id = raw.strip_prefix(CONFIGURED).unwrap_or(raw);
        if self.route(store, id).is_some() { return Some(format!("{CONFIGURED}{id}")); }
        let config = self.config.get_or_insert_with(|| crate::config::load_active_config(store));
        let (connection, model) = self.requested.entry(id.to_owned())
            .or_insert_with(|| crate::config::resolve_requested_model_selection(store, config, id)).clone()?;
        self.name(store, &connection, &model)
    }

    /// A saved choice under the profile id native pickers list. An unknown one
    /// stays as saved, so the client can say that it is gone.
    pub fn native_id(&mut self, store: &Store, saved: &str) -> String {
        let saved = saved.trim();
        self.requested_name(store, saved).map_or_else(|| saved.to_owned(), |name| name.strip_prefix(CONFIGURED).unwrap_or(&name).to_owned())
    }

    /// A choice under the id Web pickers list, which is also the form Core stores
    /// for a Bot: the id of the Web draft, or else `connection:model`.
    pub fn web_id(&mut self, store: &Store, saved: &str) -> String {
        let saved = saved.trim();
        let Some((connection, model)) = self.route(store, saved) else { return saved.to_owned() };
        let drafts = self.drafts.get_or_insert_with(|| store.get_kv("web_model_profiles").ok().flatten()
            .and_then(|v| v.as_array().cloned()).unwrap_or_default());
        let names = |draft: &Value| draft.pointer("/endpoint/id").and_then(Value::as_str) == Some(connection.as_str())
            && draft.str_non_empty(&["modelName", "model_name", "modelId"]) == Some(model.as_str());
        if drafts.iter().any(|draft| draft.str_any(&["id"]) == Some(saved) && names(draft)) { return saved.to_owned(); }
        drafts.iter().find(|draft| names(draft)).and_then(|draft| draft.str_non_empty(&["id"]))
            .map_or_else(|| format!("{connection}:{model}"), str::to_owned)
    }

    fn selection(&mut self, store: &Store, session: &Session, meta: &Value, fields: &Map<String, Value>,
                 lookup: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        if fields.get("executionHostBinding").is_some_and(Value::is_object) { return None; }
        let stored = fields.get(SELECTION).and_then(Value::as_str).filter(|s| !s.is_empty());
        if let Some(bot) = inherited_bot_id(meta) {
            let model = lookup(bot)?;
            // Core may not list the profile; then only the client's own name for it is known.
            return self.requested_name(store, model.trim())
                .or_else(|| stored.filter(|name| name.strip_prefix(CONFIGURED) == Some(model.trim())).map(str::to_owned));
        }
        let filled = |value: &Option<String>| value.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let Some(model) = filled(&session.model_id) else { return stored.map(str::to_owned) };
        match filled(&session.model_connection) {
            // A native client reports a named but unknown profile as unavailable.
            Some(connection) => self.name(store, &connection, &model).or_else(|| Some(format!("{CONFIGURED}{connection}:{model}"))),
            None => self.requested_name(store, &model),
        }
    }

    /// DirectoryBots already replaced or cleared botModelOverride from the live record.
    pub fn project(&mut self, store: &Store, session: &Session, meta: &Value, settings: Option<String>) -> Option<String> {
        self.project_with(store, session, meta, settings, |_, fields| {
            fields.get("botModelOverride").and_then(Value::as_str).map(str::to_owned)
        })
    }

    fn project_with(&mut self, store: &Store, session: &Session, meta: &Value, settings: Option<String>,
                    lookup: impl FnOnce(&str, &Map<String, Value>) -> Option<String>) -> Option<String> {
        let Ok(Value::Object(mut fields)) = serde_json::from_str(settings.as_deref().unwrap_or("{}")) else { return settings };
        let next = self.selection(store, session, meta, &fields, |id| lookup(id, &fields));
        let external = crate::execution_backends::is_external_backend(fields.get("executionBackend").and_then(Value::as_str));
        let bot_model = fields.get("botModelOverride").and_then(Value::as_str)
            .filter(|_| !external && !fields.get("executionHostBinding").is_some_and(Value::is_object))
            .map(|saved| (self.native_id(store, saved), saved)).filter(|(id, saved)| id != saved).map(|(id, _)| id);
        let shown = own_level(meta).filter(|_| !fields.get("executionHostBinding").is_some_and(Value::is_object))
            .and_then(|level| Some((next.clone().or_else(|| self.default_name(store))?, level)))
            .is_some_and(|(name, level)| show_level(store, &mut fields, &name, level));
        if !shown && bot_model.is_none() && fields.get(SELECTION).and_then(Value::as_str) == next.as_deref() { return settings; }
        if let Some(id) = bot_model { fields.insert("botModelOverride".into(), json!(id)); }
        match next {
            Some(name) => { fields.insert(SELECTION.into(), json!(name)); }
            None => { fields.remove(SELECTION); }
        }
        Some(Value::Object(fields).to_string())
    }

    /// The model of a chat that names none.
    fn default_name(&mut self, store: &Store) -> Option<String> {
        use crate::product_settings::{chat_default_model, ChatDefaultModelSelection};
        match chat_default_model(store).ok()? {
            ChatDefaultModelSelection::Profile(id) => self.requested_name(store, &id),
            _ => automatic_profile(store).map(|id| format!("{CONFIGURED}{id}")),
        }
    }

    /// Before a conversation is first stored: move a native choice into the row.
    pub fn absorb(&mut self, store: &Store, session: &mut Session, settings: &mut Map<String, Value>) {
        let named = settings.get(SELECTION).and_then(Value::as_str).map(str::to_owned)
            .or_else(|| session.model_id.clone().filter(|m| m.starts_with(CONFIGURED)));
        let Some(name) = named else { return };
        if let Some((connection, model)) = self.route(store, &name) {
            session.model_connection = Some(connection);
            session.model_id = Some(model);
            settings.remove(SELECTION);
        } else if session.model_id.as_deref().is_some_and(is_native_name) {
            session.model_connection = None;
            session.model_id = None;
            settings.insert(SELECTION.into(), json!(name));
        }
    }
}

/// The level that this chat set for itself, without what its Bot prefers.
fn own_level(meta: &Value) -> Option<&str> {
    if bots::metadata_bot_id(meta).is_some() && meta.bool_any(&["reasoningEffortExplicit", "reasoning_effort_explicit"]) != Some(true) { return None; }
    meta.str_non_empty(&["reasoningEffort", "reasoning_effort"])
}

/// A model with token budgets has three of them instead of levels.
fn thinking_budgets(store: &Store, name: &str) -> Option<[u64; 3]> {
    let row = store.get_module_record::<Value>("model", name.strip_prefix(CONFIGURED)?).ok()??;
    let source: Value = serde_json::from_str(row["source_json"].as_str()?).ok()?;
    if source["reasoning"]["control"] != "budget" { return None; }
    serde_json::from_value(source["reasoning"]["budgets"].clone()).ok()
}

/// Write a level under the names that the native pickers use. The Mac and the
/// iPhone know a budget by its tokens, Android by its place among the three.
pub(crate) fn write_level(row: &mut Map<String, Value>, level: &str, budgets: Option<[u64; 3]>) {
    let [exact, tier] = LEVEL_FIELDS;
    match budgets {
        Some(budgets) => {
            let place = level_place(level);
            row.insert(exact.into(), json!(budgets[place].to_string()));
            row.insert(tier.into(), json!(BUDGET_NAMES[place]));
        }
        None => {
            row.insert(exact.into(), json!(level));
            row.remove(tier);
        }
    }
}

pub(crate) const BUDGET_NAMES: [&str; 3] = ["concise", "balanced", "detailed"];

/// A model with token budgets has three of them: a level is one of these places.
pub(crate) fn level_place(level: &str) -> usize {
    match level { "minimal" | "low" => 0, "medium" => 1, _ => 2 }
}

/// Show the level of the chat. A model with budgets has no name for "none", so its picker then stays as it is.
fn show_level(store: &Store, fields: &mut Map<String, Value>, name: &str, level: &str) -> bool {
    let budgets = thinking_budgets(store, name);
    if budgets.is_some() && level == "none" { return false; }
    let Some(rows) = fields.entry(OVERRIDES).or_insert_with(|| json!({})).as_object_mut() else { return false };
    let Some(row) = rows.entry(name).or_insert_with(|| json!({})).as_object_mut() else { return false };
    write_level(row, level, budgets);
    true
}

fn sent_level(store: &Store, name: &str, row: &Value) -> Option<Option<String>> {
    read_level(row, || thinking_budgets(store, name))
}

/// What a client's settings for one model say about thinking. `None`: nothing.
/// `Some(None)`: the model decides.
pub(crate) fn read_level(row: &Value, budgets: impl FnOnce() -> Option<[u64; 3]>) -> Option<Option<String>> {
    LEVEL_FIELDS.iter().find(|key| row.get(**key).is_some())?;
    let Some(raw) = LEVEL_FIELDS.iter().find_map(|key| row[*key].as_str().map(str::trim).filter(|v| !v.is_empty())) else { return Some(None) };
    if matches!(raw, "automatic" | "auto") { return Some(None); }
    if let Ok(tokens) = raw.parse::<u64>() {
        let budgets = budgets()?;
        return Some(Some(["low", "medium", "high"][budgets.iter().position(|budget| tokens <= *budget).unwrap_or(2)].to_owned()));
    }
    crate::runtime_state::normalize_reasoning_effort(Some(raw)).map(Some)
}

/// The level now belongs to the chat. Its settings only keep that the model decides.
pub(crate) fn forget_level(settings: &mut Map<String, Value>, name: &str) {
    let Some(row) = settings.get_mut(OVERRIDES).and_then(|rows| rows.get_mut(name)).and_then(Value::as_object_mut) else { return };
    clear_level(row);
}

pub(crate) fn clear_level(row: &mut Map<String, Value>) {
    for key in LEVEL_FIELDS { row.remove(key); }
}

pub(crate) fn save_level(tx: &nola_store::StoreTx<'_>, id: &str, level: &str) -> Result<(), StoreError> {
    let key = session_meta_key(id);
    let mut meta = tx.get_kv(&key)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
    meta["reasoningEffort"] = json!(level);
    meta["reasoningEffortExplicit"] = json!(true);
    tx.set_kv(&key, &meta)
}

/// The level in the settings that a new or restored chat brings along.
pub(crate) fn take_level(store: &Store, settings: &mut Map<String, Value>) -> Option<String> {
    let rows = settings.get(OVERRIDES)?.as_object()?;
    let name = match settings.get(SELECTION).and_then(Value::as_str) {
        Some(name) => name.to_owned(),
        None => rows.keys().next().filter(|_| rows.len() == 1)?.clone(),
    };
    let level = sent_level(store, &name, rows.get(&name)?)??;
    forget_level(settings, &name);
    Some(level)
}

fn is_native_name(value: &str) -> bool {
    [CONFIGURED, "local:", "connectedHost:"].iter().any(|prefix| value.starts_with(prefix))
}

/// Single conversation counterpart to the batched directory read.
pub(crate) fn context_route(
    store: &Store, config: Option<&crate::config::AppliedConfig>, session: Option<&Session>,
) -> Option<ModelRouteConfig> {
    let owned;
    let cfg = match config {
        Some(cfg) => cfg,
        None => { owned = crate::config::load_active_config(store); &owned }
    };
    let (row, settings) = saved_selection(store, session).ok()?;
    Selections::default().budget_route(store, cfg, row.as_deref(), settings.as_ref())
}

fn saved_selection<'a>(
    store: &Store, session: Option<&'a Session>,
) -> Result<(Option<Cow<'a, Session>>, Option<Value>), StoreError> {
    let Some(session) = session else { return Ok((None, None)) };
    let (meta, settings) = store.with_kv_snapshot(|get| Ok((
        get(&session_meta_key(&session.id))?.unwrap_or_default(),
        get(&format!("conv_settings:{}", session.id))?,
    )))?;
    Ok((Some(effective_session(store, session, &meta, settings.as_ref())), settings))
}

/// What every native editor shows for a value that the model does not set.
fn client_default(key: &str) -> Value {
    match key {
        "temperature" => json!(0.7),
        "topP" => json!(0.9),
        "maxContextLength" => json!(nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS),
        "maxOutputTokens" => json!(crate::daemon::PRODUCT_DEFAULT_OUTPUT_TOKENS),
        "presencePenalty" | "frequencyPenalty" => json!(0),
        "stopSequences" => json!(""),
        "seed" => json!({"kind": "clear"}),
        _ => Value::Null,
    }
}

fn same_value(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-6,
        _ => a == b,
    }
}

/// The settings that clients send for models, together with what those models set themselves.
/// Some editors send every value they show. A chat keeps only what differs: a stored
/// copy of the model's value would hide a later change of the model.
pub(crate) struct SentSettings { models: Vec<(String, Value)> }

impl SentSettings {
    pub(crate) fn new(store: &Store, names: impl IntoIterator<Item = String>) -> Self {
        Self { models: names.into_iter().map(|name| {
            let own = name.strip_prefix(CONFIGURED).and_then(|id| crate::model_control::profiles::get(store, id).ok())
                .and_then(|row| serde_json::from_str(row["parameters_json"].as_str()?).ok()).unwrap_or(Value::Null);
            (name, own)
        }).collect() }
    }

    pub(crate) fn of(store: &Store, settings: &Map<String, Value>) -> Self {
        Self::new(store, settings.get(OVERRIDES).and_then(Value::as_object).into_iter().flat_map(|rows| rows.keys().cloned()))
    }

    /// A value that the chat already held stays, even where the model has caught up with it.
    pub(crate) fn keep_differences(&self, before: Option<&Value>, settings: &mut Map<String, Value>) {
        let Some(rows) = settings.get_mut(OVERRIDES).and_then(Value::as_object_mut) else { return };
        for (name, own) in &self.models {
            let Some(row) = rows.get_mut(name).and_then(Value::as_object_mut) else { continue };
            let held = before.map(|rows| &rows[name]);
            row.retain(|key, value| {
                if LEVEL_FIELDS.contains(&key.as_str()) { return true; }
                if held.is_some_and(|held| !held[key.as_str()].is_null()) { return true; }
                let own = match &own[key.as_str()] {
                    Value::Null => client_default(key),
                    seed if key == "seed" => json!({"kind": "value", "value": seed.to_string()}),
                    set => set.clone(),
                };
                !value.is_null() && !same_value(value, &own)
            });
        }
    }
}

/// The values that a person set for one chat, as every native client stores them.
fn apply_values(route: &mut ModelRouteConfig, row: &Value) {
    if let Some(window @ 512..=4_000_000) = row["maxContextLength"].as_u64() {
        route.context_window = window as usize;
    }
    if let Some(output @ 64..=1_000_000) = row["maxOutputTokens"].as_u64() {
        route.max_output_tokens = Some(output as usize);
    }
    // A model can answer in several ways of talking to it. ChatGPT accounts have their own.
    if let Some(protocol) = row["wireProtocol"].as_str().and_then(ModelProtocol::parse)
        .filter(|chosen| ![route.protocol, *chosen].contains(&ModelProtocol::SiwcResponses)) { route.protocol = protocol; }
    // Older phones stored their editor's defaults with every chat. Those say nothing about a model that sets no value.
    let chosen = |key: &str, set: bool| row[key].as_f64().filter(|_| set || !same_value(&row[key], &client_default(key)));
    if let Some(value) = chosen("temperature", route.temperature.is_some()) { route.temperature = Some(value); }
    if let Some(value) = chosen("topP", route.top_p.is_some()) { route.top_p = Some(value); }
    if let Some(value) = row["topK"].as_u64().and_then(|v| u32::try_from(v).ok()).filter(|v| *v > 0) { route.top_k = Some(value); }
    // Zero, an empty text and a cleared seed turn off what the model has by default.
    let generation = &mut route.generation;
    if let Some(value) = row["presencePenalty"].as_f64() { generation.presence_penalty = Some(value).filter(|v| *v != 0.0); }
    if let Some(value) = row["frequencyPenalty"].as_f64() { generation.frequency_penalty = Some(value).filter(|v| *v != 0.0); }
    if let Some(value) = row["repetitionPenalty"].as_f64() { generation.repetition_penalty = Some(value as f32); }
    if let Some(text) = row["stopSequences"].as_str() { generation.stop = crate::config::stop_lines(text); }
    match row["seed"]["kind"].as_str() {
        Some("clear") => generation.seed = None,
        Some("value") => generation.seed = row["seed"]["value"].as_str().and_then(|v| v.parse().ok()).or(generation.seed),
        _ => {}
    }
}

/// The same values as a Mac sends them with a message to another computer.
pub(crate) fn apply_intent(route: &mut ModelRouteConfig, body: &Value) {
    let Some(sent) = body.val_any(&["model_intent", "modelIntent"]).and_then(|intent| intent.get("overrides")) else { return };
    let options = &sent["generation_options"];
    let mut row = json!({
        "temperature": sent["temperature"], "topP": sent["top_p"], "maxOutputTokens": sent["max_output_tokens"], "maxContextLength": sent["max_context_tokens"],
        "topK": options["top_k"], "presencePenalty": options["presence_penalty"], "frequencyPenalty": options["frequency_penalty"],
        "repetitionPenalty": options["repetition_penalty"],
    });
    if let Some(stop) = options["stop"].as_array() {
        row["stopSequences"] = json!(stop.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"));
    }
    if let Some(seed) = options.get("seed") {
        row["seed"] = match seed.as_i64() {
            Some(value) => json!({"kind": "value", "value": value.to_string()}),
            None => json!({"kind": "clear"}),
        };
    }
    apply_values(route, &row);
}

pub(crate) fn stored_route(
    store: &Store, cfg: &crate::config::AppliedConfig, session: Option<&Session>,
) -> Result<ModelRouteConfig, String> {
    let (row, settings) = saved_selection(store, session).map_err(|e| e.to_string())?;
    let (source, model) = crate::model_control::routing::conversation_selection(row.as_deref(), &Value::Null);
    let mut route = crate::model_control::routing::chat_route(store, cfg, source, model)?;
    apply_choices(store, &mut route, session, settings.as_ref(), None)?;
    Ok(route)
}

/// The route of a model that a native client names. The key can be where only that client may read it; then the client
/// hands it over. The address, the protocol and every setting are what Core holds for the model and for this chat.
pub(crate) fn client_route(
    store: &Store, cfg: &crate::config::AppliedConfig, session: Option<&Session>, asked: &Map<String, Value>,
) -> Result<ModelRouteConfig, String> {
    use crate::model_control::{chatgpt_plan, profiles, remote, routing};
    let missing = || "model_not_configured".to_owned();
    let name = asked.str_non_empty(&["profile_id"]).ok_or_else(missing)?;
    let id = name.strip_prefix(CONFIGURED).unwrap_or(name);
    let row = profiles::get(store, id).map_err(|(_, error)| error)?;
    // The client read the key for this version of the model. Another version can have another address.
    if asked.u64_any(&["profile_revision"]).is_some_and(|read| row["revision"].as_u64() != Some(read)) {
        return Err("model_changed".into());
    }
    let mut route = if let Some((source, _)) = id.split_once('/').filter(|_| chatgpt_plan::is_plan_reference(id)) {
        if row["enabled"] == false || row.is_null() { return Err(missing()); }
        chatgpt_plan::route(store, source, id)?
    } else {
        let mut route = match profile_route(store, id) {
            Some((connection, model)) => routing::chat_route(store, cfg, Some(&connection), Some(&model))?,
            None => remote::native_route(store, cfg, &row)?,
        };
        if let Some(key) = asked.str_non_empty(&["api_key"]) { route.api_key = key.to_owned(); }
        route
    };
    let settings = session.map(|session| store.get_kv(&format!("conv_settings:{}", session.id))).transpose().map_err(|e| e.to_string())?.flatten();
    apply_choices(store, &mut route, session, settings.as_ref(), Some(id))?;
    crate::config::ensure_fresh_route_credentials(store, &mut route);
    Ok(route)
}

/// What a chat and its Bot set for the model. The same for every route.
fn apply_choices(
    store: &Store, route: &mut ModelRouteConfig, session: Option<&Session>, settings: Option<&Value>, profile: Option<&str>,
) -> Result<(), String> {
    let left_to_model = Selections::default().apply_overrides_of(store, route, settings, profile);
    if let Some(session) = session {
        let meta = store.get_kv(&session_meta_key(&session.id)).map_err(|e| e.to_string())?.unwrap_or_default();
        let level = own_level(&meta).map(str::to_owned).or_else(|| {
            let bot = bots::metadata_bot_id(&meta).filter(|_| !left_to_model)?;
            crate::runtime_state::normalize_reasoning_effort(bots::get_bot(store, bot)?.reasoning_effort.as_deref())
        });
        if level.is_some() { route.reasoning_effort = level; }
    }
    Ok(())
}

/// Whether a model that the person does not trust with private data may read what this run or page collects.
/// A client only names its model; without a name it is the model of the conversation. A model that Core
/// cannot find counts as one in the cloud.
pub(crate) fn discloses_to_cloud(store: &Store, conversation: Option<&str>, model: Option<&str>) -> bool {
    use nola_modules::LocalModelProcessManager as Local;
    let cfg = crate::config::load_active_config(store);
    let session = conversation.and_then(|id| store.get_session(&crate::runtime_state::resolve_canonical_session_id(store, id)).ok().flatten());
    let settings = session.as_ref().and_then(|session| store.get_kv(&format!("conv_settings:{}", session.id)).ok().flatten());
    let settings = settings.as_ref().map(settings_value);
    let mut named = model.map(str::trim).filter(|name| !name.is_empty());
    if let (None, Some(settings)) = (named, settings.as_ref()) {
        // Another computer runs this chat, with a model that only it knows.
        if settings["executionHostBinding"].is_object() { return true; }
        // The other names are in the stored route.
        named = settings.str_non_empty(&[SELECTION]).filter(|name| name.starts_with("local:") || name.starts_with("connectedHost:"));
    }
    let route = match named {
        Some(name) => {
            let (connection, model) = profile_route(store, name).map_or((None, name.to_owned()), |(connection, model)| (Some(connection), model));
            let route = crate::model_control::routing::chat_route(store, &cfg, connection.as_deref(), Some(&model)).ok();
            // The app itself runs a model that Core does not serve.
            if route.is_none() && name.starts_with("local:") { return false; }
            route
        }
        None => stored_route(store, &cfg, session.as_ref()).ok(),
    };
    route.is_none_or(|route| !Local::may_receive_private_data(&route)
        || !crate::config::resolve_fallback_routes(&cfg, &route).iter().all(Local::may_receive_private_data))
}

pub(crate) fn projected_settings(store: &Store, id: &str, meta: &Value, settings: Option<String>) -> Option<String> {
    let Some(session) = store.get_session(id).ok().flatten() else { return settings };
    let settings = Selections::default().project_with(store, &session, meta, settings, |id, _| bot_model(store, id));
    crate::conversation_knowledge::show(store.get_kv(&crate::conversation_knowledge::key(id)).ok().flatten().as_ref(), settings)
}

/// Turn the model named by a native edit into the row fields of `patch`.
/// Returns whether the settings must keep the name themselves.
pub(crate) fn native_edit(store: &Store, id: &str, requested: Option<&str>, patch: &mut Value) -> Result<bool, (&'static str, String)> {
    let session = store.get_session(id).storage_err()?;
    let meta = store.get_kv(&session_meta_key(id)).storage_err()?.unwrap_or(Value::Null);
    let settings = store.get_kv(&format!("conv_settings:{id}")).storage_err()?;
    let settings = settings.map(|raw| raw.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(raw))
        .and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let mut names = Selections::default();
    let current = session.as_ref().and_then(|s| names.selection(store, s, &meta, &settings, |id| bot_model(store, id)));
    let route = requested.and_then(|name| names.route(store, name));
    let keep = requested.is_some() && route.is_none();
    if let Some(fields) = patch.as_object_mut() {
        fields.remove("selectedModelId");
        fields.remove("selectedModelSource");
    }
    // Saving unrelated settings must not turn an inherited model into a choice.
    if current.as_deref() == requested { return Ok(keep); }
    let inherited = bots::metadata_bot_id(&meta).and_then(|bot| bots::get_bot(store, bot)).and_then(|bot| bot.model_override)
        .and_then(|model| names.requested_name(store, model.trim()));
    match route.filter(|_| inherited.as_deref() != requested) {
        Some((connection, model)) => {
            patch["selectedModelSource"] = json!(connection);
            patch["selectedModelId"] = json!(model);
        }
        None => {
            patch["selectedModelSource"] = json!("");
            patch["selectedModelId"] = Value::Null;
        }
    }
    Ok(keep)
}

fn model_parameters(store: &Store, name: &str) -> Value {
    // A Mac keeps the settings of a model that it runs itself under its own name.
    let id = name.strip_prefix(CONFIGURED).or_else(|| name.strip_prefix("local:")).unwrap_or(name);
    store.get_module_record::<Value>("model", id).ok().flatten()
        .and_then(|row| serde_json::from_str(row["parameters_json"].as_str()?).ok()).unwrap_or_default()
}

/// What a person wrote for a model, wherever it is used.
pub(crate) fn model_words(store: &Store, name: &str) -> Option<String> {
    model_parameters(store, name).str_non_empty(&["customSystemPrompt"]).map(|text| text.trim().to_owned())
}

/// What a person wrote for the model of this chat. The chat's own words come before those of the model.
pub(crate) fn own_presentation(store: &Store, id: &str) -> Value {
    let settings = store.get_kv(&format!("conv_settings:{id}")).ok().flatten().unwrap_or_default();
    let settings = settings_value(&settings);
    let empty = Map::new();
    let fields = settings.as_object().unwrap_or(&empty);
    let name = if fields.get("executionHostBinding").is_some_and(Value::is_object) { Some("execution-host".to_owned()) } else {
        let meta = store.get_kv(&session_meta_key(id)).ok().flatten().unwrap_or_default();
        let mut names = Selections::default();
        store.get_session(id).ok().flatten()
            .and_then(|session| names.selection(store, &session, &meta, fields, |id| bot_model(store, id)))
            .or_else(|| names.default_name(store))
    };
    let Some(name) = name else { return Value::Null };
    let model = model_parameters(store, &name);
    let chat = &settings["clientModelPresentation"][&name];
    ["customSystemPrompt", "responseStyle"].into_iter()
        .filter_map(|field| Some((field.to_owned(), [chat, &model].into_iter().find(|row| row[field].is_string())?[field].clone())))
        .collect::<Map<_, _>>().into()
}

pub(crate) fn drop_name(settings: &mut Map<String, Value>) { settings.remove(SELECTION); }

/// A native client keeps the thinking level with its settings for one model. For
/// Core it belongs to the chat, so that the Web, the terminal and a queued message
/// use the same one. Returns the model whose settings brought a level.
pub(crate) fn native_level(
    store: &Store, id: &str, requested: Option<&str>, rows: &Map<String, Value>, patch: &mut Value,
) -> Result<Option<String>, (&'static str, String)> {
    if !rows.values().any(|row| LEVEL_FIELDS.iter().any(|key| row.get(*key).is_some())) { return Ok(None); }
    let session = store.get_session(id).storage_err()?;
    let meta = store.get_kv(&session_meta_key(id)).storage_err()?.unwrap_or(Value::Null);
    let name = requested.map(str::to_owned).or_else(|| {
        let settings = store.get_kv(&format!("conv_settings:{id}")).ok().flatten();
        let settings = settings.as_ref().map(|raw| settings_value(raw).into_owned()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let mut names = Selections::default();
        names.selection(store, session.as_ref()?, &meta, &settings, |id| bot_model(store, id)).or_else(|| names.default_name(store))
    });
    let Some(name) = name.or_else(|| rows.keys().next().filter(|_| rows.len() == 1).cloned()) else { return Ok(None) };
    let Some(level) = rows.get(&name).and_then(|row| sent_level(store, &name, row)) else { return Ok(None) };
    // Saving unrelated settings must not turn a Bot's level into the chat's own.
    let bot = bots::metadata_bot_id(&meta).filter(|_| own_level(&meta).is_none()).and_then(|bot| bots::get_bot(store, bot));
    let inherited = bot.and_then(|bot| crate::runtime_state::normalize_reasoning_effort(bot.reasoning_effort.as_deref()));
    if patch.get("reasoningEffort").is_none() && (level.is_none() || level != inherited) { patch["reasoningEffort"] = json!(level); }
    Ok(level.map(|_| name))
}

/// Earlier versions left a level that a native client chose where only that client
/// looked, and kept copies of the model's own values that hid later changes of the model.
fn settle_levels(store: &Store) -> Result<(), StoreError> {
    if store.get_kv(LEVELS_SETTLED)?.is_some() { return Ok(()); }
    let mut names = Selections::default();
    let mut found = Vec::new();
    let mut models = std::collections::BTreeSet::new();
    for (key, raw) in store.list_kv_prefix("conv_settings:")? {
        let Value::Object(settings) = settings_value(&raw).into_owned() else { continue };
        let Some(rows) = settings.get(OVERRIDES).and_then(Value::as_object).filter(|rows| !rows.is_empty()) else { continue };
        models.extend(rows.keys().cloned());
        let id = key.trim_start_matches("conv_settings:");
        let Some(session) = store.get_session(id)? else { continue };
        let meta = store.get_kv(&session_meta_key(id))?.unwrap_or_default();
        let name = names.selection(store, &session, &meta, &settings, |id| bot_model(store, id)).or_else(|| names.default_name(store));
        let level = name.and_then(|name| Some((sent_level(store, &name, settings[OVERRIDES].get(&name)?)??, name)));
        found.push((id.to_owned(), key.clone(), level));
    }
    let models = SentSettings::new(store, models);
    store.with_write_tx(|tx| {
        for (id, key, level) in &found {
            let Some(raw) = tx.get_kv(key)? else { continue };
            let Value::Object(mut settings) = settings_value(&raw).into_owned() else { continue };
            models.keep_differences(None, &mut settings);
            if let Some((_, name)) = level { forget_level(&mut settings, name); }
            let next = json!(Value::Object(settings).to_string());
            if next != raw { tx.set_kv(key, &next)?; }
            let Some((level, _)) = level else { continue };
            if own_level(&tx.get_kv(&session_meta_key(id))?.unwrap_or_default()).is_none() { save_level(tx, id, level)?; }
        }
        tx.set_kv(LEVELS_SETTLED, &json!(1))
    })
}

/// Earlier versions wrote the native name into the row itself, where neither
/// Web nor a Core run understood it. Resolve those once.
pub(crate) fn settle(store: &Store) -> Result<(), StoreError> {
    settle_models(store)?;
    settle_levels(store)?;
    crate::conversation_knowledge::settle(store)?;
    forget_phone_summaries(store)
}

/// Earlier phones had summaries of a chat or of the calendar written beside the chat. Nothing reads them any more.
fn forget_phone_summaries(store: &Store) -> Result<(), StoreError> {
    let mut old = Vec::new();
    for prefix in ["aux_slot:", "aux_op:", "aux_source:", "aux_conv_sources:", "host_aux_op:"] {
        old.extend(store.list_kv_prefix(prefix)?.into_iter().map(|(key, _)| key));
    }
    if old.is_empty() { return Ok(()); }
    store.with_write_tx(|tx| {
        for key in &old { tx.delete_kv(key)?; }
        Ok(())
    })
}

fn settle_models(store: &Store) -> Result<(), StoreError> {
    if store.get_kv(SETTLED)?.is_some() { return Ok(()); }
    let mut names = Selections::default();
    let sessions = store.list_sessions(1_000_000)?;
    let _ = names.profiles(store, false);
    let bots = bots::try_list_bots_filtered(store, false, None)?;
    store.with_write_tx(|tx| {
        for listed in &sessions {
            let Some(mut session) = tx.get_session(&listed.id)? else { continue };
            let settings_key = format!("conv_settings:{}", session.id);
            let raw = tx.get_kv(&settings_key)?;
            let mut settings = raw.as_ref().and_then(|raw| match raw.as_str() {
                Some(text) => serde_json::from_str::<Value>(text).ok(),
                None => Some(raw.clone()),
            }).and_then(|v| v.as_object().cloned()).unwrap_or_default();
            let named_row = session.model_id.as_deref().is_some_and(is_native_name);
            let before = settings.clone();
            if session.model_id.is_none() || named_row {
                names.absorb(store, &mut session, &mut settings);
            } else if settings.get(SELECTION).and_then(Value::as_str).is_some_and(|s| s.starts_with(CONFIGURED)) {
                settings.remove(SELECTION); // Web chose a model after the native client did.
            }
            if session.model_id != listed.model_id || session.model_connection != listed.model_connection { tx.upsert_session(&session)?; }
            if settings != before { tx.set_kv(&settings_key, &json!(Value::Object(settings).to_string()))?; }
            for (key, field) in [(session_meta_key(&session.id), "selectedModelId"), (crate::runtime_state::session_draft_key(&session.id), "model_override")] {
                let Some(mut record) = tx.get_kv(&key)? else { continue };
                if !record[field].as_str().is_some_and(is_native_name) { continue; }
                // A Bot conversation was only pinned because opening it re-sent the Bot's own model.
                let bound = bots::metadata_bot_id(&record).is_some();
                match session.model_id.as_deref().filter(|_| !bound) {
                    Some(model) => record[field] = json!(model),
                    None => if let Some(fields) = record.as_object_mut() { fields.remove(field); fields.remove("modelExplicit"); },
                }
                tx.set_kv(&key, &record)?;
            }
        }
        for bot in &bots {
            let Some(saved) = bot.model_override.as_deref().filter(|_| !crate::execution_backends::is_external_backend(bot.execution_backend.as_deref())) else { continue };
            let id = names.web_id(store, saved);
            if id == saved { continue; }
            let Some(mut record) = tx.get_module_record::<Value>("bot", &bot.id)? else { continue };
            record["model_override"] = json!(id);
            tx.put_module_record("bot", &bot.id, &record)?;
        }
        tx.set_kv(SETTLED, &json!(1))
    })
}
