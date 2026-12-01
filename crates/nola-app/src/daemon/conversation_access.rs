// SPDX-License-Identifier: Apache-2.0
//! Conversation-scoped restrictions on the built-in mobile tool catalog.

use nola_store::{conversation_access::inherited, Store};
use serde_json::{json, Value};
use std::collections::BTreeSet;

type Failure = (&'static str, String);
pub(super) use nola_types::conversation_access::tool_blocked;
use nola_types::conversation_access::GROUPS;

fn storage_error(error: impl ToString) -> Failure {
    ("storage_error", error.to_string())
}

pub(super) fn bind_child(store: &Store, child: &str, parent: &str) -> Result<(), Failure> {
    if child == parent || parent.is_empty() || child.is_empty() {
        return Err((
            "invalid_argument",
            "A delegated task needs a separate child session".into(),
        ));
    }
    nola_store::conversation_access::bind_child(store, child, parent).map_err(storage_error)
}

pub(super) fn blocked(store: &Store, id: &str) -> Result<BTreeSet<String>, Failure> {
    nola_store::conversation_access::blocked(store, id).map_err(storage_error)
}

pub(super) fn lineage(store: &Store, id: &str) -> Result<Vec<String>, Failure> {
    nola_store::conversation_access::lineage(store, id).map_err(storage_error)
}

pub(super) fn command(store: &Store, args: &Value, write: bool) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let id = input["conversation_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "A conversation ID is required".into()))?;
    let blocked = if write {
        let group = input["group"]
            .as_str()
            .filter(|g| GROUPS.iter().any(|entry| entry.id == *g))
            .ok_or((
                "invalid_argument",
                "Unknown conversation access group".into(),
            ))?;
        let allowed = input["allowed"]
            .as_bool()
            .ok_or(("invalid_argument", "allowed must be a boolean".into()))?;
        let key = format!("conversation_access:{id}");
        store
            .with_write_tx(|tx| {
                let mut groups: BTreeSet<String> = tx
                    .get_kv(&key)?
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                if allowed {
                    groups.remove(group);
                } else {
                    groups.insert(group.to_string());
                }
                if groups.is_empty() {
                    tx.delete_kv(&key)?;
                } else {
                    tx.set_kv(&key, &json!(groups))?;
                }
                inherited(&|key| tx.get_kv(key), id)
            })
            .map_err(storage_error)?
    } else {
        blocked(store, id)?
    };
    let restricted: Vec<_> = GROUPS
        .iter()
        .filter(|group| blocked.contains(group.id))
        .collect();
    let blocked_tools: Vec<_> = restricted
        .iter()
        .flat_map(|group| group.tools.iter())
        .collect();
    let blocked_context_kinds: Vec<_> = restricted
        .iter()
        .flat_map(|group| group.context_kinds.iter())
        .collect();
    Ok(
        json!({"conversation_id": id, "blocked": blocked, "blocked_tools": blocked_tools, "blocked_context_kinds": blocked_context_kinds}),
    )
}

const SYSTEM_SOURCES: &[&str] = &[
    "system:contacts",
    "system:calendars",
    "system:reminders",
    "system:health",
    "health:android",
];

pub(super) fn system_sources(store: &Store, args: &Value) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let conversation = input["conversation_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or(("invalid_argument", "A conversation ID is required".into()))?;
    let groups = blocked(store, conversation)?;
    let mut allowed = Vec::new();
    let mut selectable = Vec::new();
    for source in SYSTEM_SOURCES {
        let state = system_source_state(store, conversation, source, &groups)?;
        if state.allowed {
            allowed.push(source);
        }
        if state.selectable {
            selectable.push(source);
        }
    }
    Ok(json!({"conversation_id":conversation, "allowed":allowed,"selectable":selectable}))
}

#[derive(Default)]
struct SourceState {
    allowed: bool,
    selectable: bool,
}

fn system_source_state(
    store: &Store,
    conversation: &str,
    source: &str,
    blocked: &BTreeSet<String>,
) -> Result<SourceState, Failure> {
    if !SYSTEM_SOURCES.contains(&source)
        || (matches!(source, "system:calendars" | "system:reminders")
            && blocked.contains("calendar"))
    {
        return Ok(SourceState::default());
    }
    let entry = match source.strip_prefix("system:") {
        Some(kind) => super::load_product_setting_entry(
            store,
            &format!("data-source.system-policy.ios.{kind}"),
        )?,
        None => None,
    };
    let policy = match &entry {
        None => "conversationOptIn",
        Some((setting, _, _, _)) if setting["schemaVersion"] == 1 => {
            setting["policy"].as_str().unwrap_or("blocked")
        }
        _ => return Ok(SourceState::default()),
    };
    let mut allowed = false;
    for owner in lineage(store, conversation)? {
        let settings = match store
            .get_kv(&format!("conv_settings:{owner}"))
            .map_err(storage_error)?
        {
            Some(Value::String(raw)) => serde_json::from_str(&raw).map_err(storage_error)?,
            Some(value) => value,
            None => Value::Null,
        };
        let selection = if source == "health:android" {
            Some(
                settings["dataSourceIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == source)),
            )
        } else {
            settings["dataSourceOverrides"]
                .get(source)
                .map(|v| v.as_bool().unwrap_or(false))
        };
        let selected = crate::source_policy_gate(policy, selection).is_ok();
        if owner == conversation {
            allowed = selected;
        } else if !selected {
            return Ok(SourceState::default());
        }
    }
    Ok(SourceState {
        allowed,
        selectable: crate::source_policy_gate(policy, Some(true)).is_ok(),
    })
}

pub(super) fn prepare_delivery(
    request: &mut Value,
    groups: &BTreeSet<String>,
    store: &Store,
    conversation: &str,
    cloud: bool,
) -> Result<(), Failure> {
    match request["payload"]["type"].as_str() {
        Some("execute_tool") => {
            // The grant profile may have changed since this request was queued.
            if let Some(value) = store
                .get_kv(&format!("conv_perm:{conversation}"))
                .map_err(storage_error)?
            {
                if !value.is_null() {
                    let profile = value
                        .as_str()
                        .and_then(|s| nola_types::PermissionProfile::parse_strict(s).ok())
                        .unwrap_or(nola_types::PermissionProfile::Cautious);
                    if profile == nola_types::PermissionProfile::Cautious {
                        request["payload"]["permission_profile"] =
                            json!(profile.as_canonical_str());
                    }
                }
            }
            return Ok(());
        }
        Some("model_stream") => {}
        _ => return Ok(()),
    }
    // A result can be queued after device execution but before model delivery.
    // Keep the call/result pair valid without forwarding newly restricted data.
    if let Some(messages) = request
        .pointer_mut("/payload/messages")
        .and_then(Value::as_array_mut)
    {
        let mut selected_sources = std::collections::BTreeMap::new();
        let mut accepted = Vec::with_capacity(messages.len());
        for mut message in messages.drain(..) {
            if message["context_kind"].as_str().is_some_and(|kind| {
                GROUPS
                    .iter()
                    .any(|g| groups.contains(g.id) && g.context_kinds.contains(&kind))
            }) {
                continue;
            }
            if let Some(source) = message.get("context_system_source") {
                if !system_source_state(
                    store,
                    conversation,
                    source.as_str().unwrap_or_default(),
                    groups,
                )?
                .allowed
                {
                    continue;
                }
            }
            if let Some(source) = message.get("context_source_id") {
                let Some(id) = source.as_str().filter(|id| !id.is_empty()) else {
                    continue;
                };
                let allowed = match selected_sources.get(id) {
                    Some(&allowed) => allowed,
                    None => {
                        let allowed =
                            super::conversation_source_allowed(store, conversation, id, cloud)?;
                        selected_sources.insert(id.to_owned(), allowed);
                        allowed
                    }
                };
                if !allowed {
                    continue;
                }
            }

            if message["type"] == "tool_result"
                && tool_blocked(groups, message["name"].as_str().unwrap_or(""))
            {
                message["output"] = json!({"error": "conversation_access_denied"});
                message["is_error"] = json!(true);
            }
            accepted.push(message);
        }
        *messages = accepted;
    }
    if let Some(tools) = request
        .pointer_mut("/payload/tools")
        .and_then(Value::as_array_mut)
    {
        tools.retain(|schema| {
            let name = schema
                .pointer("/function/name")
                .or_else(|| schema.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            !tool_blocked(groups, name)
        });
    }
    Ok(())
}
