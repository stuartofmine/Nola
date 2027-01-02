// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative conversation-level model selection & local runtime resolution
//! shared across WebHost SSE, Daemon, and CLI.

use nola_modules::LocalModelProcessManager;
use nola_store::Store;
use serde_json::Value;

use crate::config::{
    resolve_requested_model_selection, AppliedConfig, ConnectionConfig, DefaultModelSelection,
};
use crate::json_args::JsonValueExt;
use crate::model_control::local::apply_local_parameters_to_model_entry;

/// Resolve the source and model together before deciding which backend owns the turn.
pub(crate) fn conversation_selection<'a>(
    session: Option<&'a nola_types::Session>,
    body: &'a Value,
) -> (Option<&'a str>, Option<&'a str>) {
    let intent = body.val_any(&["model_intent", "modelIntent"]);
    let source = body
        .str_any(&["selectedModelSource", "modelSource", "model_source"])
        .or_else(|| intent?.str_any(&["source", "connection_id", "model_source"]))
        .map(str::trim);
    let model = body
        .str_any(&["modelId", "selectedModelId", "model_id"])
        .or_else(|| {
            intent?
                .as_str()
                .or_else(|| intent?.str_any(&["profile_id", "model_id", "modelId"]))
        })
        .map(str::trim);
    if matches!(model, Some("automatic" | "inherit"))
        || (source == Some("") && model.unwrap_or("").is_empty())
    {
        return (None, None);
    }
    let saved = session.filter(|s| source.is_none()
        || (source == Some("") && model == s.model_id.as_deref()));
    (
        source.filter(|s| !s.is_empty())
            .or_else(|| saved?.model_connection.as_deref())
            .filter(|s| !s.is_empty()),
        model
            .filter(|s| !s.is_empty())
            .or_else(|| saved?.model_id.as_deref()),
    )
}

/// Whether a saved model choice still names something this app can route to.
/// Stopped local models still exist.
pub(crate) fn model_choice_missing(store: &Store, cfg: &AppliedConfig, choice: &str) -> bool {
    let choice = choice.trim();
    if choice.starts_with("chatgpt-plan") { return choice.split_once('/').is_some_and(|(_, slug)| super::chatgpt_plan::is_off(store, slug)); }
    if matches!(choice, "" | "automatic" | "inherit") { return false; }
    let local = choice.strip_prefix("local:").unwrap_or(choice);
    resolve_requested_model_selection(store, cfg, choice).is_none()
        && !matches!(store.get_module_record::<Value>("local_model", local), Ok(Some(_)) | Err(_))
}

/// A Bot as clients see it: its record, plus `model_missing` when the chosen
/// model was removed or turned off. The choice itself stays, so restoring the
/// model restores the Bot. Web and native pickers name the same model by
/// different ids, so each gets the one it lists.
pub(crate) fn bot_views(store: &Store, bots: &[nola_modules::bots::BotRecord], web: bool) -> Vec<Value> {
    let cfg = crate::config::load_active_config(store);
    let mut names = crate::conversation_model::Selections::default();
    bots.iter().map(|bot| {
        let mut view = serde_json::json!(bot);
        if crate::execution_backends::is_external_backend(bot.execution_backend.as_deref()) { return view; }
        if let Some(model) = bot.model_override.as_deref().filter(|m| !m.trim().is_empty()) {
            if model_choice_missing(store, &cfg, model) { view["model_missing"] = Value::Bool(true); }
            view["model_override"] = Value::String(if web { names.web_id(store, model) } else { names.native_id(store, model) });
        }
        view
    }).collect()
}

/// Mark saved experts whose own model is gone, the same way as Bots. Delegating to
/// one fails instead of falling back, so its directory row has to say why.
pub(crate) fn mark_expert_models(store: &Store, experts: &mut [Value], web: bool) {
    let cfg = crate::config::load_active_config(store);
    let mut names = crate::conversation_model::Selections::default();
    for expert in experts {
        let external = crate::execution_backends::is_external_backend(Some(&nola_engine::expert_executor::read_expert_backend(expert)));
        let missing = !external && nola_engine::subagents::expert_model_override(expert)
            .is_some_and(|model| model_choice_missing(store, &cfg, model));
        if missing { expert["model_missing"] = Value::Bool(true); }
        if external { continue; }
        for path in ["/model_override", "/defaults/modelSelectionID"] {
            let Some(saved) = expert.pointer_mut(path) else { continue };
            let Some(model) = saved.as_str().filter(|m| !matches!(m.trim(), "" | "automatic" | "inherit")) else { continue };
            *saved = Value::String(if web { names.web_id(store, model) } else { names.native_id(store, model) });
        }
    }
}

