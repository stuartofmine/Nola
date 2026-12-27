// SPDX-License-Identifier: AGPL-3.0-only
//! Stored conversation ownership and inherited restrictions.

use crate::{Store, StoreError};
use nola_types::conversation_access::BotCapabilities;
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

/// Read the binding and conversation restrictions from the same WAL snapshot.
#[derive(Default)]
pub struct Scope {
    pub owners: Vec<String>,
    pub groups: BTreeSet<String>,
    pub bot: BotCapabilities,
}

pub fn scope(store: &Store, id: &str) -> Result<Scope, StoreError> {
    store.with_read_snapshot(|view| view.conversation_scope(id))
}

impl crate::db::StoreTx<'_> {
    pub fn conversation_scope(&self, id: &str) -> Result<Scope, StoreError> {
        let owners = owner_chain(&|k| self.get_kv(k), id)?;
        let mut groups = BTreeSet::new();
        let mut bot = BotCapabilities::default();
        for owner in &owners {
            if let Some(value) = self.get_kv(&format!("conversation_access:{owner}"))? {
                groups.extend(serde_json::from_value::<BTreeSet<String>>(value)?);
            }
            // Project only the limits, never deserialize avatars for every tool.
            if let Some(limits) = self.bot_capabilities(owner)? {
                bot.intersect(limits);
            }
        }
        Ok(Scope {
            owners,
            groups,
            bot,
        })
    }
}

pub fn bot_capabilities(store: &Store, id: &str) -> Result<BotCapabilities, StoreError> {
    if id.is_empty() {
        return Ok(BotCapabilities::default());
    }
    Ok(scope(store, id)?.bot)
}
