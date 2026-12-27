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

pub(crate) fn participant(output: &Value) -> Option<&str> {
    let object = output.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object.get("participant_id")?.as_str().filter(|id| !id.trim().is_empty())
}

/// A routing completion selects an ID, never a person by display name or a prose answer.
pub(crate) fn routing_schema(input: &str) -> Result<Value, &'static str> {
    const INVALID: &str = "invalid_room_routing_input";
    if input.len() > 256 * 1024 {
        return Err(INVALID);
    }
    let data: Value = serde_json::from_str(input).map_err(|_| INVALID)?;
    let mut ids = std::collections::BTreeSet::new();
    for candidate in data["candidates"].as_array().ok_or(INVALID)? {
        let id = candidate["participant_id"].as_str().ok_or(INVALID)?;
        if id.trim().is_empty() || !ids.insert(id) {
            return Err(INVALID);
        }
    }
    if ids.is_empty() || !data["message"].is_string() {
        return Err(INVALID);
    }
    Ok(json!({
        "type": "object", "additionalProperties": false, "required": ["participant_id"],
        "properties": {"participant_id": {"type": "string", "enum": ids}}
    }))
}