/// Subagent routing slots that name a model this app cannot route to. A run then
/// ignores the slot, so the settings page has to say so.
pub(crate) fn missing_routing_slots(store: &Store, cfg: &AppliedConfig) -> Vec<&'static str> {
    [
        ("default_subagent_model", &cfg.llm.default_subagent_model),
        ("fast_model", &cfg.llm.fast_model),
        ("strong_model", &cfg.llm.strong_model),
    ].into_iter()
        .filter(|(_, model)| model.as_deref().is_some_and(|model| model_choice_missing(store, cfg, model)))
        .map(|(slot, _)| slot)
        .chain(crate::media_generation::missing_choices(store, cfg))
        .collect()
}

/// A requester may supply a bare model name or a profile reference. A connection
/// is an account boundary, including when two providers publish the same name.
fn scoped_selection(
    store: &Store, cfg: &AppliedConfig, source: Option<&str>, model: Option<&str>,
) -> Result<Option<DefaultModelSelection>, String> {
    use crate::model_control::chatgpt_plan;
    use crate::product_settings::{chat_default_model, ChatDefaultModelSelection};
    let default;
    let model = match (source, model) {
        (_, Some(name)) => name,
        (None, None) => match chat_default_model(store)? {
            ChatDefaultModelSelection::Automatic => return Ok(None),
            ChatDefaultModelSelection::Profile(id) => {
                default = id;
                &default
            }
        },
        _ => return Err("model_not_configured".into()),
    };
    if chatgpt_plan::is_plan_reference(model) {
        let (plan_src, slug) = model.split_once('/').unwrap_or((model, ""));
        if !slug.is_empty() && source.is_none_or(|s| s == plan_src || s == "chatgpt-plan") {
            return Ok(Some(DefaultModelSelection {
                connection: plan_src.to_owned(),
                model: slug.to_owned(),
            }));
        }
    }
    if let Some(id) = source {
        if chatgpt_plan::is_plan_reference(id) {
            let slug = model
                .strip_prefix(id)
                .and_then(|r| r.strip_prefix('/').or_else(|| r.strip_prefix(':')))
                .unwrap_or(model);
            if !slug.trim().is_empty() {
                return Ok(Some(DefaultModelSelection {
                    connection: id.to_owned(),
                    model: slug.trim().to_owned(),
                }));
            }
        }
        let connection = cfg.connection(id).ok_or("model_not_configured")?;
        if connection.models.iter().any(|entry| entry.id == model) {
            return Ok(Some(DefaultModelSelection { connection: id.to_owned(), model: model.to_owned() }));
        }
    }
    let (connection, model) = resolve_requested_model_selection(store, cfg, model)
        .filter(|(id, _)| source.is_none_or(|expected| expected == id))
        .ok_or("model_not_configured")?;
    Ok(Some(DefaultModelSelection { connection, model }))
}

pub(crate) fn chat_route(
    store: &Store, cfg: &AppliedConfig, source: Option<&str>, model: Option<&str>,
) -> Result<nola_types::ModelRouteConfig, String> {
    use crate::model_control::chatgpt_plan;
    if source == Some("env") { return cfg.selected_route(source, model); }
    match scoped_selection(store, cfg, source, model)? {
        Some(choice) if chatgpt_plan::is_plan_reference(&choice.connection) => {
            chatgpt_plan::route(store, &choice.connection, &choice.model).map_err(str::to_owned)
        }
        Some(choice) => cfg.selected_route(Some(&choice.connection), Some(&choice.model)),
        None => {
            if let Some(def) = cfg.llm.default_model.as_ref().filter(|d| chatgpt_plan::is_plan_reference(&d.connection)) {
                return chatgpt_plan::route(store, &def.connection, &def.model).map_err(str::to_owned);
            }
            crate::config::resolve_model_route(cfg)
        }
    }
}

/// Whether a model can take a message: it is connected and not turned off. Never renews a sign-in.
pub(crate) fn is_usable(store: &Store, cfg: &AppliedConfig, choice: &DefaultModelSelection) -> bool {
    use crate::model_control::chatgpt_plan;
    if chatgpt_plan::is_plan_reference(&choice.connection) {
        return !chatgpt_plan::is_off(store, &choice.model)
            && chatgpt_plan::profile_facts(store, &format!("{}/{}", choice.connection, choice.model), &choice.connection).is_some();
    }
    cfg.connection(&choice.connection).is_some_and(|conn| conn.models.iter().any(|model| model.id == choice.model))
}

