// SPDX-License-Identifier: Apache-2.0
//! Crate-internal argument parsing, `ToolSpec`, and `ToolExecutionResult` helpers
//! shared across all `nola-modules` business tools.

use std::collections::BTreeMap;

use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::ModulesSuite;

pub(crate) fn tool_spec(
    name: &str,
    description: &str,
    parameters: Value,
    tier: ToolTier,
    domain: CapabilityDomain,
    read_only: bool,
) -> ToolSpec {
    ToolSpec {
        schema: ToolSchema {
            name: name.into(),
            description: description.into(),
            parameters,
        },
        tier,
        domain,
        read_only,
    }
}

pub(crate) fn deferred_spec(
    name: &str,
    description: &str,
    parameters: Value,
    domain: CapabilityDomain,
    read_only: bool,
) -> ToolSpec {
    tool_spec(name, description, parameters, ToolTier::Deferred, domain, read_only)
}

pub(crate) fn ok_json(payload: Value, summary: impl Into<String>) -> ToolExecutionResult {
    ToolExecutionResult::ok_structured(payload, summary)
}

pub(crate) fn ok_val<T: Serialize>(value: &T, summary: impl Into<String>) -> ToolExecutionResult {
    ok_json(serde_json::to_value(value).unwrap_or(json!({})), summary)
}

pub(crate) fn err_tool(code: &str, message: impl Into<String>) -> ToolExecutionResult {
    ToolExecutionResult::err_structured(code, message, None)
}

pub(crate) fn unsupported_action(entity: &str, action: &str) -> ToolExecutionResult {
    err_tool("invalid_action", format!("unsupported {entity} action '{action}'"))
}

pub(crate) fn upsert_record_res<T: Serialize>(
    suite: &ModulesSuite,
    kind: &str,
    id: &str,
    rec: &T,
    summary: impl Into<String>,
    err_code: &str,
) -> ToolExecutionResult {
    match suite.upsert_record(kind, id, rec) {
        Ok(()) => ok_val(rec, summary),
        Err(e) => err_tool(err_code, e.to_string()),
    }
}

pub(crate) fn list_records_res<T: DeserializeOwned + Serialize>(
    suite: &ModulesSuite,
    kind: &str,
    list_key: &str,
    label: &str,
    err_code: &str,
) -> ToolExecutionResult {
    match suite.list_records::<T>(kind) {
        Ok(items) => {
            let count = items.len();
            ok_json(
                json!({"count": count, list_key: items}),
                format!("Listed {count} {label}(s)"),
            )
        }
        Err(e) => err_tool(err_code, e.to_string()),
    }
}

pub(crate) fn delete_record_res(
    suite: &ModulesSuite,
    kind: &str,
    id: &str,
    label: &str,
    err_code: &str,
) -> ToolExecutionResult {
    match suite.delete_record(kind, id) {
        Ok(deleted) => ok_json(
            json!({"id": id, "deleted": deleted}),
            format!("Deleted {label} '{id}'"),
        ),
        Err(e) => err_tool(err_code, e.to_string()),
    }
}

pub(crate) struct Args<'a>(pub(crate) &'a Value);

impl<'a> Args<'a> {
    pub(crate) fn str(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).and_then(Value::as_str)
    }

    pub(crate) fn str_or(&self, key: &str, default: &'a str) -> &'a str {
        self.str(key).unwrap_or(default)
    }

    pub(crate) fn str_trimmed(&self, key: &str) -> Option<&'a str> {
        self.str(key).map(str::trim).filter(|s| !s.is_empty())
    }

    pub(crate) fn str_any(&self, keys: &[&str]) -> Option<&'a str> {
        keys.iter().find_map(|k| self.str(k))
    }

    pub(crate) fn str_any_trimmed(&self, keys: &[&str]) -> Option<&'a str> {
        keys.iter().find_map(|k| self.str_trimmed(k))
    }

    pub(crate) fn req_str(&self, key: &str) -> Result<&'a str, ToolExecutionResult> {
        self.str(key)
            .ok_or_else(|| err_tool("missing_param", format!("missing '{key}'")))
    }

    pub(crate) fn req_str_any(
        &self,
        keys: &[&str],
        label: &str,
    ) -> Result<&'a str, ToolExecutionResult> {
        self.str_any(keys)
            .ok_or_else(|| err_tool("missing_param", format!("missing '{label}'")))
    }

    pub(crate) fn bool(&self, key: &str, default: bool) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    pub(crate) fn bool_any(&self, keys: &[&str], default: bool) -> bool {
        keys.iter()
            .find_map(|k| self.0.get(*k).and_then(Value::as_bool))
            .unwrap_or(default)
    }

    pub(crate) fn u64(&self, key: &str) -> Option<u64> {
        self.0.get(key).and_then(Value::as_u64)
    }

    pub(crate) fn usize(&self, key: &str, default: usize) -> usize {
        self.u64(key).map(|n| n as usize).unwrap_or(default)
    }

    pub(crate) fn str_list(&self, key: &str) -> Vec<String> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }

    pub(crate) fn str_list_trimmed(&self, key: &str) -> Vec<String> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn str_map(&self, key: &str) -> BTreeMap<String, String> {
        self.0
            .get(key)
            .and_then(Value::as_object)
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn action(&self) -> &'a str {
        self.str_or("action", "")
    }

    pub(crate) fn action_lower(&self) -> String {
        self.str_or("action", "").trim().to_ascii_lowercase()
    }
}
