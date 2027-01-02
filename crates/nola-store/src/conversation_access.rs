// SPDX-License-Identifier: AGPL-3.0-only
//! Stored conversation ownership and inherited restrictions.

use crate::{Store, StoreError};
use nola_types::conversation_access::{BotCapabilities, DeviceRead};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub const HANDOFF_PREFIX: &str = "conversation_handoff:";
pub const HANDOFF_TTL_MS: i64 = 60_000;

pub fn handoff_deadline(record: &Value, now: i64) -> i64 {
    record["expires_at_ms"]
        .as_i64()
        .filter(|end| *end > now && *end <= now.saturating_add(HANDOFF_TTL_MS + 5_000))
        .unwrap_or(0)
}

/// The paged transcript and the older recall tool must agree. A child,
/// private task, restricted conversation or active handoff is not a source.
pub fn can_read_history(store: &Store, from: &str, target: &str) -> Result<bool, StoreError> {
    if from == target
        || from.is_empty()
        || target.is_empty()
        || target.len() > 256
        || target.chars().any(char::is_control)
    {
        return Ok(false);
    }
    store.with_read_snapshot(|view| {
        Ok(view.is_root_conversation(from)?
            && view.is_root_conversation(target)?
            && !view.conversation_scope(from)?.groups.contains("memory")
            && !view.conversation_scope(target)?.groups.contains("memory")
            && handoff_deadline(
                &view
                    .get_kv(&format!("{HANDOFF_PREFIX}{target}"))?
                    .unwrap_or(Value::Null),
                nola_types::now_ms(),
            ) == 0)
    })
}

pub fn bind_child(store: &Store, child: &str, parent: &str) -> Result<(), StoreError> {
    if child == parent || parent.is_empty() || child.is_empty() {
        return Err(StoreError::Other(
            "A delegated task needs a separate child session".into(),
        ));
    }
    let key = format!("conversation_access_parent:{child}");
    store.with_write_tx(|tx| match tx.get_kv(&key)? {
        None => {
            tx.set_kv(&key, &json!(parent))?;
            // Validate the resulting lineage inside the transaction so a cycle rolls back.
            inherited(&|key| tx.get_kv(key), child).map(|_| ())
        }
        Some(owner) if owner == parent => Ok(()),
        Some(_) => Err(StoreError::Other(
            "Child conversation already belongs to another parent".into(),
        )),
    })
}

pub fn blocked(store: &Store, id: &str) -> Result<BTreeSet<String>, StoreError> {
    store.with_kv_snapshot(|get| inherited(get, id))
}

pub fn inherited(
    get: &dyn Fn(&str) -> Result<Option<Value>, StoreError>,
    id: &str,
) -> Result<BTreeSet<String>, StoreError> {
    let mut result = BTreeSet::new();
    for owner in owner_chain(get, id)? {
        if let Some(value) = get(&format!("conversation_access:{owner}"))? {
            result.extend(serde_json::from_value::<BTreeSet<String>>(value)?);
        }
    }
    Ok(result)
}

pub fn lineage(store: &Store, id: &str) -> Result<Vec<String>, StoreError> {
    store.with_kv_snapshot(|get| owner_chain(get, id))
}

pub fn owner_chain(
    get: &dyn Fn(&str) -> Result<Option<Value>, StoreError>,
    id: &str,
) -> Result<Vec<String>, StoreError> {
    let mut result = Vec::new();
    let mut owner = id.to_owned();
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert(owner.clone()) {
            return Err(StoreError::Other(
                "Conversation access lineage contains a cycle".into(),
            ));
        }
        if crate::db::conversation_deleted_in(get, &owner)? {
            return Err(StoreError::Other(
                "Conversation access owner was deleted".into(),
            ));
        }
        result.push(owner.clone());
        match get(&format!("conversation_access_parent:{owner}"))? {
            None => return Ok(result),
            Some(Value::String(parent)) => owner = parent,
            Some(_) => {
                return Err(StoreError::Other(
                    "Invalid conversation access owner".into(),
                ))
            }
        }
    }
}

/// Sources explicitly selected by an automation. A general task never gets
/// unrelated sources merely because they are on by default in ordinary chats.
#[derive(Default)]
pub struct ScheduledSources {
    pub ids: BTreeSet<String>,
    pub registered: bool,
    /// The user started this task directly on one source. A list of ambient
    /// capabilities (e.g. the Mac's enabled system sources) is not an opt-in.
    pub explicit_source: bool,
}

