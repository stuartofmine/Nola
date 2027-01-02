// SPDX-License-Identifier: AGPL-3.0-only
//! Core-owned Bot bindings, live presentation and turn diagnostics.
use crate::json_args::{JsonValueExt, StorageErrExt};
use crate::runtime_state::resolve_canonical_session_id;
use crate::web_api::session_meta_key;
use nola_engine::bot_context::BotPrompt;
use nola_modules::bots::{self, BotRecord};
use nola_store::{Store, StoreError};
use serde_json::{json, Value};
use std::borrow::Cow;

/// Metadata wins even if the referenced Bot has been deleted. Retain the
/// published object-valued settings fallback for existing conversations.
/// Serialized client preferences alone never authorize document access.
pub(crate) fn binding_id(
    get: &dyn Fn(&str) -> Result<Option<Value>, StoreError>,
    id: &str,
) -> Result<Option<String>, StoreError> {
    if let Some(meta) = get(&session_meta_key(id))? {
        if let Some(bot_id) = bots::metadata_bot_id(&meta) {
            return Ok(Some(bot_id.to_owned()));
        }
    }
    let settings = get(&format!("conv_settings:{id}"))?;
    Ok(settings.as_ref()
        .filter(|s| !s["executionHostBinding"].is_object())
        .and_then(bots::metadata_bot_id)
        .map(str::to_owned))
}

pub fn conversation_bot_record(store: &Store, id: &str) -> Option<BotRecord> {
    let id = resolve_canonical_session_id(store, id);
    bound_bot(store, &id)
}

fn bound_bot(store: &Store, canonical: &str) -> Option<BotRecord> {
    let id = store
        .with_kv_snapshot(|get| binding_id(get, canonical))
        .ok()??;
    let bot = bots::get_bot(store, &id)?;
    #[cfg(target_os = "ios")]
    let bot = {
        use nola_modules::ios_workspace;
        let mut bot = bot;
        // Project only the bound Bot. Keep its persisted revision and the
        // original record intact for subsequent compare-and-swap edits.
        if let Some(saved) = ios_workspace::bot_app_root(std::path::Path::new(&bot.workspace_path)) {
            let database = store.database_path().ok()??;
            let app = database.parent()?;
            if saved != app && ios_workspace::is_app_root(app) {
                let moved = bots::existing_bot_workspace(&app.join("bots"), &bot).ok()?;
                bot.workspace_path = moved.to_string_lossy().into_owned();
            }
        }
        bot
    };
    Some(bot)
}

/// What a conversation itself keeps of its Bot. Clients see the live record; this is for when the Bot is gone.
fn binding(bot: &BotRecord) -> (Value, Value) {
    let shown = json!({"botId": bot.id, "botName": bot.name, "botAvatarColor": bot.avatar_color, "botAvatarImage": bot.avatar_image});
    let mut meta = shown.clone();
    for (key, value) in [("title", json!(bot.name)), ("titleSource", json!("bot_default")), ("bot_id", json!(bot.id)), ("workspaceRoot", json!(bot.workspace_path))] {
        meta[key] = value;
    }
    let mut settings = shown;
    for (keys, value) in [
        (&["executionBackend"][..], &bot.execution_backend), (&["botModelOverride"], &bot.model_override),
        (&["botReasoningEffort", "reasoningEffort"], &bot.reasoning_effort),
        (&["botPermissionProfile", "permissionModeRawValue", "permissionProfile"], &bot.permission_profile),
    ] {
        for key in keys { if let Some(value) = value { settings[*key] = json!(value); } }
    }
    (meta, settings)
}

type Outcome = Result<Value, (&'static str, String)>;

/// The Bot with a workspace that can be written to, if this client may use it.
fn ready_bot(store: &Store, suite: &nola_modules::ModulesSuite, args: &Value, id: &str) -> Result<BotRecord, (&'static str, String)> {
    let mobile = args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false);
    let (mut bot, root) = crate::daemon::requested_bot(store, suite, id, mobile)?;
    if !bot.enabled { return Err(("forbidden", "bot_paused".into())); }
    bots::ensure_writable_bot_workspace(store, &root, &mut bot).map_err(|e| ("io_error", e))?;
    Ok(bot)
}

