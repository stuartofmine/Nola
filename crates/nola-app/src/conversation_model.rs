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
use nola_types::{ModelRouteConfig, Session};
use serde_json::{json, Map, Value};
use std::{borrow::Cow, collections::HashMap};

const SELECTION: &str = "modelSelectionID";
const CONFIGURED: &str = "configured:";
const SETTLED: &str = "conversation_models_in_session";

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

    /// Apply only the active profile's explicit limits. Omitted fields follow
    /// the live catalog; settings for other models stay dormant on a switch.
    pub(crate) fn apply_limits(&mut self, store: &Store, route: &mut ModelRouteConfig, settings: Option<&Value>) {
        let Some(settings) = settings else { return };
        let settings = settings_value(settings);
        let Some(rows) = settings["modelOverrides"].as_object() else { return };
        // Most conversations inherit both values. Avoid reading the profile
        // catalog for rows that only contain sampling and presentation options.
        if !rows.values().any(|row| row["maxContextLength"].is_u64() || row["maxOutputTokens"].is_u64()) {
            return;
        }
        let key = if route.connection_id.starts_with(CONFIGURED) && route.endpoint.is_empty() {
            Cow::Borrowed(&route.connection_id)
        } else {
            let pair = (route.connection_id.clone(), route.model.clone());
            let Some(id) = self.profiles(store, false).by_route.get(&pair) else { return };
            Cow::Owned(format!("{CONFIGURED}{id}"))
        };
        let Some(row) = rows.get(key.as_str()) else { return };
        if let Some(window @ 512..=4_000_000) = row["maxContextLength"].as_u64() {
            route.context_window = window as usize;
        }
        if let Some(output @ 64..=1_000_000) = row["maxOutputTokens"].as_u64() {
            route.max_output_tokens = Some(output as usize);
        }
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
        self.apply_limits(store, &mut route, settings);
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
        if bot_model.is_none() && fields.get(SELECTION).and_then(Value::as_str) == next.as_deref() { return settings; }
        if let Some(id) = bot_model { fields.insert("botModelOverride".into(), json!(id)); }
        match next {
            Some(name) => { fields.insert(SELECTION.into(), json!(name)); }
            None => { fields.remove(SELECTION); }
        }
        Some(Value::Object(fields).to_string())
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

pub(crate) fn stored_route(
    store: &Store, cfg: &crate::config::AppliedConfig, session: Option<&Session>,
) -> Result<ModelRouteConfig, String> {
    let (row, settings) = saved_selection(store, session).map_err(|e| e.to_string())?;
    let (source, model) = crate::model_control::routing::conversation_selection(row.as_deref(), &Value::Null);
    let mut route = crate::model_control::routing::chat_route(store, cfg, source, model)?;
    Selections::default().apply_limits(store, &mut route, settings.as_ref());
    Ok(route)
}

pub(crate) fn projected_settings(store: &Store, id: &str, meta: &Value, settings: Option<String>) -> Option<String> {
    match store.get_session(id).ok().flatten() {
        Some(session) => Selections::default().project_with(store, &session, meta, settings, |id, _| bot_model(store, id)),
        None => settings,
    }
}

/// The profile a conversation's run uses, for clients that need its declaration.
pub(crate) fn profile_id(store: &Store, session: &Session, meta: &Value) -> Option<String> {
    Selections::default().selection(store, session, meta, &Map::new(), |id| bot_model(store, id))?.strip_prefix(CONFIGURED).map(str::to_owned)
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

pub(crate) fn drop_name(settings: &mut Map<String, Value>) { settings.remove(SELECTION); }

/// Earlier versions wrote the native name into the row itself, where neither
/// Web nor a Core run understood it. Resolve those once.
pub(crate) fn settle(store: &Store) -> Result<(), StoreError> {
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
