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
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::OnceLock;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::tool_helpers::Args;

pub const KIND_UI_SURFACE: &str = "ui_surface";
pub const DEFAULT_CATALOG_ID: &str = "nola.a2ui.basic.v1";

pub const MAX_ACTIVE_SURFACES_PER_CONVERSATION: usize = 32;
pub const MAX_NODES_PER_SURFACE: usize = 1_000;
pub const MAX_SURFACE_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const MAX_SUMMARY_BYTES: usize = 4_096;
pub const MAX_INTERACTION_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_COMPONENT_DEPTH: usize = 32;
pub const MAX_EVAL_OPS: usize = 10_000;
const MAX_FORMAT_STRING_BYTES: usize = 64 * 1024;
const MAX_STORED_REVISIONS: usize = 20;

const INTERNAL_TEMPLATE_PROP: &str = "__a2ui_template";
const INTERNAL_CHECKS_PROP: &str = "__a2ui_checks";
const INTERNAL_ACTION_EVENT_PROP: &str = "__a2ui_action_event";

pub const SUPPORTED_COMPONENTS: &[&str] = &[
    "Text", "Row", "Column", "List", "Card", "Tabs", "Modal", "Divider",
    "Button", "TextField", "CheckBox", "ChoicePicker", "Slider", "DateTimeInput", "Icon",
    "Table", "Chart", "Metric", "Badge", "Progress", "Accordion", "Callout",
];

pub const SUPPORTED_PURE_FUNCTIONS: &[&str] = &[
    "required", "regex", "length", "numeric", "email", "and", "or", "not",
    "formatString", "formatNumber", "formatCurrency", "formatDate", "pluralize",
    "add", "sub", "mul", "div", "round", "floor", "ceil", "abs", "min", "max", "clamp", "percent",
    "sum", "avg", "count",
    "eq", "ne", "gt", "gte", "lt", "lte", "if", "concat",
];

const A2UI_ENVELOPE_OPS: [&str; 4] = [
    "createSurface", "updateComponents", "updateDataModel", "deleteSurface",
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

fn absolute_pointer(scope: &str, path: &str) -> String {
    if path.is_empty() || path == "/" {
        if scope.is_empty() { "/".to_string() } else { scope.to_string() }
    } else if path.starts_with('/') {
        path.to_string()
    } else if scope.is_empty() || scope == "/" {
        format!("/{path}")
    } else {
        format!("{}/{path}", scope.trim_end_matches('/'))
    }
}

fn pointer_segments(pointer: &str) -> Vec<String> {
    let trimmed = pointer.trim_start_matches('/');
    if trimmed.is_empty() { return Vec::new(); }
    trimmed.split('/').map(|seg| seg.replace("~1", "/").replace("~0", "~")).collect()
}

fn overlapping_paths(a: &str, b: &str) -> bool {
    let (sa, sb) = (pointer_segments(a), pointer_segments(b));
    let n = sa.len().min(sb.len());
    sa[..n] == sb[..n]
}

fn json_pointer_get<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() || pointer == "/" { return Some(root); }
    if pointer.starts_with('/') { root.pointer(pointer) } else { root.pointer(&format!("/{pointer}")) }
}

fn json_pointer_set(root: &mut Value, pointer: &str, val: Value) {
    let segments = pointer_segments(pointer);
    if segments.is_empty() { *root = val; return; }
    let mut cursor = root;
    for seg in &segments[..segments.len() - 1] {
        if let Some(idx) = seg.parse::<usize>().ok().filter(|&i| cursor.as_array().is_some_and(|a| i < a.len())) {
            cursor = &mut cursor.as_array_mut().unwrap()[idx];
            continue;
        }
        if !cursor.is_object() { *cursor = json!({}); }
        cursor = cursor.as_object_mut().unwrap().entry(seg.clone()).or_insert_with(|| json!({}));
    }
    let last = segments.last().unwrap();
    if let Some(idx) = last.parse::<usize>().ok().filter(|&i| cursor.as_array().is_some_and(|a| i < a.len())) {
        cursor.as_array_mut().unwrap()[idx] = val;
        return;
    }
    if !cursor.is_object() { *cursor = json!({}); }
    cursor.as_object_mut().unwrap().insert(last.clone(), val);
}

fn json_pointer_delete(root: &mut Value, pointer: &str) {
    let segments = pointer_segments(pointer);
    if segments.is_empty() { return; }
    let mut cursor = root;
    for seg in &segments[..segments.len() - 1] {
        if let Ok(idx) = seg.parse::<usize>() {
            if let Some(len) = cursor.as_array().map(Vec::len) {
                if idx < len { cursor = &mut cursor.as_array_mut().unwrap()[idx]; continue; }
                return;
            }
        }
        let Some(next) = cursor.as_object_mut().and_then(|o| o.get_mut(seg)) else { return; };
        cursor = next;
    }
    let last = segments.last().unwrap();
    if let Ok(idx) = last.parse::<usize>() {
        if let Some(arr) = cursor.as_array_mut() {
            if idx < arr.len() { arr.remove(idx); return; }
        }
    }
    if let Some(obj) = cursor.as_object_mut() { obj.remove(last); }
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
                if name == "if" {
                    let cond_raw = raw_args
                        .get("cond")
                        .or_else(|| raw_args.get("condition"))
                        .or_else(|| raw_args.get("a"))
                        .unwrap_or(&Value::Null);
                    let cond_val = self.resolve_at(cond_raw, scope, depth + 1)?;
                    let branch_raw = if is_truthy(&cond_val) {
                        raw_args
                            .get("then")
                            .or_else(|| raw_args.get("b"))
                            .unwrap_or(&Value::Null)
                    } else {
                        raw_args
                            .get("else")
                            .or_else(|| raw_args.get("otherwise"))
                            .or_else(|| raw_args.get("c"))
                            .unwrap_or(&Value::Null)
                    };
                    return self.resolve_at(branch_raw, scope, depth + 1);
                }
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
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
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

fn is_value_present(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Bool(b) => *b,
        _ => true,
    }
}

fn format_string_placeholder_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"\$\{([^}]+)\}|\{([^}]+)\}").expect("valid placeholder regex")
    })
}

fn push_bounded(out: &mut String, piece: &str) -> Result<(), String> {
    if out.len().saturating_add(piece.len()) > MAX_FORMAT_STRING_BYTES {
        return Err(format!(
            "formatString() output exceeds {MAX_FORMAT_STRING_BYTES}-byte limit"
        ));
    }
    out.push_str(piece);
    Ok(())
}

fn map_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| map.get(*k).and_then(Value::as_str))
}

fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn coerce_f64(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn num_to_json(num: f64) -> Value {
    if !num.is_finite() {
        return json!(0);
    }
    if num.fract() == 0.0 && num >= (i64::MIN as f64) && num <= (i64::MAX as f64) {
        return json!(num as i64);
    }
    serde_json::Number::from_f64(num)
        .map(Value::Number)
        .unwrap_or_else(|| json!(0))
}

fn extract_numeric_list(args: &Map<String, Value>, fn_name: &str) -> Result<Vec<f64>, String> {
    let field = map_str(args, &["field", "key"]);
    if let Some(arr) = args
        .get("values")
        .or_else(|| args.get("items"))
        .or_else(|| args.get("value").filter(|v| v.is_array()))
        .and_then(Value::as_array)
    {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let target = match (item, field) {
                (Value::Object(o), Some(f)) => o.get(f).unwrap_or(&Value::Null),
                _ => item,
            };
            if let Some(n) = coerce_f64(target) {
                out.push(n);
            }
        }
        return Ok(out);
    }
    if let (Some(a), Some(b)) = (args.get("a"), args.get("b")) {
        let na = coerce_f64(a).ok_or_else(|| format!("{fn_name}() requires numeric 'a'"))?;
        let nb = coerce_f64(b).ok_or_else(|| format!("{fn_name}() requires numeric 'b'"))?;
        return Ok(vec![na, nb]);
    }
    if let Some(v) = args.get("value").and_then(coerce_f64) {
        return Ok(vec![v]);
    }
    Err(format!("{fn_name}() requires numeric 'a'/'b' or 'values' array"))
}

fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    if let (Some(na), Some(nb)) = (coerce_f64(a), coerce_f64(b)) {
        return na.partial_cmp(&nb);
    }
    match (a, b) {
        (Value::String(sa), Value::String(sb)) => Some(sa.cmp(sb)),
        (Value::Bool(ba), Value::Bool(bb)) => Some(ba.cmp(bb)),
        _ => None,
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return (na - nb).abs() < f64::EPSILON;
    }
    a == b
}