/// The Bot may change between reading it and writing the conversation.
fn same_bot(tx: &nola_store::StoreTx<'_>, bot: &BotRecord) -> Result<bool, StoreError> {
    Ok(tx.get_module_record::<BotRecord>(bots::KIND_BOT, &bot.id)?.as_ref() == Some(bot))
}

fn bot_changed() -> (&'static str, String) { ("revision_conflict", "bot_settings_changed".into()) }

pub(crate) fn create(store: &Store, suite: &nola_modules::ModulesSuite, args: &Value) -> Outcome {
    let bot_id = args.str_non_empty(&["bot_id", "botId", "id"]).ok_or(("invalid_argument", "missing bot_id".to_owned()))?;
    let bot = ready_bot(store, suite, args, bot_id)?;
    let id = args.str_non_empty(&["conversation_id", "conversationId"]).map_or_else(nola_types::new_id, str::to_owned);
    let title = args.str_non_empty(&["title"]).unwrap_or(&bot.name).to_owned();
    let now = nola_types::now_ms();
    let session = nola_types::Session {
        id: id.clone(), title: title.clone(), workspace_root: bot.workspace_path.clone(),
        model_connection: None, model_id: None, created_at_ms: now, updated_at_ms: now,
    };
    let (mut meta, settings) = binding(&bot);
    meta["title"] = json!(title);
    meta["revision"] = json!(1);
    meta["configurationRevision"] = json!(1);
    // A repeated mobile tap must not rebind an existing conversation.
    let created = store.with_write_tx(|tx| {
        if crate::runtime_state::session_in_snapshot(&tx.snapshot(), &id)?.is_some() || tx.conversation_deleted(&id)? { return Ok(Some(false)); }
        if !same_bot(tx, &bot)? { return Ok(None); }
        tx.upsert_session(&session)?;
        tx.set_kv(&session_meta_key(&id), &meta)?;
        tx.set_kv(&format!("conv_settings:{id}"), &settings)?;
        Ok(Some(true))
    }).storage_err()?.ok_or_else(bot_changed)?;
    if !created { return Err(("conflict", "Conversation id is already in use or retired".into())); }
    Ok(json!({
        "conversation_id": id, "conversationId": id, "title": title, "bot": bot,
        "workspace_root": bot.workspace_path, "workspaceRoot": bot.workspace_path,
    }))
}

/// A person picked a Bot, or a model instead of the Bot, beside the message field. A conversation
/// without messages simply changes. A Bot has its own memory and folder, so one that already has
/// messages stays as it is, and the Bot answers in a new conversation that takes over the draft.
pub(crate) fn choose(store: &Store, suite: &nola_modules::ModulesSuite, args: &Value) -> Outcome {
    let bot = args.str_non_empty(&["bot_id", "botId"]).map(|id| ready_bot(store, suite, args, id)).transpose()?;
    let current = args.str_non_empty(&["conversation_id", "conversationId"]).map(|id| resolve_canonical_session_id(store, id))
        .filter(|id| matches!(store.get_session(id), Ok(Some(_)) | Err(_)));
    let empty = match &current {
        Some(id) => store.latest_event_sequence(id).storage_err()? == 0 && crate::shared_conversation_runtime().active_run_id(id).is_none(),
        None => false,
    };
    let answer = |id: &str, created: bool| json!({"ok": true, "conversation_id": id, "conversationId": id, "created": created, "bot_id": bot.as_ref().map(|b| &b.id)});
    let (Some(id), true) = (&current, empty) else {
        let Some(bot) = &bot else {
            // Without messages there is nothing to leave; with messages the Bot stays and only its model changes.
            return Err(match current { Some(_) => ("conflict", "conversation_has_messages".into()), None => ("conversation_not_found", "Conversation not found".into()) });
        };
        let made = create(store, suite, &json!({"bot_id": bot.id, "mobile_client": args["mobile_client"]}))?;
        let id = made.str_or(&["conversation_id"], "").to_owned();
        if let Some(old) = current.filter(|_| args["move_draft"] == true) { move_draft(store, &old, &id)?; }
        return Ok(answer(&id, true));
    };
    if store.with_kv_snapshot(|get| binding_id(get, id)).storage_err()? == bot.as_ref().map(|b| b.id.clone()) { return Ok(answer(id, false)); }
    let workspace = bot.as_ref().map_or_else(|| crate::web_api::host_effective_default_workspace(store, suite).display().to_string(), |b| b.workspace_path.clone());
    // What was chosen for the earlier partner does not hold for the next one.
    let reset = json!({"model_override": null, "reasoning_effort": null, "execution_backend": null});
    crate::runtime_state::patch_control_with_commit(store, &crate::shared_conversation_runtime(), id, &reset, None, |tx| {
        if tx.latest_event_sequence(id)? != 0 { return Err(StoreError::Conflict("conversation_has_messages".into())); }
        if let Some(bot) = &bot { if !same_bot(tx, bot)? { return Err(StoreError::Conflict("bot_settings_changed".into())); } }
        let Some(mut session) = tx.get_session(id)? else { return Err(StoreError::Conflict("conversation changed".into())) };
        session.workspace_root = workspace.clone();
        session.updated_at_ms = nola_types::now_ms();
        let (mut shown, chosen) = bot.as_ref().map_or((json!({}), json!({})), binding);
        let (meta_key, settings_key) = (session_meta_key(id), format!("conv_settings:{id}"));
        let mut meta = tx.get_kv(&meta_key)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
        // A name that the person gave the conversation stays.
        if nola_engine::conversation_title::manual_title(&Value::Null, &meta) {
            for key in ["title", "titleSource"] { shown[key] = meta[key].clone(); }
        } else { session.title = bot.as_ref().map(|b| b.name.clone()).unwrap_or_default(); }
        tx.upsert_session(&session)?;
        rebind(&mut meta, shown, &["title", "titleSource", "workspaceRoot"]);
        meta["revision"] = json!(meta["revision"].as_i64().unwrap_or(1) + 1);
        let saved = tx.get_kv(&settings_key)?;
        let text = saved.as_ref().and_then(Value::as_str).map(|raw| serde_json::from_str::<Value>(raw).unwrap_or_default());
        let encoded = text.is_some();
        let mut settings = text.or(saved).filter(Value::is_object).unwrap_or_else(|| json!({}));
        rebind(&mut settings, chosen, &["executionBackend", "reasoningEffort", "permissionProfile", "permissionModeRawValue", "modelSelectionID"]);
        tx.set_kv(&meta_key, &meta)?;
        tx.set_kv(&settings_key, &if encoded { json!(settings.to_string()) } else { settings })?;
        tx.delete_kv(&snapshot_key(id)).map(drop)
    })?;
    Ok(answer(id, false))
}

/// Replace everything about the earlier Bot, and the values that came with it.
fn rebind(row: &mut Value, next: Value, with: &[&str]) {
    let Some(fields) = row.as_object_mut() else { return };
    fields.retain(|key, _| !with.contains(&key.as_str()) && !["botId", "bot_id", "botName", "bot_name", "botAvatar", "bot_avatar",
        "botModel", "bot_model", "botReasoning", "bot_reasoning", "botPermission", "bot_permission", "botEnabled"].iter().any(|old| key.starts_with(old)));
    if let Value::Object(next) = next { fields.extend(next); }
}

fn move_draft(store: &Store, from: &str, to: &str) -> Result<(), (&'static str, String)> {
    const FIELDS: [&str; 3] = ["draft_text", "draft_attachments", "draft_experts"];
    let key = crate::runtime_state::session_draft_key;
    store.with_write_tx(|tx| {
        let Some(mut old) = tx.get_kv(&key(from))?.filter(Value::is_object) else { return Ok(()) };
        let mut next = tx.get_kv(&key(to))?.filter(Value::is_object).unwrap_or_else(|| json!({}));
        for field in FIELDS {
            if let Some(value) = old.as_object_mut().and_then(|old| old.remove(field)) { next[field] = value; }
        }
        for row in [&mut old, &mut next] { row["updated_at_ms"] = json!(nola_types::now_ms()); }
        tx.set_kv(&key(from), &old)?;
        tx.set_kv(&key(to), &next)
    }).storage_err()
}

/// Keep the existing directory and preview limits. Bound each batch because
/// older metadata rows may include a full inline avatar.
pub(crate) fn recent_sessions(
    store: &Store,
    bot_id: &str,
) -> Result<(usize, Vec<Value>), StoreError> {
    let mut count = 0;
    let mut recent = Vec::new();
    for batch in store.list_sessions(500)?.chunks(32) {
        let keys: Vec<_> = batch.iter().map(|s| session_meta_key(&s.id)).collect();
        let meta = store.get_kv_batch(&keys)?;
        for (session, key) in batch.iter().zip(keys) {
            if meta.get(&key).and_then(bots::metadata_bot_id) != Some(bot_id) {
                continue;
            }
            count += 1;
            if recent.len() < 12 {
                recent.push(json!({
                    "conversation_id": session.id, "conversationId": session.id,
                    "title": session.title, "updated_at_ms": session.updated_at_ms,
                }));
            }
        }
    }
    Ok((count, recent))
}

/// Never restore a deliberately cleared avatar or model from a stale alias.
/// Missing records keep the historical display metadata of a deleted Bot.
#[derive(Clone, Default)]
pub(crate) struct BotIdentity {
    pub id: Option<String>,
    pub name: Option<String>,
    pub color: Option<String>,
    pub image: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub permission_profile: Option<String>,
    pub execution_backend: Option<String>,
    pub enabled: Option<bool>,
}

impl BotIdentity {
    /// Resolve the name lazily so ordinary and locked directory entries never fetch chat content.
    pub(crate) fn display_title(
        &self, session: &nola_types::Session, meta: &Value, has_messages: bool,
        first_caption: impl FnOnce() -> Option<String>,
    ) -> String {
        let name = self.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let bot_default = meta["titleSource"] == "bot_default"
            || (self.id.is_some() && name.is_some_and(|n| session.title.trim().eq_ignore_ascii_case(n)));
        if bot_default && !nola_engine::conversation_title::manual_title(&Value::Null, meta) {
            if !has_messages {
                if let Some(name) = name { return name.to_owned(); }
            } else if let Some(title) = first_caption().filter(|s| !s.is_empty()) {
                return title;
            }
        }
        session.title.clone()
    }

    fn from_record(bot: BotRecord) -> Self {
        let filled = |s: &String| !s.trim().is_empty();
        Self {
            id: Some(bot.id),
            name: Some(bot.name),
            color: bot.avatar_color.filter(filled),
            image: bot.avatar_image.filter(filled),
            model: bot.model_override.filter(filled),
            reasoning_effort: bot.reasoning_effort.filter(filled),
            permission_profile: bot.permission_profile.filter(filled),
            execution_backend: bot.execution_backend.filter(filled),
            enabled: Some(bot.enabled),
        }
    }

    pub fn resolve(store: &Store, meta: &Value, settings: &Value) -> Self {
        Self::resolve_with(meta, settings, |id| bots::get_bot(store, id).map(Self::from_record))
    }

    pub(crate) fn resolve_with(meta: &Value, settings: &Value, lookup: impl FnOnce(&str) -> Option<Self>) -> Self {
        let Some(id) = bots::metadata_bot_id(meta).or_else(|| bots::metadata_bot_id(settings))
        else {
            return Self::default();
        };
        // A paired host owns its Bot. Its receipt is a display snapshot only:
        // a matching local id must never substitute a different Bot or its docs.
        if bots::metadata_bot_id(meta).is_none() && settings["executionHostBinding"].is_object() {
            let field = |keys: &[&str]| settings.str_non_empty(keys).map(str::to_owned);
            return Self {
                id: Some(id.to_owned()),
                name: field(&["botName", "bot_name"]),
                color: field(&["botAvatarColor", "bot_avatar_color"]),
                image: field(&["botAvatarImage", "bot_avatar_image"]),
                model: field(&["botModelOverride", "bot_model_override"]),
                reasoning_effort: field(&["botReasoningEffort", "bot_reasoning_effort"]),
                permission_profile: field(&["botPermissionProfile", "bot_permission_profile"]),
                execution_backend: field(&["executionBackend", "execution_backend"]),
                enabled: settings.bool_any(&["botEnabled", "bot_enabled"]),
            };
        }
        if let Some(identity) = lookup(id) {
            identity
        } else {
            Self {
                id: Some(id.to_owned()),
                name: meta
                    .str_non_empty(&["botName", "bot_name"])
                    .map(str::to_owned),
                color: meta
                    .str_non_empty(&["botAvatarColor", "bot_avatar_color"])
                    .map(str::to_owned),
                image: meta
                    .str_non_empty(&["botAvatarImage", "bot_avatar_image"])
                    .map(str::to_owned),
                model: None,
                reasoning_effort: None,
                permission_profile: None,
                execution_backend: meta
                    .str_non_empty(&["execution_backend", "executionBackend"])
                    .map(str::to_owned),
                enabled: Some(true),
            }
        }
    }
}

// Control writes keep the explicit choice in session metadata. The saved
// settings may still contain the Bot's backend from conversation creation.
fn explicit_backend(meta: &Value) -> Option<&str> {
    if meta.bool_any(&["executionBackendExplicit", "execution_backend_explicit"]) != Some(true) {
        return None;
    }
    meta.str_non_empty(&["execution_backend", "executionBackend"])
}

/// Lives only for this directory request. Cache the current local identity,
/// never the per-conversation fallback or a paired Host's display snapshot.
#[derive(Default)]
pub(crate) struct DirectoryBots(std::collections::HashMap<String, Option<BotIdentity>>);

impl DirectoryBots {
    fn get(&mut self, store: &Store, id: &str) -> Option<&BotIdentity> {
        self.0.entry(id.to_owned()).or_insert_with(|| bots::get_bot(store, id).map(BotIdentity::from_record)).as_ref()
    }

    pub fn header(&mut self, store: &Store, meta: &Value) -> Cow<'_, BotIdentity> {
        let Some(id) = bots::metadata_bot_id(meta) else { return Cow::Owned(BotIdentity::default()) };
        match self.get(store, id) {
            Some(bot) => Cow::Borrowed(bot),
            None => Cow::Owned(BotIdentity::resolve_with(meta, &Value::Null, |_| None)),
        }
    }

    pub fn settings(&mut self, store: &Store, meta: &Value, raw: Option<String>) -> Option<String> {
        if matches!(raw.as_deref(), None | Some("{}")) && bots::metadata_bot_id(meta).is_none() {
            return raw;
        }
        merge_settings(raw, explicit_backend(meta), |fields| {
            BotIdentity::resolve_with(meta, fields, |id| self.get(store, id).cloned())
        })
    }
}