/// The model of a new conversation that names none.
pub(crate) fn default_choice(store: &Store, cfg: &AppliedConfig) -> Option<DefaultModelSelection> {
    let choice = match scoped_selection(store, cfg, None, None).ok()? {
        Some(choice) => choice,
        None => match cfg.llm.default_model.as_ref().filter(|saved| crate::model_control::chatgpt_plan::is_plan_reference(&saved.connection)) {
            Some(saved) => saved.clone(),
            None => cfg.default_selection().map(|(conn, model)| DefaultModelSelection { connection: conn.id.clone(), model: model.to_owned() })?,
        },
    };
    is_usable(store, cfg, &choice).then_some(choice)
}

/// Apply per-conversation or per-request model override (including `model_intent`,
/// running `local` / `local:*`, and user-created remote profile UUIDs in KV `web_model_profiles`).
/// Fails closed with `Err("local_model_not_running")` when a local model is explicitly
/// requested but not running — never silently falling back to a cloud API model.
pub fn apply_conversation_model_selection(
    store: &Store,
    cfg: &mut AppliedConfig,
    sess: Option<&nola_types::Session>,
    body: &Value,
) -> Result<(), String> {
    let (source, model) = conversation_selection(sess, body);
    let local = source
        .and_then(|s| s.strip_prefix("local:"))
        .or_else(|| model.and_then(|m| m.strip_prefix("local:")));
    let local_id = if source == Some("local") || local.is_some() {
        local.or(model)
    } else {
        let Some(choice) = scoped_selection(store, cfg, source, model)? else { return Ok(()) };
        if let Some(local) = choice.connection.strip_prefix("local:") {
            return select_local(store, cfg, Some(local));
        }
        cfg.llm.default_model = Some(choice);
        return Ok(());
    };
    select_local(store, cfg, local_id)
}

fn select_local(store: &Store, cfg: &mut AppliedConfig, id: Option<&str>) -> Result<(), String> {
    let conn = local_connection(store, cfg, id)?;
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: conn.id.clone(),
        model: conn.models[0].id.clone(),
    });
    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn.id) {
        *existing = conn;
    } else {
        cfg.llm.connections.push(conn);
    }
    Ok(())
}

pub(crate) fn local_connection(
    store: &Store,
    cfg: &AppliedConfig,
    wanted: Option<&str>,
) -> Result<ConnectionConfig, String> {
    let running = LocalModelProcessManager::global().list_running_models();
    let rt = match wanted {
        Some(id) => running
            .iter()
            .find(|r| r.str_any(&["id"]) == Some(id))
            .or_else(|| running.iter().find(|r| r.str_any(&["model"]) == Some(id))),
        None => running.first(),
    }
    .ok_or("local_model_not_running")?;
    let id = rt.str_non_empty(&["id"]).ok_or("local_model_not_running")?;
    let endpoint = rt
        .str_non_empty(&["endpoint"])
        .ok_or("local_model_not_running")?;
    let rec = store
        .get_module_record::<Value>("local_model", id)
        .map_err(|e| e.to_string())?;
    let params = rec.as_ref().and_then(|r| r.get("parameters"));
    let connection = format!("local:{id}");
    let mut entry = cfg
        .connection(&connection)
        .and_then(|c| c.models.first())
        .cloned()
        .unwrap_or_default();
    entry.id = rt
        .str_non_empty(&["model"])
        .or_else(|| (!entry.id.is_empty()).then_some(entry.id.as_str()))
        .or_else(|| rec.as_ref()?.str_non_empty(&["name"]))
        .unwrap_or(id)
        .to_owned();
    apply_local_parameters_to_model_entry(&mut entry, params);
    // A larger saved length applies after a restart; until then the running
    // server still rejects anything above the window it was launched with.
    if let Some(launched) = rt["context_window"].as_u64().map(|n| n as usize) {
        entry.context_window = Some(entry.context_window.map_or(launched, |n| n.min(launched)));
    }
    Ok(ConnectionConfig {
        id: connection,
        endpoint: format!("{}/v1", endpoint.trim_end_matches('/')),
        protocol: Some("chat_completions".into()),
        provider: Some("local".into()),
        models: vec![entry],
        ..Default::default()
    })
}
