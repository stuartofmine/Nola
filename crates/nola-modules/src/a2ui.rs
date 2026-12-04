// SPDX-License-Identifier: Apache-2.0
//! Pure-v2 Authoritative A2UI (Generative UI) Projection Engine & Tools.
//!
//! Produces exact `UiSnapshot` / `UiNodeSnapshot` / `UiDraftPreview` / `UiChangeSet`
//! schemas consumed by Web (`vendor/a2ui-svelte`), Android (`GenerativeUiSurface.kt`),
//! and Apple (`GenerativeUIProjection.swift`), with:
//! - Pure-function expression & `CheckRule` evaluator (shared 10,000-op budget)
//! - Dynamic `List` template expansion (`InvalidListIdentity` / `ImmutableListIdentity`)
//! - Component graph cycle detection & max depth (32)
//! - `sendDataModel` authoritative `a2uiClientDataModel` payload support
//! - Incremental `UiChangeSet` diff vs full snapshot size selection
//! - A2UI v0.9.1 message envelope ingestion (`createSurface`, `updateComponents`,
//!   `updateDataModel`, `deleteSurface`)

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::ModulesSuite;

pub const KIND_UI_SURFACE: &str = "ui_surface";
pub const DEFAULT_CATALOG_ID: &str = "nola.a2ui.basic.v1";

pub const MAX_ACTIVE_SURFACES_PER_CONVERSATION: usize = 8;
pub const MAX_NODES_PER_SURFACE: usize = 1_000;
pub const MAX_SURFACE_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const MAX_SUMMARY_BYTES: usize = 4_096;
pub const MAX_INTERACTION_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_COMPONENT_DEPTH: usize = 32;
pub const MAX_EVAL_OPS: usize = 10_000;
const MAX_STORED_REVISIONS: usize = 20;

const INTERNAL_TEMPLATE_PROP: &str = "__a2ui_template";
const INTERNAL_CHECKS_PROP: &str = "__a2ui_checks";
const INTERNAL_ACTION_EVENT_PROP: &str = "__a2ui_action_event";

const SUPPORTED_COMPONENTS: &[&str] = &[
    "Text",
    "Row",
    "Column",
    "List",
    "Card",
    "Tabs",
    "Modal",
    "Divider",
    "Button",
    "TextField",
    "CheckBox",
    "ChoicePicker",
    "Slider",
    "DateTimeInput",
    "Icon",
];

pub const SUPPORTED_PURE_FUNCTIONS: &[&str] = &[
    "required",
    "regex",
    "length",
    "numeric",
    "email",
    "and",
    "or",
    "not",
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
];