impl ScheduledSources {
    pub fn read(definition: &Value) -> Self {
        let spec = definition.pointer("/executionSpec/spec")
            .or_else(|| definition.pointer("/execution_spec/spec")).unwrap_or(&Value::Null);
        let refs = spec["context_refs"].as_array().map(Vec::as_slice).unwrap_or_default();
        let format = ["format", "actionKind", "action_kind"].into_iter()
            .find_map(|key| definition[key].as_str().map(str::trim).filter(|v| !v.is_empty()));
        let scope = spec.pointer("/execution_scope/kind").and_then(Value::as_str);
        if ["schedule_format", "scheduleFormat"].iter().any(|key| definition[*key] == "ios.scheduled_url_report") {
            // The person chose this one source for the task.
            let source = refs.first().filter(|source| scope == Some("device_local") && refs.len() == 1 && source["kind"] == "web_source");
            let Some(id) = source.and_then(|source| source["id"].as_str()).filter(|id| nola_types::is_session_uuid(id)) else {
                return Self::default();
            };
            return Self { ids: BTreeSet::from([id.to_owned()]), registered: false, explicit_source: true };
        }
        if format.is_some_and(|f| f.eq_ignore_ascii_case("data_source")) {
            let id = ["url", "sourceId", "source_id"].into_iter()
                .find_map(|key| definition[key].as_str().map(str::trim).filter(|v| !v.is_empty()));
            let Some(id) = id else { return Self::default() };
            if !refs.is_empty() && !(refs.len() == 1 && refs[0]["kind"] == "personal_data"
                && refs[0]["id"].as_str().and_then(|s| s.strip_prefix("data_source:")) == Some(id)) {
                return Self::default();
            }
            return Self { ids: BTreeSet::from([id.to_owned()]), registered: true, explicit_source: true };
        }
        let mut ids = BTreeSet::new();
        for reference in refs {
            let Some(id) = reference["id"].as_str().filter(|s| !s.is_empty()) else { continue };
            // The same UUID denotes different records on a Mac and on a phone.
            // A one-off URL ("scheduled_source:…") is never a connector grant.
            match (scope, reference["kind"].as_str()) {
                (Some("local_workspace"), Some("personal_data"))
                    if DeviceRead::ALL.iter().any(|reader| reader.mac_source() == Some(id)) => {
                    ids.insert(id.to_owned());
                }
                (Some("local_workspace"), Some("web_source")) if nola_types::is_session_uuid(id) => {
                    ids.insert(format!("web:{}", id.to_ascii_lowercase()));
                }
                (Some("device_local"), Some("web_source")) if nola_types::is_session_uuid(id) => {
                    ids.insert(id.to_owned());
                }
                (Some("device_local"), Some("personal_data")) => {
                    if let Some(source) = id.strip_prefix("data_source:").filter(|s| !s.trim().is_empty()) {
                        ids.insert(source.to_owned());
                    } else if DeviceRead::ALL.iter().any(|r| r.source(false) == Some(id) || r.source(true) == Some(id)) {
                        ids.insert(id.to_owned());
                    }
                }
                _ => {}
            }
        }
        Self { ids, ..Self::default() }
    }
}

/// Read the binding and conversation restrictions from the same WAL snapshot.
#[derive(Default)]
pub struct Scope {
    pub owners: Vec<String>,
    pub groups: BTreeSet<String>,
    pub bot: BotCapabilities,
    /// Only a Bot or a dedicated registered-source task bound to the root
    /// can supply an opt-in. Neither can override a denial or consent prompt.
    pub root_selects_sources: bool,
}

pub fn scope(store: &Store, id: &str) -> Result<Scope, StoreError> {
    store.with_read_snapshot(|view| view.conversation_scope(id))
}

impl crate::db::StoreTx<'_> {
    /// Pin only the definition identity. Editing or deleting that definition
    /// must not expand an admitted occurrence's access to data.
    pub fn bind_scheduled_sources(&self, owner: &str, task: &str, revision: i64) -> Result<(), StoreError> {
        if task.is_empty() || owner.is_empty() || revision <= 0 || crate::db::conversation_deleted_in(&|k| self.get_kv(k), owner)? {
            return Err(StoreError::Other("Invalid automation source binding".into()));
        }
        let key = format!("scheduled_sources:{owner}");
        let binding = json!({"task": task, "revision": revision});
        match self.get_kv(&key)? {
            Some(current) if current != binding => Err(StoreError::Other("Conflicting automation owner".into())),
            Some(_) => Ok(()),
            None => self.set_kv(&key, &binding),
        }
    }

    pub fn conversation_scope(&self, id: &str) -> Result<Scope, StoreError> {
        let owners = owner_chain(&|k| self.get_kv(k), id)?;
        let mut groups = BTreeSet::new();
        let mut bot = BotCapabilities::default();
        let mut root_selects_sources = false;
        for owner in &owners {
            if let Some(value) = self.get_kv(&format!("conversation_access:{owner}"))? {
                groups.extend(serde_json::from_value::<BTreeSet<String>>(value)?);
            }
            // Project only the limits, never deserialize avatars for every tool.
            if let Some(limits) = self.bot_capabilities(owner)? {
                if owners.last() == Some(owner) {
                    root_selects_sources = limits.data_sources.is_some();
                }
                bot.intersect(limits);
            }
            if let Some(binding) = self.get_kv(&format!("scheduled_sources:{owner}"))? {
                let task = binding["task"].as_str().unwrap_or_default();
                let selected = self.get_module_record::<Value>("automation", task)?
                    .filter(|d| !task.is_empty() && Some(d["revision"].as_i64().unwrap_or(1)) == binding["revision"].as_i64())
                    .map(|d| ScheduledSources::read(&d)).unwrap_or_default();
                if owners.last() == Some(owner) && selected.explicit_source {
                    root_selects_sources = true;
                }
                bot.intersect(BotCapabilities { data_sources: Some(selected.ids), ..Default::default() });
            }
        }
        Ok(Scope {
            owners,
            groups,
            bot,
            root_selects_sources,
        })
    }
}

pub fn bot_capabilities(store: &Store, id: &str) -> Result<BotCapabilities, StoreError> {
    if id.is_empty() {
        return Ok(BotCapabilities::default());
    }
    Ok(scope(store, id)?.bot)
}