fn evaluate_pure_function(
    name: &str,
    args: &Map<String, Value>,
    data: &Value,
    scope: &str,
) -> Result<Value, String> {
    let value = args.get("value").unwrap_or(&Value::Null);
    match name {
        "required" => Ok(Value::Bool(is_value_present(value))),
        "regex" => {
            let pattern = map_str(args, &["pattern"])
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
            let min_ok = args.get("min").and_then(Value::as_u64).is_none_or(|m| len >= m);
            let max_ok = args.get("max").and_then(Value::as_u64).is_none_or(|m| len <= m);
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
            let min_ok = args.get("min").and_then(Value::as_f64).is_none_or(|m| n >= m);
            let max_ok = args.get("max").and_then(Value::as_f64).is_none_or(|m| n <= m);
            Ok(Value::Bool(min_ok && max_ok))
        }
        "email" => Ok(Value::Bool(value.as_str().is_some_and(is_valid_email))),
        "and" => {
            let vals = args
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| "and() requires array 'values'".to_string())?;
            Ok(Value::Bool(vals.iter().all(is_truthy)))
        }
        "or" => {
            let vals = args
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| "or() requires array 'values'".to_string())?;
            if vals.is_empty() {
                return Ok(Value::Bool(false));
            }
            if vals.iter().all(Value::is_boolean) {
                return Ok(Value::Bool(vals.iter().any(is_truthy)));
            }
            for item in vals {
                if is_truthy(item) {
                    return Ok(item.clone());
                }
            }
            Ok(vals.last().cloned().unwrap_or(Value::Bool(false)))
        }
        "not" => Ok(Value::Bool(!is_truthy(value))),
        "formatString" => {
            let template = map_str(args, &["template", "value", "format"])
                .ok_or_else(|| "formatString() requires string 'template' or 'value'".to_string())?;
            let re = format_string_placeholder_regex();
            let params_obj = args.get("params").and_then(Value::as_object);
            let values_arr = args.get("values").and_then(Value::as_array);
            let mut out = String::with_capacity(template.len().min(MAX_FORMAT_STRING_BYTES));
            let mut last_end = 0;
            for caps in re.captures_iter(template) {
                let m = caps.get(0).unwrap();
                push_bounded(&mut out, &template[last_end..m.start()])?;
                if let Some(expr_m) = caps.get(1) {
                    let expr = expr_m.as_str().trim();
                    let replacement = if let Some(arg_val) = args.get(expr) {
                        value_to_display_string(arg_val)
                    } else {
                        json_pointer_get(data, &absolute_pointer(scope, expr))
                            .map(value_to_display_string)
                            .unwrap_or_default()
                    };
                    push_bounded(&mut out, &replacement)?;
                } else if let Some(key_m) = caps.get(2) {
                    let key = key_m.as_str();
                    let resolved = params_obj
                        .and_then(|p| p.get(key))
                        .or_else(|| {
                            key.parse::<usize>()
                                .ok()
                                .and_then(|idx| values_arr.and_then(|a| a.get(idx)))
                        })
                        .or_else(|| {
                            (!matches!(
                                key,
                                "template" | "value" | "format" | "params" | "values"
                            ))
                            .then(|| args.get(key))
                            .flatten()
                        });
                    if let Some(val) = resolved {
                        push_bounded(&mut out, &value_to_display_string(val))?;
                    } else {
                        push_bounded(&mut out, m.as_str())?;
                    }
                }
                last_end = m.end();
            }
            push_bounded(&mut out, &template[last_end..])?;
            Ok(Value::String(out))
        }
        "formatNumber" => {
            if value.is_null() {
                return Ok(Value::String("—".to_string()));
            }
            let num = coerce_f64(value)
                .ok_or_else(|| "formatNumber() requires numeric 'value'".to_string())?;
            let decimals = ["decimals", "maximumFractionDigits"]
                .iter()
                .find_map(|k| args.get(*k).and_then(Value::as_u64))
                .map(|d| d as usize);
            let grouping = ["grouping", "useGrouping"]
                .iter()
                .find_map(|k| args.get(*k).and_then(Value::as_bool))
                .unwrap_or(true);
            Ok(Value::String(format_number_with_grouping(num, decimals, grouping)))
        }
        "formatCurrency" => {
            if value.is_null() {
                return Ok(Value::String("—".to_string()));
            }
            let num = coerce_f64(value)
                .ok_or_else(|| "formatCurrency() requires numeric 'value'".to_string())?;
            let code = map_str(args, &["currency"]).unwrap_or("USD").trim().to_ascii_uppercase();
            let default_decimals = if matches!(code.as_str(), "JPY" | "KRW") { 0 } else { 2 };
            let decimals = args.get("decimals").and_then(Value::as_u64).map_or(default_decimals, |d| d as usize);
            let symbol = match code.as_str() {
                "USD" => "$",
                "EUR" => "€",
                "GBP" => "£",
                "CNY" | "JPY" => "¥",
                other => other,
            };
            let abs_formatted = format_number_with_grouping(num.abs(), Some(decimals), true);
            let sign = if num < 0.0 { "-" } else { "" };
            let sep = if symbol.len() > 1 && symbol.is_ascii() { " " } else { "" };
            Ok(Value::String(format!("{sign}{symbol}{sep}{abs_formatted}")))
        }
        "formatDate" => {
            let dt: DateTime<Utc> = match value {
                Value::String(s) => {
                    let trimmed = s.trim();
                    if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
                        parsed.with_timezone(&Utc)
                    } else if let Ok(ndt) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
                        ndt.and_utc()
                    } else if let Ok(nd) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
                        nd.and_hms_opt(0, 0, 0).ok_or_else(|| "invalid date".to_string())?.and_utc()
                    } else {
                        return Err(format!("formatDate() cannot parse '{trimmed}'"));
                    }
                }
                Value::Number(n) => {
                    let raw = n.as_i64().ok_or_else(|| "formatDate() requires integer timestamp".to_string())?;
                    let parsed = if raw.abs() > 10_000_000_000 {
                        DateTime::<Utc>::from_timestamp_millis(raw)
                    } else {
                        DateTime::<Utc>::from_timestamp(raw, 0)
                    };
                    parsed.ok_or_else(|| "formatDate() timestamp out of range".to_string())?
                }
                _ => return Err("formatDate() requires ISO date string or unix timestamp".into()),
            };
            let formatted = match map_str(args, &["format"]).unwrap_or("medium") {
                "iso" => dt.to_rfc3339(),
                "short" => dt.format("%Y-%m-%d").to_string(),
                "medium" => dt.format("%b %d, %Y").to_string(),
                "long" => dt.format("%B %d, %Y %H:%M UTC").to_string(),
                custom => {
                    let mut out = String::new();
                    write!(&mut out, "{}", dt.format(custom))
                        .map_err(|_| format!("formatDate() invalid format string '{custom}'"))?;
                    out
                }
            };
            Ok(Value::String(formatted))
        }
        "pluralize" => {
            let count = ["count", "value"]
                .iter()
                .find_map(|k| args.get(*k).and_then(Value::as_f64))
                .ok_or_else(|| "pluralize() requires numeric 'count' or 'value'".to_string())?;
            let one = map_str(args, &["one"]).ok_or_else(|| "pluralize() requires string 'one'".to_string())?;
            let other = map_str(args, &["other"]).ok_or_else(|| "pluralize() requires string 'other'".to_string())?;
            let chosen = if count == 0.0 {
                map_str(args, &["zero"]).unwrap_or(other)
            } else if (count - 1.0).abs() < f64::EPSILON {
                one
            } else {
                other
            };
            let count_str = if count.fract() == 0.0 { format!("{}", count as i64) } else { count.to_string() };
            Ok(Value::String(chosen.replace("{count}", &count_str).replace('#', &count_str)))
        }
        "add" => {
            if let (Some(a), Some(b)) = (args.get("a"), args.get("b")) {
                if a.is_string() || b.is_string() {
                    return Ok(Value::String(format!(
                        "{}{}",
                        value_to_display_string(a),
                        value_to_display_string(b)
                    )));
                }
            }
            if let Some(arr) = args.get("values").and_then(Value::as_array) {
                if arr.iter().any(Value::is_string) {
                    let joined: String = arr.iter().map(value_to_display_string).collect();
                    return Ok(Value::String(joined));
                }
            }
            let nums = extract_numeric_list(args, "add")?;
            Ok(num_to_json(nums.into_iter().sum()))
        }
        "sub" => {
            let nums = extract_numeric_list(args, "sub")?;
            let mut iter = nums.into_iter();
            let first = iter.next().unwrap_or(0.0);
            Ok(num_to_json(iter.fold(first, |acc, x| acc - x)))
        }
        "mul" => {
            let nums = extract_numeric_list(args, "mul")?;
            if nums.is_empty() {
                return Ok(json!(0));
            }
            Ok(num_to_json(nums.into_iter().product()))
        }
        "div" => {
            let nums = extract_numeric_list(args, "div")?;
            let mut iter = nums.into_iter();
            let first = iter.next().unwrap_or(0.0);
            let mut acc = first;
            for denom in iter {
                if denom == 0.0 || !denom.is_finite() {
                    return Ok(json!(0));
                }
                acc /= denom;
            }
            Ok(num_to_json(acc))
        }
        "round" => {
            let raw = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw).ok_or_else(|| "round() requires numeric 'value'".to_string())?;
            let decimals = args
                .get("decimals")
                .or_else(|| args.get("b"))
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(12) as i32;
            let factor = 10_f64.powi(decimals);
            Ok(num_to_json((num * factor).round() / factor))
        }
        "floor" => {
            let raw = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw).ok_or_else(|| "floor() requires numeric 'value'".to_string())?;
            Ok(num_to_json(num.floor()))
        }
        "ceil" => {
            let raw = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw).ok_or_else(|| "ceil() requires numeric 'value'".to_string())?;
            Ok(num_to_json(num.ceil()))
        }
        "abs" => {
            let raw = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw).ok_or_else(|| "abs() requires numeric 'value'".to_string())?;
            Ok(num_to_json(num.abs()))
        }
        "min" => {
            let nums = extract_numeric_list(args, "min")?;
            Ok(num_to_json(
                nums.into_iter().reduce(f64::min).unwrap_or(0.0),
            ))
        }
        "max" => {
            let nums = extract_numeric_list(args, "max")?;
            Ok(num_to_json(
                nums.into_iter().reduce(f64::max).unwrap_or(0.0),
            ))
        }
        "clamp" => {
            let raw = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw).ok_or_else(|| "clamp() requires numeric 'value'".to_string())?;
            let min_v = args
                .get("min")
                .or_else(|| args.get("b"))
                .and_then(coerce_f64)
                .unwrap_or(f64::NEG_INFINITY);
            let max_v = args
                .get("max")
                .or_else(|| args.get("c"))
                .and_then(coerce_f64)
                .unwrap_or(f64::INFINITY);
            let (lo, hi) = if min_v <= max_v { (min_v, max_v) } else { (max_v, min_v) };
            Ok(num_to_json(num.clamp(lo, hi)))
        }
        "percent" => {
            let raw_val = args.get("value").or_else(|| args.get("a")).unwrap_or(&Value::Null);
            let raw_total = args.get("total").or_else(|| args.get("b")).unwrap_or(&Value::Null);
            let num = coerce_f64(raw_val).ok_or_else(|| "percent() requires numeric 'value'".to_string())?;
            let total = coerce_f64(raw_total).ok_or_else(|| "percent() requires numeric 'total'".to_string())?;
            if total == 0.0 || !total.is_finite() {
                return Ok(json!(0));
            }
            Ok(num_to_json((num / total) * 100.0))
        }
        "sum" => {
            let nums = extract_numeric_list(args, "sum")?;
            Ok(num_to_json(nums.into_iter().sum()))
        }
        "avg" => {
            let nums = extract_numeric_list(args, "avg")?;
            if nums.is_empty() {
                return Ok(json!(0));
            }
            let total: f64 = nums.iter().sum();
            Ok(num_to_json(total / (nums.len() as f64)))
        }
        "count" => {
            let target = args
                .get("values")
                .or_else(|| args.get("items"))
                .or_else(|| args.get("value"))
                .unwrap_or(&Value::Null);
            let n = match target {
                Value::Array(a) => a.len(),
                Value::String(s) => s.chars().count(),
                Value::Object(o) => o.len(),
                Value::Null => 0,
                _ => 1,
            };
            Ok(json!(n))
        }
        "eq" => {
            let a = args.get("a").or_else(|| args.get("value")).unwrap_or(&Value::Null);
            let b = args.get("b").or_else(|| args.get("other")).unwrap_or(&Value::Null);
            Ok(Value::Bool(values_equal(a, b)))
        }
        "ne" => {
            let a = args.get("a").or_else(|| args.get("value")).unwrap_or(&Value::Null);
            let b = args.get("b").or_else(|| args.get("other")).unwrap_or(&Value::Null);
            Ok(Value::Bool(!values_equal(a, b)))
        }
        "gt" | "gte" | "lt" | "lte" => {
            let a = args.get("a").or_else(|| args.get("value")).unwrap_or(&Value::Null);
            let b = args.get("b").or_else(|| args.get("other")).unwrap_or(&Value::Null);
            let ord = compare_values(a, b);
            let res = match (name, ord) {
                ("gt", Some(std::cmp::Ordering::Greater)) => true,
                ("gte", Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)) => true,
                ("lt", Some(std::cmp::Ordering::Less)) => true,
                ("lte", Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)) => true,
                _ => false,
            };
            Ok(Value::Bool(res))
        }
        "if" => {
            let cond = args
                .get("cond")
                .or_else(|| args.get("condition"))
                .or_else(|| args.get("a"))
                .unwrap_or(&Value::Null);
            if is_truthy(cond) {
                Ok(args.get("then").or_else(|| args.get("b")).cloned().unwrap_or(Value::Null))
            } else {
                Ok(args
                    .get("else")
                    .or_else(|| args.get("otherwise"))
                    .or_else(|| args.get("c"))
                    .cloned()
                    .unwrap_or(Value::Null))
            }
        }
        "concat" => {
            let sep = map_str(args, &["separator", "sep"]).unwrap_or("");
            if let Some(arr) = args.get("values").and_then(Value::as_array) {
                let parts: Vec<String> = arr.iter().map(value_to_display_string).collect();
                return Ok(Value::String(parts.join(sep)));
            }
            let a = args.get("a").map(value_to_display_string).unwrap_or_default();
            let b = args.get("b").map(value_to_display_string).unwrap_or_default();
            if sep.is_empty() {
                Ok(Value::String(format!("{a}{b}")))
            } else {
                Ok(Value::String(format!("{a}{sep}{b}")))
            }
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

    // Resolve dynamic expressions / path bindings in props with per-node Error Boundary safety
    let mut eval_errors: Vec<String> = Vec::new();
    let prop_keys: Vec<String> = projected.props.keys().cloned().collect();
    for key in prop_keys {
        if let Some(raw_val) = projected.props.get(&key).cloned() {
            if is_dynamic_expr(&raw_val) {
                match evaluator.resolve(&raw_val, scope) {
                    Ok(resolved) => {
                        projected.props.insert(key, resolved);
                    }
                    Err(err) => {
                        if is_fatal_eval_error(&err) {
                            return Err(err);
                        }
                        eval_errors.push(format!("prop '{key}': {err}"));
                        projected
                            .props
                            .insert(key.clone(), safe_default_for_prop(&projected.component, &key));
                    }
                }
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

    // Post-resolution component normalization & prop sanitization
    sanitize_props_uris(&mut projected.props);
    if projected.component == "Text" {
        normalize_text_variant_props(&mut projected.props);
    }
    if projected.component == "Badge" && !projected.props.contains_key("tone") {
        if let Some(c) = projected.props.remove("color") {
            projected.props.insert("tone".into(), c);
        }
    }
    if projected.component == "Chart" {
        normalize_chart_series_props(&mut projected.props);
    }
    if projected.component == "Progress" {
        let safe_max = match projected.props.get("max").and_then(coerce_f64) {
            Some(m) if m.is_finite() && m > 0.0 => m.max(1.0),
            _ => 100.0,
        };
        projected.props.insert("max".into(), num_to_json(safe_max));
        if let Some(raw_v) = projected.props.get("value") {
            let safe_v = coerce_f64(raw_v).filter(|v| v.is_finite()).unwrap_or(0.0);
            projected.props.insert("value".into(), num_to_json(safe_v));
        }
    }
    if projected.component == "Table" {
        if !projected.props.get("rows").is_some_and(Value::is_array) {
            projected.props.insert("rows".into(), Value::Array(Vec::new()));
        }
        let needs_cols = match projected.props.get("columns") {
            Some(Value::Array(a)) => a.is_empty(),
            _ => true,
        };
        if needs_cols {
            if let Some(first_row) = projected
                .props
                .get("rows")
                .and_then(Value::as_array)
                .and_then(|r| r.first())
                .and_then(Value::as_object)
            {
                let inferred: Vec<Value> = first_row
                    .keys()
                    .map(|k| json!({ "key": k, "label": k }))
                    .collect();
                if !inferred.is_empty() {
                    projected.props.insert("columns".into(), Value::Array(inferred));
                }
            }
        }
    }

    // Built-in prop-based validation
    let mut errors = validate_node(&projected)?;
    errors.extend(eval_errors);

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
                    let rule = serde_json::from_value::<CheckRule>(item.clone()).ok().or_else(|| {
                        let obj = item.as_object()?;
                        let condition = obj.get("condition")?.clone();
                        let message = map_str(obj, &["message"])
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("Invalid value")
                            .to_string();
                        Some(CheckRule { condition, message })
                    });
                    if let Some(rule) = rule {
                        match evaluator.resolve(&rule.condition, scope) {
                            Ok(val) => {
                                if val.as_bool() != Some(true) {
                                    errors.push(rule.message);
                                }
                            }
                            Err(err) => {
                                if is_fatal_eval_error(&err) {
                                    return Err(err);
                                }
                                errors.push(format!("check: {err}"));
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

fn is_dangerous_uri(raw: &str) -> bool {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    cleaned.starts_with("javascript:")
        || cleaned.starts_with("vbscript:")
        || cleaned.starts_with("data:text/html")
}

fn is_url_like_prop_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "url" | "href" | "src" | "link" | "uri" | "image" | "iconurl" | "icon_url"
            | "avatar" | "actionurl" | "action_url" | "redirect"
    )
}

fn sanitize_value_uris(val: &mut Value) {
    match val {
        Value::Object(map) => sanitize_props_uris(map),
        Value::Array(arr) => {
            for item in arr {
                sanitize_value_uris(item);
            }
        }
        _ => {}
    }
}

fn sanitize_props_uris(props: &mut Map<String, Value>) {
    for (k, v) in props.iter_mut() {
        if is_url_like_prop_key(k) {
            if let Value::String(s) = v {
                if is_dangerous_uri(s) {
                    s.clear();
                }
            }
        }
        sanitize_value_uris(v);
    }
}

fn is_fatal_eval_error(err: &str) -> bool {
    err.contains("operation budget") || err.contains("max depth")
}

fn safe_default_for_prop(component: &str, key: &str) -> Value {
    match key {
        "rows" | "columns" | "series" | "options" | "tab_titles" => Value::Array(Vec::new()),
        "sortable" | "searchable" | "compact" | "showLegend" | "showPercent"
        | "defaultExpanded" | "disabled" | "required" | "filterable" => Value::Bool(false),
        "max" if component == "Progress" => json!(100),
        "value" if matches!(component, "Progress" | "Slider") => json!(0),
        "min" | "max" | "step" | "steps" => json!(0),
        "text" | "label" | "title" | "subtitle" | "caption" | "delta" | "unit" => {
            Value::String(String::new())
        }
        "value" if component == "Metric" => Value::String("—".to_string()),
        _ => Value::Null,
    }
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
    let label = node.props.get("label").and_then(Value::as_str).unwrap_or(&node.component_id);
    if node.props.get("required").and_then(Value::as_bool).unwrap_or(false) && !val.is_some_and(is_value_present) {
        errors.push(format!("{label} is required"));
    }
    if let Some(Value::String(s)) = val {
        let len = s.chars().count() as u64;
        if let Some(min_len) = node.props.get("minLength").and_then(Value::as_u64) {
            if !s.is_empty() && len < min_len { errors.push(format!("{label} must be at least {min_len} characters")); }
        }
        if let Some(max_len) = node.props.get("maxLength").and_then(Value::as_u64) {
            if len > max_len { errors.push(format!("{label} must be at most {max_len} characters")); }
        }
        if node.component == "TextField" {
            if let Some(pattern) = node.props.get("validationRegexp").and_then(Value::as_str) {
                match bounded_regex(pattern) {
                    Ok(re) => {
                        if !re.is_match(s) {
                            errors.push(format!("{label} does not match required format"));
                        }
                    }
                    Err(e) => {
                        errors.push(format!("{label}: {e}"));
                    }
                }
            }
        }
    }
    if is_value_input_component(&node.component) {
        if let Some(num) = val.and_then(Value::as_f64) {
            if let Some(min_v) = node.props.get("min").and_then(Value::as_f64) {
                if num < min_v { errors.push(format!("{label} must be at least {min_v}")); }
            }
            if let Some(max_v) = node.props.get("max").and_then(Value::as_f64) {
                if num > max_v { errors.push(format!("{label} must be at most {max_v}")); }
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
    is_value_input_component(&node.component) && node.bindings.contains_key("value")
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
    root_id: Option<&str>, base_nodes: &BTreeMap<String, UiNodeSnapshot>, data_model: &Value, read_only: bool,
) -> Result<(Option<String>, BTreeMap<String, UiNodeSnapshot>), String> {
    validate_component_graph(base_nodes)?;
    let budget = Rc::new(Cell::new(MAX_EVAL_OPS));
    if !base_nodes.values().any(|n| n.props.contains_key(INTERNAL_TEMPLATE_PROP)) {
        let mut out = BTreeMap::new();
        for (id, node) in base_nodes {
            out.insert(id.clone(), project_single_node(node, data_model, "", &budget, read_only)?);
        }
        return Ok((root_id.map(ToString::to_string), out));
    }

    let mut template_subtree_ids = BTreeSet::new();
    let mut queue: std::collections::VecDeque<String> = base_nodes.values()
        .filter_map(|n| n.props.get(INTERNAL_TEMPLATE_PROP)?.get("componentId")?.as_str().map(str::to_string))
        .collect();
    while let Some(id) = queue.pop_front() {
        if !template_subtree_ids.insert(id.clone()) { continue; }
        if let Some(node) = base_nodes.get(&id) {
            for child_id in node_child_ids(node) {
                if !template_subtree_ids.contains(&child_id) { queue.push_back(child_id); }
            }
        }
    }
    let outside_refs: BTreeSet<String> = base_nodes.iter()
        .filter(|(nid, _)| !template_subtree_ids.contains(*nid))
        .flat_map(|(_, node)| node.slots.values().flatten().cloned())
        .collect();
    template_subtree_ids.retain(|id| !outside_refs.contains(id));

    struct SurfaceExpander<'a> {
        base_nodes: &'a BTreeMap<String, UiNodeSnapshot>,
        data_model: &'a Value,
        budget: &'a Rc<Cell<usize>>,
        read_only: bool,
        out_nodes: BTreeMap<String, UiNodeSnapshot>,
        protected_identity_paths: BTreeSet<String>,
    }

    impl<'a> SurfaceExpander<'a> {
        fn expand(&mut self, comp_id: &str, scope: &str, instance_key: &str, depth: usize) -> Result<String, String> {
            if depth > MAX_COMPONENT_DEPTH { return Err(format!("component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH}")); }
            let inst_id = template_instance_id(comp_id, instance_key);
            if self.out_nodes.contains_key(&inst_id) { return Ok(inst_id); }
            if self.out_nodes.len() >= MAX_NODES_PER_SURFACE { return Err(format!("UI surface exceeds max {MAX_NODES_PER_SURFACE} expanded nodes")); }
            let base = self.base_nodes.get(comp_id).ok_or_else(|| format!("referenced component '{comp_id}' not found"))?;
            let mut projected = project_single_node(base, self.data_model, scope, self.budget, self.read_only)?;
            projected.instance_id = inst_id.clone();
            for action_ref in projected.actions.values_mut() { action_ref.instance_id = inst_id.clone(); }

            projected.slots.clear();
            for (slot_name, child_ids) in &base.slots {
                let mut expanded = Vec::with_capacity(child_ids.len());
                for child_id in child_ids {
                    expanded.push(if self.base_nodes.contains_key(child_id) {
                        self.expand(child_id, scope, instance_key, depth + 1)?
                    } else {
                        child_id.clone()
                    });
                }
                projected.slots.insert(slot_name.clone(), expanded);
            }

            if let Some(tpl) = base.props.get(INTERNAL_TEMPLATE_PROP) {
                let tpl_comp_id = tpl.get("componentId").and_then(Value::as_str).ok_or_else(|| "List template missing 'componentId'".to_string())?;
                let raw_list_path = tpl.get("path").and_then(Value::as_str).ok_or_else(|| "List template missing 'path'".to_string())?;
                let abs_list_path = absolute_pointer(scope, raw_list_path);
                let collection = json_pointer_get(self.data_model, &abs_list_path).cloned().unwrap_or_else(|| Value::Array(Vec::new()));
                let items = collection.as_array().ok_or_else(|| format!("List template path '{abs_list_path}' does not resolve to an array"))?;
                if items.len() > MAX_NODES_PER_SURFACE {
                    return Err(format!("List at '{abs_list_path}' exceeds max {MAX_NODES_PER_SURFACE} items"));
                }
                let editable = !self.read_only && has_editable_descendant(tpl_comp_id, self.base_nodes, &mut BTreeSet::new())?;
                let (mut seen_ids, mut expanded_children) = (BTreeSet::new(), Vec::with_capacity(items.len()));
                for (idx, item) in items.iter().enumerate() {
                    if editable {
                        let id_val = item.get("id").filter(|id| id.as_str().is_some_and(|s| !s.trim().is_empty()) || id.is_number())
                            .ok_or_else(|| format!("InvalidListIdentity: editable list '{abs_list_path}' item[{idx}] must have a non-empty string or numeric 'id'"))?;
                        if !seen_ids.insert(serde_json::to_string(id_val).unwrap_or_default()) {
                            return Err(format!("InvalidListIdentity: editable list '{abs_list_path}' has duplicate item id {id_val}"));
                        }
                        self.protected_identity_paths.insert(absolute_pointer(&abs_list_path, &format!("{idx}/id")));
                    }
                    let item_key = stable_item_key(item, idx);
                    let nested_key = if instance_key.is_empty() { item_key } else { format!("{instance_key}_{item_key}") };
                    let item_scope = absolute_pointer(&abs_list_path, &idx.to_string());
                    expanded_children.push(self.expand(tpl_comp_id, &item_scope, &nested_key, depth + 1)?);
                }
                projected.slots.insert("children".into(), expanded_children);
            }
            self.out_nodes.insert(inst_id.clone(), projected);
            Ok(inst_id)
        }
    }

    let mut expander = SurfaceExpander {
        base_nodes, data_model, budget: &budget, read_only,
        out_nodes: BTreeMap::new(), protected_identity_paths: BTreeSet::new(),
    };
    let expanded_root = root_id.map(|root| expander.expand(root, "", "", 0)).transpose()?;
    for id in base_nodes.keys() {
        if !expander.out_nodes.contains_key(id) && !template_subtree_ids.contains(id) {
            expander.expand(id, "", "", 0)?;
        }
    }
    for node in expander.out_nodes.values() {
        for binding_path in node.bindings.values() {
            if expander.protected_identity_paths.iter().any(|id_path| overlapping_paths(binding_path, id_path)) {
                return Err(format!("ImmutableListIdentity: binding '{}' on '{}' cannot mutate protected list item identity", binding_path, node.instance_id));
            }
        }
    }
    Ok((expanded_root, expander.out_nodes))
}

fn apply_edits_to_model(
    nodes: &BTreeMap<String, UiNodeSnapshot>,
    data_model: &mut Value,
    edits: &[UiEdit],
) -> Result<(), String> {
    for edit in edits {
        let (instance_id, binding, value) = match edit {
            UiEdit::Set { instance_id, binding, value } => (instance_id, binding, Some(value)),
            UiEdit::Delete { instance_id, binding } => (instance_id, binding, None),
        };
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
        match value {
            Some(v) => {
                let effective = if node.component == "ChoicePicker"
                    && binding == "value"
                    && node.props.get("variant").and_then(Value::as_str)
                        != Some("multipleSelection")
                    && json_pointer_get(data_model, pointer).is_some_and(Value::is_string)
                {
                    match v {
                        Value::Array(items) if items.len() == 1 && items[0].is_string() => {
                            items[0].clone()
                        }
                        _ => v.clone(),
                    }
                } else {
                    v.clone()
                };
                json_pointer_set(data_model, pointer, effective);
            }
            None => json_pointer_delete(data_model, pointer),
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
        "heading" | "title" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        | "label" | "paragraph" | "markdown" | "text" => "Text".to_string(),
        "btn" | "submit" | "button" => "Button".to_string(),
        "card" | "panel" | "section" => "Card".to_string(),
        "divider" | "separator" | "hr" => "Divider".to_string(),
        "list" => "List".to_string(),
        "tabs" => "Tabs".to_string(),
        "modal" | "dialog" => "Modal".to_string(),
        "icon" => "Icon".to_string(),
        "table" | "datatable" | "data_table" => "Table".to_string(),
        "chart" | "graph" | "barchart" | "bar_chart" | "linechart" | "line_chart"
        | "piechart" | "pie_chart" | "donutchart" | "donut_chart" => "Chart".to_string(),
        "metric" | "kpi" | "stat" | "statcard" | "stat_card" => "Metric".to_string(),
        "badge" | "tag" | "pill" | "chip" => "Badge".to_string(),
        "progress" | "progressbar" | "progress_bar" => "Progress".to_string(),
        "accordion" | "collapsible" | "disclosure" | "details" => "Accordion".to_string(),
        "callout" | "alert" | "banner" | "notice" => "Callout".to_string(),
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
    if A2UI_ENVELOPE_OPS
        .iter()
        .any(|op| obj.get(*op).and_then(Value::as_object).is_some())
    {
        return None;
    }
    let op = map_str(obj, &["type", "op"])?;
    if !A2UI_ENVELOPE_OPS.contains(&op) {
        return None;
    }
    let mut inner = obj.clone();
    inner.remove("type");
    inner.remove("op");
    let mut wrapped = Map::new();
    wrapped.insert(op.to_string(), Value::Object(inner));
    Some(wrapped)
}

fn take_prop(obj: &Map<String, Value>, props: &mut Map<String, Value>, key: &str) -> Option<Value> {
    obj.get(key).cloned().or_else(|| props.remove(key))
}

fn strip_value_input_actions(
    component: &str,
    actions: &mut BTreeMap<String, UiActionRef>,
    props: &mut Map<String, Value>,
) {
    if is_value_input_component(component) {
        actions.clear();
        props.remove("trigger");
        props.remove(INTERNAL_ACTION_EVENT_PROP);
    }
}

pub(crate) fn normalize_component_name_pub(raw: &str) -> String {
    normalize_component_name(raw)
}

const KNOWN_COMPONENT_PROPS: &[&str] = &[
    "text", "label", "placeholder", "variant", "value", "options", "required",
    "minLength", "maxLength", "min", "max", "step", "steps", "axis",
    "displayStyle", "filterable", "name", "ariaLabel", "weight", "disabled",
    "tab_titles", "enableDate", "enableTime", "direction", "justify", "align",
    "gap", "message", "prompt", "payload",
    "validationRegexp",
    // Intelligent UI primitives: Table, Chart, Metric, Badge, Progress, Accordion, Callout
    "columns", "rows", "sortable", "searchable", "compact", "caption",
    "chartType", "title", "series", "labels", "values", "xKey", "yKey", "unit", "showLegend",
    "delta", "trend", "tone", "showPercent", "subtitle", "defaultExpanded",
];

fn normalize_chart_series_props(props: &mut Map<String, Value>) {
    let x_key = props
        .get("xKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let y_key = props
        .get("yKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(Value::Array(raw_series)) = props.get("series").cloned() {
        if !raw_series.is_empty() {
            let normalized: Vec<Value> = raw_series
                .into_iter()
                .map(|item| match item {
                    Value::Object(mut o) => {
                        if (o.len() == 1 && o.contains_key("path")) || o.contains_key("call") {
                            return Value::Object(o);
                        }
                        let has_label = o.get("label").is_some_and(|v| match v {
                            Value::String(s) => !s.trim().is_empty(),
                            Value::Null => false,
                            _ => true,
                        });
                        if !has_label {
                            let mut label_keys: Vec<&str> = Vec::with_capacity(6);
                            if let Some(ref xk) = x_key {
                                label_keys.push(xk.as_str());
                            }
                            label_keys.extend_from_slice(&["name", "title", "category", "x", "key"]);
                            for k in label_keys {
                                if let Some(v) = o.get(k) {
                                    match v {
                                        Value::Null => continue,
                                        Value::String(s) if s.trim().is_empty() => continue,
                                        Value::String(s) => {
                                            o.insert("label".into(), Value::String(s.clone()));
                                            break;
                                        }
                                        other if is_dynamic_expr(other) => {
                                            o.insert("label".into(), other.clone());
                                            break;
                                        }
                                        Value::Number(_) | Value::Bool(_) => {
                                            o.insert("label".into(), Value::String(v.to_string()));
                                            break;
                                        }
                                        _ => continue,
                                    }
                                }
                            }
                        }
                        let has_value = o.get("value").is_some_and(|v| !v.is_null());
                        if !has_value {
                            let mut value_keys: Vec<&str> = Vec::with_capacity(4);
                            if let Some(ref yk) = y_key {
                                value_keys.push(yk.as_str());
                            }
                            value_keys.extend_from_slice(&["y", "count", "amount"]);
                            for k in value_keys {
                                if let Some(v) = o.get(k) {
                                    if !v.is_null() {
                                        o.insert("value".into(), v.clone());
                                        break;
                                    }
                                }
                            }
                        }
                        Value::Object(o)
                    }
                    other => other,
                })
                .collect();
            props.insert("series".into(), Value::Array(normalized));
            return;
        }
    }
    let Some(values) = props.get("values").and_then(Value::as_array) else {
        return;
    };
    if values.is_empty() {
        return;
    }
    let labels = props.get("labels").and_then(Value::as_array);
    let mut series = Vec::with_capacity(values.len());
    for (idx, val) in values.iter().enumerate() {
        let label = labels
            .and_then(|ls| ls.get(idx))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("#{}", idx + 1));
        series.push(json!({ "label": label, "value": val.clone() }));
    }
    if !series.is_empty() {
        props.insert("series".into(), Value::Array(series));
    }
}

fn normalize_text_variant_props(props: &mut Map<String, Value>) {
    if let Some(v) = props.get("variant").and_then(Value::as_str) {
        let mapped = match v.trim().to_ascii_lowercase().as_str() {
            "title" => Some("h3"),
            "subtitle" => Some("h5"),
            "heading" => Some("h2"),
            _ => None,
        };
        if let Some(norm) = mapped {
            props.insert("variant".into(), Value::String(norm.to_string()));
        }
    }
}

fn validate_supported_component(component: &str) -> Result<(), String> {
    if !SUPPORTED_COMPONENTS.contains(&component) {
        return Err(format!("unsupported A2UI component '{component}' (supported: {})", SUPPORTED_COMPONENTS.join(", ")));
    }
    Ok(())
}

fn parse_component_object(idx: usize, obj: &Map<String, Value>) -> Result<UiNodeSnapshot, String> {
    let id = map_str(obj, &["instance_id", "id"]).filter(|s| !s.trim().is_empty()).map(str::to_string).unwrap_or_else(|| format!("node_{idx}"));
    let raw_component = map_str(obj, &["component", "type"]).unwrap_or("Text");
    let raw_lc = raw_component.trim().to_ascii_lowercase();
    let component = normalize_component_name(raw_component);
    validate_supported_component(&component)?;
    let mut props = obj.get("props").and_then(Value::as_object).cloned().unwrap_or_default();
    for key in KNOWN_COMPONENT_PROPS {
        if !props.contains_key(*key) {
            if let Some(val) = obj.get(*key) { props.insert((*key).into(), val.clone()); }
        }
    }
    // Preserve semantic defaults from component aliases
    match raw_lc.as_str() {
        "barchart" | "bar_chart" => { props.entry("chartType").or_insert_with(|| json!("bar")); }
        "linechart" | "line_chart" => { props.entry("chartType").or_insert_with(|| json!("line")); }
        "piechart" | "pie_chart" => { props.entry("chartType").or_insert_with(|| json!("pie")); }
        "donutchart" | "donut_chart" => { props.entry("chartType").or_insert_with(|| json!("donut")); }
        "heading" | "title" => { props.entry("variant").or_insert_with(|| json!("h2")); }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            props.entry("variant").or_insert_with(|| json!(raw_lc));
        }
        "textarea" => { props.entry("variant").or_insert_with(|| json!("longText")); }
        _ => {}
    }
    // Normalize common LLM prop aliases
    if component == "Chart" {
        if !props.contains_key("chartType") {
            if let Some(t) = props.remove("type").or_else(|| {
                obj.contains_key("component")
                    .then(|| obj.get("type").cloned())
                    .flatten()
            }) {
                props.insert("chartType".into(), t);
            }
        }
        if !props.contains_key("series") {
            if let Some(s) = props.remove("data").or_else(|| props.remove("points"))
                .or_else(|| obj.get("data").or_else(|| obj.get("points")).cloned())
            {
                props.insert("series".into(), s);
            }
        }
        normalize_chart_series_props(&mut props);
    }
    if component == "Badge" && !props.contains_key("tone") {
        if let Some(c) = props.remove("color").or_else(|| obj.get("color").cloned()) {
            props.insert("tone".into(), c);
        }
    }
    if component == "Text" {
        normalize_text_variant_props(&mut props);
    }
    if component == "Table" && !props.contains_key("rows") {
        if let Some(r) = props.remove("data").or_else(|| props.remove("items"))
            .or_else(|| obj.get("data").or_else(|| obj.get("items")).cloned())
        {
            props.insert("rows".into(), r);
        }
    }
    if component == "ChoicePicker" && !props.contains_key("options") {
        if let Some(o) = props.remove("items").or_else(|| obj.get("items").cloned()) {
            props.insert("options".into(), o);
        }
    }
    if component == "CheckBox" && !props.contains_key("value") {
        if let Some(c) = props.remove("checked").or_else(|| obj.get("checked").cloned()) {
            props.insert("value".into(), c);
        }
    }
    if component == "Accordion" && !props.contains_key("title") {
        if let Some(t) = props.remove("label").or_else(|| props.remove("summary"))
            .or_else(|| obj.get("label").or_else(|| obj.get("summary")).cloned())
        {
            props.insert("title".into(), t);
        }
    }
    if let Some(checks) = obj.get("checks").or_else(|| props.get("checks")).cloned().filter(Value::is_array) {
        props.remove("checks");
        props.insert(INTERNAL_CHECKS_PROP.into(), checks);
    }
    if component == "Slider" && !props.contains_key("steps") {
        if let Some(step) = props.get("step").or_else(|| obj.get("step")).and_then(Value::as_f64) {
            let (min, max) = (props.get("min").and_then(Value::as_f64).unwrap_or(0.0), props.get("max").and_then(Value::as_f64).unwrap_or(100.0));
            if step.is_finite() && min.is_finite() && max.is_finite() && step > 0.0 && max > min {
                props.insert("steps".into(), json!(((max - min) / step).round().max(1.0) as u64));
            }
        }
    }
    if component == "ChoicePicker" {
        if let Some(Value::Array(raw_opts)) = props.get("options").cloned() {
            let normalized_opts: Vec<Value> = raw_opts.into_iter().filter_map(|item| match item {
                Value::String(s) if !s.trim().is_empty() => Some(json!({ "label": s, "value": s })),
                Value::Number(n) => { let s = n.to_string(); Some(json!({ "label": s, "value": s })) }
                Value::Object(mut o) => {
                    let label = map_str(&o, &["label", "title", "text", "value"]).map(str::to_string)?;
                    let value = o.get("value").cloned().unwrap_or_else(|| Value::String(label.clone()));
                    o.insert("label".into(), Value::String(label));
                    o.insert("value".into(), value);
                    Some(Value::Object(o))
                }
                _ => None,
            }).collect();
            if !normalized_opts.is_empty() { props.insert("options".into(), Value::Array(normalized_opts)); }
        }
    }
    if component == "DateTimeInput" && !props.contains_key("enableDate") && !props.contains_key("enableTime") {
        props.insert("enableDate".into(), Value::Bool(true));
    }
    if component == "Progress" && !props.contains_key("max") {
        props.insert("max".into(), json!(100));
    }
    if component == "Chart" && !props.contains_key("chartType") {
        props.insert("chartType".into(), json!("bar"));
    }
    if component == "Table" {
        if let Some(Value::Array(raw_cols)) = props.get("columns").cloned() {
            let normalized_cols: Vec<Value> = raw_cols
                .into_iter()
                .filter_map(|item| match item {
                    Value::String(s) if !s.trim().is_empty() => {
                        Some(json!({ "key": s, "label": s }))
                    }
                    Value::Object(mut o) => {
                        let key = map_str(&o, &["key", "field", "id", "label"])
                            .map(str::to_string)?;
                        let label = map_str(&o, &["label", "title", "header"])
                            .map(str::to_string)
                            .unwrap_or_else(|| key.clone());
                        o.insert("key".into(), Value::String(key));
                        o.insert("label".into(), Value::String(label));
                        Some(Value::Object(o))
                    }
                    _ => None,
                })
                .collect();
            if !normalized_cols.is_empty() {
                props.insert("columns".into(), Value::Array(normalized_cols));
            }
        }
    }

    let mut slots = BTreeMap::new();
    if let Some(raw_slots) = obj.get("slots").and_then(Value::as_object) {
        for (slot_name, ids_val) in raw_slots {
            let ids = extract_slot_ids(ids_val);
            if !ids.is_empty() || ids_val.is_array() { slots.insert(slot_name.clone(), ids); }
        }
    }
    if let Some(child_id) = take_prop(obj, &mut props, "child").as_ref().and_then(Value::as_str) {
        slots.entry("child".into()).or_insert_with(|| vec![child_id.to_string()]);
    }
    if component == "Modal" {
        for slot_key in ["trigger", "content"] {
            if let Some(val) = take_prop(obj, &mut props, slot_key) {
                let ids = extract_slot_ids(&val);
                if !ids.is_empty() { slots.entry(slot_key.into()).or_insert(ids); }
            }
        }
    }
    if component == "Tabs" {
        if let Some(tabs) = take_prop(obj, &mut props, "tabs").as_ref().and_then(Value::as_array) {
            let mut titles = Vec::with_capacity(tabs.len());
            for (tab_idx, tab) in tabs.iter().enumerate() {
                if let Some(title) = tab.get("title") { titles.push(title.clone()); }
                if let Some(child_id) = tab.get("child").and_then(Value::as_str) {
                    slots.entry(format!("tab:{tab_idx}")).or_insert_with(|| vec![child_id.to_string()]);
                }
            }
            if !titles.is_empty() && !props.contains_key("tab_titles") {
                props.insert("tab_titles".into(), Value::Array(titles));
            }
        }
    }
    if let Some(ref children_val) = take_prop(obj, &mut props, "children") {
        if let Some(children) = children_val.as_array() {
            if component == "Tabs" {
                for (tab_idx, child_val) in children.iter().enumerate() {
                    let ids = extract_slot_ids(child_val);
                    if !ids.is_empty() { slots.entry(format!("tab:{tab_idx}")).or_insert(ids); }
                }
            }
            slots.entry("children".into()).or_insert_with(|| children.iter().filter_map(|v| v.as_str().map(str::to_string)).collect());
        } else if let Some(tpl_obj) = children_val.as_object() {
            if tpl_obj.get("componentId").and_then(Value::as_str).is_some() && tpl_obj.get("path").and_then(Value::as_str).is_some() {
                props.insert(INTERNAL_TEMPLATE_PROP.into(), children_val.clone());
            } else {
                return Err(format!("component '{id}' template children requires string 'componentId' and 'path'"));
            }
        }
    }

    let mut bindings = BTreeMap::new();
    if let Some(raw_bindings) = obj.get("bindings").and_then(Value::as_object) {
        for (b_name, ptr) in raw_bindings {
            if let Some(s) = ptr.as_str() { bindings.insert(b_name.clone(), s.to_string()); }
        }
    }
    if let Some(bind_val) = take_prop(obj, &mut props, "bind") {
        if let Some(bind_path) = bind_val.as_str().or_else(|| {
            bind_val
                .as_object()
                .and_then(|o| o.get("path"))
                .and_then(Value::as_str)
        }) {
            bindings.entry("value".into()).or_insert_with(|| bind_path.to_string());
        }
    }
    if let Some(path) = props.get("value").and_then(Value::as_object).filter(|o| o.len() == 1).and_then(|o| o.get("path").and_then(Value::as_str)) {
        bindings.entry("value".into()).or_insert_with(|| path.to_string());
    }

    let mut actions = BTreeMap::new();
    if let Some(raw_actions) = obj.get("actions").and_then(Value::as_object) {
        for (a_name, a_val) in raw_actions {
            if let Ok(a_ref) = serde_json::from_value::<UiActionRef>(a_val.clone()) {
                actions.insert(a_name.clone(), a_ref);
            } else if let Some(action_id) = a_val.as_str() {
                actions.insert(a_name.clone(), UiActionRef { instance_id: id.clone(), action_id: action_id.to_string() });
            }
        }
    }
    let action_id_val = take_prop(obj, &mut props, "action_id");
    let action_val = take_prop(obj, &mut props, "action")
        .or_else(|| take_prop(obj, &mut props, "onClick"))
        .or_else(|| take_prop(obj, &mut props, "onPress"))
        .or_else(|| take_prop(obj, &mut props, "onSubmit"));
    if let Some(action_id) = action_id_val.as_ref().or(action_val.as_ref()).and_then(Value::as_str) {
        actions.entry("action".into()).or_insert(UiActionRef { instance_id: id.clone(), action_id: action_id.to_string() });
    } else if let Some(action_obj) = action_val.as_ref().and_then(Value::as_object) {
        let action_name = action_obj.get("event").and_then(|e| e.get("name")).and_then(Value::as_str).unwrap_or("action");
        actions.entry("action".into()).or_insert(UiActionRef { instance_id: id.clone(), action_id: action_name.to_string() });
        props.insert(INTERNAL_ACTION_EVENT_PROP.into(), Value::Object(action_obj.clone()));
    }
    if component == "Button" && actions.is_empty() {
        actions.insert("action".into(), UiActionRef { instance_id: id.clone(), action_id: id.clone() });
    }
    strip_value_input_actions(&component, &mut actions, &mut props);

    Ok(UiNodeSnapshot {
        instance_id: id.clone(),
        component_id: map_str(obj, &["component_id"]).unwrap_or(&id).to_string(),
        component, props, slots, bindings, actions, validation_errors: Vec::new(),
    })
}

pub fn build_nodes_from_spec(raw: &Value) -> Result<(Option<String>, BTreeMap<String, UiNodeSnapshot>), String> {
    let effective = raw.get("updateComponents").unwrap_or(raw);
    let mut nodes = BTreeMap::new();
    let explicit_root = Args(effective).str_any(&["root_instance_id", "root_id", "root"]).map(ToString::to_string);
    let mut first_id: Option<String> = None;

    if let Some(arr) = effective.get("components").and_then(Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            let obj = item.as_object().ok_or_else(|| format!("component[{idx}] must be an object"))?;
            let node = parse_component_object(idx, obj)?;
            if first_id.is_none() { first_id = Some(node.instance_id.clone()); }
            nodes.insert(node.instance_id.clone(), node);
        }
    } else if let Some(map) = effective.get("nodes").and_then(Value::as_object) {
        for (id, node_val) in map {
            let mut node: UiNodeSnapshot = serde_json::from_value(node_val.clone()).map_err(|e| format!("invalid node '{id}': {e}"))?;
            node.component = normalize_component_name(&node.component);
            validate_supported_component(&node.component)?;
            if node.instance_id.is_empty() { node.instance_id = id.clone(); }
            strip_value_input_actions(&node.component, &mut node.actions, &mut node.props);
            if first_id.is_none() { first_id = Some(node.instance_id.clone()); }
            nodes.insert(node.instance_id.clone(), node);
        }
    } else {
        return Err("missing 'components' array or 'nodes' map".into());
    }

    let root = explicit_root.or_else(|| nodes.contains_key("root").then(|| "root".to_string())).or(first_id);
    if let Some(ref r) = root {
        if !nodes.contains_key(r) { return Err(format!("root component '{r}' not found in components")); }
    }
    validate_component_graph(&nodes)?;
    Ok((root, nodes))
}

/// Automatically bind interactive input components (`TextField`, `Slider`, `ChoicePicker`,
/// `CheckBox`, `DateTimeInput`) when the LLM omitted explicit `bindings["value"]` / `value: {"path": ...}`
/// so controls are never rendered permanently disabled. Matches existing `data_model` keys first
/// (exact -> case-insensitive -> unique prefix like `dest` -> `destination`), falling back to `/<id>`,
/// and seeds missing `data_model` entries from literal component defaults (e.g. `TextField.text`).
fn auto_bind_unbound_input_nodes(raw_nodes: &mut BTreeMap<String, UiNodeSnapshot>, data_model: &mut Value) {
    if !data_model.is_object() { *data_model = json!({}); }
    let mut claimed: BTreeSet<String> = raw_nodes.values().flat_map(|n| n.bindings.values().cloned()).collect();
    let template_children: BTreeSet<String> = raw_nodes.values()
        .filter_map(|n| n.props.get(INTERNAL_TEMPLATE_PROP)?.get("componentId")?.as_str().map(str::to_string))
        .collect();
    let model_keys: Vec<String> = data_model.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();

    for node in raw_nodes.values_mut() {
        if !is_value_input_component(&node.component) || node.bindings.contains_key("value") || template_children.contains(&node.component_id) {
            continue;
        }
        let cid = node.component_id.as_str();
        let cid_lc = cid.to_ascii_lowercase();
        let unclaimed = |k: &&String| !claimed.contains(&format!("/{k}"));
        let matched_key = model_keys.iter().find(|k| k.as_str() == cid && unclaimed(k))
            .or_else(|| model_keys.iter().find(|k| k.to_ascii_lowercase() == cid_lc && unclaimed(k)))
            .or_else(|| {
                let hits: Vec<&String> = model_keys.iter().filter(|k| {
                    let klc = k.to_ascii_lowercase();
                    (klc.starts_with(&cid_lc) || cid_lc.starts_with(&klc)) && unclaimed(k)
                }).collect();
                (hits.len() == 1).then(|| hits[0])
            })
            .cloned()
            .unwrap_or_else(|| cid.to_string());

        let ptr = format!("/{matched_key}");
        claimed.insert(ptr.clone());
        node.bindings.insert("value".into(), ptr);

        if let Some(obj) = data_model.as_object_mut().filter(|o| !o.contains_key(&matched_key)) {
            let p = &node.props;
            let seed = match node.component.as_str() {
                "TextField" => p.get("text").or_else(|| p.get("value")).or_else(|| p.get("defaultValue")).filter(|v| v.is_string()).cloned().unwrap_or_else(|| json!("")),
                "Slider" => p.get("value").or_else(|| p.get("defaultValue")).or_else(|| p.get("min")).filter(|v| v.is_number()).cloned().unwrap_or_else(|| json!(0)),
                "CheckBox" => p.get("checked").or_else(|| p.get("value")).filter(|v| v.is_boolean()).cloned().unwrap_or(Value::Bool(false)),
                "ChoicePicker" => match p.get("value").or_else(|| p.get("defaultValue")) {
                    Some(Value::Array(arr)) => Value::Array(arr.clone()),
                    Some(Value::String(s)) if !s.is_empty() => Value::Array(vec![Value::String(s.clone())]),
                    _ => Value::Array(Vec::new()),
                },
                "DateTimeInput" => p.get("value").filter(|v| v.is_string()).cloned().unwrap_or_else(|| json!("")),
                _ => Value::Null,
            };
            if !seed.is_null() { obj.insert(matched_key, seed); }
        }
    }
}

impl StoredUiSurface {
    fn source_nodes(&self) -> &BTreeMap<String, UiNodeSnapshot> {
        if self.base_nodes.is_empty() { &self.current.nodes } else { &self.base_nodes }
    }

    fn source_root(&self) -> Option<&str> {
        self.base_root_id.as_deref().or(self.current.root_instance_id.as_deref())
    }

    fn record_revision(&mut self, rev: u64, snap: &UiSnapshot) {
        push_revision(&mut self.revisions, &mut self.live_revisions, rev, snap);
    }
}

fn load_surface_record(store: &Store, conversation_id: &str, surface_id: &str) -> Result<(String, Option<StoredUiSurface>), String> {
    let key = surface_storage_key(conversation_id, surface_id);
    let rec = store.get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key).map_err(|e| e.to_string())?;
    Ok((key, rec))
}

fn load_active_surface(
    store: &Store, identity: &UiSurfaceIdentity, expected_rev: u64, deleted_err: &str, check_owner: bool,
) -> Result<(String, StoredUiSurface), String> {
    let (key, stored_opt) = load_surface_record(store, &identity.owner.conversation_id, &identity.surface_id)?;
    let stored = stored_opt.ok_or_else(|| "UI surface not found".to_string())?;
    if check_owner && stored.current.identity.owner != identity.owner { return Err("UI surface owner mismatch".into()); }
    if stored.current.phase == "deleted" { return Err(deleted_err.into()); }
    if stored.current.identity.generation != identity.generation {
        return Err(format!("generation conflict: expected {}, actual {}", identity.generation, stored.current.identity.generation));
    }
    if stored.current.revision != expected_rev {
        return Err(format!("revision conflict: expected {}, actual {}", expected_rev, stored.current.revision));
    }
    Ok((key, stored))
}

fn push_revision(
    revisions: &mut BTreeMap<u64, UiSnapshot>,
    live_revisions: &mut BTreeMap<u64, UiSnapshot>,
    revision: u64,
    snapshot: &UiSnapshot,
) {
    revisions.insert(revision, to_read_only_snapshot(snapshot));
    trim_revisions(revisions);
    live_revisions.insert(revision, snapshot.clone());
    trim_revisions(live_revisions);
}

pub fn upsert_ui_surface(
    store: &Store, owner: UiSurfaceOwner, surface_id: &str, summary: &str,
    root_instance_id: Option<String>, raw_nodes: BTreeMap<String, UiNodeSnapshot>, data_model: Value,
) -> Result<UiSnapshot, String> {
    upsert_ui_surface_with_options(store, owner, surface_id, summary, root_instance_id, raw_nodes, data_model, false)
}

#[allow(clippy::too_many_arguments)]
pub fn upsert_ui_surface_with_options(
    store: &Store, owner: UiSurfaceOwner, surface_id: &str, summary: &str,
    root_instance_id: Option<String>, mut raw_nodes: BTreeMap<String, UiNodeSnapshot>,
    mut data_model: Value, send_data_model: bool,
) -> Result<UiSnapshot, String> {
    if summary.len() > MAX_SUMMARY_BYTES {
        return Err(format!("UI surface summary exceeds {} byte budget ({} bytes)", MAX_SUMMARY_BYTES, summary.len()));
    }
    if raw_nodes.len() > MAX_NODES_PER_SURFACE {
        return Err(format!("UI surface exceeds max {} nodes ({} provided)", MAX_NODES_PER_SURFACE, raw_nodes.len()));
    }
    if send_data_model && !data_model.is_object() {
        return Err("sendDataModel requires data_model to be a JSON object".into());
    }

    let (key, existing) = load_surface_record(store, &owner.conversation_id, surface_id)?;
    if existing.as_ref().is_none_or(|prev| prev.current.phase == "deleted") {
        let active_count = list_conversation_surfaces(store, &owner.conversation_id).into_iter().filter(|s| s.phase != "deleted").count();
        if active_count >= MAX_ACTIVE_SURFACES_PER_CONVERSATION {
            return Err(format!("conversation '{}' already has the maximum {} active UI surfaces", owner.conversation_id, MAX_ACTIVE_SURFACES_PER_CONVERSATION));
        }
    }

    let (generation, revision, mut revisions, mut live_revisions, same_run_update) = match existing {
        Some(prev) if prev.current.phase == "deleted" => (
            prev.current.identity.generation.saturating_add(1),
            1,
            BTreeMap::new(),
            BTreeMap::new(),
            false,
        ),
        Some(prev) => {
            let same_run = !owner.originating_run_id.is_empty()
                && prev.current.identity.owner.originating_run_id == owner.originating_run_id;
            (
                prev.current.identity.generation,
                prev.current.revision + 1,
                prev.revisions,
                prev.live_revisions,
                same_run,
            )
        }
        None => (1, 1, BTreeMap::new(), BTreeMap::new(), false),
    };

    auto_bind_unbound_input_nodes(&mut raw_nodes, &mut data_model);
    let (projected_root, projected) = project_surface_nodes(root_instance_id.as_deref(), &raw_nodes, &data_model, false)?;
    let snapshot = UiSnapshot {
        identity: UiSurfaceIdentity { owner: owner.clone(), surface_id: surface_id.to_string(), generation },
        revision, catalog_id: DEFAULT_CATALOG_ID.into(), catalog_digest: catalog_digest(),
        phase: "ready".into(), root_instance_id: projected_root, nodes: projected, summary: summary.to_string(),
    };

    let payload_size = serde_json::to_vec(&json!({ "snapshot": &snapshot, "data_model": &data_model })).map_or(0, |v| v.len());
    if payload_size > MAX_SURFACE_PAYLOAD_BYTES {
        return Err(format!("UI surface serialized payload exceeds {} byte budget ({} bytes)", MAX_SURFACE_PAYLOAD_BYTES, payload_size));
    }

    if same_run_update {
        revisions.retain(|_, s| s.identity.owner.originating_run_id != owner.originating_run_id);
        live_revisions.retain(|_, s| s.identity.owner.originating_run_id != owner.originating_run_id);
        while revisions.len() > 1 {
            if let Some(oldest) = revisions.keys().next().copied() {
                revisions.remove(&oldest);
            } else {
                break;
            }
        }
        while live_revisions.len() > 1 {
            if let Some(oldest) = live_revisions.keys().next().copied() {
                live_revisions.remove(&oldest);
            } else {
                break;
            }
        }
    }

    push_revision(&mut revisions, &mut live_revisions, revision, &snapshot);
    let stored = StoredUiSurface {
        storage_key: key.clone(), conversation_id: owner.conversation_id, surface_id: surface_id.to_string(),
        current: snapshot.clone(), data_model, revisions, updated_at_ms: now_ms(),
        base_nodes: raw_nodes, base_root_id: root_instance_id, send_data_model, live_revisions,
    };
    store.put_module_record(KIND_UI_SURFACE, &key, &stored).map_err(|e| e.to_string())?;
    Ok(snapshot)
}

pub fn apply_a2ui_messages(store: &Store, mut owner: UiSurfaceOwner, messages: &[Value]) -> Result<Option<UiSnapshot>, String> {
    if messages.is_empty() { return Err("A2UI messages array must not be empty".into()); }
    struct Batch {
        sid: Option<String>,
        base_nodes: BTreeMap<String, UiNodeSnapshot>,
        root_id: Option<String>,
        data_model: Value,
        send_data_model: bool,
        summary: String,
        deleted: bool,
        loaded: bool,
    }
    impl Batch {
        fn check_sid(&mut self, sid: &str) -> Result<(), String> {
            if let Some(existing) = self.sid.as_deref() {
                if existing != sid { return Err(format!("mixed surfaceId in single A2UI messages batch: '{existing}' vs '{sid}'")); }
            } else {
                self.sid = Some(sid.to_string());
            }
            Ok(())
        }
        fn resolve_sid(&mut self, map: &Map<String, Value>, op: &str) -> Result<String, String> {
            let sid = map_str(map, &["surfaceId", "surface_id"]).map(str::to_string).or_else(|| self.sid.clone())
                .ok_or_else(|| format!("{op} missing 'surfaceId'"))?;
            self.check_sid(&sid)?;
            Ok(sid)
        }
        fn load_existing(&mut self, store: &Store, conv_id: &str, sid: &str) -> Result<(), String> {
            if self.loaded { return Ok(()); }
            if let Some(prev) = load_surface_record(store, conv_id, sid)?.1 {
                self.base_nodes = if prev.base_nodes.is_empty() { prev.current.nodes } else { prev.base_nodes };
                self.root_id = prev.base_root_id.or(prev.current.root_instance_id);
                self.data_model = prev.data_model;
                self.send_data_model = prev.send_data_model;
                self.summary = prev.current.summary;
            }
            self.loaded = true;
            Ok(())
        }
    }
    let mut b = Batch {
        sid: None, base_nodes: BTreeMap::new(), root_id: None, data_model: json!({}),
        send_data_model: false, summary: "Interactive UI Surface".into(), deleted: false, loaded: false,
    };

    for msg in messages {
        let raw_obj = msg.as_object().ok_or_else(|| "each A2UI message must be a JSON object".to_string())?;
        let normalized = normalize_a2ui_message_envelope(raw_obj);
        let obj = normalized.as_ref().unwrap_or(raw_obj);
        if let Some(create) = obj.get("createSurface").and_then(Value::as_object) {
            let sid = map_str(create, &["surfaceId", "surface_id"]).filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "createSurface missing non-empty 'surfaceId'".to_string())?;
            b.check_sid(sid)?;
            b.send_data_model = create.get("sendDataModel").or_else(|| create.get("send_data_model")).and_then(Value::as_bool).unwrap_or(false);
            if let Some(s) = map_str(create, &["summary"]) { b.summary = s.to_string(); }
            b.base_nodes.clear();
            b.root_id = None;
            b.data_model = json!({});
            b.deleted = false;
            b.loaded = true;
        } else if let Some(update) = obj.get("updateComponents").and_then(Value::as_object) {
            let sid = b.resolve_sid(update, "updateComponents")?;
            b.load_existing(store, &owner.conversation_id, &sid)?;
            let explicit_root = map_str(update, &["root_instance_id", "root_id", "root"]).is_some();
            let (parsed_root, parsed_nodes) = build_nodes_from_spec(&Value::Object(update.clone()))?;
            let has_root = parsed_nodes.contains_key("root");
            b.base_nodes.extend(parsed_nodes);
            if explicit_root || has_root || b.root_id.is_none() { b.root_id = parsed_root.or(b.root_id); }
            validate_component_graph(&b.base_nodes)?;
        } else if let Some(dm) = obj.get("updateDataModel").and_then(Value::as_object) {
            let sid = b.resolve_sid(dm, "updateDataModel")?;
            b.load_existing(store, &owner.conversation_id, &sid)?;
            let path = map_str(dm, &["path"]).unwrap_or("/");
            if let Some(val) = dm.get("value") {
                json_pointer_set(&mut b.data_model, path, val.clone());
            } else if let Some(val) = dm.get("data").or_else(|| dm.get("data_model")).or_else(|| dm.get("dataModel")) {
                if path == "/" && b.data_model.is_object() && val.is_object() {
                    b.data_model.as_object_mut().unwrap().extend(val.as_object().unwrap().clone());
                } else {
                    json_pointer_set(&mut b.data_model, path, val.clone());
                }
            } else {
                json_pointer_delete(&mut b.data_model, path);
            }
        } else if let Some(del) = obj.get("deleteSurface").and_then(Value::as_object) {
            let _ = b.resolve_sid(del, "deleteSurface")?;
            b.deleted = true;
        } else {
            return Err("unsupported A2UI message envelope: use an operation key (createSurface, updateComponents, updateDataModel, deleteSurface), e.g. {\"updateDataModel\":{\"surfaceId\":\"form\",\"path\":\"/days\",\"value\":5}}".into());
        }
    }

    let sid = b.sid.ok_or_else(|| "A2UI messages did not identify a surfaceId".to_string())?;
    owner.part_id = format!("part-{sid}");
    if b.deleted { return delete_ui_surface(store, &owner.conversation_id, &sid); }
    Ok(Some(upsert_ui_surface_with_options(store, owner, &sid, &b.summary, b.root_id, b.base_nodes, b.data_model, b.send_data_model)?))
}

pub fn list_conversation_surfaces(store: &Store, conversation_id: &str) -> Vec<UiSnapshot> {
    let prefix = format!("{conversation_id}::");
    store
        .list_module_records_with_prefix::<StoredUiSurface>(KIND_UI_SURFACE, &prefix)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.conversation_id == conversation_id)
        .map(|s| s.current)
        .collect()
}

pub fn read_ui_surface_revision(store: &Store, reference: &UiSurfaceRevisionRef) -> Result<Option<UiSnapshot>, String> {
    let Some(stored) = load_surface_record(store, &reference.identity.owner.conversation_id, &reference.identity.surface_id)?.1
        .filter(|s| s.current.identity.generation == reference.identity.generation) else {
        return Ok(None);
    };
    if let Some(rev) = stored.revisions.get(&reference.revision) {
        return Ok(Some(rev.clone()));
    }
    Ok((stored.current.revision == reference.revision).then(|| to_read_only_snapshot(&stored.current)))
}

pub fn read_ui_surface_changes(store: &Store, identity: &UiSurfaceIdentity, base_revision: Option<u64>) -> Result<Value, String> {
    let Some(stored) = load_surface_record(store, &identity.owner.conversation_id, &identity.surface_id)?.1
        .filter(|s| s.current.identity.generation == identity.generation) else {
        return Ok(json!({ "type": "missing", "kind": "missing", "identity": identity }));
    };
    if base_revision == Some(stored.current.revision) {
        return Ok(json!({ "type": "unchanged", "kind": "unchanged", "identity": stored.current.identity, "revision": stored.current.revision }));
    }
    if let Some(prev) = base_revision.filter(|&r| r < stored.current.revision).and_then(|r| stored.live_revisions.get(&r)) {
        let upserted_nodes: Vec<UiNodeSnapshot> = stored.current.nodes.iter()
            .filter(|(id, node)| prev.nodes.get(*id) != Some(*node)).map(|(_, node)| node.clone()).collect();
        let removed_instance_ids: Vec<String> = prev.nodes.keys()
            .filter(|id| !stored.current.nodes.contains_key(*id)).cloned().collect();
        let changes = UiChangeSet {
            identity: stored.current.identity.clone(), base_revision: prev.revision, revision: stored.current.revision,
            catalog_digest: stored.current.catalog_digest.clone(), phase: stored.current.phase.clone(),
            root_instance_id: stored.current.root_instance_id.clone(), upserted_nodes, removed_instance_ids,
            summary: stored.current.summary.clone(),
        };
        let diff_size = serde_json::to_vec(&changes).map_or(usize::MAX, |v| v.len());
        let snap_size = serde_json::to_vec(&stored.current).map_or(0, |v| v.len());
        if diff_size < snap_size {
            let mut val = serde_json::to_value(&changes).map_err(|e| e.to_string())?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("type".into(), json!("changes"));
                obj.insert("kind".into(), json!("changes"));
                obj.insert("changes".into(), serde_json::to_value(&changes).map_err(|e| e.to_string())?);
            }
            return Ok(val);
        }
    }
    Ok(json!({ "type": "snapshot", "kind": "snapshot", "snapshot": stored.current }))
}

pub fn preview_ui_surface(store: &Store, input: &UiDraftPreviewInput) -> Result<UiDraftPreview, String> {
    let (_, stored) = load_active_surface(store, &input.identity, input.expected_surface_revision, "cannot preview a deleted UI surface", false)?;
    let mut draft_model = stored.data_model.clone();
    apply_edits_to_model(&stored.current.nodes, &mut draft_model, &input.edits)?;
    let (projected_root, projected_nodes) = project_surface_nodes(stored.source_root(), stored.source_nodes(), &draft_model, false)?;
    let mut snapshot = stored.current.clone();
    snapshot.root_instance_id = projected_root;
    snapshot.nodes = projected_nodes;
    Ok(UiDraftPreview { identity: stored.current.identity, base_revision: stored.current.revision, draft_generation: input.draft_generation, snapshot })
}

pub fn commit_ui_interaction(
    store: &Store,
    interaction: &UiInteraction,
) -> Result<CommittedInteraction, String> {
    commit_ui_submission(store, interaction, None)
}

/// A queued action and the surface revision it refers to must become visible together.
pub fn commit_ui_submission(
    store: &Store, interaction: &UiInteraction, queue: Option<(&str, &str)>,
) -> Result<CommittedInteraction, String> {
    let interaction_bytes = serde_json::to_vec(interaction).map_or(0, |v| v.len());
    if interaction_bytes > MAX_INTERACTION_PAYLOAD_BYTES {
        return Err(format!("UI interaction payload exceeds {} byte budget ({} bytes)", MAX_INTERACTION_PAYLOAD_BYTES, interaction_bytes));
    }

    let (key, mut stored) = load_active_surface(store, &interaction.identity, interaction.expected_surface_revision, "cannot interact with a deleted UI surface", true)?;
    let mut next_model = stored.data_model.clone();
    apply_edits_to_model(&stored.current.nodes, &mut next_model, &interaction.edits)?;
    if stored.send_data_model && !next_model.is_object() {
        return Err("sendDataModel requires data_model to remain a JSON object".into());
    }

    let (projected_root, projected_nodes) = project_surface_nodes(stored.source_root(), stored.source_nodes(), &next_model, false)?;
    let source_nodes = stored.source_nodes();
    let all_errors: Vec<String> = projected_nodes
        .values()
        .filter(|n| {
            is_value_input_component(&n.component)
                || source_nodes
                    .get(&n.component_id)
                    .is_some_and(|src| src.props.contains_key(INTERNAL_CHECKS_PROP))
        })
        .flat_map(|n| n.validation_errors.iter().cloned())
        .collect();
    if !all_errors.is_empty() && interaction.action.is_some() {
        return Err(format!("validation failed: {}", all_errors.join("; ")));
    }

    let action_id = interaction.action.as_ref().map(|a| a.action_id.clone());
    if let Some(ref act) = interaction.action {
        let target_node = projected_nodes.get(&act.instance_id)
            .ok_or_else(|| format!("action '{}' not found on node '{}'", act.action_id, act.instance_id))?;
        if target_node.props.get("disabled") == Some(&Value::Bool(true)) {
            return Err(format!("UI node '{}' is disabled", act.instance_id));
        }
        if !target_node.actions.values().any(|a| a.action_id == act.action_id) {
            return Err(format!("action '{}' not found on node '{}'", act.action_id, act.instance_id));
        }
    }

    let next_rev = stored.current.revision + 1;
    stored.current.revision = next_rev;
    stored.current.root_instance_id = projected_root;
    stored.current.nodes = projected_nodes;
    stored.data_model = next_model.clone();
    let snap_for_rev = stored.current.clone();
    stored.record_revision(next_rev, &snap_for_rev);
    stored.updated_at_ms = now_ms();
    let a2ui_client_data_model = (stored.send_data_model && action_id.is_some()).then(|| json!({
        "version": "v0.9", "surfaces": { stored.surface_id.clone(): next_model.clone() }
    }));

    let submission_text = interaction.action.as_ref().map(|action| {
        let nodes = &stored.current.nodes;
        fn non_empty_str(v: &Value) -> Option<&str> {
            v.as_str().map(str::trim).filter(|s| !s.is_empty())
        }
        if let Some(custom_msg) = nodes.get(&action.instance_id).and_then(|node| {
            node.props
                .get("message")
                .and_then(non_empty_str)
                .or_else(|| node.props.get("prompt").and_then(non_empty_str))
                .or_else(|| {
                    node.props.get("payload").and_then(|p| {
                        p.get("text")
                            .and_then(non_empty_str)
                            .or_else(|| p.get("message").and_then(non_empty_str))
                    })
                })
        }) {
            return custom_msg.to_owned();
        }
        let caption = nodes[&action.instance_id].slots.get("child").into_iter().flatten()
            .filter_map(|id| nodes.get(id)?.props.get("text")?.as_str()).next().unwrap_or(&action.action_id);
        let mut lines = vec![caption.to_owned()];
        if stored.send_data_model {
            for (key, value) in next_model.as_object().into_iter().flatten() {
                if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) { continue; }
                let path = format!("/{}", key.replace('~', "~0").replace('/', "~1"));
                let label = nodes.values().find(|n| n.bindings.get("value") == Some(&path))
                    .and_then(|n| n.props.get("label")?.as_str()).unwrap_or(key);
                let display = match value {
                    Value::String(text) if !text.is_empty() => text.clone(),
                    Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_string) =>
                        items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                    value => value.to_string(),
                };
                lines.push(format!("{label}: {display}"));
            }
        }
        lines.join("\n")
    });
    let summary = submission_text.clone().unwrap_or_else(|| stored.current.summary.clone());
    store.with_write_tx(|tx| {
        let current = tx.get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key)?;
        if !current.is_some_and(|s| s.current.identity == interaction.identity && s.current.revision == interaction.expected_surface_revision) {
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
            let item = json!({"type":"ui_action","id":message_id,"action":{"action_id":action_id,"summary":text,"surface":{"identity":interaction.identity,"revision":next_rev}}});
            let payload = json!({"type":"submission","submission":{"type":"user_input","submission_id":command_id,"items":[item]}});
            fifo.push(json!({"session_id":interaction.identity.owner.conversation_id,"kind":"user_input","command_id":command_id,"user_message_id":message_id,"submission_text":text,"payload_json":payload.to_string()}));
            tx.set_kv(queue_key, &entries)?;
        }
        Ok(())
    }).map_err(|e| e.to_string())?;
    Ok(CommittedInteraction { submission_text, snapshot: stored.current, data_model: next_model, action_id, summary, a2ui_client_data_model })
}

