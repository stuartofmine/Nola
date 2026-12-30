// SPDX-License-Identifier: AGPL-3.0-only
//! Shared physical attempt contract for native and hosted auxiliary operations.
use serde_json::{json, Value};

pub(crate) fn terminal(state: &Value) -> bool {
    matches!(state.as_str(), Some("succeeded" | "failed" | "cancelled"))
}

pub(crate) fn attempt(id: &str, operation: &str) -> Value {
    json!({
        "id": id, "operation_id": operation, "revision": 1, "state": "running",
        "usage": {"coverage": "unknown", "provider_raw": null, "normalized": null}
    })
}