pub(crate) fn live_settings(store: &Store, meta: &Value, raw: Option<String>) -> Option<String> {
    merge_settings(raw, explicit_backend(meta), |fields| BotIdentity::resolve(store, meta, fields))
}

/// Use the already projected header so a concurrent edit cannot produce a
/// different name or avatar in the settings of the very same response.
pub(crate) fn settings_from_header(
    store: &Store,
    header: &Value,
    raw: Option<String>,
) -> Option<String> {
    // The header already resolved the session override. Its display fallback
    // must not turn an absent backend into an explicit selection.
    let backend = header.str_non_empty(&["executionBackend"])
        .filter(|&id| id != "nola-v2" && bots::metadata_bot_id(header).is_some());
    merge_settings(raw, backend, |fields| {
        if let Some(id) = bots::metadata_bot_id(header) {
            BotIdentity {
                id: Some(id.to_owned()),
                name: header["botName"].as_str().map(str::to_owned),
                color: header["botAvatarColor"].as_str().map(str::to_owned),
                image: header["botAvatarImage"].as_str().map(str::to_owned),
                model: header["botModelOverride"].as_str().map(str::to_owned),
                reasoning_effort: header["botReasoningEffort"].as_str().map(str::to_owned),
                permission_profile: header["botPermissionProfile"].as_str().map(str::to_owned),
                execution_backend: header["botExecutionBackend"].as_str().map(str::to_owned),
                enabled: header["botEnabled"].as_bool(),
            }
        } else {
            BotIdentity::resolve(store, header, fields)
        }
    })
}