pub fn delete_ui_surface(store: &Store, conversation_id: &str, surface_id: &str) -> Result<Option<UiSnapshot>, String> {
    let (key, Some(mut stored)) = load_surface_record(store, conversation_id, surface_id)? else { return Ok(None); };
    stored.current.revision += 1;
    stored.current.phase = "deleted".into();
    stored.current.root_instance_id = None;
    stored.current.nodes.clear();
    stored.base_nodes.clear();
    stored.base_root_id = None;
    let del_snap = stored.current.clone();
    stored.record_revision(del_snap.revision, &del_snap);
    stored.updated_at_ms = now_ms();
    store.put_module_record(KIND_UI_SURFACE, &key, &stored).map_err(|e| e.to_string())?;
    Ok(Some(stored.current))
}

/// Render or update an A2UI surface directly from a compiled JSON spec
/// (`surface_id`, `summary`, `root_id`, `components`, `data_model`, or v0.9.1 `messages` envelopes).
pub fn render_ui_surface_for_owner(
    store: &Store,
    mut owner: UiSurfaceOwner,
    args: &Value,
) -> Result<Option<UiSnapshot>, String> {
    if let Some(msgs) = args.get("messages").and_then(Value::as_array) {
        return apply_a2ui_messages(store, owner, msgs);
    }
    if A2UI_ENVELOPE_OPS.iter().any(|op| args.get(*op).is_some()) {
        return apply_a2ui_messages(store, owner, std::slice::from_ref(args));
    }
    let a = Args(args);
    let surface_id = a
        .str_any_trimmed(&["surface_id", "surfaceId", "id"])
        .map(str::to_string)
        .unwrap_or_else(|| format!("surface-{}", &new_id()[..8]));
    owner.part_id = format!("part-{surface_id}");
    let summary = a.str_or("summary", "Interactive UI Surface");
    let data_model = args
        .get("data_model")
        .or_else(|| args.get("dataModel"))
        .or_else(|| args.get("data"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let send_data_model = a.bool_any(&["sendDataModel", "send_data_model"], false);
    let (root_id, nodes) = build_nodes_from_spec(args)?;
    let snapshot = upsert_ui_surface_with_options(
        store,
        owner,
        &surface_id,
        summary,
        root_id,
        nodes,
        data_model,
        send_data_model,
    )?;
    Ok(Some(snapshot))
}