pub fn catalog_digest() -> String {
    sha256_hex(format!("{DEFAULT_CATALOG_ID}:{}", SUPPORTED_COMPONENTS.join(",")).as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaceOwner {
    pub authority_id: String,
    pub conversation_id: String,
    pub participant_id: String,
    pub context_id: String,
    pub originating_run_id: String,
    pub message_id: String,
    pub part_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaceIdentity {
    pub owner: UiSurfaceOwner,
    pub surface_id: String,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiActionRef {
    pub instance_id: String,
    pub action_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRule {
    pub condition: Value,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNodeSnapshot {
    pub instance_id: String,
    pub component_id: String,
    pub component: String,
    pub props: Map<String, Value>,
    pub slots: BTreeMap<String, Vec<String>>,
    pub bindings: BTreeMap<String, String>,
    pub actions: BTreeMap<String, UiActionRef>,
    pub validation_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub identity: UiSurfaceIdentity,
    pub revision: u64,
    pub catalog_id: String,
    pub catalog_digest: String,
    pub phase: String,
    pub root_instance_id: Option<String>,
    pub nodes: BTreeMap<String, UiNodeSnapshot>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiChangeSet {
    pub identity: UiSurfaceIdentity,
    pub base_revision: u64,
    pub revision: u64,
    pub catalog_digest: String,
    pub phase: String,
    pub root_instance_id: Option<String>,
    pub upserted_nodes: Vec<UiNodeSnapshot>,
    pub removed_instance_ids: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEdit {
    Set {
        instance_id: String,
        binding: String,
        value: Value,
    },
    Delete {
        instance_id: String,
        binding: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiInteraction {
    pub identity: UiSurfaceIdentity,
    pub expected_surface_revision: u64,
    #[serde(default)]
    pub edits: Vec<UiEdit>,
    pub action: Option<UiActionRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiDraftPreviewInput {
    pub identity: UiSurfaceIdentity,
    pub expected_surface_revision: u64,
    #[serde(default)]
    pub edits: Vec<UiEdit>,
    pub draft_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiDraftPreview {
    pub identity: UiSurfaceIdentity,
    pub base_revision: u64,
    pub draft_generation: u64,
    pub snapshot: UiSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSurfaceRevisionRef {
    pub identity: UiSurfaceIdentity,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredUiSurface {
    pub storage_key: String,
    pub conversation_id: String,
    pub surface_id: String,
    pub current: UiSnapshot,
    pub data_model: Value,
    pub revisions: BTreeMap<u64, UiSnapshot>,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub base_nodes: BTreeMap<String, UiNodeSnapshot>,
    #[serde(default)]
    pub base_root_id: Option<String>,
    #[serde(default)]
    pub send_data_model: bool,
    #[serde(default)]
    pub live_revisions: BTreeMap<u64, UiSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommittedInteraction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_text: Option<String>,
    pub snapshot: UiSnapshot,
    pub data_model: Value,
    pub action_id: Option<String>,
    pub summary: String,
    #[serde(
        rename = "a2uiClientDataModel",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub a2ui_client_data_model: Option<Value>,
}

impl CommittedInteraction {
    /// Provider-facing context. The full editing model stays in the UI receipt.
    pub fn model_action(&self) -> Option<Value> {
        let id = self.action_id.as_ref()?;
        let surface = &self.snapshot.identity.surface_id;
        let model = self.a2ui_client_data_model.as_ref()
            .and_then(|dm| dm["surfaces"].get(surface)).cloned().unwrap_or_else(|| json!({}));
        Some(json!({"actionId":id,"surfaceId":surface,"summary":self.summary,"dataModel":model}))
    }
}

/// Resolve the user message from the committed surface action.
pub fn queued_ui_action_text(store: &Store, key: &str, id: &str) -> Result<String, String> {
    let queue = store.get_kv(key).map_err(|e| e.to_string())?;
    queue.as_ref().and_then(|q| q.get(0))
        .filter(|entry| entry["kind"] == "user_input" && entry["command_id"] == id)
        .and_then(|entry| entry["submission_text"].as_str())
        .filter(|text| !text.is_empty()).map(str::to_owned)
        .ok_or_else(|| "queued action mismatch".to_owned())
}

/// Remove only the FIFO head in the same transaction as admission or cancellation.
pub fn consume_ui_action(
    tx: &nola_store::StoreTx<'_>, key: &str, id: &str,
    text: Option<&str>, lease: Option<(&str, i64)>,
) -> Result<(), nola_store::StoreError> {
    let mut queue = tx.get_kv(key)?.unwrap_or(Value::Null);
    let entries = queue.as_array_mut().ok_or_else(|| nola_store::StoreError::Other("queued action missing".into()))?;
    if !entries.first().is_some_and(|h| h["command_id"] == id && h["kind"] == "user_input"
        && h["user_message_id"] == format!("ui:{id}:user")
        && text.is_none_or(|value| h["submission_text"] == value)
        && lease.is_none_or(|(owner, attempt)| h["lease_owner"] == owner && h["delivery_attempt"] == attempt)) {
        return Err(nola_store::StoreError::Other("queued action mismatch".into()));
    }
    entries.remove(0);
    tx.set_kv(key, &queue)
}

pub fn surface_storage_key(conversation_id: &str, surface_id: &str) -> String {
    format!("{conversation_id}::{surface_id}")
}

/// Extract the target `surface_id` from `render_ui_surface` or `delete_ui_surface` tool arguments
/// (supports direct `surface_id`, single v0.9.1 envelopes, and `messages` arrays).
pub fn extract_surface_id_from_args(args: &Value) -> Option<String> {
    if let Some(sid) = args
        .get("surface_id")
        .or_else(|| args.get("surfaceId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(sid.to_string());
    }
    let from_envelope = |obj: &Value| -> Option<String> {
        for key in [
            "createSurface",
            "updateComponents",
            "updateDataModel",
            "deleteSurface",
        ] {
            if let Some(sid) = obj
                .get(key)
                .and_then(|inner| inner.get("surfaceId").or_else(|| inner.get("surface_id")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(sid.to_string());
            }
        }
        None
    };
    if let Some(sid) = from_envelope(args) {
        return Some(sid);
    }
    if let Some(msgs) = args.get("messages").and_then(Value::as_array) {
        for msg in msgs {
            if let Some(sid) = from_envelope(msg) {
                return Some(sid);
            }
        }
    }
    None
}

fn absolute_pointer(scope: &str, path: &str) -> String {
    if path.is_empty() || path == "/" {
        return if scope.is_empty() {
            "/".to_string()
        } else {
            scope.to_string()
        };
    }
    if path.starts_with('/') {
        path.to_string()
    } else if scope.is_empty() || scope == "/" {
        format!("/{path}")
    } else {
        format!("{}/{path}", scope.trim_end_matches('/'))
    }
}

fn pointer_segments(pointer: &str) -> Vec<String> {
    let trimmed = pointer.trim_start_matches('/');
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed
        .split('/')
        .map(|seg| seg.replace("~1", "/").replace("~0", "~"))
        .collect()
}

fn overlapping_paths(a: &str, b: &str) -> bool {
    let sa = pointer_segments(a);
    let sb = pointer_segments(b);
    let min_len = sa.len().min(sb.len());
    sa[..min_len] == sb[..min_len]
}

fn json_pointer_get<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() || pointer == "/" {
        return Some(root);
    }
    let normalized = if pointer.starts_with('/') {
        pointer.to_string()
    } else {
        format!("/{pointer}")
    };
    root.pointer(&normalized)
}

fn json_pointer_set(root: &mut Value, pointer: &str, val: Value) {
    let segments = pointer_segments(pointer);
    if segments.is_empty() {
        *root = val;
        return;
    }
    let mut cursor = root;
    for seg in &segments[..segments.len() - 1] {
        let arr_idx = seg
            .parse::<usize>()
            .ok()
            .filter(|&idx| cursor.as_array().is_some_and(|arr| idx < arr.len()));
        if let Some(idx) = arr_idx {
            cursor = &mut cursor.as_array_mut().unwrap()[idx];
            continue;
        }
        if !cursor.is_object() {
            *cursor = json!({});
        }
        let obj = cursor.as_object_mut().unwrap();
        cursor = obj.entry(seg.clone()).or_insert_with(|| json!({}));
    }
    let last_key = segments.last().unwrap();
    if let Ok(idx) = last_key.parse::<usize>() {
        if let Some(arr) = cursor.as_array_mut() {
            if idx < arr.len() {
                arr[idx] = val;
                return;
            }
        }
    }
    if !cursor.is_object() {
        *cursor = json!({});
    }
    cursor.as_object_mut().unwrap().insert(last_key.clone(), val);
}

fn json_pointer_delete(root: &mut Value, pointer: &str) {
    let segments = pointer_segments(pointer);
    if segments.is_empty() {
        return;
    }
    let mut cursor = root;
    for seg in &segments[..segments.len() - 1] {
        if let Ok(idx) = seg.parse::<usize>() {
            if let Some(arr_len) = cursor.as_array().map(|a| a.len()) {
                if idx < arr_len {
                    cursor = &mut cursor.as_array_mut().unwrap()[idx];
                    continue;
                }
                return;
            }
        }
        let Some(next) = cursor.as_object_mut().and_then(|o| o.get_mut(seg)) else {
            return;
        };
        cursor = next;
    }
    let last_key = segments.last().unwrap();
    if let Ok(idx) = last_key.parse::<usize>() {
        if let Some(arr) = cursor.as_array_mut() {
            if idx < arr.len() {
                arr.remove(idx);
                return;
            }
        }
    }
    if let Some(obj) = cursor.as_object_mut() {
        obj.remove(last_key);
    }
}

/// Pure-function expression & check evaluator with a shared 10,000-operation budget.
pub struct PureEvaluator<'a> {
    data: &'a Value,
    remaining: Rc<Cell<usize>>,
}

impl<'a> PureEvaluator<'a> {
    pub fn new(data: &'a Value) -> Self {
        Self::with_budget(data, Rc::new(Cell::new(MAX_EVAL_OPS)))
    }

    pub fn with_budget(data: &'a Value, remaining: Rc<Cell<usize>>) -> Self {
        Self { data, remaining }
    }

    pub fn resolve(&mut self, value: &Value, scope: &str) -> Result<Value, String> {
        self.resolve_at(value, scope, 0)
    }

    fn consume_op(&self) -> Result<(), String> {
        let left = self.remaining.get();
        if left == 0 {
            return Err(format!(
                "expression evaluation exceeded {MAX_EVAL_OPS}-operation budget"
            ));
        }
        self.remaining.set(left - 1);
        Ok(())
    }

    fn resolve_at(&mut self, value: &Value, scope: &str, depth: usize) -> Result<Value, String> {
        self.consume_op()?;
        if depth > MAX_COMPONENT_DEPTH {
            return Err(format!(
                "expression evaluation exceeded max depth of {MAX_COMPONENT_DEPTH}"
            ));
        }
        match value {
            Value::Object(obj) if obj.len() == 1 && obj.contains_key("path") => {
                let raw_path = obj["path"]
                    .as_str()
                    .ok_or_else(|| "binding path must be a string".to_string())?;
                let abs = absolute_pointer(scope, raw_path);
                Ok(json_pointer_get(self.data, &abs)
                    .cloned()
                    .unwrap_or(Value::Null))
            }
            Value::Object(obj) if obj.contains_key("call") => {
                let name = obj["call"]
                    .as_str()
                    .ok_or_else(|| "'call' function name must be a string".to_string())?;
                if !SUPPORTED_PURE_FUNCTIONS.contains(&name) {
                    return Err(format!("unsupported pure function '{name}'"));
                }
                let raw_args = obj
                    .get("args")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let mut resolved_args = Map::new();
                for (k, v) in &raw_args {
                    resolved_args.insert(k.clone(), self.resolve_at(v, scope, depth + 1)?);
                }
                evaluate_pure_function(name, &resolved_args, self.data, scope)
            }
            Value::Object(obj) => {
                let mut out = Map::new();
                for (k, v) in obj {
                    out.insert(k.clone(), self.resolve_at(v, scope, depth + 1)?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.resolve_at(item, scope, depth + 1)?);
                }
                Ok(Value::Array(out))
            }
            _ => Ok(value.clone()),
        }
    }
}

fn bounded_regex(pattern: &str) -> Result<regex::Regex, String> {
    if pattern.len() > 4096 {
        return Err("regex pattern exceeds 4096-byte limit".into());
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(256 * 1024)
        .build()
        .map_err(|e| format!("invalid regex pattern: {e}"))
}

fn is_valid_email(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > 254 || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = trimmed.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
    {
        return false;
    }
    if domain.len() < 3
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn value_to_display_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn format_number_with_grouping(num: f64, decimals: Option<usize>, grouping: bool) -> String {
    let raw = match decimals {
        Some(d) => format!("{num:.*}", d.min(12)),
        None => {
            if num.fract() == 0.0 && num.abs() < 1e15 {
                format!("{:.0}", num)
            } else {
                format!("{num}")
            }
        }
    };
    if !grouping {
        return raw;
    }
    let (neg, rest) = if let Some(stripped) = raw.strip_prefix('-') {
        ("-", stripped)
    } else {
        ("", raw.as_str())
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped_int: String = grouped.chars().rev().collect();
    match frac_part {
        Some(f) => format!("{neg}{grouped_int}.{f}"),
        None => format!("{neg}{grouped_int}"),
    }
}

fn evaluate_pure_function(
    name: &str,
    args: &Map<String, Value>,
    data: &Value,
    scope: &str,
) -> Result<Value, String> {
    let value = args.get("value").unwrap_or(&Value::Null);
    match name {
        "required" => {
            let ok = match value {
                Value::Null => false,
                Value::String(s) => !s.trim().is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::Bool(b) => *b,
                _ => true,
            };
            Ok(Value::Bool(ok))
        }
        "regex" => {
            let pattern = args
                .get("pattern")
                .and_then(Value::as_str)
                .ok_or_else(|| "regex() requires string 'pattern'".to_string())?;
            let re = bounded_regex(pattern)?;
            Ok(Value::Bool(value.as_str().is_some_and(|s| re.is_match(s))))
        }
        "length" => {
            let len = match value {
                Value::String(s) => s.chars().count() as u64,
                Value::Array(a) => a.len() as u64,
                _ => return Ok(Value::Bool(false)),
            };
            let min_ok = args
                .get("min")
                .and_then(Value::as_u64)
                .is_none_or(|min| len >= min);
            let max_ok = args
                .get("max")
                .and_then(Value::as_u64)
                .is_none_or(|max| len <= max);
            Ok(Value::Bool(min_ok && max_ok))
        }
        "numeric" => {
            let num = match value {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            };
            let Some(n) = num.filter(|v| v.is_finite()) else {
                return Ok(Value::Bool(false));
            };
            let min_ok = args
                .get("min")
                .and_then(Value::as_f64)
                .is_none_or(|min| n >= min);
            let max_ok = args
                .get("max")
                .and_then(Value::as_f64)
                .is_none_or(|max| n <= max);
            Ok(Value::Bool(min_ok && max_ok))
        }
        "email" => Ok(Value::Bool(
            value.as_str().is_some_and(is_valid_email),
        )),
        "and" | "or" => {
            let vals = args
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{name}() requires boolean array 'values'"))?;
            let mut bools = Vec::with_capacity(vals.len());
            for item in vals {
                bools.push(
                    item.as_bool()
                        .ok_or_else(|| format!("{name}() requires boolean elements in 'values'"))?,
                );
            }
            let res = if name == "and" {
                bools.into_iter().all(|b| b)
            } else {
                bools.into_iter().any(|b| b)
            };
            Ok(Value::Bool(res))
        }
        "not" => {
            let b = value
                .as_bool()
                .ok_or_else(|| "not() requires boolean 'value'".to_string())?;
            Ok(Value::Bool(!b))
        }
        "formatString" => {
            let template = args
                .get("template")
                .or_else(|| args.get("value"))
                .or_else(|| args.get("format"))
                .and_then(Value::as_str)
                .ok_or_else(|| "formatString() requires string 'template' or 'value'".to_string())?;
            let mut out = template.to_string();

            // Replace `${path}` expressions from data_model (A2UI v0.9.1 string interpolation)
            let interp_re = bounded_regex(r"\$\{([^}]+)\}")?;
            let mut replaced = String::with_capacity(out.len());
            let mut last_end = 0;
            for caps in interp_re.captures_iter(&out) {
                let m = caps.get(0).unwrap();
                replaced.push_str(&out[last_end..m.start()]);
                let expr = caps[1].trim();
                let replacement = if let Some(arg_val) = args.get(expr) {
                    value_to_display_string(arg_val)
                } else {
                    let abs = absolute_pointer(scope, expr);
                    json_pointer_get(data, &abs)
                        .map(value_to_display_string)
                        .unwrap_or_default()
                };
                replaced.push_str(&replacement);
                last_end = m.end();
            }
            replaced.push_str(&out[last_end..]);
            out = replaced;

            // Replace `{key}` from args.params / args.values / top-level args
            if let Some(params) = args.get("params").and_then(Value::as_object) {
                for (k, v) in params {
                    out = out.replace(&format!("{{{k}}}"), &value_to_display_string(v));
                }
            }
            if let Some(vals) = args.get("values").and_then(Value::as_array) {
                for (idx, v) in vals.iter().enumerate() {
                    out = out.replace(&format!("{{{idx}}}"), &value_to_display_string(v));
                }
            }
            for (k, v) in args {
                if !matches!(k.as_str(), "template" | "value" | "format" | "params" | "values") {
                    out = out.replace(&format!("{{{k}}}"), &value_to_display_string(v));
                }
            }
            Ok(Value::String(out))
        }
        "formatNumber" => {
            let num = value
                .as_f64()
                .ok_or_else(|| "formatNumber() requires numeric 'value'".to_string())?;
            if !num.is_finite() {
                return Err("formatNumber() requires finite 'value'".into());
            }
            let decimals = args
                .get("decimals")
                .or_else(|| args.get("maximumFractionDigits"))
                .and_then(Value::as_u64)
                .map(|d| d as usize);
            let grouping = args
                .get("grouping")
                .or_else(|| args.get("useGrouping"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            Ok(Value::String(format_number_with_grouping(
                num, decimals, grouping,
            )))
        }
        "formatCurrency" => {
            let num = value
                .as_f64()
                .ok_or_else(|| "formatCurrency() requires numeric 'value'".to_string())?;
            if !num.is_finite() {
                return Err("formatCurrency() requires finite 'value'".into());
            }
            let code = args
                .get("currency")
                .and_then(Value::as_str)
                .unwrap_or("USD")
                .trim()
                .to_ascii_uppercase();
            let default_decimals = if code == "JPY" || code == "KRW" { 0 } else { 2 };
            let decimals = args
                .get("decimals")
                .and_then(Value::as_u64)
                .map(|d| d as usize)
                .unwrap_or(default_decimals);
            let symbol = match code.as_str() {
                "USD" => "$",
                "EUR" => "€",
                "GBP" => "£",
                "CNY" | "JPY" => "¥",
                other => other,
            };
            let abs_formatted = format_number_with_grouping(num.abs(), Some(decimals), true);
            let sign = if num < 0.0 { "-" } else { "" };
            let sep = if symbol.len() > 1 && symbol.is_ascii() {
                " "
            } else {
                ""
            };
            Ok(Value::String(format!("{sign}{symbol}{sep}{abs_formatted}")))
        }
        "formatDate" => {
            let dt: DateTime<Utc> = match value {
                Value::String(s) => {
                    let trimmed = s.trim();
                    if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
                        parsed.with_timezone(&Utc)
                    } else if let Ok(ndt) =
                        NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S")
                    {
                        ndt.and_utc()
                    } else if let Ok(nd) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
                        nd.and_hms_opt(0, 0, 0)
                            .ok_or_else(|| "invalid date".to_string())?
                            .and_utc()
                    } else {
                        return Err(format!("formatDate() cannot parse '{trimmed}'"));
                    }
                }
                Value::Number(n) => {
                    let raw = n
                        .as_i64()
                        .ok_or_else(|| "formatDate() requires integer timestamp".to_string())?;
                    if raw.abs() > 10_000_000_000 {
                        DateTime::<Utc>::from_timestamp_millis(raw)
                            .ok_or_else(|| "formatDate() timestamp out of range".to_string())?
                    } else {
                        DateTime::<Utc>::from_timestamp(raw, 0)
                            .ok_or_else(|| "formatDate() timestamp out of range".to_string())?
                    }
                }
                _ => return Err("formatDate() requires ISO date string or unix timestamp".into()),
            };
            let fmt = args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or("medium");
            let formatted = match fmt {
                "iso" => dt.to_rfc3339(),
                "short" => dt.format("%Y-%m-%d").to_string(),
                "medium" => dt.format("%b %d, %Y").to_string(),
                "long" => dt.format("%B %d, %Y %H:%M UTC").to_string(),
                custom => dt.format(custom).to_string(),
            };
            Ok(Value::String(formatted))
        }
        "pluralize" => {
            let count = args
                .get("count")
                .or_else(|| args.get("value"))
                .and_then(Value::as_f64)
                .ok_or_else(|| "pluralize() requires numeric 'count' or 'value'".to_string())?;
            let one = args
                .get("one")
                .and_then(Value::as_str)
                .ok_or_else(|| "pluralize() requires string 'one'".to_string())?;
            let other = args
                .get("other")
                .and_then(Value::as_str)
                .ok_or_else(|| "pluralize() requires string 'other'".to_string())?;
            let chosen = if count == 0.0 {
                args.get("zero").and_then(Value::as_str).unwrap_or(other)
            } else if (count - 1.0).abs() < f64::EPSILON {
                one
            } else {
                other
            };
            let count_str = if count.fract() == 0.0 {
                format!("{}", count as i64)
            } else {
                count.to_string()
            };
            Ok(Value::String(
                chosen
                    .replace("{count}", &count_str)
                    .replace('#', &count_str),
            ))
        }
        _ => Err(format!("unsupported pure function '{name}'")),
    }
}

/// Evaluate bindings from `data_model` onto every node and compute authoritative validation errors.
/// Preserves infallible v2 signature; for full dynamic List template expansion and error propagation,
/// use `project_surface_nodes`.
pub fn project_nodes(
    base_nodes: &BTreeMap<String, UiNodeSnapshot>,
    data_model: &Value,
) -> BTreeMap<String, UiNodeSnapshot> {
    let budget = Rc::new(Cell::new(MAX_EVAL_OPS));
    let mut out = BTreeMap::new();
    for (id, node) in base_nodes {
        if let Ok(projected) = project_single_node(node, data_model, "", &budget, false) {
            out.insert(id.clone(), projected);
        }
    }
    out
}

fn project_single_node(
    node: &UiNodeSnapshot,
    data_model: &Value,
    scope: &str,
    budget: &Rc<Cell<usize>>,
    read_only: bool,
) -> Result<UiNodeSnapshot, String> {
    let mut projected = node.clone();
    let mut evaluator = PureEvaluator::with_budget(data_model, Rc::clone(budget));

    // Extract internal metadata before resolving props
    let checks_val = projected.props.remove(INTERNAL_CHECKS_PROP);
    projected.props.remove(INTERNAL_TEMPLATE_PROP);
    projected.props.remove(INTERNAL_ACTION_EVENT_PROP);

    // Resolve dynamic expressions / path bindings in props
    let prop_keys: Vec<String> = projected.props.keys().cloned().collect();
    for key in prop_keys {
        if let Some(raw_val) = projected.props.get(&key).cloned() {
            if is_dynamic_expr(&raw_val) {
                let resolved = evaluator.resolve(&raw_val, scope)?;
                projected.props.insert(key, resolved);
            }
        }
    }

    // Rewrite relative bindings to absolute paths and project bound values
    let mut abs_bindings = BTreeMap::new();
    for (binding_name, pointer) in &projected.bindings {
        let abs = absolute_pointer(scope, pointer);
        if let Some(bound_val) = json_pointer_get(data_model, &abs) {
            let normalized_val = if projected.component == "ChoicePicker"
                && binding_name == "value"
                && bound_val.is_string()
            {
                Value::Array(vec![bound_val.clone()])
            } else {
                bound_val.clone()
            };
            projected
                .props
                .insert(binding_name.clone(), normalized_val);
        }
        abs_bindings.insert(binding_name.clone(), abs);
    }
    projected.bindings = abs_bindings;

    // Built-in prop-based validation
    let mut errors = validate_node(&projected)?;

    // CheckRule validation arrays (forgiving against model mistakes like omitted `message`
    // or mistakenly putting ChoicePicker string options into `checks`)
    if let Some(raw_checks) = checks_val {
        if let Some(arr) = raw_checks.as_array() {
            let all_strings = !arr.is_empty() && arr.iter().all(|v| v.is_string());
            if all_strings
                && projected.component == "ChoicePicker"
                && !projected.props.contains_key("options")
            {
                let opts: Vec<Value> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| json!({"label": s, "value": s}))
                    .collect();
                projected.props.insert("options".into(), Value::Array(opts));
            } else {
                for item in arr {
                    if let Ok(rule) = serde_json::from_value::<CheckRule>(item.clone()) {
                        let cond_val = evaluator.resolve(&rule.condition, scope)?;
                        if cond_val.as_bool() != Some(true) {
                            errors.push(rule.message);
                        }
                    } else if let Some(obj) = item.as_object() {
                        if let Some(cond) = obj.get("condition") {
                            let msg = obj
                                .get("message")
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or("Invalid value")
                                .to_string();
                            let cond_val = evaluator.resolve(cond, scope)?;
                            if cond_val.as_bool() != Some(true) {
                                errors.push(msg);
                            }
                        }
                    }
                }
            }
        }
    }
    projected.validation_errors = errors;

    if read_only {
        projected.props.insert("disabled".into(), Value::Bool(true));
        projected.actions.clear();
        projected.bindings.clear();
    }

    Ok(projected)
}

fn is_dynamic_expr(val: &Value) -> bool {
    match val {
        Value::Object(obj) => {
            (obj.len() == 1 && obj.contains_key("path"))
                || obj.contains_key("call")
                || obj.values().any(is_dynamic_expr)
        }
        Value::Array(arr) => arr.iter().any(is_dynamic_expr),
        _ => false,
    }
}

fn validate_node(node: &UiNodeSnapshot) -> Result<Vec<String>, String> {
    let mut errors = Vec::new();
    let val = node.props.get("value");
    let required = node
        .props
        .get("required")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let label = node
        .props
        .get("label")
        .and_then(|v| v.as_str())
        .unwrap_or(&node.component_id);

    if required {
        let empty = match val {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::Bool(b)) => !*b,
            _ => false,
        };
        if empty {
            errors.push(format!("{label} is required"));
        }
    }

    if let Some(Value::String(s)) = val {
        if let Some(min_len) = node.props.get("minLength").and_then(|v| v.as_u64()) {
            if !s.is_empty() && (s.chars().count() as u64) < min_len {
                errors.push(format!("{label} must be at least {min_len} characters"));
            }
        }
        if let Some(max_len) = node.props.get("maxLength").and_then(|v| v.as_u64()) {
            if (s.chars().count() as u64) > max_len {
                errors.push(format!("{label} must be at most {max_len} characters"));
            }
        }
        if node.component == "TextField" {
            if let Some(pattern) = node.props.get("validationRegexp").and_then(Value::as_str) {
                let re = bounded_regex(pattern)?;
                if !re.is_match(s) {
                    errors.push(format!("{label} does not match required format"));
                }
            }
        }
    }

    if let Some(num) = val.and_then(|v| v.as_f64()) {
        if let Some(min_v) = node.props.get("min").and_then(|v| v.as_f64()) {
            if num < min_v {
                errors.push(format!("{label} must be at least {min_v}"));
            }
        }
        if let Some(max_v) = node.props.get("max").and_then(|v| v.as_f64()) {
            if num > max_v {
                errors.push(format!("{label} must be at most {max_v}"));
            }
        }
    }

    Ok(errors)
}

fn node_child_ids(node: &UiNodeSnapshot) -> Vec<String> {
    let mut ids = Vec::new();
    for slot_ids in node.slots.values() {
        ids.extend(slot_ids.iter().cloned());
    }
    if let Some(tpl) = node
        .props
        .get(INTERNAL_TEMPLATE_PROP)
        .and_then(|v| v.get("componentId"))
        .and_then(Value::as_str)
    {
        ids.push(tpl.to_string());
    }
    ids
}

fn validate_component_graph(nodes: &BTreeMap<String, UiNodeSnapshot>) -> Result<(), String> {
    let mut completed: BTreeMap<String, usize> = BTreeMap::new();
    let mut visiting: BTreeSet<String> = BTreeSet::new();

    fn dfs(
        id: &str,
        nodes: &BTreeMap<String, UiNodeSnapshot>,
        visiting: &mut BTreeSet<String>,
        completed: &mut BTreeMap<String, usize>,
        depth: usize,
    ) -> Result<usize, String> {
        if depth > MAX_COMPONENT_DEPTH {
            return Err(format!(
                "component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH} at '{id}'"
            ));
        }
        if let Some(&height) = completed.get(id) {
            if depth + height > MAX_COMPONENT_DEPTH {
                return Err(format!(
                    "component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH} at '{id}'"
                ));
            }
            return Ok(height);
        }
        let Some(node) = nodes.get(id) else {
            return Ok(0);
        };
        if !visiting.insert(id.to_string()) {
            return Err(format!("component graph contains a cycle involving '{id}'"));
        }
        let mut max_child_height = 0usize;
        for child_id in node_child_ids(node) {
            let child_h = dfs(&child_id, nodes, visiting, completed, depth + 1)?;
            max_child_height = max_child_height.max(child_h + 1);
        }
        visiting.remove(id);
        completed.insert(id.to_string(), max_child_height);
        Ok(max_child_height)
    }

    for id in nodes.keys() {
        dfs(id, nodes, &mut visiting, &mut completed, 0)?;
    }
    Ok(())
}

fn is_editable_component_node(node: &UiNodeSnapshot) -> bool {
    matches!(
        node.component.as_str(),
        "TextField" | "DateTimeInput" | "CheckBox" | "Slider" | "ChoicePicker"
    ) && node.bindings.contains_key("value")
}

fn has_editable_descendant(
    id: &str,
    base_nodes: &BTreeMap<String, UiNodeSnapshot>,
    visiting: &mut BTreeSet<String>,
) -> Result<bool, String> {
    if !visiting.insert(id.to_string()) {
        return Err(format!("component graph contains a cycle involving '{id}'"));
    }
    let Some(node) = base_nodes.get(id) else {
        visiting.remove(id);
        return Ok(false);
    };
    let mut editable = is_editable_component_node(node);
    for child in node_child_ids(node) {
        if has_editable_descendant(&child, base_nodes, visiting)? {
            editable = true;
        }
    }
    visiting.remove(id);
    Ok(editable)
}

fn template_instance_id(component_id: &str, item_scope_key: &str) -> String {
    if item_scope_key.is_empty() {
        component_id.to_string()
    } else {
        format!("{component_id}__{item_scope_key}")
    }
}

fn stable_item_key(item: &Value, index: usize) -> String {
    if let Some(id_val) = item.get("id") {
        if let Some(s) = id_val.as_str().filter(|s| !s.trim().is_empty()) {
            let clean: String = s
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect();
            if !clean.is_empty() && clean == s {
                return clean;
            }
            let h = hex::encode(Sha256::digest(s.as_bytes()));
            return format!("k_{}", &h[..12]);
        }
        if let Some(n) = id_val.as_i64() {
            return n.to_string();
        }
        if let Some(n) = id_val.as_u64() {
            return n.to_string();
        }
    }
    format!("idx_{index}")
}

/// Full authoritative projection: expands dynamic `List` templates, enforces `InvalidListIdentity`
/// & `ImmutableListIdentity`, evaluates pure-function expressions and `CheckRule`s under the shared
/// 10,000-op budget, and checks node count limits.
pub fn project_surface_nodes(
    root_id: Option<&str>,
    base_nodes: &BTreeMap<String, UiNodeSnapshot>,
    data_model: &Value,
    read_only: bool,
) -> Result<(Option<String>, BTreeMap<String, UiNodeSnapshot>), String> {
    validate_component_graph(base_nodes)?;
    let has_templates = base_nodes
        .values()
        .any(|n| n.props.contains_key(INTERNAL_TEMPLATE_PROP));
    let budget = Rc::new(Cell::new(MAX_EVAL_OPS));

    if !has_templates {
        let mut out = BTreeMap::new();
        for (id, node) in base_nodes {
            let projected = project_single_node(node, data_model, "", &budget, read_only)?;
            out.insert(id.clone(), projected);
        }
        return Ok((root_id.map(ToString::to_string), out));
    }

    let mut out_nodes: BTreeMap<String, UiNodeSnapshot> = BTreeMap::new();
    let mut protected_identity_paths: BTreeSet<String> = BTreeSet::new();
    let mut template_only_ids: BTreeSet<String> = BTreeSet::new();
    for node in base_nodes.values() {
        if let Some(tpl_id) = node
            .props
            .get(INTERNAL_TEMPLATE_PROP)
            .and_then(|v| v.get("componentId"))
            .and_then(Value::as_str)
        {
            template_only_ids.insert(tpl_id.to_string());
        }
    }
    // Recursively collect all descendants of template roots so grandchildren of List templates
    // are never expanded at root scope as phantom nodes.
    let mut template_subtree_ids: BTreeSet<String> = BTreeSet::new();
    let mut queue: std::collections::VecDeque<String> = template_only_ids.iter().cloned().collect();
    while let Some(id) = queue.pop_front() {
        if !template_subtree_ids.insert(id.clone()) {
            continue;
        }
        if let Some(node) = base_nodes.get(&id) {
            for child_id in node_child_ids(node) {
                if !template_subtree_ids.contains(&child_id) {
                    queue.push_back(child_id);
                }
            }
        }
    }
    // Exclude any node that is also referenced from a static slot outside a template subtree.
    let mut outside_referenced_ids: BTreeSet<String> = BTreeSet::new();
    for (nid, node) in base_nodes {
        if !template_subtree_ids.contains(nid) {
            for slot_ids in node.slots.values() {
                for child_id in slot_ids {
                    outside_referenced_ids.insert(child_id.clone());
                }
            }
        }
    }
    template_subtree_ids.retain(|id| !outside_referenced_ids.contains(id));

    #[allow(clippy::too_many_arguments)]
    fn expand_node(
        comp_id: &str,
        scope: &str,
        instance_key: &str,
        depth: usize,
        base_nodes: &BTreeMap<String, UiNodeSnapshot>,
        data_model: &Value,
        budget: &Rc<Cell<usize>>,
        read_only: bool,
        out_nodes: &mut BTreeMap<String, UiNodeSnapshot>,
        protected_identity_paths: &mut BTreeSet<String>,
    ) -> Result<String, String> {
        if depth > MAX_COMPONENT_DEPTH {
            return Err(format!(
                "component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH}"
            ));
        }
        let inst_id = template_instance_id(comp_id, instance_key);
        if out_nodes.contains_key(&inst_id) {
            return Ok(inst_id);
        }
        if out_nodes.len() >= MAX_NODES_PER_SURFACE {
            return Err(format!(
                "UI surface exceeds max {MAX_NODES_PER_SURFACE} expanded nodes"
            ));
        }
        let base = base_nodes
            .get(comp_id)
            .ok_or_else(|| format!("referenced component '{comp_id}' not found"))?;
        let mut projected = project_single_node(base, data_model, scope, budget, read_only)?;
        projected.instance_id = inst_id.clone();
        // Rewrite action instance_ids to match expanded instance_id
        for action_ref in projected.actions.values_mut() {
            action_ref.instance_id = inst_id.clone();
        }

        // Expand static slots
        let raw_slots = base.slots.clone();
        projected.slots.clear();
        for (slot_name, child_ids) in raw_slots {
            let mut expanded_children = Vec::with_capacity(child_ids.len());
            for child_id in child_ids {
                if base_nodes.contains_key(&child_id) {
                    let expanded_id = expand_node(
                        &child_id,
                        scope,
                        instance_key,
                        depth + 1,
                        base_nodes,
                        data_model,
                        budget,
                        read_only,
                        out_nodes,
                        protected_identity_paths,
                    )?;
                    expanded_children.push(expanded_id);
                } else {
                    expanded_children.push(child_id);
                }
            }
            projected.slots.insert(slot_name, expanded_children);
        }

        // Expand dynamic List template if present
        if let Some(tpl) = base.props.get(INTERNAL_TEMPLATE_PROP) {
            let tpl_comp_id = tpl
                .get("componentId")
                .and_then(Value::as_str)
                .ok_or_else(|| "List template missing 'componentId'".to_string())?;
            let raw_list_path = tpl
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "List template missing 'path'".to_string())?;
            let abs_list_path = absolute_pointer(scope, raw_list_path);
            let collection = json_pointer_get(data_model, &abs_list_path)
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let items = collection.as_array().ok_or_else(|| {
                format!("List template path '{abs_list_path}' does not resolve to an array")
            })?;
            if items.len() > MAX_NODES_PER_SURFACE {
                return Err(format!(
                    "List at '{abs_list_path}' exceeds max {MAX_NODES_PER_SURFACE} items"
                ));
            }
            let editable = !read_only
                && has_editable_descendant(tpl_comp_id, base_nodes, &mut BTreeSet::new())?;
            let mut seen_ids = BTreeSet::new();
            let mut expanded_children = Vec::with_capacity(items.len());

            for (idx, item) in items.iter().enumerate() {
                let valid_id = item.get("id").filter(|id| {
                    id.as_str().is_some_and(|s| !s.trim().is_empty()) || id.is_number()
                });
                if editable {
                    let Some(id_val) = valid_id else {
                        return Err(format!(
                            "InvalidListIdentity: editable list '{abs_list_path}' item[{idx}] must have a non-empty string or numeric 'id'"
                        ));
                    };
                    let key_encoded = serde_json::to_string(id_val).unwrap_or_default();
                    if !seen_ids.insert(key_encoded) {
                        return Err(format!(
                            "InvalidListIdentity: editable list '{abs_list_path}' has duplicate item id {id_val}"
                        ));
                    }
                    protected_identity_paths
                        .insert(absolute_pointer(&abs_list_path, &format!("{idx}/id")));
                }
                let item_key = stable_item_key(item, idx);
                let nested_key = if instance_key.is_empty() {
                    item_key
                } else {
                    format!("{instance_key}_{item_key}")
                };
                let item_scope = absolute_pointer(&abs_list_path, &idx.to_string());
                let child_inst = expand_node(
                    tpl_comp_id,
                    &item_scope,
                    &nested_key,
                    depth + 1,
                    base_nodes,
                    data_model,
                    budget,
                    read_only,
                    out_nodes,
                    protected_identity_paths,
                )?;
                expanded_children.push(child_inst);
            }
            projected.slots.insert("children".into(), expanded_children);
        }

        out_nodes.insert(inst_id.clone(), projected);
        Ok(inst_id)
    }

    let expanded_root = if let Some(root) = root_id {
        Some(expand_node(
            root,
            "",
            "",
            0,
            base_nodes,
            data_model,
            &budget,
            read_only,
            &mut out_nodes,
            &mut protected_identity_paths,
        )?)
    } else {
        None
    };

    // Also include any non-template top-level nodes not already expanded (preserves disconnected static nodes)
    for id in base_nodes.keys() {
        if !out_nodes.contains_key(id) && !template_subtree_ids.contains(id) {
            expand_node(
                id,
                "",
                "",
                0,
                base_nodes,
                data_model,
                &budget,
                read_only,
                &mut out_nodes,
                &mut protected_identity_paths,
            )?;
        }
    }

    // Enforce ImmutableListIdentity across all projected bindings
    for node in out_nodes.values() {
        for binding_path in node.bindings.values() {
            if protected_identity_paths
                .iter()
                .any(|id_path| overlapping_paths(binding_path, id_path))
            {
                return Err(format!(
                    "ImmutableListIdentity: binding '{}' on '{}' cannot mutate protected list item identity",
                    binding_path, node.instance_id
                ));
            }
        }
    }

    Ok((expanded_root, out_nodes))
}

fn apply_edits_to_model(
    nodes: &BTreeMap<String, UiNodeSnapshot>,
    data_model: &mut Value,
    edits: &[UiEdit],
) -> Result<(), String> {
    for edit in edits {
        match edit {
            UiEdit::Set {
                instance_id,
                binding,
                value,
            } => {
                let node = nodes
                    .get(instance_id)
                    .ok_or_else(|| format!("unknown UI node '{instance_id}'"))?;
                if node.props.get("disabled") == Some(&Value::Bool(true)) {
                    return Err(format!("UI node '{instance_id}' is disabled"));
                }
                let pointer = node
                    .bindings
                    .get(binding)
                    .ok_or_else(|| format!("node '{instance_id}' has no binding '{binding}'"))?;
                json_pointer_set(data_model, pointer, value.clone());
            }
            UiEdit::Delete {
                instance_id,
                binding,
            } => {
                let node = nodes
                    .get(instance_id)
                    .ok_or_else(|| format!("unknown UI node '{instance_id}'"))?;
                if node.props.get("disabled") == Some(&Value::Bool(true)) {
                    return Err(format!("UI node '{instance_id}' is disabled"));
                }
                let pointer = node
                    .bindings
                    .get(binding)
                    .ok_or_else(|| format!("node '{instance_id}' has no binding '{binding}'"))?;
                json_pointer_delete(data_model, pointer);
            }
        }
    }
    Ok(())
}

/// Convert a snapshot into a strictly immutable historical read-only snapshot (no actions/bindings).
pub fn to_read_only_snapshot(snapshot: &UiSnapshot) -> UiSnapshot {
    let mut ro = snapshot.clone();
    if ro.phase != "deleted" {
        ro.phase = "read_only".into();
    }
    for node in ro.nodes.values_mut() {
        node.actions.clear();
        node.bindings.clear();
    }
    ro
}

fn trim_revisions(revisions: &mut BTreeMap<u64, UiSnapshot>) {
    while revisions.len() > MAX_STORED_REVISIONS {
        if let Some(oldest) = revisions.keys().next().copied() {
            revisions.remove(&oldest);
        } else {
            break;
        }
    }
}

fn extract_slot_ids(val: &Value) -> Vec<String> {
    match val {
        Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn normalize_component_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if SUPPORTED_COMPONENTS.contains(&trimmed) {
        return trimmed.to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "input" | "textinput" | "text_input" | "textfield" | "text_field" | "textarea"
        | "textbox" => "TextField".to_string(),
        "select" | "dropdown" | "radiogroup" | "radio_group" | "radio" | "picker"
        | "choicepicker" | "choice_picker" | "segmentedcontrol" => "ChoicePicker".to_string(),
        "checkbox" | "check_box" | "toggle" | "switch" => "CheckBox".to_string(),
        "datetime" | "date_time" | "datepicker" | "date_picker" | "timepicker"
        | "datetimeinput" | "date_time_input" => "DateTimeInput".to_string(),
        "slider" | "range" => "Slider".to_string(),
        "container" | "box" | "stack" | "vstack" | "div" | "form" | "column" => {
            "Column".to_string()
        }
        "hstack" | "flex" | "row" => "Row".to_string(),
        "heading" | "title" | "label" | "paragraph" | "markdown" | "text" => "Text".to_string(),
        "btn" | "submit" | "button" => "Button".to_string(),
        "card" | "panel" | "section" => "Card".to_string(),
        "divider" | "separator" | "hr" => "Divider".to_string(),
        "list" => "List".to_string(),
        "tabs" => "Tabs".to_string(),
        "modal" | "dialog" => "Modal".to_string(),
        "icon" => "Icon".to_string(),
        _ => trimmed.to_string(),
    }
}

fn is_value_input_component(component: &str) -> bool {
    matches!(
        component,
        "DateTimeInput" | "TextField" | "Slider" | "ChoicePicker" | "CheckBox"
    )
}

fn normalize_a2ui_message_envelope(obj: &Map<String, Value>) -> Option<Map<String, Value>> {
    const OPS: [&str; 4] = [
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ];
    if OPS.iter().any(|op| obj.get(*op).and_then(Value::as_object).is_some()) {
        return None;
    }
    let op = obj
        .get("type")
        .or_else(|| obj.get("op"))
        .and_then(Value::as_str)?;
    if !OPS.contains(&op) {
        return None;
    }
    let mut inner = obj.clone();
    inner.remove("type");
    inner.remove("op");
    let mut wrapped = Map::new();
    wrapped.insert(op.to_string(), Value::Object(inner));
    Some(wrapped)
}

fn parse_component_object(idx: usize, obj: &Map<String, Value>) -> Result<UiNodeSnapshot, String> {
    let id = obj
        .get("instance_id")
        .or_else(|| obj.get("id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("node_{idx}"));
    let raw_component = obj
        .get("component")
        .or_else(|| obj.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("Text");
    let component = normalize_component_name(raw_component);
    if !SUPPORTED_COMPONENTS.contains(&component.as_str()) {
        return Err(format!(
            "unsupported A2UI component '{component}' (supported: {})",
            SUPPORTED_COMPONENTS.join(", ")
        ));
    }
    let mut props = obj
        .get("props")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    for key in [
        "text",
        "label",
        "placeholder",
        "variant",
        "value",
        "options",
        "required",
        "minLength",
        "maxLength",
        "min",
        "max",
        "step",
        "steps",
        "axis",
        "displayStyle",
        "filterable",
        "name",
        "ariaLabel",
        "weight",
        "disabled",
        "tab_titles",
        "enableDate",
        "enableTime",
        "direction",
        "justify",
        "align",
        "validationRegexp",
    ] {
        if !props.contains_key(key) {
            if let Some(val) = obj.get(key) {
                props.insert(key.into(), val.clone());
            }
        }
    }
    if let Some(checks) = obj.get("checks").or_else(|| props.get("checks")).cloned() {
        if checks.is_array() {
            props.remove("checks");
            props.insert(INTERNAL_CHECKS_PROP.into(), checks);
        }
    }
    if component == "Slider" && !props.contains_key("steps") {
        if let Some(step) = props
            .get("step")
            .or_else(|| obj.get("step"))
            .and_then(Value::as_f64)
        {
            let min = props.get("min").and_then(Value::as_f64).unwrap_or(0.0);
            let max = props.get("max").and_then(Value::as_f64).unwrap_or(100.0);
            if step.is_finite() && min.is_finite() && max.is_finite() && step > 0.0 && max > min {
                let intervals = ((max - min) / step).round().max(1.0) as u64;
                props.insert("steps".into(), json!(intervals));
            }
        }
    }
    if component == "ChoicePicker" {
        if let Some(Value::Array(raw_opts)) = props.get("options").cloned() {
            let normalized_opts: Vec<Value> = raw_opts
                .into_iter()
                .filter_map(|item| match item {
                    Value::String(s) if !s.trim().is_empty() => {
                        Some(json!({ "label": s, "value": s }))
                    }
                    Value::Number(n) => {
                        let s = n.to_string();
                        Some(json!({ "label": s, "value": s }))
                    }
                    Value::Object(mut o) => {
                        let label = o
                            .get("label")
                            .or_else(|| o.get("title"))
                            .or_else(|| o.get("text"))
                            .or_else(|| o.get("value"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let value = o
                            .get("value")
                            .cloned()
                            .or_else(|| label.as_ref().map(|l| Value::String(l.clone())));
                        match (label, value) {
                            (Some(l), Some(v)) => {
                                o.insert("label".into(), Value::String(l));
                                o.insert("value".into(), v);
                                Some(Value::Object(o))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .collect();
            if !normalized_opts.is_empty() {
                props.insert("options".into(), Value::Array(normalized_opts));
            }
        }
    }
    if component == "DateTimeInput"
        && !props.contains_key("enableDate")
        && !props.contains_key("enableTime")
    {
        props.insert("enableDate".into(), Value::Bool(true));
    }

    let mut slots = BTreeMap::new();
    if let Some(raw_slots) = obj.get("slots").and_then(|v| v.as_object()) {
        for (slot_name, ids_val) in raw_slots {
            let ids = extract_slot_ids(ids_val);
            if !ids.is_empty() || ids_val.is_array() {
                slots.insert(slot_name.clone(), ids);
            }
        }
    }
    let child_val = obj.get("child").cloned().or_else(|| props.remove("child"));
    if let Some(child_id) = child_val.as_ref().and_then(|v| v.as_str()) {
        slots
            .entry("child".into())
            .or_insert_with(|| vec![child_id.to_string()]);
    }
    if component == "Modal" {
        let trig_val = obj
            .get("trigger")
            .cloned()
            .or_else(|| props.remove("trigger"));
        if let Some(ref trig) = trig_val {
            let ids = extract_slot_ids(trig);
            if !ids.is_empty() {
                slots.entry("trigger".into()).or_insert(ids);
            }
        }
        let cont_val = obj
            .get("content")
            .cloned()
            .or_else(|| props.remove("content"));
        if let Some(ref cont) = cont_val {
            let ids = extract_slot_ids(cont);
            if !ids.is_empty() {
                slots.entry("content".into()).or_insert(ids);
            }
        }
    }
    if component == "Tabs" {
        let tabs_val = obj.get("tabs").cloned().or_else(|| props.remove("tabs"));
        if let Some(tabs) = tabs_val.as_ref().and_then(Value::as_array) {
            let mut titles = Vec::with_capacity(tabs.len());
            for (tab_idx, tab) in tabs.iter().enumerate() {
                if let Some(title) = tab.get("title") {
                    titles.push(title.clone());
                }
                if let Some(child_id) = tab.get("child").and_then(Value::as_str) {
                    slots
                        .entry(format!("tab:{tab_idx}"))
                        .or_insert_with(|| vec![child_id.to_string()]);
                }
            }
            if !titles.is_empty() && !props.contains_key("tab_titles") {
                props.insert("tab_titles".into(), Value::Array(titles));
            }
        }
    }
    let children_val = obj
        .get("children")
        .cloned()
        .or_else(|| props.remove("children"));
    if let Some(ref children_val) = children_val {
        if let Some(children) = children_val.as_array() {
            if component == "Tabs" {
                for (tab_idx, child_val) in children.iter().enumerate() {
                    let ids = extract_slot_ids(child_val);
                    if !ids.is_empty() {
                        slots.entry(format!("tab:{tab_idx}")).or_insert(ids);
                    }
                }
            }
            slots.entry("children".into()).or_insert_with(|| {
                children
                    .iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            });
        } else if let Some(tpl_obj) = children_val.as_object() {
            if tpl_obj.get("componentId").and_then(Value::as_str).is_some()
                && tpl_obj.get("path").and_then(Value::as_str).is_some()
            {
                props.insert(INTERNAL_TEMPLATE_PROP.into(), children_val.clone());
            } else {
                return Err(format!(
                    "component '{id}' template children requires string 'componentId' and 'path'"
                ));
            }
        }
    }

    let mut bindings = BTreeMap::new();
    if let Some(raw_bindings) = obj.get("bindings").and_then(|v| v.as_object()) {
        for (b_name, ptr) in raw_bindings {
            if let Some(s) = ptr.as_str() {
                bindings.insert(b_name.clone(), s.to_string());
            }
        }
    }
    let bind_val = obj.get("bind").cloned().or_else(|| props.remove("bind"));
    if let Some(bind_path) = bind_val.as_ref().and_then(|v| v.as_str()) {
        bindings
            .entry("value".into())
            .or_insert_with(|| bind_path.to_string());
    }
    // Support v0.9.1 `value: {"path": "/..."}` two-way binding declaration
    if let Some(val_obj) = props.get("value").and_then(Value::as_object) {
        if val_obj.len() == 1 {
            if let Some(path) = val_obj.get("path").and_then(Value::as_str) {
                bindings
                    .entry("value".into())
                    .or_insert_with(|| path.to_string());
            }
        }
    }

    let mut actions = BTreeMap::new();
    if let Some(raw_actions) = obj.get("actions").and_then(|v| v.as_object()) {
        for (a_name, a_val) in raw_actions {
            if let Ok(a_ref) = serde_json::from_value::<UiActionRef>(a_val.clone()) {
                actions.insert(a_name.clone(), a_ref);
            } else if let Some(action_id) = a_val.as_str() {
                actions.insert(
                    a_name.clone(),
                    UiActionRef {
                        instance_id: id.clone(),
                        action_id: action_id.to_string(),
                    },
                );
            }
        }
    }
    let action_id_val = obj
        .get("action_id")
        .cloned()
        .or_else(|| props.remove("action_id"));
    let action_val = obj
        .get("action")
        .cloned()
        .or_else(|| props.remove("action"));
    if let Some(action_id) = action_id_val
        .as_ref()
        .or(action_val.as_ref())
        .and_then(|v| v.as_str())
    {
        actions.entry("action".into()).or_insert(UiActionRef {
            instance_id: id.clone(),
            action_id: action_id.to_string(),
        });
    } else if let Some(action_obj) = action_val.as_ref().and_then(Value::as_object) {
        // v0.9.1 `action: {"event": {"name": "...", "context": {...}}}`
        let action_name = action_obj
            .get("event")
            .and_then(|e| e.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("action");
        actions.entry("action".into()).or_insert(UiActionRef {
            instance_id: id.clone(),
            action_id: action_name.to_string(),
        });
        props.insert(INTERNAL_ACTION_EVENT_PROP.into(), Value::Object(action_obj.clone()));
    }
    // Forgive Button nodes where the model omitted `action` / `action_id`:
    // synthesize a default action using the button's own id so the control is clickable.
    if component == "Button" && actions.is_empty() {
        actions.insert(
            "action".into(),
            UiActionRef {
                instance_id: id.clone(),
                action_id: id.clone(),
            },
        );
    }
    // Value-input controls edit the data_model via two-way bindings and must never
    // carry submit-turn actions or Modal `trigger` props that fire bogus form turns.
    if is_value_input_component(&component) {
        actions.clear();
        props.remove("trigger");
        props.remove(INTERNAL_ACTION_EVENT_PROP);
    }

    Ok(UiNodeSnapshot {
        instance_id: id.clone(),
        component_id: obj
            .get("component_id")
            .and_then(|v| v.as_str())
            .unwrap_or(&id)
            .to_string(),
        component,
        props,
        slots,
        bindings,
        actions,
        validation_errors: Vec::new(),
    })
}

/// Parse LLM tool arguments (`components` array, `nodes` map, or v0.9.1 `updateComponents` envelope)
/// into normalized `UiNodeSnapshot`s and validate the component graph for cycles and max depth (32).
pub fn build_nodes_from_spec(
    raw: &Value,
) -> Result<(Option<String>, BTreeMap<String, UiNodeSnapshot>), String> {
    let effective = raw.get("updateComponents").unwrap_or(raw);
    let mut nodes = BTreeMap::new();
    let explicit_root = effective
        .get("root_instance_id")
        .or_else(|| effective.get("root_id"))
        .or_else(|| effective.get("root"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let mut first_id: Option<String> = None;

    if let Some(arr) = effective.get("components").and_then(|v| v.as_array()) {
        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                return Err(format!("component[{idx}] must be an object"));
            };
            let node = parse_component_object(idx, obj)?;
            if first_id.is_none() {
                first_id = Some(node.instance_id.clone());
            }
            nodes.insert(node.instance_id.clone(), node);
        }
    } else if let Some(map) = effective.get("nodes").and_then(|v| v.as_object()) {
        for (id, node_val) in map {
            let mut node: UiNodeSnapshot = serde_json::from_value(node_val.clone())
                .map_err(|e| format!("invalid node '{id}': {e}"))?;
            node.component = normalize_component_name(&node.component);
            if !SUPPORTED_COMPONENTS.contains(&node.component.as_str()) {
                return Err(format!(
                    "unsupported A2UI component '{}' (supported: {})",
                    node.component,
                    SUPPORTED_COMPONENTS.join(", ")
                ));
            }
            if node.instance_id.is_empty() {
                node.instance_id = id.clone();
            }
            if is_value_input_component(&node.component) {
                node.actions.clear();
                node.props.remove("trigger");
                node.props.remove(INTERNAL_ACTION_EVENT_PROP);
            }
            if first_id.is_none() {
                first_id = Some(node.instance_id.clone());
            }
            nodes.insert(node.instance_id.clone(), node);
        }
    } else {
        return Err("missing 'components' array or 'nodes' map".into());
    }

    let root = explicit_root
        .or_else(|| {
            if nodes.contains_key("root") {
                Some("root".to_string())
            } else {
                None
            }
        })
        .or(first_id);
    if let Some(ref r) = root {
        if !nodes.contains_key(r) {
            return Err(format!("root component '{r}' not found in components"));
        }
    }

    validate_component_graph(&nodes)?;
    Ok((root, nodes))
}

/// Automatically bind interactive input components (`TextField`, `Slider`, `ChoicePicker`,
/// `CheckBox`, `DateTimeInput`) when the LLM omitted explicit `bindings["value"]` / `value: {"path": ...}`
/// so controls are never rendered permanently disabled. Matches existing `data_model` keys first
/// (exact -> case-insensitive -> unique prefix like `dest` -> `destination`), falling back to `/<id>`,
/// and seeds missing `data_model` entries from literal component defaults (e.g. `TextField.text`).
fn auto_bind_unbound_input_nodes(
    raw_nodes: &mut BTreeMap<String, UiNodeSnapshot>,
    data_model: &mut Value,
) {
    if !data_model.is_object() {
        *data_model = json!({});
    }
    // Collect already-claimed top-level pointers so prefix matching never steals another node's key.
    let mut claimed: BTreeSet<String> = raw_nodes
        .values()
        .flat_map(|n| n.bindings.values().cloned())
        .collect();
    // Skip nodes referenced as template children (they resolve relative to a list item scope).
    let template_children: BTreeSet<String> = raw_nodes
        .values()
        .filter_map(|n| {
            n.props
                .get(INTERNAL_TEMPLATE_PROP)
                .and_then(|v| v.get("componentId"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();

    let model_keys: Vec<String> = data_model
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    for node in raw_nodes.values_mut() {
        if !matches!(
            node.component.as_str(),
            "TextField" | "Slider" | "ChoicePicker" | "CheckBox" | "DateTimeInput"
        ) {
            continue;
        }
        if node.bindings.contains_key("value") || template_children.contains(&node.component_id) {
            continue;
        }
        let cid = node.component_id.as_str();
        let cid_lc = cid.to_ascii_lowercase();
        let matched_key = model_keys
            .iter()
            .find(|k| k.as_str() == cid && !claimed.contains(&format!("/{k}")))
            .or_else(|| {
                model_keys
                    .iter()
                    .find(|k| k.to_ascii_lowercase() == cid_lc && !claimed.contains(&format!("/{k}")))
            })
            .or_else(|| {
                let prefix_hits: Vec<&String> = model_keys
                    .iter()
                    .filter(|k| {
                        let klc = k.to_ascii_lowercase();
                        (klc.starts_with(&cid_lc) || cid_lc.starts_with(&klc))
                            && !claimed.contains(&format!("/{k}"))
                    })
                    .collect();
                if prefix_hits.len() == 1 {
                    Some(prefix_hits[0])
                } else {
                    None
                }
            })
            .cloned()
            .unwrap_or_else(|| cid.to_string());

        let ptr = format!("/{matched_key}");
        claimed.insert(ptr.clone());
        node.bindings.insert("value".into(), ptr.clone());

        if let Some(obj) = data_model.as_object_mut() {
            if !obj.contains_key(&matched_key) {
                let seed = match node.component.as_str() {
                    "TextField" => node
                        .props
                        .get("text")
                        .or_else(|| node.props.get("value"))
                        .or_else(|| node.props.get("defaultValue"))
                        .filter(|v| v.is_string())
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new())),
                    "Slider" => node
                        .props
                        .get("value")
                        .or_else(|| node.props.get("defaultValue"))
                        .or_else(|| node.props.get("min"))
                        .filter(|v| v.is_number())
                        .cloned()
                        .unwrap_or_else(|| json!(0)),
                    "CheckBox" => node
                        .props
                        .get("checked")
                        .or_else(|| node.props.get("value"))
                        .filter(|v| v.is_boolean())
                        .cloned()
                        .unwrap_or(Value::Bool(false)),
                    "ChoicePicker" => match node
                        .props
                        .get("value")
                        .or_else(|| node.props.get("defaultValue"))
                    {
                        Some(Value::Array(arr)) => Value::Array(arr.clone()),
                        Some(Value::String(s)) if !s.is_empty() => {
                            Value::Array(vec![Value::String(s.clone())])
                        }
                        _ => Value::Array(Vec::new()),
                    },
                    "DateTimeInput" => node
                        .props
                        .get("value")
                        .filter(|v| v.is_string())
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new())),
                    _ => Value::Null,
                };
                if !seed.is_null() {
                    obj.insert(matched_key, seed);
                }
            }
        }
    }
}

/// Upsert a surface in SQLite and return the projected `UiSnapshot`.
pub fn upsert_ui_surface(
    store: &Store,
    owner: UiSurfaceOwner,
    surface_id: &str,
    summary: &str,
    root_instance_id: Option<String>,
    raw_nodes: BTreeMap<String, UiNodeSnapshot>,
    data_model: Value,
) -> Result<UiSnapshot, String> {
    upsert_ui_surface_with_options(
        store,
        owner,
        surface_id,
        summary,
        root_instance_id,
        raw_nodes,
        data_model,
        false,
    )
}

/// Upsert a surface with explicit `send_data_model` setting.
#[allow(clippy::too_many_arguments)]
pub fn upsert_ui_surface_with_options(
    store: &Store,
    owner: UiSurfaceOwner,
    surface_id: &str,
    summary: &str,
    root_instance_id: Option<String>,
    raw_nodes: BTreeMap<String, UiNodeSnapshot>,
    data_model: Value,
    send_data_model: bool,
) -> Result<UiSnapshot, String> {
    if summary.len() > MAX_SUMMARY_BYTES {
        return Err(format!(
            "UI surface summary exceeds {} byte budget ({} bytes)",
            MAX_SUMMARY_BYTES,
            summary.len()
        ));
    }
    if raw_nodes.len() > MAX_NODES_PER_SURFACE {
        return Err(format!(
            "UI surface exceeds max {} nodes ({} provided)",
            MAX_NODES_PER_SURFACE,
            raw_nodes.len()
        ));
    }
    if send_data_model && !data_model.is_object() {
        return Err("sendDataModel requires data_model to be a JSON object".into());
    }

    let key = surface_storage_key(&owner.conversation_id, surface_id);
    let existing: Option<StoredUiSurface> = store
        .get_module_record(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?;

    let needs_new_active_slot = match &existing {
        None => true,
        Some(prev) => prev.current.phase == "deleted",
    };
    if needs_new_active_slot {
        let active_count = list_conversation_surfaces(store, &owner.conversation_id)
            .into_iter()
            .filter(|s| s.phase != "deleted")
            .count();
        if active_count >= MAX_ACTIVE_SURFACES_PER_CONVERSATION {
            return Err(format!(
                "conversation '{}' already has the maximum {} active UI surfaces",
                owner.conversation_id, MAX_ACTIVE_SURFACES_PER_CONVERSATION
            ));
        }
    }

    let (generation, revision, mut revisions, mut live_revisions) = match existing {
        Some(prev) if prev.current.phase == "deleted" => (
            prev.current.identity.generation.saturating_add(1),
            1,
            BTreeMap::new(),
            BTreeMap::new(),
        ),
        Some(prev) => (
            prev.current.identity.generation,
            prev.current.revision + 1,
            prev.revisions,
            prev.live_revisions,
        ),
        None => (1, 1, BTreeMap::new(), BTreeMap::new()),
    };

    let mut raw_nodes = raw_nodes;
    let mut data_model = data_model;
    auto_bind_unbound_input_nodes(&mut raw_nodes, &mut data_model);

    let (projected_root, projected) =
        project_surface_nodes(root_instance_id.as_deref(), &raw_nodes, &data_model, false)?;
    let identity = UiSurfaceIdentity {
        owner: owner.clone(),
        surface_id: surface_id.to_string(),
        generation,
    };
    let snapshot = UiSnapshot {
        identity,
        revision,
        catalog_id: DEFAULT_CATALOG_ID.into(),
        catalog_digest: catalog_digest(),
        phase: "ready".into(),
        root_instance_id: projected_root,
        nodes: projected,
        summary: summary.to_string(),
    };

    let payload_size = serde_json::to_vec(&json!({
        "snapshot": &snapshot,
        "data_model": &data_model
    }))
    .map(|v| v.len())
    .unwrap_or(0);
    if payload_size > MAX_SURFACE_PAYLOAD_BYTES {
        return Err(format!(
            "UI surface serialized payload exceeds {} byte budget ({} bytes)",
            MAX_SURFACE_PAYLOAD_BYTES, payload_size
        ));
    }

    revisions.insert(revision, to_read_only_snapshot(&snapshot));
    trim_revisions(&mut revisions);
    live_revisions.insert(revision, snapshot.clone());
    trim_revisions(&mut live_revisions);

    let stored = StoredUiSurface {
        storage_key: key.clone(),
        conversation_id: owner.conversation_id,
        surface_id: surface_id.to_string(),
        current: snapshot.clone(),
        data_model,
        revisions,
        updated_at_ms: now_ms(),
        base_nodes: raw_nodes,
        base_root_id: root_instance_id,
        send_data_model,
        live_revisions,
    };
    store
        .put_module_record(KIND_UI_SURFACE, &key, &stored)
        .map_err(|e| e.to_string())?;
    Ok(snapshot)
}

/// Apply one or more A2UI v0.9.1 protocol messages (`createSurface`, `updateComponents`,
/// `updateDataModel`, `deleteSurface`) atomically to SQLite storage.
pub fn apply_a2ui_messages(
    store: &Store,
    mut owner: UiSurfaceOwner,
    messages: &[Value],
) -> Result<Option<UiSnapshot>, String> {
    if messages.is_empty() {
        return Err("A2UI messages array must not be empty".into());
    }
    let mut active_surface_id: Option<String> = None;
    let mut base_nodes: BTreeMap<String, UiNodeSnapshot> = BTreeMap::new();
    let mut root_id: Option<String> = None;
    let mut data_model = json!({});
    let mut send_data_model = false;
    let mut summary = "Interactive UI Surface".to_string();
    let mut deleted = false;
    let mut loaded_existing = false;

    let check_surface_id = |active: &mut Option<String>, sid: &str| -> Result<(), String> {
        if let Some(existing) = active.as_deref() {
            if existing != sid {
                return Err(format!(
                    "mixed surfaceId in single A2UI messages batch: '{existing}' vs '{sid}'"
                ));
            }
        } else {
            *active = Some(sid.to_string());
        }
        Ok(())
    };

    for msg in messages {
        let Some(raw_obj) = msg.as_object() else {
            return Err("each A2UI message must be a JSON object".into());
        };
        let normalized_obj = normalize_a2ui_message_envelope(raw_obj);
        let obj = normalized_obj.as_ref().unwrap_or(raw_obj);
        if let Some(create) = obj.get("createSurface").and_then(Value::as_object) {
            let sid = create
                .get("surfaceId")
                .or_else(|| create.get("surface_id"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "createSurface missing non-empty 'surfaceId'".to_string())?;
            check_surface_id(&mut active_surface_id, sid)?;
            send_data_model = create
                .get("sendDataModel")
                .or_else(|| create.get("send_data_model"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(s) = create.get("summary").and_then(Value::as_str) {
                summary = s.to_string();
            }
            base_nodes.clear();
            root_id = None;
            data_model = json!({});
            deleted = false;
            loaded_existing = true;
        } else if let Some(update) = obj.get("updateComponents").and_then(Value::as_object) {
            let sid = update
                .get("surfaceId")
                .or_else(|| update.get("surface_id"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| active_surface_id.clone())
                .ok_or_else(|| "updateComponents missing 'surfaceId'".to_string())?;
            check_surface_id(&mut active_surface_id, &sid)?;
            if !loaded_existing {
                let key = surface_storage_key(&owner.conversation_id, &sid);
                if let Some(prev) = store
                    .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
                    .map_err(|e| e.to_string())?
                {
                    base_nodes = if prev.base_nodes.is_empty() {
                        prev.current.nodes
                    } else {
                        prev.base_nodes
                    };
                    root_id = prev.base_root_id.or(prev.current.root_instance_id);
                    data_model = prev.data_model;
                    send_data_model = prev.send_data_model;
                    summary = prev.current.summary;
                }
                loaded_existing = true;
            }
            let explicit_root_in_update = update
                .get("root_instance_id")
                .or_else(|| update.get("root_id"))
                .or_else(|| update.get("root"))
                .and_then(Value::as_str)
                .is_some();
            let (parsed_root, parsed_nodes) = build_nodes_from_spec(&Value::Object(update.clone()))?;
            let has_root_in_update = parsed_nodes.contains_key("root");
            for (k, v) in parsed_nodes {
                base_nodes.insert(k, v);
            }
            if explicit_root_in_update || has_root_in_update || root_id.is_none() {
                root_id = parsed_root.or(root_id);
            }
            validate_component_graph(&base_nodes)?;
        } else if let Some(dm) = obj.get("updateDataModel").and_then(Value::as_object) {
            let sid = dm
                .get("surfaceId")
                .or_else(|| dm.get("surface_id"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| active_surface_id.clone())
                .ok_or_else(|| "updateDataModel missing 'surfaceId'".to_string())?;
            check_surface_id(&mut active_surface_id, &sid)?;
            if !loaded_existing {
                let key = surface_storage_key(&owner.conversation_id, &sid);
                if let Some(prev) = store
                    .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
                    .map_err(|e| e.to_string())?
                {
                    base_nodes = if prev.base_nodes.is_empty() {
                        prev.current.nodes
                    } else {
                        prev.base_nodes
                    };
                    root_id = prev.base_root_id.or(prev.current.root_instance_id);
                    data_model = prev.data_model;
                    send_data_model = prev.send_data_model;
                    summary = prev.current.summary;
                }
                loaded_existing = true;
            }
            let path = dm.get("path").and_then(Value::as_str).unwrap_or("/");
            if let Some(val) = dm.get("value") {
                json_pointer_set(&mut data_model, path, val.clone());
            } else if let Some(val) = dm
                .get("data")
                .or_else(|| dm.get("data_model"))
                .or_else(|| dm.get("dataModel"))
            {
                if path == "/" {
                    if let (Some(dst), Some(src)) = (data_model.as_object_mut(), val.as_object()) {
                        for (k, v) in src {
                            dst.insert(k.clone(), v.clone());
                        }
                    } else {
                        json_pointer_set(&mut data_model, path, val.clone());
                    }
                } else {
                    json_pointer_set(&mut data_model, path, val.clone());
                }
            } else {
                json_pointer_delete(&mut data_model, path);
            }
        } else if let Some(del) = obj.get("deleteSurface").and_then(Value::as_object) {
            let sid = del
                .get("surfaceId")
                .or_else(|| del.get("surface_id"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| active_surface_id.clone())
                .ok_or_else(|| "deleteSurface missing 'surfaceId'".to_string())?;
            check_surface_id(&mut active_surface_id, &sid)?;
            deleted = true;
        } else {
            return Err(
                "unsupported A2UI message envelope: use an operation key (createSurface, updateComponents, updateDataModel, deleteSurface), e.g. {\"updateDataModel\":{\"surfaceId\":\"form\",\"path\":\"/days\",\"value\":5}}"
                    .into(),
            );
        }
    }

    let sid = active_surface_id
        .ok_or_else(|| "A2UI messages did not identify a surfaceId".to_string())?;
    owner.part_id = format!("part-{sid}");
    if deleted {
        return delete_ui_surface(store, &owner.conversation_id, &sid);
    }
    let snap = upsert_ui_surface_with_options(
        store,
        owner,
        &sid,
        &summary,
        root_id,
        base_nodes,
        data_model,
        send_data_model,
    )?;
    Ok(Some(snap))
}

pub fn list_conversation_surfaces(store: &Store, conversation_id: &str) -> Vec<UiSnapshot> {
    store
        .list_module_records::<StoredUiSurface>(KIND_UI_SURFACE)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.conversation_id == conversation_id)
        .map(|s| s.current)
        .collect()
}

pub fn read_ui_surface_revision(
    store: &Store,
    reference: &UiSurfaceRevisionRef,
) -> Result<Option<UiSnapshot>, String> {
    let key = surface_storage_key(
        &reference.identity.owner.conversation_id,
        &reference.identity.surface_id,
    );
    let Some(stored) = store
        .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    if stored.current.identity.generation != reference.identity.generation {
        return Ok(None);
    }
    if let Some(rev) = stored.revisions.get(&reference.revision) {
        return Ok(Some(rev.clone()));
    }
    if stored.current.revision == reference.revision {
        return Ok(Some(to_read_only_snapshot(&stored.current)));
    }
    Ok(None)
}

/// Compare `base_revision` snapshot against current snapshot; emit an incremental `UiChangeSet`
/// (`kind: "changes"`, `upserted_nodes`, `removed_instance_ids`) when the serialized diff is
/// smaller than the full snapshot, otherwise emit `"snapshot"`.
pub fn read_ui_surface_changes(
    store: &Store,
    identity: &UiSurfaceIdentity,
    base_revision: Option<u64>,
) -> Result<Value, String> {
    let key = surface_storage_key(&identity.owner.conversation_id, &identity.surface_id);
    let Some(stored) = store
        .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?
    else {
        return Ok(json!({
            "type": "missing",
            "kind": "missing",
            "identity": identity
        }));
    };
    if stored.current.identity.generation != identity.generation {
        return Ok(json!({
            "type": "missing",
            "kind": "missing",
            "identity": identity
        }));
    }
    if base_revision == Some(stored.current.revision) {
        return Ok(json!({
            "type": "unchanged",
            "kind": "unchanged",
            "identity": stored.current.identity,
            "revision": stored.current.revision
        }));
    }

    if let Some(base_rev) = base_revision {
        if base_rev < stored.current.revision {
            if let Some(prev) = stored.live_revisions.get(&base_rev) {
                let upserted_nodes: Vec<UiNodeSnapshot> = stored
                    .current
                    .nodes
                    .iter()
                    .filter(|(id, node)| prev.nodes.get(*id) != Some(*node))
                    .map(|(_, node)| node.clone())
                    .collect();
                let removed_instance_ids: Vec<String> = prev
                    .nodes
                    .keys()
                    .filter(|id| !stored.current.nodes.contains_key(*id))
                    .cloned()
                    .collect();

                let changes = UiChangeSet {
                    identity: stored.current.identity.clone(),
                    base_revision: prev.revision,
                    revision: stored.current.revision,
                    catalog_digest: stored.current.catalog_digest.clone(),
                    phase: stored.current.phase.clone(),
                    root_instance_id: stored.current.root_instance_id.clone(),
                    upserted_nodes,
                    removed_instance_ids,
                    summary: stored.current.summary.clone(),
                };
                let diff_size = serde_json::to_vec(&changes)
                    .map(|v| v.len())
                    .unwrap_or(usize::MAX);
                let snap_size = serde_json::to_vec(&stored.current)
                    .map(|v| v.len())
                    .unwrap_or(0);
                if diff_size < snap_size {
                    return Ok(json!({
                        "type": "changes",
                        "kind": "changes",
                        "identity": changes.identity,
                        "base_revision": changes.base_revision,
                        "revision": changes.revision,
                        "catalog_digest": changes.catalog_digest,
                        "phase": changes.phase,
                        "root_instance_id": changes.root_instance_id,
                        "upserted_nodes": changes.upserted_nodes,
                        "removed_instance_ids": changes.removed_instance_ids,
                        "summary": changes.summary,
                        "changes": changes
                    }));
                }
            }
        }
    }

    Ok(json!({
        "type": "snapshot",
        "kind": "snapshot",
        "snapshot": stored.current
    }))
}

pub fn preview_ui_surface(
    store: &Store,
    input: &UiDraftPreviewInput,
) -> Result<UiDraftPreview, String> {
    let key = surface_storage_key(
        &input.identity.owner.conversation_id,
        &input.identity.surface_id,
    );
    let stored = store
        .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "UI surface not found".to_string())?;
    if stored.current.phase == "deleted" {
        return Err("cannot preview a deleted UI surface".into());
    }
    if stored.current.identity.generation != input.identity.generation {
        return Err(format!(
            "generation conflict: expected {}, actual {}",
            input.identity.generation, stored.current.identity.generation
        ));
    }
    if stored.current.revision != input.expected_surface_revision {
        return Err(format!(
            "revision conflict: expected {}, actual {}",
            input.expected_surface_revision, stored.current.revision
        ));
    }
    let mut draft_model = stored.data_model.clone();
    apply_edits_to_model(&stored.current.nodes, &mut draft_model, &input.edits)?;
    let source_nodes = if stored.base_nodes.is_empty() {
        &stored.current.nodes
    } else {
        &stored.base_nodes
    };
    let source_root = stored
        .base_root_id
        .as_deref()
        .or(stored.current.root_instance_id.as_deref());
    let (projected_root, projected_nodes) =
        project_surface_nodes(source_root, source_nodes, &draft_model, false)?;
    let mut snapshot = stored.current.clone();
    snapshot.root_instance_id = projected_root;
    snapshot.nodes = projected_nodes;
    Ok(UiDraftPreview {
        identity: stored.current.identity,
        base_revision: stored.current.revision,
        draft_generation: input.draft_generation,
        snapshot,
    })
}

pub fn commit_ui_interaction(
    store: &Store,
    interaction: &UiInteraction,
) -> Result<CommittedInteraction, String> {
    commit_ui_submission(store, interaction, None)
}

/// A queued action and the surface revision it refers to must become visible together.
pub fn commit_ui_submission(
    store: &Store,
    interaction: &UiInteraction,
    queue: Option<(&str, &str)>,
) -> Result<CommittedInteraction, String> {
    let interaction_bytes = serde_json::to_vec(interaction)
        .map(|v| v.len())
        .unwrap_or(0);
    if interaction_bytes > MAX_INTERACTION_PAYLOAD_BYTES {
        return Err(format!(
            "UI interaction payload exceeds {} byte budget ({} bytes)",
            MAX_INTERACTION_PAYLOAD_BYTES, interaction_bytes
        ));
    }

    let key = surface_storage_key(
        &interaction.identity.owner.conversation_id,
        &interaction.identity.surface_id,
    );
    let mut stored = store
        .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "UI surface not found".to_string())?;
    if stored.current.identity.owner != interaction.identity.owner {
        return Err("UI surface owner mismatch".into());
    }
    if stored.current.phase == "deleted" {
        return Err("cannot interact with a deleted UI surface".into());
    }
    if stored.current.identity.generation != interaction.identity.generation {
        return Err(format!(
            "generation conflict: expected {}, actual {}",
            interaction.identity.generation, stored.current.identity.generation
        ));
    }
    if stored.current.revision != interaction.expected_surface_revision {
        return Err(format!(
            "revision conflict: expected {}, actual {}",
            interaction.expected_surface_revision, stored.current.revision
        ));
    }
    let mut next_model = stored.data_model.clone();
    apply_edits_to_model(&stored.current.nodes, &mut next_model, &interaction.edits)?;
    if stored.send_data_model && !next_model.is_object() {
        return Err("sendDataModel requires data_model to remain a JSON object".into());
    }

    let source_nodes = if stored.base_nodes.is_empty() {
        stored.current.nodes.clone()
    } else {
        stored.base_nodes.clone()
    };
    let source_root = stored
        .base_root_id
        .as_deref()
        .or(stored.current.root_instance_id.as_deref());
    let (projected_root, projected_nodes) =
        project_surface_nodes(source_root, &source_nodes, &next_model, false)?;

    let all_errors: Vec<String> = projected_nodes
        .values()
        .flat_map(|n| n.validation_errors.iter().cloned())
        .collect();
    if !all_errors.is_empty() && interaction.action.is_some() {
        return Err(format!("validation failed: {}", all_errors.join("; ")));
    }

    let action_id = interaction.action.as_ref().map(|a| a.action_id.clone());
    if let Some(ref act) = interaction.action {
        let Some(target_node) = projected_nodes.get(&act.instance_id) else {
            return Err(format!(
                "action '{}' not found on node '{}'",
                act.action_id, act.instance_id
            ));
        };
        if target_node.props.get("disabled") == Some(&Value::Bool(true)) {
            return Err(format!("UI node '{}' is disabled", act.instance_id));
        }
        let valid_action = target_node
            .actions
            .values()
            .any(|a| a.action_id == act.action_id);
        if !valid_action {
            return Err(format!(
                "action '{}' not found on node '{}'",
                act.action_id, act.instance_id
            ));
        }
    }

    let next_rev = stored.current.revision + 1;
    stored.current.revision = next_rev;
    stored.current.root_instance_id = projected_root;
    stored.current.nodes = projected_nodes;
    stored.data_model = next_model.clone();
    stored
        .revisions
        .insert(next_rev, to_read_only_snapshot(&stored.current));
    trim_revisions(&mut stored.revisions);
    stored
        .live_revisions
        .insert(next_rev, stored.current.clone());
    trim_revisions(&mut stored.live_revisions);
    stored.updated_at_ms = now_ms();
    let a2ui_client_data_model = if stored.send_data_model && action_id.is_some() {
        Some(json!({
            "version": "v0.9",
            "surfaces": {
                stored.surface_id.clone(): next_model.clone()
            }
        }))
    } else {
        None
    };

    let submission_text = interaction.action.as_ref().map(|action| {
        let nodes = &stored.current.nodes;
        let button = &nodes[&action.instance_id];
        let caption = button
            .slots
            .get("child")
            .into_iter()
            .flatten()
            .filter_map(|id| nodes.get(id)?.props.get("text")?.as_str())
            .next()
            .unwrap_or(&action.action_id);
        let mut lines = vec![caption.to_owned()];
        if stored.send_data_model {
            if let Some(fields) = next_model.as_object() {
                for (key, value) in fields {
                    // Empty optional fields stay in the structured model, not in the transcript.
                    if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
                        continue;
                    }
                    let path = format!("/{}", key.replace('~', "~0").replace('/', "~1"));
                    let label = nodes.values()
                        .find(|node| node.bindings.get("value") == Some(&path))
                        .and_then(|node| node.props.get("label")?.as_str())
                        .unwrap_or(key);
                    let display = match value {
                        Value::String(text) if !text.is_empty() => text.clone(),
                        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_string) =>
                            items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                        value => value.to_string(),
                    };
                    lines.push(format!("{label}: {display}"));
                }
            }
        }
        lines.join("\n")
    });
    let summary = submission_text.clone().unwrap_or_else(|| stored.current.summary.clone());
    store.with_write_tx(|tx| {
        let current = tx.get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)?;
        if !current.is_some_and(|s| s.current.identity == interaction.identity &&
            s.current.revision == interaction.expected_surface_revision) {
            return Err(nola_store::StoreError::Other("revision conflict".into()));
        }
        tx.put_module_record(KIND_UI_SURFACE, &key, &stored)?;
        if let (Some((queue_key, command_id)), Some(text)) = (queue, submission_text.as_ref()) {
            let mut entries = tx.get_kv(queue_key)?.unwrap_or_else(|| json!([]));
            let fifo = entries.as_array_mut().ok_or_else(|| nola_store::StoreError::Other("invalid command queue".into()))?;
            if command_id.is_empty() || fifo.iter().any(|e| e["command_id"] == command_id) {
                return Err(nola_store::StoreError::Other("invalid or duplicate submission id".into()));
            }
            let message_id = format!("ui:{command_id}:user");
            let item = json!({"type":"ui_action","id":message_id,"action":{
                "action_id":action_id,"summary":text,
                "surface":{"identity":interaction.identity,"revision":next_rev}
            }});
            let payload = json!({"type":"submission","submission":{"type":"user_input",
                "submission_id":command_id,"items":[item]}});
            fifo.push(json!({"session_id":interaction.identity.owner.conversation_id,
                "kind":"user_input","command_id":command_id,"user_message_id":message_id,
                "submission_text":text,"payload_json":payload.to_string()}));
            tx.set_kv(queue_key, &entries)?;
        }
        Ok(())
    }).map_err(|e| e.to_string())?;
    Ok(CommittedInteraction {
        submission_text,
        snapshot: stored.current,
        data_model: next_model,
        action_id,
        summary,
        a2ui_client_data_model,
    })
}

pub fn delete_ui_surface(
    store: &Store,
    conversation_id: &str,
    surface_id: &str,
) -> Result<Option<UiSnapshot>, String> {
    let key = surface_storage_key(conversation_id, surface_id);
    let Some(mut stored) = store
        .get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    stored.current.revision += 1;
    stored.current.phase = "deleted".into();
    stored.current.root_instance_id = None;
    stored.current.nodes.clear();
    stored.base_nodes.clear();
    stored.base_root_id = None;
    stored
        .revisions
        .insert(stored.current.revision, stored.current.clone());
    trim_revisions(&mut stored.revisions);
    stored
        .live_revisions
        .insert(stored.current.revision, stored.current.clone());
    trim_revisions(&mut stored.live_revisions);
    stored.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_UI_SURFACE, &key, &stored)
        .map_err(|e| e.to_string())?;
    Ok(Some(stored.current))
}

/// Register A2UI tools on a `ToolRegistry`.
pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    register_scoped_tools(suite, registry, "local-host", "default");
}

/// Register A2UI tools bound to a specific conversation + host identity (used by WebHost / Desktop).
pub fn register_scoped_tools(
    suite: &Arc<ModulesSuite>,
    registry: &mut ToolRegistry,
    authority_id: &str,
    conversation_id: &str,
) {
    register_scoped_tools_with_turn(suite, registry, authority_id, conversation_id, None, None);
}

/// Register A2UI tools bound to a specific conversation, authority, and active turn identity.
pub fn register_scoped_tools_with_turn(
    suite: &Arc<ModulesSuite>,
    registry: &mut ToolRegistry,
    authority_id: &str,
    conversation_id: &str,
    originating_run_id: Option<&str>,
    message_id: Option<&str>,
) {
    registry.register(Arc::new(RenderUiSurfaceTool {
        suite: Arc::clone(suite),
        authority_id: authority_id.to_string(),
        conversation_id: conversation_id.to_string(),
        originating_run_id: originating_run_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        message_id: message_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
    }));
    registry.register(Arc::new(DeleteUiSurfaceTool {
        suite: Arc::clone(suite),
        conversation_id: conversation_id.to_string(),
    }));
}

pub struct RenderUiSurfaceTool {
    suite: Arc<ModulesSuite>,
    authority_id: String,
    conversation_id: String,
    originating_run_id: Option<String>,
    message_id: Option<String>,
}

fn effective_conversation_id(bound_id: &str, ctx_session_id: &str) -> String {
    let bound = bound_id.trim();
    if !bound.is_empty() && bound != "default" {
        return bound.to_string();
    }
    let session = ctx_session_id.trim();
    if !session.is_empty() {
        return session.to_string();
    }
    if !bound.is_empty() {
        bound.to_string()
    } else {
        "default".to_string()
    }
}

impl ToolHandler for RenderUiSurfaceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "render_ui_surface".into(),
                description: "Render or update a native interactive A2UI card directly inside the chat (auto-allowed, instant inline UI). Proactively prefer this over plain-text questionnaires or static lists whenever the user benefits from interactive controls: multi-field forms, trip/schedule/budget planners, preference/parameter selectors (ChoicePicker, Slider, CheckBox, DateTimeInput, TextField), tabbed comparisons (Tabs), interactive checklists, quizzes, or decision/action cards (Card + Button). Use `request_user_input` only for a single blocking mid-task question. Let the card present its fields and defaults once. After a form action, fulfil the selected action using the submitted values; leave empty dates unspecified. Example: {\"sendDataModel\":true,\"surface_id\":\"trip_prefs\",\"summary\":\"Trip Preferences\",\"root_id\":\"card\",\"components\":[{\"id\":\"card\",\"component\":\"Card\",\"child\":\"col\"},{\"id\":\"col\",\"component\":\"Column\",\"children\":[\"title\",\"dest\",\"days\",\"style\",\"go\"]},{\"id\":\"title\",\"component\":\"Text\",\"variant\":\"h3\",\"text\":\"Plan your trip\"},{\"id\":\"dest\",\"component\":\"TextField\",\"label\":\"Destination\",\"bind\":\"/destination\"},{\"id\":\"days\",\"component\":\"Slider\",\"label\":\"Days\",\"min\":1,\"max\":14,\"step\":1,\"bind\":\"/days\"},{\"id\":\"style\",\"component\":\"ChoicePicker\",\"label\":\"Pace\",\"options\":[\"Relaxed\",\"Balanced\",\"Packed\"],\"bind\":\"/pace\"},{\"id\":\"go\",\"component\":\"Button\",\"variant\":\"primary\",\"child\":\"go_lbl\",\"action_id\":\"plan_trip\"},{\"id\":\"go_lbl\",\"component\":\"Text\",\"text\":\"Generate Plan\"}],\"data_model\":{\"destination\":\"\",\"days\":5,\"pace\":\"Balanced\"}}.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "surface_id": { "type": "string", "description": "Stable identifier for this UI surface (e.g. 'trip_prefs')" },
                        "summary": { "type": "string", "description": "Short human-readable title/summary of the surface" },
                        "root_id": { "type": "string", "description": "ID of the root component (typically a Card or Column)" },
                        "sendDataModel": { "type": "boolean", "description": "Include authoritative a2uiClientDataModel in committed action payloads" },
                        "components": {
                            "type": "array",
                            "description": "Flat list of A2UI Basic Catalog components (Card, Column, Row, Text, Button, TextField, CheckBox, ChoicePicker, Slider, DateTimeInput, Tabs, Modal, List, Divider, Icon)",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "component": { "type": "string" },
                                    "props": { "type": "object" },
                                    "children": {},
                                    "child": { "type": "string" },
                                    "bind": { "type": "string" },
                                    "checks": { "type": "array", "description": "Optional validation rules [{condition, message}] (NOT checkbox options; use 'options' on ChoicePicker)" },
                                    "action_id": { "type": "string" },
                                    "text": { "type": "string" },
                                    "label": { "type": "string" },
                                    "variant": { "type": "string", "description": "ChoicePicker defaults to single selection. Use multipleSelection for multi-select preferences." },
                                    "placeholder": { "type": "string" },
                                    "options": { "type": "array" },
                                    "min": { "type": "number" },
                                    "max": { "type": "number" },
                                    "step": { "type": "number" },
                                    "tabs": { "type": "array" },
                                    "trigger": { "type": "string" },
                                    "content": { "type": "string" },
                                    "disabled": { "type": "boolean" }
                                },
                                "required": ["id", "component"],
                                "additionalProperties": true
                            }
                        },
                        "data_model": { "type": "object", "description": "Initial JSON data model for two-way component bindings" },
                        "messages": { "type": "array", "description": "Each envelope is keyed by its operation: e.g. {\"updateDataModel\":{\"surfaceId\":\"trip_prefs\",\"path\":\"/days\",\"value\":5}}. Other keys: createSurface, updateComponents, deleteSurface. To answer a submitted form, use the supplied values directly; updates modify the card." }
                    }
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let conversation_id = effective_conversation_id(&self.conversation_id, &ctx.session_id);
        let mut owner = UiSurfaceOwner {
            authority_id: self.authority_id.clone(),
            conversation_id,
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: self.originating_run_id.clone().unwrap_or_else(new_id),
            message_id: self
                .message_id
                .clone()
                .unwrap_or_else(|| format!("ui-{}", now_ms())),
            part_id: format!(
                "part-{}",
                args.get("surface_id")
                    .and_then(Value::as_str)
                    .unwrap_or("surface")
            ),
        };

        // Support v0.9.1 message envelope list or single envelope directly
        if let Some(msgs) = args.get("messages").and_then(Value::as_array) {
            return match apply_a2ui_messages(&self.suite.store, owner, msgs) {
                Ok(Some(snapshot)) => ToolExecutionResult::ok_structured(
                    json!({
                        "ui_surface": snapshot,
                        "surface_id": snapshot.identity.surface_id,
                        "revision": snapshot.revision
                    }),
                    format!(
                        "Applied A2UI messages to '{}' (rev {}, {} nodes)",
                        snapshot.identity.surface_id,
                        snapshot.revision,
                        snapshot.nodes.len()
                    ),
                ),
                Ok(None) => ToolExecutionResult::ok_structured(
                    json!({"deleted": true}),
                    "Deleted A2UI surface via message envelope",
                ),
                Err(e) => ToolExecutionResult::err_structured("ui_surface_error", e, None),
            };
        }
        if args.get("createSurface").is_some()
            || args.get("updateComponents").is_some()
            || args.get("updateDataModel").is_some()
            || args.get("deleteSurface").is_some()
        {
            return match apply_a2ui_messages(&self.suite.store, owner, &[args]) {
                Ok(Some(snapshot)) => ToolExecutionResult::ok_structured(
                    json!({
                        "ui_surface": snapshot,
                        "surface_id": snapshot.identity.surface_id,
                        "revision": snapshot.revision
                    }),
                    format!(
                        "Applied A2UI envelope to '{}' (rev {}, {} nodes)",
                        snapshot.identity.surface_id,
                        snapshot.revision,
                        snapshot.nodes.len()
                    ),
                ),
                Ok(None) => ToolExecutionResult::ok_structured(
                    json!({"deleted": true}),
                    "Deleted A2UI surface via envelope",
                ),
                Err(e) => ToolExecutionResult::err_structured("ui_surface_error", e, None),
            };
        }

        let surface_id = args
            .get("surface_id")
            .or_else(|| args.get("surfaceId"))
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("surface-{}", &new_id()[..8]));
        owner.part_id = format!("part-{surface_id}");
        let summary = args
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("Interactive UI Surface");
        let data_model = args.get("data_model").cloned().unwrap_or_else(|| json!({}));
        let send_data_model = args
            .get("sendDataModel")
            .or_else(|| args.get("send_data_model"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (root_id, nodes) = match build_nodes_from_spec(&args) {
            Ok(pair) => pair,
            Err(e) => return ToolExecutionResult::err_structured("invalid_ui_spec", e, None),
        };
        match upsert_ui_surface_with_options(
            &self.suite.store,
            owner,
            &surface_id,
            summary,
            root_id,
            nodes,
            data_model,
            send_data_model,
        ) {
            Ok(snapshot) => ToolExecutionResult::ok_structured(
                json!({
                    "ui_surface": snapshot,
                    "surface_id": surface_id,
                    "revision": snapshot.revision
                }),
                format!(
                    "Rendered A2UI surface '{}' (rev {}, {} nodes)",
                    surface_id,
                    snapshot.revision,
                    snapshot.nodes.len()
                ),
            ),
            Err(e) => ToolExecutionResult::err_structured("ui_surface_error", e, None),
        }
    }
}

pub struct DeleteUiSurfaceTool {
    suite: Arc<ModulesSuite>,
    conversation_id: String,
}

impl ToolHandler for DeleteUiSurfaceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "delete_ui_surface".into(),
                description: "Remove an existing interactive A2UI surface from the conversation."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "surface_id": { "type": "string" }
                    },
                    "required": ["surface_id"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(surface_id) = args.get("surface_id").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured(
                "missing_param",
                "missing 'surface_id'",
                None,
            );
        };
        let conversation_id = effective_conversation_id(&self.conversation_id, &ctx.session_id);
        match delete_ui_surface(&self.suite.store, &conversation_id, surface_id) {
            Ok(Some(snapshot)) => ToolExecutionResult::ok_structured(
                json!({"ui_surface": snapshot, "surface_id": surface_id, "deleted": true}),
                format!("Deleted A2UI surface '{surface_id}'"),
            ),
            Ok(None) => ToolExecutionResult::ok_structured(
                json!({"deleted": false, "surface_id": surface_id}),
                format!("UI surface '{surface_id}' did not exist"),
            ),
            Err(e) => ToolExecutionResult::err_structured("ui_surface_error", e, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_owner(conv_id: &str) -> UiSurfaceOwner {
        UiSurfaceOwner {
            authority_id: "host-1".into(),
            conversation_id: conv_id.into(),
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: "run-1".into(),
            message_id: "msg-1".into(),
            part_id: "part-1".into(),
        }
    }

    #[test]
    fn render_ui_surface_tool_is_core_tier_and_resolves_session_id_and_aliases() {
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(
            store.clone(),
            std::path::PathBuf::from("."),
            None,
        ));
        let mut reg = ToolRegistry::with_builtin_tools();
        register_tools(&suite, &mut reg);

        let tool = reg.get("render_ui_surface").unwrap();
        assert_eq!(tool.spec().tier, ToolTier::Core);

        // When registered via `register_tools` (conversation_id = "default"),
        // execution MUST route the surface to `ctx.session_id` and normalize common component aliases.
        let mut ctx = ToolContext::new(".");
        ctx.session_id = "conv-live-42".into();
        let res = reg.execute(
            "render_ui_surface",
            &ctx,
            json!({
                "surface_id": "quick_form",
                "summary": "Quick Form",
                "root_id": "wrap",
                "components": [
                    { "id": "wrap", "component": "Container", "children": ["hdr", "inp", "sel", "chk", "btn"] },
                    { "id": "hdr", "component": "Heading", "text": "Settings" },
                    { "id": "inp", "component": "Input", "label": "Name", "bind": "/name" },
                    { "id": "sel", "component": "Select", "label": "Region", "bind": "/region", "options": ["us", "eu"] },
                    { "id": "chk", "component": "Toggle", "label": "Enabled", "bind": "/enabled" },
                    { "id": "btn", "component": "Submit", "child": "btn_lbl", "action_id": "save" },
                    { "id": "btn_lbl", "component": "Label", "text": "Save" }
                ],
                "data_model": { "name": "", "region": "us", "enabled": true }
            }),
        );
        assert!(
            !res.is_error,
            "render_ui_surface with aliases should succeed: {:?}",
            res.payload
        );

        let surfaces = list_conversation_surfaces(&store, "conv-live-42");
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].identity.owner.conversation_id, "conv-live-42");
        assert_eq!(surfaces[0].nodes["wrap"].component, "Column");
        assert_eq!(surfaces[0].nodes["hdr"].component, "Text");
        assert_eq!(surfaces[0].nodes["inp"].component, "TextField");
        assert_eq!(surfaces[0].nodes["sel"].component, "ChoicePicker");
        assert_eq!(surfaces[0].nodes["chk"].component, "CheckBox");
        assert_eq!(surfaces[0].nodes["btn"].component, "Button");

        // Deleting via default-registered DeleteUiSurfaceTool also routes to `ctx.session_id`.
        let del = reg.execute("delete_ui_surface", &ctx, json!({ "surface_id": "quick_form" }));
        assert!(
            !del.is_error,
            "delete_ui_surface should succeed: {:?}",
            del.payload
        );
        let after = list_conversation_surfaces(&store, "conv-live-42");
        assert_eq!(after[0].phase, "deleted");
    }

    #[test]
    fn a2ui_surface_lifecycle_preview_validation_interaction_and_history() {
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(
            store.clone(),
            std::path::PathBuf::from("."),
            None,
        ));
        let mut reg = ToolRegistry::with_builtin_tools();
        register_scoped_tools(&suite, &mut reg, "host-1", "conv-1");
        let ctx = ToolContext::new(".");

        let res = reg.execute(
            "render_ui_surface",
            &ctx,
            json!({
                "surface_id": "deploy_form",
                "summary": "Deploy Configuration",
                "root_id": "card",
                "components": [
                    { "id": "card", "component": "Card", "child": "col" },
                    { "id": "col", "component": "Column", "children": ["title", "env_input", "submit_btn"] },
                    { "id": "title", "component": "Text", "text": "Deploy Service", "variant": "h2" },
                    { "id": "env_input", "component": "TextField", "label": "Environment", "bind": "/env", "required": true, "minLength": 3 },
                    { "id": "submit_btn", "component": "Button", "variant": "primary", "child": "btn_label", "action_id": "confirm_deploy" },
                    { "id": "btn_label", "component": "Text", "text": "Deploy Now" }
                ],
                "data_model": { "env": "" }
            }),
        );
        assert!(
            !res.is_error,
            "render_ui_surface failed: {}",
            res.payload.to_model_value()
        );
        let snap: UiSnapshot =
            serde_json::from_value(res.payload.to_model_value()["ui_surface"].clone()).unwrap();
        assert_eq!(snap.revision, 1);
        assert_eq!(snap.phase, "ready");
        assert!(!snap.nodes["env_input"].validation_errors.is_empty());

        let bad_preview = preview_ui_surface(
            &store,
            &UiDraftPreviewInput {
                identity: snap.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "env_input".into(),
                    binding: "value".into(),
                    value: json!("ab"),
                }],
                draft_generation: 2,
            },
        )
        .unwrap();
        assert!(!bad_preview.snapshot.nodes["env_input"]
            .validation_errors
            .is_empty());

        let ok_preview = preview_ui_surface(
            &store,
            &UiDraftPreviewInput {
                identity: snap.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "env_input".into(),
                    binding: "value".into(),
                    value: json!("production"),
                }],
                draft_generation: 3,
            },
        )
        .unwrap();
        assert!(ok_preview.snapshot.nodes["env_input"]
            .validation_errors
            .is_empty());
        assert_eq!(
            ok_preview.snapshot.nodes["env_input"].props["value"],
            json!("production")
        );

        let committed = commit_ui_interaction(
            &store,
            &UiInteraction {
                identity: snap.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "env_input".into(),
                    binding: "value".into(),
                    value: json!("production"),
                }],
                action: Some(UiActionRef {
                    instance_id: "submit_btn".into(),
                    action_id: "confirm_deploy".into(),
                }),
            },
        )
        .unwrap();
        assert_eq!(committed.snapshot.revision, 2);
        assert_eq!(committed.action_id.as_deref(), Some("confirm_deploy"));
        assert_eq!(committed.data_model["env"], json!("production"));

        let hist = read_ui_surface_revision(
            &store,
            &UiSurfaceRevisionRef {
                identity: snap.identity.clone(),
                revision: 1,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(hist.phase, "read_only");
        assert!(hist
            .nodes
            .values()
            .all(|n| n.actions.is_empty() && n.bindings.is_empty()));

        let deleted = delete_ui_surface(&store, "conv-1", "deploy_form")
            .unwrap()
            .unwrap();
        assert_eq!(deleted.phase, "deleted");
    }

    #[test]
    fn pure_function_evaluator_and_check_rules() {
        let data = json!({
            "email": "alice@example.com",
            "bad_email": "not-an-email",
            "price": 1234.5,
            "count": 3,
            "date": "2026-11-25T15:30:00Z",
            "name": "Nola"
        });
        let mut eval = PureEvaluator::new(&data);

        assert_eq!(
            eval.resolve(
                &json!({"call": "email", "args": {"value": {"path": "/email"}}}),
                ""
            )
            .unwrap(),
            json!(true)
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "email", "args": {"value": {"path": "/bad_email"}}}),
                ""
            )
            .unwrap(),
            json!(false)
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "and", "args": {"values": [
                    {"call": "required", "args": {"value": {"path": "/name"}}},
                    {"call": "length", "args": {"value": {"path": "/name"}, "min": 2, "max": 10}},
                    {"call": "regex", "args": {"value": {"path": "/name"}, "pattern": "^N[a-z]+$"}},
                    {"call": "numeric", "args": {"value": {"path": "/price"}, "min": 100, "max": 2000}},
                    {"call": "not", "args": {"value": false}}
                ]}}),
                ""
            )
            .unwrap(),
            json!(true)
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "or", "args": {"values": [false, true]}}),
                ""
            )
            .unwrap(),
            json!(true)
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "formatString", "args": {"template": "Hello ${/name}, total {count}", "count": {"path": "/count"}}}),
                ""
            )
            .unwrap(),
            json!("Hello Nola, total 3")
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "formatNumber", "args": {"value": {"path": "/price"}, "decimals": 2}}),
                ""
            )
            .unwrap(),
            json!("1,234.50")
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "formatCurrency", "args": {"value": {"path": "/price"}, "currency": "USD"}}),
                ""
            )
            .unwrap(),
            json!("$1,234.50")
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "formatDate", "args": {"value": {"path": "/date"}, "format": "short"}}),
                ""
            )
            .unwrap(),
            json!("2026-11-25")
        );
        assert_eq!(
            eval.resolve(
                &json!({"call": "pluralize", "args": {"count": {"path": "/count"}, "one": "{count} item", "other": "{count} items"}}),
                ""
            )
            .unwrap(),
            json!("3 items")
        );

        // Shared op budget exhaustion check
        let tiny_budget = Rc::new(Cell::new(2));
        let mut bounded_eval = PureEvaluator::with_budget(&data, tiny_budget);
        let budget_err = bounded_eval
            .resolve(
                &json!({"call": "and", "args": {"values": [true, true, true]}}),
                "",
            )
            .unwrap_err();
        assert!(budget_err.contains("budget"), "got: {budget_err}");

        // CheckRule validation on component
        let store = Store::open_in_memory().unwrap();
        let (root, nodes) = build_nodes_from_spec(&json!({
            "root_id": "email_field",
            "components": [{
                "id": "email_field",
                "component": "TextField",
                "label": "Email",
                "bind": "/email",
                "checks": [
                    {
                        "condition": { "call": "email", "args": { "value": { "path": "/email" } } },
                        "message": "Must be a valid email address"
                    }
                ]
            }]
        }))
        .unwrap();
        let bad_snap = upsert_ui_surface(
            &store,
            test_owner("conv-chk"),
            "chk",
            "Check test",
            root,
            nodes,
            json!({"email": "bad"}),
        )
        .unwrap();
        assert_eq!(
            bad_snap.nodes["email_field"].validation_errors,
            vec!["Must be a valid email address"]
        );
    }

    #[test]
    fn dynamic_list_expansion_enforces_identity_and_immutability() {
        let store = Store::open_in_memory().unwrap();
        let (root, nodes) = build_nodes_from_spec(&json!({
            "root_id": "list",
            "components": [
                { "id": "list", "component": "List", "children": { "componentId": "row_field", "path": "/items" } },
                { "id": "row_field", "component": "TextField", "label": "Item Name", "value": { "path": "name" } }
            ]
        }))
        .unwrap();

        // Valid editable list with unique stable ids
        let snap = upsert_ui_surface(
            &store,
            test_owner("conv-list"),
            "items_surf",
            "Items",
            root.clone(),
            nodes.clone(),
            json!({
                "items": [
                    { "id": "a", "name": "Alpha" },
                    { "id": "b", "name": "Beta" }
                ]
            }),
        )
        .unwrap();
        assert_eq!(snap.nodes["list"].slots["children"].len(), 2);
        let first_inst = &snap.nodes["list"].slots["children"][0];
        assert_eq!(snap.nodes[first_inst].props["value"], json!("Alpha"));
        assert_eq!(snap.nodes[first_inst].bindings["value"], "/items/0/name");

        // Missing or duplicate id on editable list -> InvalidListIdentity
        let missing_id_err = upsert_ui_surface(
            &store,
            test_owner("conv-list"),
            "items_bad1",
            "Items",
            root.clone(),
            nodes.clone(),
            json!({ "items": [{ "name": "NoId" }] }),
        )
        .unwrap_err();
        assert!(
            missing_id_err.contains("InvalidListIdentity"),
            "got: {missing_id_err}"
        );

        let dup_id_err = upsert_ui_surface(
            &store,
            test_owner("conv-list"),
            "items_bad2",
            "Items",
            root,
            nodes,
            json!({ "items": [{ "id": "dup", "name": "A" }, { "id": "dup", "name": "B" }] }),
        )
        .unwrap_err();
        assert!(
            dup_id_err.contains("InvalidListIdentity"),
            "got: {dup_id_err}"
        );

        // Attempting to bind editable input to item `id` -> ImmutableListIdentity
        let (bad_root, bad_nodes) = build_nodes_from_spec(&json!({
            "root_id": "list",
            "components": [
                { "id": "list", "component": "List", "children": { "componentId": "id_field", "path": "/items" } },
                { "id": "id_field", "component": "TextField", "label": "ID", "value": { "path": "id" } }
            ]
        }))
        .unwrap();
        let immut_err = upsert_ui_surface(
            &store,
            test_owner("conv-list"),
            "items_immut",
            "Items",
            bad_root,
            bad_nodes,
            json!({ "items": [{ "id": "a", "name": "Alpha" }] }),
        )
        .unwrap_err();
        assert!(
            immut_err.contains("ImmutableListIdentity"),
            "got: {immut_err}"
        );
    }

    #[test]
    fn component_graph_cycle_detection_and_max_depth_32() {
        // Direct cycle A -> B -> A
        let cycle_err = build_nodes_from_spec(&json!({
            "root_id": "a",
            "components": [
                { "id": "a", "component": "Card", "child": "b" },
                { "id": "b", "component": "Card", "child": "a" }
            ]
        }))
        .unwrap_err();
        assert!(cycle_err.contains("cycle"), "got: {cycle_err}");

        // Chain deeper than 32 rejected
        let mut chain = Vec::new();
        for i in 0..=34 {
            let mut obj = json!({ "id": format!("n{i}"), "component": "Card" });
            if i < 34 {
                obj["child"] = json!(format!("n{}", i + 1));
            }
            chain.push(obj);
        }
        let depth_err = build_nodes_from_spec(&json!({
            "root_id": "n0",
            "components": chain
        }))
        .unwrap_err();
        assert!(depth_err.contains("maximum depth"), "got: {depth_err}");
    }

    #[test]
    fn send_data_model_v091_envelopes_and_incremental_changeset_diff() {
        let store = Store::open_in_memory().unwrap();
        let owner = test_owner("conv-v091");

        // 1. Ingest v0.9.1 message envelopes with sendDataModel: true and many sibling nodes
        let mut comps = vec![json!({
            "id": "root",
            "component": "Column",
            "children": ["input_0", "btn_submit", "t1", "t2", "t3", "t4", "t5", "t6"]
        })];
        comps.push(json!({
            "id": "input_0",
            "component": "TextField",
            "label": "Title",
            "value": { "path": "/title" }
        }));
        comps.push(json!({
            "id": "btn_submit",
            "component": "Button",
            "child": "t1",
            "action": { "event": { "name": "save_form" } }
        }));
        for i in 1..=6 {
            comps.push(json!({
                "id": format!("t{i}"),
                "component": "Text",
                "text": format!("Static description paragraph #{i} with enough content to make full snapshots noticeably larger than single-node diffs.")
            }));
        }

        let snap1 = apply_a2ui_messages(
            &store,
            owner,
            &[
                json!({ "createSurface": { "surfaceId": "v091_form", "sendDataModel": true, "summary": "v0.9.1 Form" } }),
                json!({ "updateComponents": { "surfaceId": "v091_form", "components": comps } }),
                json!({ "updateDataModel": { "surfaceId": "v091_form", "path": "/title", "value": "Initial" } }),
                json!({ "updateDataModel": { "surfaceId": "v091_form", "path": "/optionalDate", "value": "" } }),
            ],
        )
        .unwrap()
        .unwrap();
        assert_eq!(snap1.revision, 1);
        assert_eq!(snap1.nodes["input_0"].props["value"], json!("Initial"));

        // 2. Commit edit + action -> includes authoritative a2uiClientDataModel
        let committed = commit_ui_interaction(
            &store,
            &UiInteraction {
                identity: snap1.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "input_0".into(),
                    binding: "value".into(),
                    value: json!("Updated Title"),
                }],
                action: Some(UiActionRef {
                    instance_id: "btn_submit".into(),
                    action_id: "save_form".into(),
                }),
            },
        )
        .unwrap();
        assert_eq!(committed.snapshot.revision, 2);
        let (caption, values) = committed
            .submission_text
            .as_ref()
            .unwrap()
            .split_once('\n')
            .unwrap();
        assert_eq!(caption, snap1.nodes["t1"].props["text"].as_str().unwrap());
        assert_eq!(values, "Title: Updated Title");
        let client_dm = committed
            .a2ui_client_data_model
            .expect("sendDataModel must include a2uiClientDataModel");
        assert_eq!(
            client_dm["surfaces"]["v091_form"]["title"],
            json!("Updated Title")
        );

        // 3. Incremental UiChangeSet diff between rev 1 and rev 2 emits "changes" with only input_0
        let diff = read_ui_surface_changes(&store, &snap1.identity, Some(1)).unwrap();
        assert_eq!(diff["kind"], json!("changes"));
        assert_eq!(diff["type"], json!("changes"));
        let upserted = diff["upserted_nodes"].as_array().unwrap();
        assert_eq!(upserted.len(), 1);
        assert_eq!(upserted[0]["instance_id"], json!("input_0"));
        assert_eq!(diff["removed_instance_ids"], json!([]));

        // Same revision emits "unchanged"
        let unchanged = read_ui_surface_changes(&store, &snap1.identity, Some(2)).unwrap();
        assert_eq!(unchanged["kind"], json!("unchanged"));
    }

    #[test]
    fn a2ui_enforces_generation_bump_disabled_edits_and_budgets() {
        let store = Store::open_in_memory().unwrap();
        let (_, nodes) = build_nodes_from_spec(&json!({
            "root_id": "locked",
            "components": [
                { "id": "locked", "component": "TextField", "label": "Locked", "bind": "/val", "disabled": true }
            ]
        }))
        .unwrap();

        let s1 = upsert_ui_surface(
            &store,
            test_owner("conv-g"),
            "panel",
            "First generation",
            Some("locked".into()),
            nodes.clone(),
            json!({"val": "initial"}),
        )
        .unwrap();
        assert_eq!(s1.identity.generation, 1);
        assert_eq!(s1.revision, 1);

        let disabled_err = commit_ui_interaction(
            &store,
            &UiInteraction {
                identity: s1.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "locked".into(),
                    binding: "value".into(),
                    value: json!("hacked"),
                }],
                action: None,
            },
        )
        .unwrap_err();
        assert!(disabled_err.contains("disabled"));

        let del = delete_ui_surface(&store, "conv-g", "panel")
            .unwrap()
            .unwrap();
        assert_eq!(del.phase, "deleted");

        let s2 = upsert_ui_surface(
            &store,
            test_owner("conv-g"),
            "panel",
            "Second generation",
            Some("locked".into()),
            nodes.clone(),
            json!({"val": "fresh"}),
        )
        .unwrap();
        assert_eq!(s2.identity.generation, 2);
        assert_eq!(s2.revision, 1);
        assert_eq!(s2.phase, "ready");

        let huge_summary = "x".repeat(MAX_SUMMARY_BYTES + 1);
        let summary_err = upsert_ui_surface(
            &store,
            test_owner("conv-g"),
            "panel",
            &huge_summary,
            Some("locked".into()),
            nodes.clone(),
            json!({}),
        )
        .unwrap_err();
        assert!(summary_err.contains("summary"));

        for i in 0..MAX_ACTIVE_SURFACES_PER_CONVERSATION {
            upsert_ui_surface(
                &store,
                test_owner("conv-limit"),
                &format!("surf-{i}"),
                "ok",
                Some("locked".into()),
                nodes.clone(),
                json!({}),
            )
            .unwrap();
        }
        let limit_err = upsert_ui_surface(
            &store,
            test_owner("conv-limit"),
            "surf-overflow",
            "ok",
            Some("locked".into()),
            nodes.clone(),
            json!({}),
        )
        .unwrap_err();
        assert!(limit_err.contains("maximum 8"));

        let huge_interaction_err = commit_ui_interaction(
            &store,
            &UiInteraction {
                identity: s2.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![UiEdit::Set {
                    instance_id: "locked".into(),
                    binding: "value".into(),
                    value: json!("a".repeat(MAX_INTERACTION_PAYLOAD_BYTES + 100)),
                }],
                action: None,
            },
        )
        .unwrap_err();
        assert!(huge_interaction_err.contains("budget"));
    }

    #[test]
    fn a2ui_basic_catalog_parity_and_revision_cap() {
        let store = Store::open_in_memory().unwrap();
        let (_, nodes) = build_nodes_from_spec(&json!({
            "root_id": "tabs",
            "components": [
                { "id": "tabs", "component": "Tabs", "tab_titles": ["A", "B"], "children": ["modal", "dt"] },
                { "id": "modal", "component": "Modal", "trigger": "open_btn", "content": "slider" },
                { "id": "open_btn", "component": "Button", "text": "Open" },
                { "id": "slider", "component": "Slider", "min": 0, "max": 100, "step": 5 },
                { "id": "dt", "component": "DateTimeInput", "label": "When" },
                { "id": "div", "component": "Divider", "axis": "vertical" },
                { "id": "cp", "component": "ChoicePicker", "displayStyle": "chips", "filterable": true }
            ]
        }))
        .unwrap();
        assert_eq!(nodes["tabs"].slots["tab:0"], vec!["modal"]);
        assert_eq!(nodes["tabs"].slots["tab:1"], vec!["dt"]);
        assert_eq!(nodes["modal"].slots["trigger"], vec!["open_btn"]);
        assert_eq!(nodes["modal"].slots["content"], vec!["slider"]);
        assert_eq!(nodes["slider"].props["steps"], json!(20));
        assert_eq!(nodes["dt"].props["enableDate"], json!(true));
        assert_eq!(nodes["div"].props["axis"], json!("vertical"));
        assert_eq!(nodes["cp"].props["displayStyle"], json!("chips"));
        assert_eq!(nodes["cp"].props["filterable"], json!(true));

        let bad_nodes = build_nodes_from_spec(&json!({
            "nodes": {
                "x": {
                    "instance_id": "x",
                    "component_id": "x",
                    "component": "EvilScriptTag",
                    "props": {},
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                }
            }
        }));
        assert!(bad_nodes.is_err());

        for _ in 0..25 {
            upsert_ui_surface(
                &store,
                test_owner("conv-rev"),
                "surf",
                "summary",
                Some("tabs".into()),
                nodes.clone(),
                json!({}),
            )
            .unwrap();
        }
        let key = surface_storage_key("conv-rev", "surf");
        let stored: StoredUiSurface = store
            .get_module_record(KIND_UI_SURFACE, &key)
            .unwrap()
            .unwrap();
        assert_eq!(stored.revisions.len(), 20);
        assert_eq!(*stored.revisions.keys().next().unwrap(), 6);
        assert_eq!(*stored.revisions.keys().last().unwrap(), 25);
    }

    #[test]
    fn list_template_grandchildren_do_not_leak_to_root_scope() {
        let store = Store::open_in_memory().unwrap();
        let (root, nodes) = build_nodes_from_spec(&json!({
            "root_id": "list",
            "components": [
                { "id": "list", "component": "List", "children": { "componentId": "item_card", "path": "/items" } },
                { "id": "item_card", "component": "Card", "child": "item_col" },
                { "id": "item_col", "component": "Column", "children": ["item_name"] },
                { "id": "item_name", "component": "TextField", "label": "Name", "required": true, "value": { "path": "name" } }
            ]
        }))
        .unwrap();

        let snap = upsert_ui_surface(
            &store,
            test_owner("conv-grandchild"),
            "nested_list",
            "Nested List",
            root,
            nodes,
            json!({
                "items": [
                    { "id": "a", "name": "Alpha" },
                    { "id": "b", "name": "Beta" }
                ]
            }),
        )
        .unwrap();

        // Template root, child, and grandchild must NOT appear unexpanded at root scope
        assert!(!snap.nodes.contains_key("item_card"));
        assert!(!snap.nodes.contains_key("item_col"));
        assert!(!snap.nodes.contains_key("item_name"));
        // Expanded instances exist and pass validation
        assert!(snap.nodes.contains_key("item_name__a"));
        assert!(snap.nodes.contains_key("item_name__b"));
        assert!(snap.nodes["item_name__a"].validation_errors.is_empty());
        assert!(snap.nodes["item_name__b"].validation_errors.is_empty());
    }

    #[test]
    fn apply_a2ui_messages_preserves_root_id_rejects_mixed_surface_and_sets_part_id() {
        let store = Store::open_in_memory().unwrap();

        // Mixed surfaceId in a single batch must be rejected
        let mixed_err = apply_a2ui_messages(
            &store,
            test_owner("conv-mix"),
            &[
                json!({ "createSurface": { "surfaceId": "s1" } }),
                json!({ "updateDataModel": { "surfaceId": "s2", "path": "/x", "value": 1 } }),
            ],
        )
        .unwrap_err();
        assert!(mixed_err.contains("mixed surfaceId"), "got: {mixed_err}");

        // Initial creation with root_id = "root"
        let snap1 = apply_a2ui_messages(
            &store,
            test_owner("conv-root"),
            &[
                json!({ "createSurface": { "surfaceId": "panel_a", "summary": "Panel A" } }),
                json!({
                    "updateComponents": {
                        "surfaceId": "panel_a",
                        "components": [
                            { "id": "root", "component": "Column", "children": ["hdr"] },
                            { "id": "hdr", "component": "Text", "text": "Original" }
                        ]
                    }
                }),
            ],
        )
        .unwrap()
        .unwrap();
        assert_eq!(snap1.root_instance_id.as_deref(), Some("root"));
        assert_eq!(snap1.identity.owner.part_id, "part-panel_a");

        // Follow-up leaf-only updateComponents must NOT overwrite root_id with "hdr"
        let snap2 = apply_a2ui_messages(
            &store,
            test_owner("conv-root"),
            &[json!({
                "updateComponents": {
                    "surfaceId": "panel_a",
                    "components": [
                        { "id": "hdr", "component": "Text", "text": "Updated" }
                    ]
                }
            })],
        )
        .unwrap()
        .unwrap();
        assert_eq!(snap2.root_instance_id.as_deref(), Some("root"));
        assert_eq!(snap2.nodes["hdr"].props["text"], json!("Updated"));
        assert_eq!(snap2.identity.owner.part_id, "part-panel_a");
    }

    #[test]
    fn generation_deleted_and_disabled_action_guards() {
        let store = Store::open_in_memory().unwrap();
        let (root, nodes) = build_nodes_from_spec(&json!({
            "root_id": "col",
            "components": [
                { "id": "col", "component": "Column", "children": ["btn"] },
                { "id": "btn", "component": "Button", "text": "Submit", "action_id": "go", "disabled": true }
            ]
        }))
        .unwrap();

        let s1 = upsert_ui_surface(
            &store,
            test_owner("conv-guards"),
            "g_surf",
            "Guards",
            root.clone(),
            nodes.clone(),
            json!({}),
        )
        .unwrap();

        // Disabled button action must be rejected
        let disabled_act_err = commit_ui_interaction(
            &store,
            &UiInteraction {
                identity: s1.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![],
                action: Some(UiActionRef {
                    instance_id: "btn".into(),
                    action_id: "go".into(),
                }),
            },
        )
        .unwrap_err();
        assert!(disabled_act_err.contains("disabled"), "got: {disabled_act_err}");

        // Delete surface -> preview must reject deleted surface
        let _ = delete_ui_surface(&store, "conv-guards", "g_surf").unwrap();
        let del_preview_err = preview_ui_surface(
            &store,
            &UiDraftPreviewInput {
                identity: s1.identity.clone(),
                expected_surface_revision: 2,
                edits: vec![],
                draft_generation: 1,
            },
        )
        .unwrap_err();
        assert!(del_preview_err.contains("deleted"), "got: {del_preview_err}");

        // Recreate surface -> generation bumps to 2
        let s2 = upsert_ui_surface(
            &store,
            test_owner("conv-guards"),
            "g_surf",
            "Guards Gen 2",
            root,
            nodes,
            json!({}),
        )
        .unwrap();
        assert_eq!(s2.identity.generation, 2);

        // Stale gen 1 identity rejected/missing across preview, revision, and changes
        let gen_preview_err = preview_ui_surface(
            &store,
            &UiDraftPreviewInput {
                identity: s1.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![],
                draft_generation: 2,
            },
        )
        .unwrap_err();
        assert!(
            gen_preview_err.contains("generation conflict"),
            "got: {gen_preview_err}"
        );

        let rev_stale = read_ui_surface_revision(
            &store,
            &UiSurfaceRevisionRef {
                identity: s1.identity.clone(),
                revision: 1,
            },
        )
        .unwrap();
        assert!(rev_stale.is_none());

        let changes_stale = read_ui_surface_changes(&store, &s1.identity, Some(1)).unwrap();
        assert_eq!(changes_stale["type"], json!("missing"));
    }

    #[test]
    fn props_fallback_slider_steps_and_turn_scoped_tool_registration() {
        let (_, nodes) = build_nodes_from_spec(&json!({
            "root_id": "card",
            "components": [
                { "id": "card", "component": "Card", "props": { "child": "col" } },
                { "id": "col", "component": "Column", "props": { "children": ["inp", "sld", "btn"] } },
                { "id": "inp", "component": "TextField", "props": { "label": "Title", "bind": "/title" } },
                { "id": "sld", "component": "Slider", "props": { "min": 0, "max": 10, "step": 0.5 } },
                { "id": "btn", "component": "Button", "props": { "text": "Go", "action_id": "submit_go" } }
            ]
        }))
        .unwrap();

        assert_eq!(nodes["card"].slots["child"], vec!["col"]);
        assert!(!nodes["card"].props.contains_key("child"));
        assert_eq!(nodes["col"].slots["children"], vec!["inp", "sld", "btn"]);
        assert!(!nodes["col"].props.contains_key("children"));
        assert_eq!(nodes["inp"].bindings["value"], "/title");
        assert!(!nodes["inp"].props.contains_key("bind"));
        assert_eq!(nodes["sld"].props["steps"], json!(20));
        assert_eq!(nodes["btn"].actions["action"].action_id, "submit_go");
        assert!(!nodes["btn"].props.contains_key("action_id"));

        // Unsupported media aliases must be rejected
        assert!(build_nodes_from_spec(&json!({
            "components": [{ "id": "img", "component": "Image" }]
        }))
        .is_err());

        // Turn-scoped registration stamps originating_run_id, message_id, and part_id
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(
            store.clone(),
            std::path::PathBuf::from("."),
            None,
        ));
        let mut reg = ToolRegistry::with_builtin_tools();
        register_scoped_tools_with_turn(
            &suite,
            &mut reg,
            "epoch-99",
            "conv-turn",
            Some("run-abc"),
            Some("msg-xyz"),
        );
        let ctx = ToolContext::new(".");
        let res = reg.execute(
            "render_ui_surface",
            &ctx,
            json!({
                "messages": [
                    { "createSurface": { "surfaceId": "env_surf" } },
                    { "updateComponents": { "surfaceId": "env_surf", "components": [{ "id": "root", "component": "Text", "text": "Hi" }] } }
                ]
            }),
        );
        assert!(!res.is_error, "failed: {:?}", res.payload);
        let surfaces = list_conversation_surfaces(&store, "conv-turn");
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].identity.owner.authority_id, "epoch-99");
        assert_eq!(surfaces[0].identity.owner.originating_run_id, "run-abc");
        assert_eq!(surfaces[0].identity.owner.message_id, "msg-xyz");
        assert_eq!(surfaces[0].identity.owner.part_id, "part-env_surf");
    }

    #[test]
    fn real_llm_omitted_bindings_string_options_and_button_action_auto_repair() {
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(
            store.clone(),
            std::path::PathBuf::from("."),
            None,
        ));
        let mut reg = ToolRegistry::with_builtin_tools();
        register_scoped_tools(&suite, &mut reg, "epoch-1", "conv-paris");
        let ctx = ToolContext::new(".");

        // Exact payload emitted by openrouter/free on macOS:
        // omitted bindings on TextField/Slider/ChoicePicker, string-array options,
        // scalar string ChoicePicker value in data_model, and omitted action on Button.
        let res = reg.execute(
            "render_ui_surface",
            &ctx,
            json!({
                "surface_id": "paris_planner",
                "summary": "Paris Trip Planner",
                "root_id": "card",
                "data_model": {
                    "days": 5,
                    "destination": "巴黎",
                    "style": "适中"
                },
                "components": [
                    { "id": "card", "component": "Card", "child": "col" },
                    { "id": "col", "component": "Column", "children": ["title", "dest", "days", "style", "go"] },
                    { "id": "title", "component": "Text", "text": "巴黎之旅规划", "variant": "h3" },
                    { "id": "dest", "component": "TextField", "label": "目的地", "placeholder": "默认：巴黎", "text": "巴黎" },
                    { "id": "days", "component": "Slider", "label": "旅行天数", "min": 1, "max": 14, "step": 1 },
                    { "id": "style", "component": "ChoicePicker", "label": "行程风格", "options": ["悠闲", "适中", "紧凑"] },
                    { "id": "go", "component": "Button", "variant": "primary", "child": "go_lbl" },
                    { "id": "go_lbl", "component": "Text", "text": "生成行程" }
                ]
            }),
        );
        assert!(!res.is_error, "render failed: {:?}", res.payload);

        let surfaces = list_conversation_surfaces(&store, "conv-paris");
        assert_eq!(surfaces.len(), 1);
        let snap = &surfaces[0];

        // TextField auto-bound to `/destination` with initial value `"巴黎"`
        assert_eq!(snap.nodes["dest"].bindings.get("value").map(String::as_str), Some("/destination"));
        assert_eq!(snap.nodes["dest"].props.get("value"), Some(&json!("巴黎")));

        // Slider auto-bound to `/days` with initial value `5`
        assert_eq!(snap.nodes["days"].bindings.get("value").map(String::as_str), Some("/days"));
        assert_eq!(snap.nodes["days"].props.get("value"), Some(&json!(5)));

        // ChoicePicker options normalized from strings to `{label, value}` AND scalar `"适中"` projected as `["适中"]`
        assert_eq!(snap.nodes["style"].bindings.get("value").map(String::as_str), Some("/style"));
        assert_eq!(snap.nodes["style"].props.get("value"), Some(&json!(["适中"])));
        assert_eq!(
            snap.nodes["style"].props.get("options"),
            Some(&json!([
                { "label": "悠闲", "value": "悠闲" },
                { "label": "适中", "value": "适中" },
                { "label": "紧凑", "value": "紧凑" }
            ]))
        );

        // Button auto-synthesized clickable action `"go"`
        assert_eq!(snap.nodes["go"].actions.get("action").map(|a| a.action_id.as_str()), Some("go"));
    }

    #[test]
    fn flat_a2ui_envelope_and_input_trigger_stripping() {
        let store = Store::open_in_memory().unwrap();
        let owner = UiSurfaceOwner {
            authority_id: "local".into(),
            conversation_id: "conv-flat".into(),
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: "run-1".into(),
            message_id: "msg-1".into(),
            part_id: "part-trip".into(),
        };

        // 1. Flat discriminated envelopes using `type` and `op`, including `updateDataModel` with `data`
        let messages = vec![
            json!({
                "op": "createSurface",
                "surfaceId": "trip",
                "sendDataModel": true,
                "summary": "Trip Planner"
            }),
            json!({
                "type": "updateComponents",
                "surfaceId": "trip",
                "components": [
                    { "id": "root", "component": "Column", "children": ["when", "days", "go"] },
                    {
                        "id": "when",
                        "component": "DateTimeInput",
                        "label": "Start Date",
                        "bind": "/startDate",
                        "trigger": "pick_date",
                        "action_id": "submit_date",
                        "props": { "trigger": "bogus_trigger" }
                    },
                    {
                        "id": "days",
                        "component": "Slider",
                        "label": "Days",
                        "min": 1,
                        "max": 10,
                        "bind": "/days",
                        "action": { "event": { "name": "bogus_slider_submit" } }
                    },
                    {
                        "id": "go",
                        "component": "Button",
                        "child": "go_lbl",
                        "action_id": "plan_trip"
                    },
                    { "id": "go_lbl", "component": "Text", "text": "Plan" }
                ]
            }),
            json!({
                "type": "updateDataModel",
                "surfaceId": "trip",
                "data": { "startDate": "2026-06-01", "days": 4 }
            }),
        ];

        let snap = apply_a2ui_messages(&store, owner.clone(), &messages)
            .expect("flat A2UI envelopes should succeed")
            .expect("surface snapshot should be created");

        assert_eq!(snap.identity.surface_id, "trip");
        assert_eq!(snap.nodes["when"].props.get("value"), Some(&json!("2026-06-01")));
        assert_eq!(snap.nodes["days"].props.get("value"), Some(&json!(4)));

        // Non-button value inputs MUST NOT register submit-turn actions or leak `trigger` props
        assert!(snap.nodes["when"].actions.is_empty(), "DateTimeInput must not have actions");
        assert!(!snap.nodes["when"].props.contains_key("trigger"), "DateTimeInput must not keep trigger prop");
        assert!(snap.nodes["days"].actions.is_empty(), "Slider must not have actions");
        assert!(!snap.nodes["days"].props.contains_key(INTERNAL_ACTION_EVENT_PROP));

        // Explicit Button action MUST be preserved
        assert_eq!(
            snap.nodes["go"].actions.get("action").map(|a| a.action_id.as_str()),
            Some("plan_trip")
        );

        // 2. Subsequent flat `updateDataModel` patch merges `data` without wiping sibling keys
        let patch = vec![json!({
            "type": "updateDataModel",
            "surfaceId": "trip",
            "data": { "days": 7 }
        })];
        let updated = apply_a2ui_messages(&store, owner, &patch)
            .expect("flat updateDataModel patch should succeed")
            .expect("updated snapshot");
        assert_eq!(updated.nodes["when"].props.get("value"), Some(&json!("2026-06-01")));
        assert_eq!(updated.nodes["days"].props.get("value"), Some(&json!(7)));
    }
}