fn merge_settings(
    raw: Option<String>,
    backend: Option<&str>,
    resolve: impl FnOnce(&Value) -> BotIdentity,
) -> Option<String> {
    let Ok(mut fields @ Value::Object(_)) = serde_json::from_str(raw.as_deref().unwrap_or("{}"))
    else {
        return raw;
    };
    let identity = resolve(&fields);
    if identity.id.is_none() {
        return raw;
    }
    let map = fields.as_object_mut()?;
    let live_model = identity.model.clone();
    for (key, alias, value) in [
        ("botId", "bot_id", identity.id),
        ("botName", "bot_name", identity.name),
        ("botAvatarColor", "bot_avatar_color", identity.color),
        ("botAvatarImage", "bot_avatar_image", identity.image),
        ("botModelOverride", "bot_model_override", identity.model),
        ("botReasoningEffort", "bot_reasoning_effort", identity.reasoning_effort.clone()),
        ("botPermissionProfile", "bot_permission_profile", identity.permission_profile.clone()),
    ] {
        let had_alias = map.remove(alias).is_some();
        if let Some(s) = value {
            if had_alias {
                map.insert(alias.to_owned(), Value::String(s.clone()));
            }
            map.insert(key.to_owned(), Value::String(s));
        } else {
            map.remove(key);
        }
    }
    if let Some(enabled) = identity.enabled {
        map.insert("botEnabled".to_owned(), Value::Bool(enabled));
    }
    let explicit_conv_backend = map
        .get("executionBackendExplicit")
        .or_else(|| map.get("execution_backend_explicit"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let explicit_conv_model = map
        .get("modelExplicit")
        .or_else(|| map.get("model_explicit"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(id) = backend.filter(|&id| Some(id) != identity.execution_backend.as_deref()) {
        map.remove("execution_backend");
        map.insert("executionBackend".to_owned(), json!(id));
    } else if !explicit_conv_backend {
        if let Some(s) = identity.execution_backend {
            let is_external = crate::execution_backends::is_external_backend(Some(s.as_str()));
            map.insert("executionBackend".to_owned(), Value::String(s.clone()));
            if is_external && !explicit_conv_model {
                if let Some(ref m) = live_model {
                    let ext_map = map
                        .entry("externalExecutionModelIDs".to_owned())
                        .or_insert_with(|| Value::Object(serde_json::Map::new()));
                    if let Some(obj) = ext_map.as_object_mut() {
                        obj.insert(s, Value::String(m.clone()));
                    }
                }
            }
        } else {
            map.remove("executionBackend");
            map.remove("execution_backend");
        }
    }
    let explicit_conv_effort = map
        .get("reasoningEffortExplicit")
        .or_else(|| map.get("reasoning_effort_explicit"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !explicit_conv_effort {
        if let Some(s) = identity.reasoning_effort {
            map.insert("reasoningEffort".to_owned(), Value::String(s));
        } else {
            map.remove("reasoningEffort");
            map.remove("reasoning_effort");
        }
    }
    let explicit_conv_perm = map
        .get("permissionProfileExplicit")
        .or_else(|| map.get("permission_profile_explicit"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !explicit_conv_perm {
        if let Some(s) = identity.permission_profile {
            map.insert("permissionProfile".to_owned(), Value::String(s.clone()));
            map.insert("permissionModeRawValue".to_owned(), Value::String(s));
        } else {
            map.remove("permissionProfile");
            map.remove("permission_profile");
            map.remove("permissionModeRawValue");
        }
    }
    Some(fields.to_string())
}

fn snapshot_key(id: &str) -> String {
    format!("bot_context:{id}")
}

pub(crate) fn latest(
    store: &Store,
    raw_id: &str,
    mobile: bool,
) -> Result<Value, (&'static str, String)> {
    let id = resolve_canonical_session_id(store, raw_id);
    let bot =
        bound_bot(store, &id).ok_or(("not_found", "Bot conversation not found".to_owned()))?;
    let via_handoff = crate::continuity::holds_active_handoff(store, &id);
    if mobile && (!bot.enabled || (!via_handoff && !bot.mobile_accessible)) {
        return Err(("forbidden", "Bot unavailable".to_owned()));
    }
    let saved = store
        .get_kv(&snapshot_key(&id))
        .storage_err()?
        .filter(|v| v["conversation_id"] == id && v["bot_id"] == bot.id);
    Ok(json!({"context":saved.map(|v| v["context"].clone())}))
}

pub(crate) fn turn_bot_access_error(
    store: &Store,
    conversation_id: &str,
    paired_mobile: bool,
    via_handoff: bool,
    lang: crate::tui::i18n::TuiLocale,
) -> Option<(&'static str, &'static str)> {
    let bot = conversation_bot_record(store, conversation_id)?;
    if !bot.enabled {
        return Some((
            "bot_paused",
            lang.pick([
                "This Bot is paused. Resume it on the host to continue.",
                "该 Bot 已暂停，请在宿主机恢复后再继续。",
                "此 Bot 已暫停，請在主機恢復後再繼續。",
                "この Bot は一時停止中です。ホストで再開してから続けてください。",
                "이 Bot은 일시 중지되었습니다. 호스트에서 재개한 뒤 계속하세요.",
                "Dieser Bot ist pausiert. Setze ihn auf dem Host fort, um weiterzumachen.",
                "Este Bot está en pausa. Reanúdalo en el host para continuar.",
                "Ce Bot est en pause. Reprenez-le sur l’hôte pour continuer.",
                "Этот Bot приостановлен. Возобновите его на хосте, чтобы продолжить.",
                "Este Bot está pausado. Retome-o no host para continuar.",
                "هذا البوت متوقف مؤقتًا. استأنفه على الجهاز المضيف للمتابعة.",
                "Questo Bot è in pausa. Riprendilo sull'host per continuare.",
                "यह Bot रुका हुआ है। जारी रखने के लिए इसे होस्ट पर फिर से शुरू करें।",
                "Bot ini dijeda. Lanjutkan di host untuk meneruskan.",
            ]),
        ));
    }
    if paired_mobile && !via_handoff && !bot.mobile_accessible {
        return Some((
            "forbidden",
            lang.pick([
                "This Bot is not enabled for mobile access.",
                "该 Bot 未开启移动端访问权限。",
                "此 Bot 未開啟行動端存取權限。",
                "この Bot はモバイルアクセスが有効になっていません。",
                "이 Bot은 모바일 접근이 활성화되어 있지 않습니다.",
                "Für diesen Bot ist der mobile Zugriff nicht aktiviert.",
                "Este Bot no tiene habilitado el acceso móvil.",
                "L’accès mobile n’est pas activé pour ce Bot.",
                "Для этого Bot не включён мобильный доступ.",
                "Este Bot não está habilitado para acesso móvel.",
                "لم يتم تفعيل الوصول عبر الجوّال لهذا البوت.",
                "Questo Bot non è abilitato per l'accesso mobile.",
                "इस Bot के लिए मोबाइल एक्सेस सक्षम नहीं है।",
                "Bot ini tidak diaktifkan untuk akses seluler.",
            ]),
        ));
    }
    None
}

/// Read-only preview uses the same permission checks without replacing the last turn.
pub fn conversation_bot_context_block(
    store: &Store,
    id: &str,
) -> Option<nola_types::FrozenSystemBlock> {
    let (_, context) = project(store, id, "", std::iter::empty())?;
    Some(context.prompt.combined())
}

pub fn prepare_turn_bot_context(
    store: &Store,
    id: &str,
    prompt: &str,
) -> Option<nola_types::FrozenSystemBlock> {
    external_bot_context(store, id, prompt, prompt)
}

pub(crate) fn external_bot_context(
    store: &Store,
    id: &str,
    prompt: &str,
    visible: &str,
) -> Option<nola_types::FrozenSystemBlock> {
    Some(resolve_bot_context(store, id, prompt, std::iter::once(visible))?.combined())
}

pub(crate) fn engine_bot_context(
    store: &Store,
    id: &str,
    prompt: &str,
    history: &[nola_types::HistoryMessage],
) -> Option<BotPrompt> {
    use nola_types::HistoryMessage;
    let visible = history.iter().filter_map(|message| match message {
        HistoryMessage::User { content, .. } | HistoryMessage::Assistant { content, .. } => {
            Some(content.as_str())
        }
        HistoryMessage::Tool {
            payload: nola_types::ToolModelPayload::Text(text),
            ..
        } => Some(text.as_str()),
        HistoryMessage::Tool { .. } => None,
    });
    let prompt = nola_types::data_tier::prompt_without_attachments(prompt);
    resolve_bot_context(store, id, prompt, visible)
}

fn project<'a>(
    store: &Store,
    id: &str,
    prompt: &str,
    visible: impl Iterator<Item = &'a str>,
) -> Option<(String, bots::BotContext)> {
    let canonical = resolve_canonical_session_id(store, id);
    let bot = bound_bot(store, &canonical)?;
    let allowed = nola_store::conversation_access::blocked(store, &canonical)
        .is_ok_and(|groups| !groups.contains("memory"));
    Some((
        canonical,
        bots::prepare_visible_context(&bot, prompt, visible, allowed),
    ))
}

/// Save only the projection, never the query or the history used to deduplicate it.
fn resolve_bot_context<'a>(
    store: &Store,
    id: &str,
    prompt: &str,
    visible: impl Iterator<Item = &'a str>,
) -> Option<BotPrompt> {
    let (canonical, context) = project(store, id, prompt, visible)?;
    let bot_id = &context.prompt.bot_id;
    let snapshot = json!({"bot_id": bot_id, "conversation_id": canonical, "context": context});
    let key = snapshot_key(&canonical);
    // A deletion or rebind during document I/O invalidates both the snapshot
    // and the outgoing prompt. Do not publish either to a different owner.
    match store.with_write_tx(|tx| {
        if tx.get_session(&canonical)?.is_none()
            || binding_id(&|k| tx.get_kv(k), &canonical)?.as_deref() != Some(bot_id)
            || tx
                .get_module_record::<Value>(bots::KIND_BOT, bot_id)?
                .is_none()
        {
            return Ok(false);
        }
        if tx.get_kv(&key)?.as_ref() != Some(&snapshot) {
            tx.set_kv(&key, &snapshot)?;
        }
        Ok(true)
    }) {
        Ok(true) => Some(context.prompt),
        Ok(false) => None,
        Err(_) => {
            eprintln!("Could not validate Bot context ownership or save diagnostics");
            None
        }
    }
}

/// Configuration only. Opening an editor never starts an MCP process or reads source content.
pub(crate) fn catalog(
    store: &Store, suite: &nola_modules::ModulesSuite, args: &Value,
) -> Result<Value, (&'static str, String)> {
    let workspace = args.str_non_empty(&["bot_id"])
        .and_then(|id| bots::get_bot(store, id))
        .map(|b| std::path::PathBuf::from(b.workspace_path))
        .unwrap_or_else(|| suite.workspace_root.clone());
    let mut result = json!({});
    for key in ["mcp", "data_sources", "skills"] {
        let mut items: Vec<Value> = Vec::new();
        let mut add = |id: &str, name: &str, available: bool, shown: [&Value; 2]| {
            if !id.is_empty() && !items.iter().any(|item| item["id"] == id) {
                let name = if name.trim().is_empty() { id } else { name };
                let label = id.strip_prefix("plugin:").and_then(|s| s.split_once(':'))
                    .map(|(plugin, _)| format!("{name} · {plugin}")).unwrap_or_else(|| name.to_owned());
                let mut item = json!({"id":id,"name":label,"available":available});
                for (field, value) in ["summary", "localized"].into_iter().zip(shown) { if !value.is_null() { item[field] = value.clone(); } }
                items.push(item);
            }
        };
        match key {
            "mcp" => for server in nola_modules::effective_mcp_servers(store, &workspace).storage_err()? {
                let supported = !cfg!(any(target_os = "android", target_os = "ios"))
                    || server.transport != nola_types::McpTransport::Stdio;
                add(&server.id, &server.name, server.enabled && supported, [&Value::Null; 2]);
            },
            "data_sources" => {
                let access = nola_modules::source_access::SourceAccess::load(store, None, false)?;
                // Native clients supply localized labels for their built-in device sources.
                if cfg!(any(target_os = "ios", target_os = "android")) {
                    for &id in crate::daemon::conversation_access::SYSTEM_SOURCES {
                        if (cfg!(target_os = "ios") && id == "health:android")
                            || (cfg!(target_os = "android") && id == "system:health") { continue; }
                        add(id, id, true, [&Value::Null; 2]);
                    }
                }
                for source in store.list_module_records::<Value>("data_source").storage_err()? {
                    if source["deleted_at_ms"].is_null() {
                        add(source.str_or(&["id"], ""), source.str_or(&["title","name"], ""), access.selection(&source)?.1, [&Value::Null; 2]);
                    }
                }
            }
            _ => for skill in nola_modules::skills::discover_skills_detailed(store, &workspace, suite.user_home.as_deref()) {
                let name = skill.str_or(&["name"], "");
                let label = skill["plugin_id"].as_str().map(|id| format!("{name} · {id}")).unwrap_or_else(|| name.to_owned());
                add(skill.str_or(&["id"], ""), &label, skill["enabled"].as_bool().unwrap_or(true), [&skill["description"], &skill["localized"]]);
            },
        }
        // Skills keep the order of their kinds.
        if key != "skills" { items.sort_by_cached_key(|row| row["name"].as_str().unwrap_or_default().to_lowercase()); }
        result[key] = Value::Array(items);
    }
    Ok(result)
}
