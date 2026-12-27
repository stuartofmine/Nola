// SPDX-License-Identifier: AGPL-3.0-only
//! Shared projection of conversation directory preferences. Reading a legacy
//! value does not migrate it. Each explicit edit preserves its revision chain.

use super::{parse_setting_u64, unwrap_product_setting_value, Store, StoreError};
use serde_json::Value;
use std::collections::HashSet;

pub const ARCHIVE_DAYS: &str = "conversations.auto_archive_days";
pub const GROUP_WORKSPACES: &str = "conversations.group_by_workspace";
pub const WORKSPACE_ORDER: &str = "conversations.workspace_order";
pub use nola_types::presentation::{DEFAULT_ARCHIVE_DAYS, MAX_ARCHIVE_DAYS};

pub struct ConversationOrganization {
    pub days: u16,
    pub grouped: bool,
    pub order: Vec<String>,
}

pub fn archive_days(value: &Value) -> Option<u16> {
    parse_setting_u64(value, true).map(|v| v.min(u64::from(MAX_ARCHIVE_DAYS)) as u16)
}

/// The empty string is the default workspace. Preserve it, path case, and
/// entries hidden by a search or a temporary disconnection.
pub fn workspace_order(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array()?;
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    for item in list {
        let key = item.as_str()?;
        if key.contains('\0') { return None; }
        if seen.insert(key) { order.push(key.to_owned()); }
    }
    Some(order)
}

impl ConversationOrganization {
    fn read(mut get: impl FnMut(&str) -> Result<Option<Value>, StoreError>) -> Result<Self, StoreError> {
        fn read<T>(
            record: Option<Value>, key: &str, decode: impl FnOnce(&Value) -> Option<T>, default: T,
        ) -> Result<T, StoreError> {
            let Some(record) = record else { return Ok(default) };
            if record["__nola_setting"] == true && record["deleted"] == true { return Ok(default); }
            unwrap_product_setting_value(&record).and_then(decode)
                .ok_or_else(|| StoreError::Other(format!("invalid stored preference: {key}")))
        }
        let mut record = |key: &str| get(&format!("product_setting:{key}"));
        Ok(Self {
            days: read(record(ARCHIVE_DAYS)?, ARCHIVE_DAYS, archive_days, DEFAULT_ARCHIVE_DAYS)?,
            grouped: read(record(GROUP_WORKSPACES)?, GROUP_WORKSPACES, Value::as_bool, false)?,
            order: read(record(WORKSPACE_ORDER)?, WORKSPACE_ORDER, workspace_order, Vec::new())?,
        })
    }
}

impl Store {
    pub fn conversation_organization(&self) -> Result<ConversationOrganization, StoreError> {
        self.with_read_snapshot(|view| ConversationOrganization::read(|key| view.get_kv(key)))
    }

    /// Return the committed projection from the very same SQLite transaction.
    pub fn patch_conversation_organization(
        &self, days: Option<u16>, grouped: Option<bool>, order: Option<Vec<String>>,
    ) -> Result<ConversationOrganization, StoreError> {
        self.with_write_tx(|tx| {
            if let Some(days) = days {
                tx.set_product_setting(ARCHIVE_DAYS, Value::from(days.min(MAX_ARCHIVE_DAYS)))?;
            }
            if let Some(grouped) = grouped {
                tx.set_product_setting(GROUP_WORKSPACES, Value::from(grouped))?;
            }
            if let Some(order) = order {
                tx.set_product_setting(WORKSPACE_ORDER, Value::from(order))?;
            }
            ConversationOrganization::read(|key| tx.get_kv(key))
        })
    }
}
