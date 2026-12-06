// SPDX-License-Identifier: Apache-2.0
//! Ergonomic JSON field extraction and storage-error mapping helpers shared across
//! `daemon`, `web_server`, and `ffi`.

use std::fmt::Display;

use serde_json::Value;

/// Extension methods on `serde_json::Value` for concise camelCase/snake_case alias extraction.
pub(crate) trait JsonValueExt {
    fn val_any(&self, keys: &[&str]) -> Option<&Value>;

    fn str_any(&self, keys: &[&str]) -> Option<&str> {
        self.val_any(keys).and_then(Value::as_str)
    }

    fn str_non_empty(&self, keys: &[&str]) -> Option<&str> {
        self.str_any(keys)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn str_or<'a>(&'a self, keys: &[&str], default: &'a str) -> &'a str {
        self.str_any(keys).unwrap_or(default)
    }

    fn u64_any(&self, keys: &[&str]) -> Option<u64> {
        self.val_any(keys).and_then(Value::as_u64)
    }

    fn i64_any(&self, keys: &[&str]) -> Option<i64> {
        self.val_any(keys).and_then(Value::as_i64)
    }

    fn bool_any(&self, keys: &[&str]) -> Option<bool> {
        self.val_any(keys).and_then(Value::as_bool)
    }

    fn arr_any(&self, keys: &[&str]) -> Option<&Vec<Value>> {
        self.val_any(keys).and_then(Value::as_array)
    }

    fn req_str(
        &self,
        keys: &[&str],
        code: &'static str,
        msg: &str,
    ) -> Result<&str, (&'static str, String)> {
        self.str_any(keys).ok_or_else(|| (code, msg.to_string()))
    }

    fn req_str_non_empty(
        &self,
        keys: &[&str],
        code: &'static str,
        msg: &str,
    ) -> Result<&str, (&'static str, String)> {
        self.str_non_empty(keys)
            .ok_or_else(|| (code, msg.to_string()))
    }
}

impl JsonValueExt for Value {
    fn val_any(&self, keys: &[&str]) -> Option<&Value> {
        keys.iter().find_map(|k| self.get(*k))
    }
}

impl JsonValueExt for serde_json::Map<String, Value> {
    fn val_any(&self, keys: &[&str]) -> Option<&Value> {
        keys.iter().find_map(|k| self.get(*k))
    }
}

/// Search multiple JSON layers in priority order (e.g. `&[input, payload, args]`).
pub(crate) fn pick_val<'a>(layers: &[&'a Value], keys: &[&str]) -> Option<&'a Value> {
    layers.iter().find_map(|layer| layer.val_any(keys))
}

pub(crate) fn pick_str<'a>(layers: &[&'a Value], keys: &[&str]) -> Option<&'a str> {
    pick_val(layers, keys).and_then(Value::as_str)
}

pub(crate) fn pick_str_non_empty<'a>(layers: &[&'a Value], keys: &[&str]) -> Option<&'a str> {
    pick_str(layers, keys)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn pick_u64(layers: &[&Value], keys: &[&str]) -> Option<u64> {
    pick_val(layers, keys).and_then(Value::as_u64)
}

pub(crate) fn pick_i64(layers: &[&Value], keys: &[&str]) -> Option<i64> {
    pick_val(layers, keys).and_then(Value::as_i64)
}

pub(crate) fn pick_bool(layers: &[&Value], keys: &[&str]) -> Option<bool> {
    pick_val(layers, keys).and_then(Value::as_bool)
}

/// Extension trait mapping any `Display` error into the canonical daemon `("storage_error", msg)`.
pub(crate) trait StorageErrExt<T> {
    fn storage_err(self) -> Result<T, (&'static str, String)>;
}

impl<T, E: Display> StorageErrExt<T> for Result<T, E> {
    fn storage_err(self) -> Result<T, (&'static str, String)> {
        self.map_err(|e| ("storage_error", e.to_string()))
    }
}
