// SPDX-License-Identifier: AGPL-3.0-only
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
/// What a click or a change sets, as `{ path, value, when?, live? }`.
const INTERNAL_SET_PROP: &str = "__a2ui_set";

/// Children that are there only under a condition (`when`) or once for every item (`each`).
/// It is never shown itself, so clients do not know it.
pub const GROUP: &str = "Group";
/// Data of the source that never changes. It is kept beside the state and never sent to the model.
pub const CONSTANTS_KEY: &str = "$const";
/// The value a control passes to its handler.
const EVENT_NAME: &str = "$event";

pub const SUPPORTED_COMPONENTS: &[&str] = &[
    "Text", "Row", "Column", "List", "Card", "Tabs", "Modal", "Divider",
    "Button", "TextField", "CheckBox", "ChoicePicker", "Slider", "DateTimeInput", "Icon", "Image",
    "Table", "Chart", "Metric", "Badge", "Progress", "Accordion", "Callout",
];

pub const SUPPORTED_PURE_FUNCTIONS: &[&str] = &[
    "required", "regex", "length", "numeric", "email", "and", "or", "not",
    "formatString", "formatNumber", "formatCurrency", "formatDate", "pluralize",
    "add", "sub", "mul", "div", "round", "floor", "ceil", "abs", "min", "max", "clamp", "percent",
    "sum", "avg", "count",
    "eq", "ne", "gt", "gte", "lt", "lte", "if", "concat",
    "andThen", "coalesce", "mod", "pow", "sqrt", "trunc", "sign", "number",
    "get", "range", "list", "merge", "entry", "keys", "values", "entries", "isList",
    "map", "filter", "find", "findIndex", "some", "every", "reduce", "sort",
    "slice", "reverse", "includes", "indexOf", "startsWith", "endsWith",
    "upper", "lower", "trim", "split", "replace", "padStart", "repeat",
];

const A2UI_ENVELOPE_OPS: [&str; 4] = [
    "createSurface", "updateComponents", "updateDataModel", "deleteSurface",
];

pub fn catalog_digest() -> String {
    sha256_hex(format!("{DEFAULT_CATALOG_ID}:{}", SUPPORTED_COMPONENTS.join(",")).as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaceOwner {
    pub authority_id: String, pub conversation_id: String, pub participant_id: String,
    pub context_id: String, pub originating_run_id: String, pub message_id: String, pub part_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaceIdentity { pub owner: UiSurfaceOwner, pub surface_id: String, pub generation: u64 }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiActionRef {
    pub instance_id: String, pub action_id: String,
    /// It only changes the state of the surface. Nothing is sent to the model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub local: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRule { pub condition: Value, pub message: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNodeSnapshot {
    pub instance_id: String, pub component_id: String, pub component: String,
    pub props: Map<String, Value>, pub slots: BTreeMap<String, Vec<String>>,
    pub bindings: BTreeMap<String, String>, pub actions: BTreeMap<String, UiActionRef>, pub validation_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub identity: UiSurfaceIdentity, pub revision: u64, pub catalog_id: String, pub catalog_digest: String,
    pub phase: String, pub root_instance_id: Option<String>, pub nodes: BTreeMap<String, UiNodeSnapshot>, pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiChangeSet {
    pub identity: UiSurfaceIdentity, pub base_revision: u64, pub revision: u64, pub catalog_digest: String,
    pub phase: String, pub root_instance_id: Option<String>, pub upserted_nodes: Vec<UiNodeSnapshot>,
    pub removed_instance_ids: Vec<String>, pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiEdit {
    Set { instance_id: String, binding: String, value: Value },
    Delete { instance_id: String, binding: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiInteraction {
    pub identity: UiSurfaceIdentity, pub expected_surface_revision: u64,
    #[serde(default)] pub edits: Vec<UiEdit>, pub action: Option<UiActionRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiDraftPreviewInput {
    pub identity: UiSurfaceIdentity, pub expected_surface_revision: u64,
    #[serde(default)] pub edits: Vec<UiEdit>, pub draft_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiDraftPreview {
    pub identity: UiSurfaceIdentity, pub base_revision: u64, pub draft_generation: u64, pub snapshot: UiSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSurfaceRevisionRef { pub identity: UiSurfaceIdentity, pub revision: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredUiSurface {
    pub storage_key: String, pub conversation_id: String, pub surface_id: String,
    pub current: UiSnapshot, pub data_model: Value, pub revisions: BTreeMap<u64, UiSnapshot>, pub updated_at_ms: i64,
    #[serde(default)] pub base_nodes: BTreeMap<String, UiNodeSnapshot>,
    #[serde(default)] pub base_root_id: Option<String>,
    #[serde(default)] pub send_data_model: bool,
    #[serde(default)] pub live_revisions: BTreeMap<u64, UiSnapshot>,
    /// State the person changed while the reply was still arriving. Its next part does not reset it.
    #[serde(default)] pub kept: BTreeSet<String>,
    /// The revision of the last local click. The next one replaces it in the history.
    #[serde(default)] pub local_revision: Option<u64>,
    /// The addresses that the reply wrote in full. Only these are loaded as pictures.
    #[serde(default)] pub pictures: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommittedInteraction {
    #[serde(default, skip_serializing_if = "Option::is_none")] pub submission_text: Option<String>,
    pub snapshot: UiSnapshot, pub data_model: Value, pub action_id: Option<String>, pub summary: String,
    #[serde(rename = "a2uiClientDataModel", default, skip_serializing_if = "Option::is_none")]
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

/// What the model gets of a click: the message, and what the person has filled in. The chat shows only the message.
pub fn model_prompt(text: &str, action: &Value) -> String {
    if action.is_null() { text.to_owned() } else { format!("{text}\n\n[UI Action Context]\n{action}") }
}

/// A click that waits in the queue, as the message in the chat and as the prompt of the model.
pub fn queued_ui_action(store: &Store, key: &str, id: &str) -> Result<(String, String), String> {
    let queue = store.get_kv(key).map_err(|e| e.to_string())?;
    queue.as_ref().and_then(|q| q.get(0))
        .filter(|entry| entry["kind"] == "user_input" && entry["command_id"] == id)
        .and_then(|entry| Some((entry["submission_text"].as_str().filter(|text| !text.is_empty())?, &entry["model_action"])))
        .map(|(text, action)| (text.to_owned(), model_prompt(text, action)))
        .ok_or_else(|| "queued action mismatch".to_owned())
}

/// Remove only the FIFO head in the same transaction as admission or cancellation. Returns the prompt of the model.
pub fn consume_ui_action(
    tx: &nola_store::StoreTx<'_>, key: &str, id: &str, text: Option<&str>,
) -> Result<String, nola_store::StoreError> {
    let mut queue = tx.get_kv(key)?.unwrap_or(Value::Null);
    let entries = queue.as_array_mut().ok_or_else(|| nola_store::StoreError::Other("queued action missing".into()))?;
    if !entries.first().is_some_and(|h| h["command_id"] == id && h["kind"] == "user_input"
        && h["user_message_id"] == format!("ui:{id}:user")
        && text.is_none_or(|value| h["submission_text"] == value)) {
        return Err(nola_store::StoreError::Other("queued action mismatch".into()));
    }
    let head = entries.remove(0);
    tx.set_kv(key, &queue)?;
    Ok(model_prompt(head["submission_text"].as_str().unwrap_or_default(), &head["model_action"]))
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

/// A name that exists only inside a list: the item or its index.
#[derive(Clone)]
struct Local { name: String, value: Rc<Value>, pointer: Option<String> }

/// Where a node is: the item of a `List` template and the items of the groups around it.
#[derive(Clone, Default)]
struct Scope { base: String, locals: Vec<Local> }

impl Scope {
    /// Absolute place of a path in the data. `None`: the item was computed and has no place of its own.
    fn pointer(&self, path: &str) -> Option<String> {
        let Some(local) = path.strip_prefix('@') else { return Some(absolute_pointer(&self.base, path)) };
        let (name, rest) = local.split_once('/').unwrap_or((local, ""));
        let base = self.locals.iter().rev().find(|l| l.name == name)?.pointer.clone()?;
        Some(if rest.is_empty() { base } else { format!("{base}/{rest}") })
    }

    fn with(&self, name: &str, value: Value, pointer: Option<String>) -> Self {
        let mut inner = self.clone();
        inner.locals.push(Local { name: name.to_string(), value: Rc::new(value), pointer });
        inner
    }
}

/// Pure-function expression & check evaluator with a shared 10,000-operation budget.
pub struct PureEvaluator<'a> { data: &'a Value, remaining: Rc<Cell<usize>>, locals: Vec<Local> }

impl<'a> PureEvaluator<'a> {
    pub fn new(data: &'a Value) -> Self { Self::with_budget(data, Rc::new(Cell::new(MAX_EVAL_OPS))) }
    pub fn with_budget(data: &'a Value, remaining: Rc<Cell<usize>>) -> Self { Self { data, remaining, locals: Vec::new() } }
    fn in_scope(data: &'a Value, remaining: &Rc<Cell<usize>>, scope: &Scope) -> Self {
        Self { data, remaining: Rc::clone(remaining), locals: scope.locals.clone() }
    }
    pub fn resolve(&mut self, value: &Value, scope: &str) -> Result<Value, String> { self.resolve_at(value, scope, 0) }

    fn consume_op(&self) -> Result<(), String> {
        let left = self.remaining.get();
        if left == 0 { return Err(format!("expression evaluation exceeded {MAX_EVAL_OPS}-operation budget")); }
        self.remaining.set(left - 1);
        Ok(())
    }

    fn lookup(&self, path: &str, scope: &str) -> Value {
        let found = match path.strip_prefix('@') {
            Some(local) => {
                let (name, rest) = local.split_once('/').unwrap_or((local, ""));
                self.locals.iter().rev().find(|l| l.name == name).and_then(|l| json_pointer_get(&l.value, rest))
            }
            None => json_pointer_get(self.data, &absolute_pointer(scope, path)),
        };
        found.cloned().unwrap_or(Value::Null)
    }

    fn resolve_at(&mut self, value: &Value, scope: &str, depth: usize) -> Result<Value, String> {
        self.consume_op()?;
        if depth > 2 * MAX_COMPONENT_DEPTH {
            return Err(format!("expression evaluation exceeded max depth of {}", 2 * MAX_COMPONENT_DEPTH));
        }
        match value {
            Value::Object(obj) if obj.len() == 1 && obj.contains_key("path") => {
                Ok(self.lookup(obj["path"].as_str().ok_or_else(|| "binding path must be a string".to_string())?, scope))
            }
            Value::Object(obj) if obj.contains_key("call") => {
                let name = obj["call"].as_str().ok_or_else(|| "'call' function name must be a string".to_string())?;
                if !SUPPORTED_PURE_FUNCTIONS.contains(&name) { return Err(format!("unsupported pure function '{name}'")); }
                let empty = Map::new();
                let raw_args = obj.get("args").and_then(Value::as_object).unwrap_or(&empty);
                if name == "if" {
                    let cond_val = self.resolve_at(map_val(raw_args, &["cond", "condition", "a"]), scope, depth + 1)?;
                    let branch_raw = if is_truthy(&cond_val) { map_val(raw_args, &["then", "b"]) } else { map_val(raw_args, &["else", "otherwise", "c"]) };
                    return self.resolve_at(branch_raw, scope, depth + 1);
                }
                if raw_args.contains_key("body") || name == "sort" { return self.resolve_list_call(name, raw_args, scope, depth); }
                let mut resolved_args = Map::new();
                for (k, v) in raw_args { resolved_args.insert(k.clone(), self.resolve_at(v, scope, depth + 1)?); }
                evaluate_pure_function(name, &resolved_args, self.data, scope)
            }
            Value::Object(obj) => {
                let mut out = Map::new();
                for (k, v) in obj { out.insert(k.clone(), self.resolve_at(v, scope, depth + 1)?); }
                Ok(Value::Object(out))
            }
            Value::Array(items) => items.iter().map(|i| self.resolve_at(i, scope, depth + 1)).collect::<Result<Vec<_>, _>>().map(Value::Array),
            _ => Ok(value.clone()),
        }
    }

    /// Evaluates the body of a list function with its parameters in place.
    fn apply(&mut self, body: &Value, names: [(&str, &Value); 3], scope: &str, depth: usize) -> Result<Value, String> {
        let before = self.locals.len();
        self.locals.extend(names.iter().filter(|(name, _)| !name.is_empty())
            .map(|(name, value)| Local { name: (*name).to_string(), value: Rc::new((*value).clone()), pointer: None }));
        let result = self.resolve_at(body, scope, depth + 1);
        self.locals.truncate(before);
        result
    }

    /// `map`, `filter`, `reduce` and the others that take a function.
    fn resolve_list_call(&mut self, name: &str, args: &Map<String, Value>, scope: &str, depth: usize) -> Result<Value, String> {
        let list = match self.resolve_at(map_val(args, &["values"]), scope, depth + 1)? {
            Value::Array(items) => items,
            Value::Null => Vec::new(),
            _ => return Err(format!("{name}() requires a list")),
        };
        let (body, none) = (map_val(args, &["body"]), Value::Null);
        let named = |key: &str| map_str(args, &[key]).unwrap_or("");
        if name == "sort" {
            return self.sort(list, &mut |e, a, b| {
                let order = match args.get("body") {
                    Some(body) => coerce_f64(&e.apply(body, [(named("a"), a), (named("b"), b), ("", &none)], scope, depth)?).unwrap_or(0.0),
                    None => return Ok(compare_values(a, b).is_none_or(|o| o.is_le())),
                };
                Ok(order <= 0.0)
            }).map(Value::Array);
        }
        if name == "reduce" {
            let mut items = list.into_iter().enumerate();
            let mut acc = match args.get("init") {
                Some(init) => self.resolve_at(init, scope, depth + 1)?,
                None => items.next().map_or(Value::Null, |(_, first)| first),
            };
            for (i, item) in items { acc = self.apply(body, [(named("acc"), &acc), (named("as"), &item), (named("index"), &json!(i))], scope, depth)?; }
            return Ok(acc);
        }
        let mut out = Vec::new();
        for (i, item) in list.into_iter().enumerate() {
            let result = self.apply(body, [(named("as"), &item), (named("index"), &json!(i)), ("", &none)], scope, depth)?;
            let holds = is_truthy(&result);
            match name {
                "map" => out.push(result),
                "filter" if holds => out.push(item),
                "find" if holds => return Ok(item),
                "findIndex" if holds => return Ok(json!(i)),
                "some" if holds => return Ok(json!(true)),
                "every" if !holds => return Ok(json!(false)),
                _ => {}
            }
        }
        Ok(match name { "map" | "filter" => Value::Array(out), "findIndex" => json!(-1), "some" => json!(false), "every" => json!(true), _ => Value::Null })
    }

    /// A merge sort: the order comes from the source and may contradict itself, which `sort_by` does not allow.
    #[allow(clippy::type_complexity)]
    fn sort(&mut self, mut items: Vec<Value>, first: &mut dyn FnMut(&mut Self, &Value, &Value) -> Result<bool, String>) -> Result<Vec<Value>, String> {
        if items.len() < 2 { return Ok(items); }
        let right = items.split_off(items.len() / 2);
        let (left, right) = (self.sort(items, first)?, self.sort(right, first)?);
        let mut out = Vec::with_capacity(left.len() + right.len());
        let (mut left, mut right) = (left.into_iter().peekable(), right.into_iter().peekable());
        while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
            self.consume_op()?;
            out.extend(if first(self, a, b)? { left.next() } else { right.next() });
        }
        out.extend(left.chain(right));
        Ok(out)
    }
}

fn bounded_regex(pattern: &str) -> Result<regex::Regex, String> {
    if pattern.len() > 4096 { return Err("regex pattern exceeds 4096-byte limit".into()); }
    regex::RegexBuilder::new(pattern).size_limit(256 * 1024).build().map_err(|e| format!("invalid regex pattern: {e}"))
}

fn is_valid_email(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.len() > 254 || t.chars().any(char::is_whitespace) { return false; }
    let mut parts = t.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    if local.is_empty() || local.len() > 64 || local.starts_with('.') || local.ends_with('.') || local.contains("..") { return false; }
    if domain.len() < 3 || !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") { return false; }
    domain.split('.').all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

pub(crate) fn value_to_display_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn format_number_with_grouping(num: f64, decimals: Option<usize>, grouping: bool) -> String {
    let raw = match decimals {
        Some(d) => format!("{num:.*}", d.min(12)),
        None if num.fract() == 0.0 && num.abs() < 1e15 => format!("{num:.0}"),
        None => format!("{num}"),
    };
    if !grouping { return raw; }
    let (neg, rest) = raw.strip_prefix('-').map_or(("", raw.as_str()), |r| ("-", r));
    let (int_part, frac_part) = rest.split_once('.').map_or((rest, None), |(i, f)| (i, Some(f)));
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 { grouped.push(','); }
        grouped.push(ch);
    }
    let grouped_int: String = grouped.chars().rev().collect();
    frac_part.map_or_else(|| format!("{neg}{grouped_int}"), |f| format!("{neg}{grouped_int}.{f}"))
}

fn is_value_present(val: &Value) -> bool {
    match val {
        Value::Null => false, Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(), Value::Bool(b) => *b, _ => true,
    }
}

fn format_string_placeholder_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\$\{([^}]+)\}|\{([^}]+)\}").expect("valid placeholder regex"))
}

fn push_bounded(out: &mut String, piece: &str) -> Result<(), String> {
    if out.len().saturating_add(piece.len()) > MAX_FORMAT_STRING_BYTES {
        return Err(format!("formatString() output exceeds {MAX_FORMAT_STRING_BYTES}-byte limit"));
    }
    out.push_str(piece);
    Ok(())
}

fn map_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| map.get(*k).and_then(Value::as_str))
}

fn map_val<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> &'a Value {
    keys.iter().find_map(|k| map.get(*k)).unwrap_or(&Value::Null)
}

fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false, Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(), Value::Array(a) => !a.is_empty(), Value::Object(o) => !o.is_empty(),
    }
}

pub(crate) fn coerce_f64(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

pub(crate) fn num_to_json(num: f64) -> Value {
    if !num.is_finite() { return json!(0); }
    if num.fract() == 0.0 && num >= (i64::MIN as f64) && num <= (i64::MAX as f64) { return json!(num as i64); }
    // 0.1 + 0.2 is 0.3 for a person.
    let num = format!("{num:.12e}").parse().unwrap_or(num);
    serde_json::Number::from_f64(num).map(Value::Number).unwrap_or_else(|| json!(0))
}

fn extract_numeric_list(args: &Map<String, Value>, fn_name: &str) -> Result<Vec<f64>, String> {
    let field = map_str(args, &["field", "key"]);
    if let Some(arr) = args.get("values").or_else(|| args.get("items"))
        .or_else(|| args.get("value").filter(|v| v.is_array())).and_then(Value::as_array)
    {
        return Ok(arr.iter().filter_map(|item| {
            let target = match (item, field) { (Value::Object(o), Some(f)) => o.get(f).unwrap_or(&Value::Null), _ => item };
            coerce_f64(target)
        }).collect());
    }
    if let (Some(a), Some(b)) = (args.get("a"), args.get("b")) {
        return Ok(vec![
            coerce_f64(a).ok_or_else(|| format!("{fn_name}() requires numeric 'a'"))?,
            coerce_f64(b).ok_or_else(|| format!("{fn_name}() requires numeric 'b'"))?,
        ]);
    }
    if let Some(v) = args.get("value").and_then(coerce_f64) { return Ok(vec![v]); }
    Err(format!("{fn_name}() requires numeric 'a'/'b' or 'values' array"))
}

fn compare_values(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    if let (Some(na), Some(nb)) = (coerce_f64(a), coerce_f64(b)) { return na.partial_cmp(&nb); }
    match (a, b) {
        (Value::String(sa), Value::String(sb)) => Some(sa.cmp(sb)),
        (Value::Bool(ba), Value::Bool(bb)) => Some(ba.cmp(bb)),
        _ => None,
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    // A picker gives the text of an option, also when its value is the number 3.
    let number = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
    if let (Some(na), Some(nb), true) = (number(a), number(b), a.is_number() || b.is_number()) { return (na - nb).abs() < f64::EPSILON; }
    a == b
}

fn evaluate_pure_function(name: &str, args: &Map<String, Value>, data: &Value, scope: &str) -> Result<Value, String> {
    let value = args.get("value").unwrap_or(&Value::Null);
    match name {
        "required" => Ok(Value::Bool(is_value_present(value))),
        "email" => Ok(Value::Bool(value.as_str().is_some_and(is_valid_email))),
        "not" => Ok(Value::Bool(!is_truthy(value))),
        "regex" => {
            let re = bounded_regex(map_str(args, &["pattern"]).ok_or_else(|| "regex() requires string 'pattern'".to_string())?)?;
            Ok(Value::Bool(value.as_str().is_some_and(|s| re.is_match(s))))
        }
        "length" => {
            let len = match value { Value::String(s) => s.chars().count() as u64, Value::Array(a) => a.len() as u64, _ => return Ok(Value::Bool(false)) };
            Ok(Value::Bool(args.get("min").and_then(Value::as_u64).is_none_or(|m| len >= m) && args.get("max").and_then(Value::as_u64).is_none_or(|m| len <= m)))
        }
        "numeric" => {
            let num = match value { Value::Number(n) => n.as_f64(), Value::String(s) => s.trim().parse::<f64>().ok(), _ => None };
            let Some(n) = num.filter(|v| v.is_finite()) else { return Ok(Value::Bool(false)) };
            Ok(Value::Bool(args.get("min").and_then(Value::as_f64).is_none_or(|m| n >= m) && args.get("max").and_then(Value::as_f64).is_none_or(|m| n <= m)))
        }
        "and" => Ok(Value::Bool(args.get("values").and_then(Value::as_array).ok_or_else(|| "and() requires array 'values'".to_string())?.iter().all(is_truthy))),
        "or" => {
            let vals = args.get("values").and_then(Value::as_array).ok_or_else(|| "or() requires array 'values'".to_string())?;
            if vals.is_empty() { return Ok(Value::Bool(false)); }
            if vals.iter().all(Value::is_boolean) { return Ok(Value::Bool(vals.iter().any(is_truthy))); }
            Ok(vals.iter().find(|v| is_truthy(v)).or_else(|| vals.last()).cloned().unwrap_or(Value::Bool(false)))
        }
        "formatString" => {
            let template = map_str(args, &["template", "value", "format"]).ok_or_else(|| "formatString() requires string 'template' or 'value'".to_string())?;
            let (params_obj, values_arr) = (args.get("params").and_then(Value::as_object), args.get("values").and_then(Value::as_array));
            let (mut out, mut last_end) = (String::with_capacity(template.len().min(MAX_FORMAT_STRING_BYTES)), 0);
            for caps in format_string_placeholder_regex().captures_iter(template) {
                let m = caps.get(0).unwrap();
                push_bounded(&mut out, &template[last_end..m.start()])?;
                if let Some(expr_m) = caps.get(1) {
                    let expr = expr_m.as_str().trim();
                    let repl = args.get(expr).or_else(|| json_pointer_get(data, &absolute_pointer(scope, expr)))
                        .map(value_to_display_string).unwrap_or_default();
                    push_bounded(&mut out, &repl)?;
                } else if let Some(key_m) = caps.get(2) {
                    let key = key_m.as_str();
                    let resolved = params_obj.and_then(|p| p.get(key))
                        .or_else(|| key.parse::<usize>().ok().and_then(|idx| values_arr.and_then(|a| a.get(idx))))
                        .or_else(|| (!matches!(key, "template" | "value" | "format" | "params" | "values")).then(|| args.get(key)).flatten());
                    push_bounded(&mut out, &resolved.map(value_to_display_string).unwrap_or_else(|| m.as_str().to_string()))?;
                }
                last_end = m.end();
            }
            push_bounded(&mut out, &template[last_end..])?;
            Ok(Value::String(out))
        }
        "formatNumber" => {
            if value.is_null() { return Ok(Value::String("—".into())); }
            let num = coerce_f64(value).ok_or_else(|| "formatNumber() requires numeric 'value'".to_string())?;
            let decimals = ["decimals", "maximumFractionDigits"].iter().find_map(|k| args.get(*k).and_then(Value::as_u64)).map(|d| d as usize);
            let grouping = ["grouping", "useGrouping"].iter().find_map(|k| args.get(*k).and_then(Value::as_bool)).unwrap_or(true);
            Ok(Value::String(format_number_with_grouping(num, decimals, grouping)))
        }
        "formatCurrency" => {
            if value.is_null() { return Ok(Value::String("—".into())); }
            let num = coerce_f64(value).ok_or_else(|| "formatCurrency() requires numeric 'value'".to_string())?;
            let code = map_str(args, &["currency"]).unwrap_or("USD").trim().to_ascii_uppercase();
            let decimals = args.get("decimals").and_then(Value::as_u64).map_or(if matches!(code.as_str(), "JPY" | "KRW") { 0 } else { 2 }, |d| d as usize);
            let sym = match code.as_str() { "USD" => "$", "EUR" => "€", "GBP" => "£", "CNY" | "JPY" => "¥", other => other };
            let sign = if num < 0.0 { "-" } else { "" };
            let sep = if sym.len() > 1 && sym.is_ascii() { " " } else { "" };
            Ok(Value::String(format!("{sign}{sym}{sep}{}", format_number_with_grouping(num.abs(), Some(decimals), true))))
        }
        "formatDate" => {
            let dt: DateTime<Utc> = match value {
                Value::String(s) => {
                    let t = s.trim();
                    DateTime::parse_from_rfc3339(t).map(|p| p.with_timezone(&Utc))
                        .or_else(|_| NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").map(|n| n.and_utc()))
                        .or_else(|_| NaiveDate::parse_from_str(t, "%Y-%m-%d").map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc()))
                        .map_err(|_| format!("formatDate() cannot parse '{t}'"))?
                }
                Value::Number(n) => {
                    let raw = n.as_i64().ok_or_else(|| "formatDate() requires integer timestamp".to_string())?;
                    if raw.abs() > 10_000_000_000 { DateTime::<Utc>::from_timestamp_millis(raw) } else { DateTime::<Utc>::from_timestamp(raw, 0) }
                        .ok_or_else(|| "formatDate() timestamp out of range".to_string())?
                }
                _ => return Err("formatDate() requires ISO date string or unix timestamp".into()),
            };
            let formatted = match map_str(args, &["format"]).unwrap_or("medium") {
                "iso" => dt.to_rfc3339(), "short" => dt.format("%Y-%m-%d").to_string(),
                "medium" => dt.format("%b %d, %Y").to_string(), "long" => dt.format("%B %d, %Y %H:%M UTC").to_string(),
                custom => {
                    let mut out = String::new();
                    write!(&mut out, "{}", dt.format(custom)).map_err(|_| format!("formatDate() invalid format string '{custom}'"))?;
                    out
                }
            };
            Ok(Value::String(formatted))
        }
        "pluralize" => {
            let count = ["count", "value"].iter().find_map(|k| args.get(*k).and_then(Value::as_f64))
                .ok_or_else(|| "pluralize() requires numeric 'count' or 'value'".to_string())?;
            let one = map_str(args, &["one"]).ok_or_else(|| "pluralize() requires string 'one'".to_string())?;
            let other = map_str(args, &["other"]).ok_or_else(|| "pluralize() requires string 'other'".to_string())?;
            let chosen = if count == 0.0 { map_str(args, &["zero"]).unwrap_or(other) } else if (count - 1.0).abs() < f64::EPSILON { one } else { other };
            let count_str = if count.fract() == 0.0 { format!("{}", count as i64) } else { count.to_string() };
            Ok(Value::String(chosen.replace("{count}", &count_str).replace('#', &count_str)))
        }
        "add" => {
            if let (Some(a), Some(b)) = (args.get("a"), args.get("b")) {
                if a.is_string() || b.is_string() { return Ok(Value::String(format!("{}{}", value_to_display_string(a), value_to_display_string(b)))); }
            }
            if let Some(arr) = args.get("values").and_then(Value::as_array).filter(|a| a.iter().any(Value::is_string)) {
                return Ok(Value::String(arr.iter().map(value_to_display_string).collect()));
            }
            Ok(num_to_json(extract_numeric_list(args, "add")?.into_iter().sum()))
        }
        "sub" => {
            let mut it = extract_numeric_list(args, "sub")?.into_iter();
            let first = it.next().unwrap_or(0.0);
            Ok(num_to_json(it.fold(first, |acc, x| acc - x)))
        }
        "mul" => {
            let nums = extract_numeric_list(args, "mul")?;
            Ok(if nums.is_empty() { json!(0) } else { num_to_json(nums.into_iter().product()) })
        }
        "div" => {
            let mut it = extract_numeric_list(args, "div")?.into_iter();
            let mut acc = it.next().unwrap_or(0.0);
            for d in it { if d == 0.0 || !d.is_finite() { return Ok(json!(0)); } acc /= d; }
            Ok(num_to_json(acc))
        }
        "round" => {
            let num = coerce_f64(map_val(args, &["value", "a"])).ok_or_else(|| "round() requires numeric 'value'".to_string())?;
            let factor = 10_f64.powi(map_val(args, &["decimals", "b"]).as_u64().unwrap_or(0).min(12) as i32);
            Ok(num_to_json((num * factor).round() / factor))
        }
        "floor" | "ceil" | "abs" => {
            let num = coerce_f64(map_val(args, &["value", "a"])).ok_or_else(|| format!("{name}() requires numeric 'value'"))?;
            Ok(num_to_json(match name { "floor" => num.floor(), "ceil" => num.ceil(), _ => num.abs() }))
        }
        "min" => Ok(num_to_json(extract_numeric_list(args, "min")?.into_iter().reduce(f64::min).unwrap_or(0.0))),
        "max" => Ok(num_to_json(extract_numeric_list(args, "max")?.into_iter().reduce(f64::max).unwrap_or(0.0))),
        "sum" => Ok(num_to_json(extract_numeric_list(args, "sum")?.into_iter().sum())),
        "avg" => {
            let nums = extract_numeric_list(args, "avg")?;
            Ok(if nums.is_empty() { json!(0) } else { num_to_json(nums.iter().sum::<f64>() / nums.len() as f64) })
        }
        "clamp" => {
            let num = coerce_f64(map_val(args, &["value", "a"])).ok_or_else(|| "clamp() requires numeric 'value'".to_string())?;
            let min_v = coerce_f64(map_val(args, &["min", "b"])).unwrap_or(f64::NEG_INFINITY);
            let max_v = coerce_f64(map_val(args, &["max", "c"])).unwrap_or(f64::INFINITY);
            let (lo, hi) = if min_v <= max_v { (min_v, max_v) } else { (max_v, min_v) };
            Ok(num_to_json(num.clamp(lo, hi)))
        }
        "percent" => {
            let num = coerce_f64(map_val(args, &["value", "a"])).ok_or_else(|| "percent() requires numeric 'value'".to_string())?;
            let total = coerce_f64(map_val(args, &["total", "b"])).ok_or_else(|| "percent() requires numeric 'total'".to_string())?;
            Ok(if total == 0.0 || !total.is_finite() { json!(0) } else { num_to_json((num / total) * 100.0) })
        }
        "count" => Ok(json!(match map_val(args, &["values", "items", "value"]) {
            Value::Array(a) => a.len(), Value::String(s) => s.chars().count(), Value::Object(o) => o.len(), Value::Null => 0, _ => 1,
        })),
        "eq" | "ne" => {
            let eq = values_equal(map_val(args, &["a", "value"]), map_val(args, &["b", "other"]));
            Ok(Value::Bool(if name == "eq" { eq } else { !eq }))
        }
        "gt" | "gte" | "lt" | "lte" => {
            use std::cmp::Ordering::*;
            let ord = compare_values(map_val(args, &["a", "value"]), map_val(args, &["b", "other"]));
            Ok(Value::Bool(matches!((name, ord), ("gt", Some(Greater)) | ("gte", Some(Greater | Equal)) | ("lt", Some(Less)) | ("lte", Some(Less | Equal)))))
        }
        "if" => Ok(if is_truthy(map_val(args, &["cond", "condition", "a"])) { map_val(args, &["then", "b"]) } else { map_val(args, &["else", "otherwise", "c"]) }.clone()),
        "concat" => {
            let sep = map_str(args, &["separator", "sep"]).unwrap_or("");
            if let Some(arr) = args.get("values").and_then(Value::as_array) {
                return Ok(Value::String(arr.iter().map(value_to_display_string).collect::<Vec<_>>().join(sep)));
            }
            let (a, b) = (args.get("a").map(value_to_display_string).unwrap_or_default(), args.get("b").map(value_to_display_string).unwrap_or_default());
            Ok(Value::String(if sep.is_empty() { format!("{a}{b}") } else { format!("{a}{sep}{b}") }))
        }
        // The value of `a && b`, as in the language: the first that is not, or the last.
        "andThen" => {
            let values = args.get("values").and_then(Value::as_array).ok_or("andThen() requires 'values'")?;
            Ok(values.iter().find(|v| !is_truthy(v)).or(values.last()).cloned().unwrap_or(Value::Null))
        }
        "coalesce" => Ok(args.get("values").and_then(Value::as_array).and_then(|v| v.iter().find(|v| !v.is_null())).cloned().unwrap_or(Value::Null)),
        "mod" | "pow" => {
            let nums = extract_numeric_list(args, name)?;
            let (a, b) = (nums.first().copied().unwrap_or(0.0), nums.get(1).copied().unwrap_or(0.0));
            Ok(num_to_json(if name == "pow" { a.powf(b) } else if b == 0.0 { 0.0 } else { a % b }))
        }
        "sqrt" | "trunc" | "sign" => {
            let num = coerce_f64(value).ok_or_else(|| format!("{name}() requires numeric 'value'"))?;
            Ok(num_to_json(match name { "sqrt" => num.max(0.0).sqrt(), "trunc" => num.trunc(), _ if num == 0.0 => 0.0, _ => num.signum() }))
        }
        "number" => Ok(match value {
            Value::String(s) => {
                let digits = s.trim_start().find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).map_or(s.trim(), |end| s.trim_start()[..end].trim());
                digits.parse().map_or(json!(0), num_to_json)
            }
            other => coerce_f64(other).map_or(json!(0), num_to_json),
        }),
        "get" => {
            let key = args.get("key").unwrap_or(&Value::Null);
            Ok(match value {
                Value::Array(items) => key.as_i64().or_else(|| key.as_str()?.parse().ok())
                    .and_then(|i| usize::try_from(if i < 0 { i + items.len() as i64 } else { i }).ok()).and_then(|i| items.get(i)).cloned(),
                Value::Object(map) => map.get(&value_to_display_string(key)).cloned(),
                Value::String(s) => key.as_u64().and_then(|i| s.chars().nth(i as usize)).map(|c| json!(c.to_string())),
                _ => None,
            }.unwrap_or(Value::Null))
        }
        "range" => Ok(Value::Array((0..args.get("count").and_then(coerce_f64).unwrap_or(0.0).clamp(0.0, MAX_NODES_PER_SURFACE as f64) as u64).map(|i| json!(i)).collect())),
        "list" => {
            let mut out = Vec::new();
            for part in args.get("parts").and_then(Value::as_array).into_iter().flatten() {
                match (part.get("spread"), part.get("item")) {
                    (Some(Value::Array(items)), _) => out.extend(items.iter().cloned()),
                    (Some(Value::Null), _) => {}
                    (Some(one), _) | (None, Some(one)) => out.push(one.clone()),
                    _ => {}
                }
            }
            Ok(Value::Array(out))
        }
        "merge" => {
            let mut out = Map::new();
            for part in args.get("parts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) { out.extend(part.clone()); }
            Ok(Value::Object(out))
        }
        "entry" => Ok(json!({ value_to_display_string(map_val(args, &["key"])): value })),
        "keys" | "values" | "entries" => Ok(Value::Array(value.as_object().into_iter().flatten().map(|(k, v)| match name {
            "keys" => json!(k), "values" => v.clone(), _ => json!([k, v]),
        }).collect())),
        "isList" => Ok(json!(value.is_array())),
        "slice" => {
            let len = match value { Value::Array(a) => a.len(), Value::String(s) => s.chars().count(), _ => return Ok(Value::Null) } as i64;
            let at = |key: &str, other: i64| args.get(key).and_then(Value::as_f64).map_or(other, |n| if n < 0.0 { len + n as i64 } else { n as i64 }).clamp(0, len);
            let (start, end) = (at("start", 0), at("end", len));
            let (start, count) = (start as usize, (end - start).max(0) as usize);
            Ok(match value {
                Value::Array(a) => Value::Array(a.iter().skip(start).take(count).cloned().collect()),
                other => json!(other.as_str().unwrap_or("").chars().skip(start).take(count).collect::<String>()),
            })
        }
        "reverse" => Ok(Value::Array(value.as_array().into_iter().flatten().rev().cloned().collect())),
        "includes" | "indexOf" | "startsWith" | "endsWith" => {
            let item = args.get("item").unwrap_or(&Value::Null);
            let at = match value {
                Value::Array(items) => items.iter().position(|v| values_equal(v, item)),
                Value::String(s) => {
                    let part = value_to_display_string(item);
                    match name {
                        "startsWith" => return Ok(json!(s.starts_with(&part))),
                        "endsWith" => return Ok(json!(s.ends_with(&part))),
                        _ => s.find(&part).map(|byte| s[..byte].chars().count()),
                    }
                }
                _ => None,
            };
            Ok(if name == "indexOf" { at.map_or(json!(-1), |i| json!(i)) } else { json!(at.is_some()) })
        }
        "upper" | "lower" | "trim" => {
            let text = value_to_display_string(value);
            Ok(json!(match name { "upper" => text.to_uppercase(), "lower" => text.to_lowercase(), _ => text.trim().to_string() }))
        }
        "split" => {
            let (text, separator) = (value_to_display_string(value), map_str(args, &["separator"]).unwrap_or(""));
            Ok(Value::Array(if separator.is_empty() { text.chars().map(|c| json!(c.to_string())).collect() } else { text.split(separator).map(|p| json!(p)).collect() }))
        }
        "replace" => {
            let (text, from, to) = (value_to_display_string(value), map_str(args, &["from"]).unwrap_or(""), value_to_display_string(map_val(args, &["to"])));
            let out = if from.is_empty() { text } else if args.get("all") == Some(&json!(true)) { text.replace(from, &to) } else { text.replacen(from, &to, 1) };
            if out.len() > MAX_FORMAT_STRING_BYTES { return Err("replace() output is too long".into()); }
            Ok(json!(out))
        }
        "padStart" | "repeat" => {
            let text = value_to_display_string(value);
            let count = args.get(if name == "repeat" { "count" } else { "length" }).and_then(coerce_f64).unwrap_or(0.0).clamp(0.0, 1000.0) as usize;
            if name == "repeat" {
                if text.len() * count > MAX_FORMAT_STRING_BYTES { return Err("repeat() output is too long".into()); }
                return Ok(json!(text.repeat(count)));
            }
            let fill: Vec<char> = map_str(args, &["fill"]).unwrap_or(" ").chars().collect();
            let missing = count.saturating_sub(text.chars().count());
            Ok(json!(fill.iter().cycle().take(if fill.is_empty() { 0 } else { missing }).collect::<String>() + &text))
        }
        _ => Err(format!("unsupported pure function '{name}'")),
    }
}

/// A slider without a step moves the way a person would count: by one, or by a hundredth of a small range.
/// Without this a phone gives 6.37 months, and a browser only knows 0 and 1 between 0 and 1.
fn settle_slider(props: &mut Map<String, Value>) {
    let number = |props: &Map<String, Value>, key: &str| props.get(key).and_then(coerce_f64).filter(|n| n.is_finite());
    let (min, max) = (number(props, "min").unwrap_or(0.0), number(props, "max").unwrap_or(100.0));
    if max <= min || number(props, "steps").is_some_and(|steps| steps >= 1.0) { return; }
    let span = max - min;
    // Only the ends count. The present value would change the step while someone moves the slider.
    let even = |step: f64| [span, min].iter().all(|n| ((n / step) - (n / step).round()).abs() < 1e-6);
    let step = number(props, "step").filter(|step| *step > 0.0).unwrap_or_else(|| {
        let size = 10f64.powf(span.log10().ceil());
        // From coarse to fine, until both ends are steps too.
        let steps = if span > 2.0 { [(size / 1000.0).max(1.0), (size / 10_000.0).max(1.0), 1.0, 0.1, 0.01] } else { [0.01, 0.005, 0.001, 0.0005, 0.0001].map(|part| part * size) };
        steps.into_iter().find(|step| even(*step)).unwrap_or(steps[0])
    });
    props.insert("steps".into(), json!((span / step).round().clamp(1.0, 100_000.0) as u64));
}

fn project_single_node(
    node: &UiNodeSnapshot, data_model: &Value, at: &Scope, budget: &Rc<Cell<usize>>, read_only: bool,
) -> Result<UiNodeSnapshot, String> {
    let mut projected = node.clone();
    let scope = at.base.as_str();
    let mut evaluator = PureEvaluator::in_scope(data_model, budget, at);
    let checks_val = projected.props.remove(INTERNAL_CHECKS_PROP);
    projected.props.remove(INTERNAL_TEMPLATE_PROP);
    projected.props.remove(INTERNAL_ACTION_EVENT_PROP);
    projected.props.remove(INTERNAL_SET_PROP);

    let mut eval_errors: Vec<String> = Vec::new();
    for key in projected.props.keys().cloned().collect::<Vec<_>>() {
        if let Some(raw_val) = projected.props.get(&key).cloned().filter(is_dynamic_expr) {
            match evaluator.resolve(&raw_val, scope) {
                Ok(resolved) => { projected.props.insert(key, resolved); }
                Err(err) => {
                    if is_fatal_eval_error(&err) { return Err(err); }
                    eval_errors.push(format!("prop '{key}': {err}"));
                    projected.props.insert(key.clone(), safe_default_for_prop(&projected.component, &key));
                }
            }
        }
    }

    let mut abs_bindings = BTreeMap::new();
    for (binding_name, pointer) in &projected.bindings {
        // A field of a computed list has no place to write to.
        let Some(abs) = at.pointer(pointer) else { continue };
        if let Some(bound_val) = json_pointer_get(data_model, &abs) {
            let v = match bound_val {
                Value::Array(_) => bound_val.clone(),
                Value::Null if projected.component == "ChoicePicker" => json!([]),
                one if projected.component == "ChoicePicker" && binding_name == "value" => json!([value_to_display_string(one)]),
                other => other.clone(),
            };
            projected.props.insert(binding_name.clone(), v);
        }
        abs_bindings.insert(binding_name.clone(), abs);
    }
    projected.bindings = abs_bindings;

    sanitize_props_uris(&mut projected.props);
    if let Some(disabled) = projected.props.get_mut("disabled") { *disabled = Value::Bool(is_truthy(disabled)); }
    match projected.component.as_str() {
        "Text" => normalize_text_variant_props(&mut projected.props),
        "Badge" if !projected.props.contains_key("tone") => {
            if let Some(c) = projected.props.remove("color") { projected.props.insert("tone".into(), c); }
        }
        "Chart" => {
            normalize_chart_series_props(&mut projected.props);
            crate::a2ui_chart::settle(&mut projected.props);
        }
        "ChoicePicker" => normalize_options(&mut projected.props),
        "Progress" => {
            let safe_max = projected.props.get("max").and_then(coerce_f64).filter(|m| m.is_finite() && *m > 0.0).map_or(100.0, |m| m.max(1.0));
            projected.props.insert("max".into(), num_to_json(safe_max));
            if let Some(raw_v) = projected.props.get("value") {
                projected.props.insert("value".into(), num_to_json(coerce_f64(raw_v).filter(|v| v.is_finite()).unwrap_or(0.0)));
            }
        }
        "Slider" => settle_slider(&mut projected.props),
        "Table" => {
            if !projected.props.get("rows").is_some_and(Value::is_array) {
                projected.props.insert("rows".into(), Value::Array(Vec::new()));
            }
            if !projected.props.get("columns").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
                if let Some(first_row) = projected.props.get("rows").and_then(Value::as_array).and_then(|r| r.first()).and_then(Value::as_object) {
                    let inferred: Vec<Value> = first_row.keys().map(|k| json!({"key": k, "label": k})).collect();
                    if !inferred.is_empty() { projected.props.insert("columns".into(), Value::Array(inferred)); }
                }
            }
        }
        _ => {}
    }

    let mut errors = validate_node(&projected)?;
    errors.extend(eval_errors);

    if let Some(arr) = checks_val.as_ref().and_then(Value::as_array) {
        if !arr.is_empty() && arr.iter().all(Value::is_string) && projected.component == "ChoicePicker" && !projected.props.contains_key("options") {
            let opts: Vec<Value> = arr.iter().filter_map(Value::as_str).map(|s| json!({"label": s, "value": s})).collect();
            projected.props.insert("options".into(), Value::Array(opts));
        } else {
            for item in arr {
                let rule = serde_json::from_value::<CheckRule>(item.clone()).ok().or_else(|| {
                    let obj = item.as_object()?;
                    Some(CheckRule {
                        condition: obj.get("condition")?.clone(),
                        message: map_str(obj, &["message"]).filter(|s| !s.trim().is_empty()).unwrap_or("Invalid value").to_string(),
                    })
                });
                if let Some(rule) = rule {
                    match evaluator.resolve(&rule.condition, scope) {
                        Ok(val) if !is_truthy(&val) => errors.push(rule.message),
                        Ok(_) => {}
                        Err(err) => {
                            if is_fatal_eval_error(&err) { return Err(err); }
                            errors.push(format!("check: {err}"));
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
    let cleaned: String = raw.chars().filter(|c| !c.is_ascii_control() && !c.is_whitespace()).map(|c| c.to_ascii_lowercase()).collect();
    cleaned.starts_with("javascript:") || cleaned.starts_with("vbscript:") || cleaned.starts_with("data:text/html")
}

fn is_url_like_prop_key(key: &str) -> bool {
    matches!(key.to_ascii_lowercase().as_str(), "url" | "href" | "src" | "link" | "uri" | "image" | "iconurl" | "icon_url" | "avatar" | "actionurl" | "action_url" | "redirect")
}

fn sanitize_value_uris(val: &mut Value) {
    match val {
        Value::Object(map) => sanitize_props_uris(map),
        Value::Array(arr) => arr.iter_mut().for_each(sanitize_value_uris),
        _ => {}
    }
}

fn sanitize_props_uris(props: &mut Map<String, Value>) {
    for (k, v) in props.iter_mut() {
        if is_url_like_prop_key(k) {
            if let Value::String(s) = v { if is_dangerous_uri(s) { s.clear(); } }
        }
        sanitize_value_uris(v);
    }
}

fn is_fatal_eval_error(err: &str) -> bool { err.contains("operation budget") || err.contains("max depth") }

fn safe_default_for_prop(component: &str, key: &str) -> Value {
    match key {
        "rows" | "columns" | "series" | "options" | "tab_titles" => Value::Array(Vec::new()),
        "sortable" | "searchable" | "compact" | "showLegend" | "showPercent" | "defaultExpanded" | "disabled" | "required" | "filterable" => Value::Bool(false),
        "max" if component == "Progress" => json!(100),
        "value" if matches!(component, "Progress" | "Slider") => json!(0),
        "min" | "max" | "step" | "steps" => json!(0),
        "text" | "label" | "title" | "subtitle" | "caption" | "delta" | "unit" => Value::String(String::new()),
        "value" if component == "Metric" => Value::String("—".into()),
        _ => Value::Null,
    }
}

fn is_dynamic_expr(val: &Value) -> bool {
    match val {
        Value::Object(o) => (o.len() == 1 && o.contains_key("path")) || o.contains_key("call") || o.values().any(is_dynamic_expr),
        Value::Array(a) => a.iter().any(is_dynamic_expr),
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
        if let Some(m) = node.props.get("minLength").and_then(Value::as_u64).filter(|&m| !s.is_empty() && len < m) {
            errors.push(format!("{label} must be at least {m} characters"));
        }
        if let Some(m) = node.props.get("maxLength").and_then(Value::as_u64).filter(|&m| len > m) {
            errors.push(format!("{label} must be at most {m} characters"));
        }
        if node.component == "TextField" {
            if let Some(pattern) = node.props.get("validationRegexp").and_then(Value::as_str) {
                match bounded_regex(pattern) {
                    Ok(re) if !re.is_match(s) => errors.push(format!("{label} does not match required format")),
                    Ok(_) => {}
                    Err(e) => errors.push(format!("{label}: {e}")),
                }
            }
        }
    }
    if is_value_input_component(&node.component) {
        if let Some(num) = val.and_then(Value::as_f64) {
            if let Some(m) = node.props.get("min").and_then(Value::as_f64).filter(|&m| num < m) { errors.push(format!("{label} must be at least {m}")); }
            if let Some(m) = node.props.get("max").and_then(Value::as_f64).filter(|&m| num > m) { errors.push(format!("{label} must be at most {m}")); }
        }
    }
    Ok(errors)
}

fn node_child_ids(node: &UiNodeSnapshot) -> Vec<String> {
    let mut ids: Vec<String> = node.slots.values().flatten().cloned().collect();
    if let Some(tpl) = node.props.get(INTERNAL_TEMPLATE_PROP).and_then(|v| v.get("componentId")).and_then(Value::as_str) {
        ids.push(tpl.to_string());
    }
    ids
}

fn validate_component_graph(nodes: &BTreeMap<String, UiNodeSnapshot>) -> Result<(), String> {
    let (mut completed, mut visiting) = (BTreeMap::new(), BTreeSet::new());
    fn dfs(id: &str, nodes: &BTreeMap<String, UiNodeSnapshot>, visiting: &mut BTreeSet<String>, completed: &mut BTreeMap<String, usize>, depth: usize) -> Result<usize, String> {
        if depth > MAX_COMPONENT_DEPTH { return Err(format!("component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH} at '{id}'")); }
        if let Some(&h) = completed.get(id) {
            if depth + h > MAX_COMPONENT_DEPTH { return Err(format!("component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH} at '{id}'")); }
            return Ok(h);
        }
        let Some(node) = nodes.get(id) else { return Ok(0) };
        if !visiting.insert(id.to_string()) { return Err(format!("component graph contains a cycle involving '{id}'")); }
        let mut max_h = 0usize;
        for child_id in node_child_ids(node) { max_h = max_h.max(dfs(&child_id, nodes, visiting, completed, depth + 1)? + 1); }
        visiting.remove(id);
        completed.insert(id.to_string(), max_h);
        Ok(max_h)
    }
    for id in nodes.keys() { dfs(id, nodes, &mut visiting, &mut completed, 0)?; }
    Ok(())
}

fn is_editable_component_node(node: &UiNodeSnapshot) -> bool {
    is_value_input_component(&node.component) && node.bindings.contains_key("value")
}

fn has_editable_descendant(id: &str, base_nodes: &BTreeMap<String, UiNodeSnapshot>, visiting: &mut BTreeSet<String>) -> Result<bool, String> {
    if !visiting.insert(id.to_string()) { return Err(format!("component graph contains a cycle involving '{id}'")); }
    let Some(node) = base_nodes.get(id) else { visiting.remove(id); return Ok(false); };
    let mut editable = is_editable_component_node(node);
    for child in node_child_ids(node) { if has_editable_descendant(&child, base_nodes, visiting)? { editable = true; } }
    visiting.remove(id);
    Ok(editable)
}

fn template_instance_id(component_id: &str, item_scope_key: &str) -> String {
    if item_scope_key.is_empty() { component_id.to_string() } else { format!("{component_id}__{item_scope_key}") }
}

fn stable_item_key(item: &Value, index: usize) -> String {
    if let Some(id_val) = item.get("id") {
        if let Some(s) = id_val.as_str().filter(|s| !s.trim().is_empty()) {
            if s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) { return s.to_string(); }
            return format!("k_{}", &hex::encode(Sha256::digest(s.as_bytes()))[..12]);
        }
        if let Some(n) = id_val.as_i64() { return n.to_string(); }
        if let Some(n) = id_val.as_u64() { return n.to_string(); }
    }
    format!("idx_{index}")
}

/// A surface as it is shown, and what a click or a change on one of its nodes sets.
struct Projection {
    root: Option<String>,
    nodes: BTreeMap<String, UiNodeSnapshot>,
    sets: Vec<(String, Value)>,
}

/// What a handler sets, in the order of the source. Every value is computed from the state before the
/// click, unless the source asks for the value so far (`setN(n => n + 1)`).
fn run_sets(node: &UiNodeSnapshot, data_model: &Value, at: &Scope, budget: &Rc<Cell<usize>>, event: &Value) -> Result<Vec<(String, Value)>, String> {
    let at = at.with(EVENT_NAME, event.clone(), None);
    let (mut live, mut out) = (data_model.clone(), Vec::new());
    for set in node.props.get(INTERNAL_SET_PROP).and_then(Value::as_array).into_iter().flatten() {
        let holds = set.get("when").map(|when| PureEvaluator::in_scope(data_model, budget, &at).resolve(when, &at.base)).transpose()?;
        if holds.is_some_and(|v| !is_truthy(&v)) { continue; }
        let Some(pointer) = set.get("path").and_then(Value::as_str).and_then(|path| at.pointer(path)) else { continue };
        let data = if set.get("live") == Some(&Value::Bool(true)) { &live } else { data_model };
        let value = PureEvaluator::in_scope(data, budget, &at).resolve(set.get("value").unwrap_or(&Value::Null), &at.base)?;
        json_pointer_set(&mut live, &pointer, value.clone());
        out.push((pointer, value));
    }
    Ok(out)
}

fn nested_instance_key(outer: &str, key: &str) -> String {
    if outer.is_empty() { key.to_string() } else { format!("{outer}_{key}") }
}

/// Full authoritative projection: expands dynamic `List` templates and groups, enforces `InvalidListIdentity`
/// & `ImmutableListIdentity`, evaluates pure-function expressions and `CheckRule`s under the shared
/// 10,000-op budget, and checks node count limits. `acting` is the node whose handler runs, and its new value.
fn project_surface_nodes(
    root_id: Option<&str>, base_nodes: &BTreeMap<String, UiNodeSnapshot>, pictures: &BTreeSet<String>, data_model: &Value, acting: Option<(&str, &Value)>,
) -> Result<Projection, String> {
    let mut shown = expand_surface_nodes(root_id, base_nodes, data_model, acting)?;
    settle_rows(&mut shown.nodes);
    settle_pictures(&mut shown.nodes, pictures);
    Ok(shown)
}

/// A surface from an earlier version has no widths for its rows yet, no plot for its charts and no steps for its sliders.
fn settle_older(nodes: &mut BTreeMap<String, UiNodeSnapshot>) {
    settle_rows(nodes);
    for node in nodes.values_mut() {
        match node.component.as_str() {
            "Chart" if !node.props.contains_key("plot") => crate::a2ui_chart::settle(&mut node.props),
            "Slider" => settle_slider(&mut node.props),
            _ => {}
        }
    }
}

/// `96`, `"96"` or `"96px"`.
fn length(value: Option<&Value>) -> Option<f64> {
    value.and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().trim_end_matches("px").parse().ok())).filter(|n| n.is_finite() && *n > 0.0)
}

/// Who gets the width of a row, the same on every screen. `share` is a part of what is left and `minWidth` the
/// least that is useful: what does not fit moves to the next line. `hug` stops at the width of the words.
/// A child without these keeps its own size. Done twice, it gives the same.
fn settle_rows(nodes: &mut BTreeMap<String, UiNodeSnapshot>) {
    let rows: Vec<String> = nodes.iter()
        .filter(|(_, node)| node.component == "Row" || node.component == "List" && node.props.get("direction").and_then(Value::as_str) == Some("horizontal"))
        .map(|(id, _)| id.clone()).collect();
    for row in rows {
        let Some(children) = nodes[&row].slots.get("children").map(|ids| ids.iter().filter(|id| nodes.contains_key(*id)).cloned().collect::<Vec<_>>()) else { continue };
        let kinds: Vec<&str> = children.iter().map(|id| nodes[id].component.as_str()).collect();
        let among = |kind: &str, set: &[&str]| set.contains(&kind);
        let boxes = ["Metric", "Card", "Image", "Chart", "Table", "Callout", "Accordion", "Tabs"];
        let align = if kinds.iter().all(|kind| among(kind, &boxes)) { "stretch" }
            else if kinds.iter().any(|kind| among(kind, &["TextField", "ChoicePicker", "DateTimeInput"])) { "end" }
            else if kinds.iter().filter(|kind| among(kind, &["Column", "List"])).count() > 1 { "start" }
            else { "center" };
        let pictures = kinds.iter().filter(|kind| **kind == "Image").count();
        let beside = pictures > 0 && pictures < kinds.len();
        // Groups that are pushed apart keep their own width.
        let apart = nodes[&row].props.get("justify").and_then(Value::as_str).is_some_and(|how| !matches!(how, "start" | "stretch"));
        for id in &children {
            let Some(node) = nodes.get_mut(id) else { continue };
            let props = &mut node.props;
            if node.component == "Image" && beside && length(props.get("width")).is_none() {
                // One beside other things is a small picture.
                props.insert("width".into(), json!(96));
                if !["ratio", "aspectRatio", "aspect", "height"].iter().any(|key| props.contains_key(*key)) { props.insert("ratio".into(), json!(1)); }
            }
            // A number is a share of the row. A word such as "bold" is the weight of a text.
            let asked = length(props.get("weight"));
            let (least, hug) = match node.component.as_str() {
                "Image" if length(props.get("width")).is_some() => continue,
                "Column" | "List" | "Row" if apart && asked.is_none() => continue,
                "Text" | "CheckBox" => (120, asked.is_none()),
                // Three fit side by side on a phone. Four make two lines of two.
                "Image" => (if pictures == 4 { 140 } else { 96 }, false),
                "Column" | "List" | "Row" if beside => (120, false),
                "Metric" => (140, false),
                "TextField" | "ChoicePicker" | "DateTimeInput" | "Slider" | "Progress" => (150, false),
                "Column" | "List" | "Row" => (160, false),
                "Card" | "Callout" | "Accordion" => (200, false),
                "Chart" | "Table" | "Tabs" => (260, false),
                _ if asked.is_some() => (80, false),
                _ => continue,
            };
            props.insert("share".into(), num_to_json(asked.unwrap_or(1.0)));
            props.insert("minWidth".into(), json!(least));
            if hug { props.insert("hug".into(), json!(true)); }
        }
        if let Some(row) = nodes.get_mut(&row) { row.props.entry("align").or_insert(json!(align)); }
    }
}

/// The address of a picture: a public one without sign-in data, or a file of this app's chats.
fn picture_address(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() || text.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) { return None; }
    if text.starts_with("/api/chat/") { return (!text.contains("..") && !text.contains('\\')).then(|| text.to_string()); }
    let url = url::Url::parse(text).ok()?;
    // It is loaded without a click, so it may not reach this computer or the local network.
    let public = match url.host()? {
        url::Host::Ipv4(ip) => !nola_types::net::is_forbidden_ip(ip.into()),
        url::Host::Ipv6(ip) => !nola_types::net::is_forbidden_ip(ip.into()),
        url::Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            name.contains('.') && !["localhost", "local", "internal", "lan", "home.arpa"].iter().any(|end| name == *end || name.strip_suffix(end).is_some_and(|rest| rest.ends_with('.')))
        }
    };
    (public && nola_types::presentation::EXTERNAL_WEB_SCHEMES.contains(&url.scheme()) && url.username().is_empty() && url.password().is_none()).then(|| url.to_string())
}

fn collect_picture_addresses(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => out.extend(picture_address(text)),
        Value::Array(items) => items.iter().for_each(|item| collect_picture_addresses(item, out)),
        // The parts of a text that is put together are no addresses.
        Value::Object(fields) if matches!(fields.get("call").and_then(Value::as_str), Some("concat" | "add")) => {
            let parts = fields.get("args").into_iter().flat_map(|args| args.as_object().into_iter().flat_map(|args| args.values())).flat_map(|part| part.as_array().map_or(std::slice::from_ref(part), Vec::as_slice));
            parts.filter(|part| !part.is_string()).for_each(|part| collect_picture_addresses(part, out));
        }
        Value::Object(fields) => fields.values().for_each(|field| collect_picture_addresses(field, out)),
        _ => {}
    }
}

/// `1.5`, `"16:9"`, `"16/9"` or a word for it.
fn picture_ratio(value: &Value) -> Option<f64> {
    let ratio = match value.as_str().map(|text| text.trim().to_ascii_lowercase()) {
        Some(text) => match text.as_str() {
            "square" => 1.0,
            "portrait" => 0.75,
            "landscape" => 1.5,
            "wide" | "video" => 16.0 / 9.0,
            _ => match text.split_once([':', '/']) {
                Some((across, down)) => across.trim().parse::<f64>().ok()? / down.trim().parse::<f64>().ok()?,
                None => text.parse().ok()?,
            },
        },
        None => value.as_f64()?,
    };
    (ratio.is_finite() && ratio > 0.0).then(|| ratio.clamp(0.4, 4.0))
}

/// Every client gets the same few facts about a picture: where it is, its words, and the room it takes
/// before it has arrived. An address that the source puts together is left out, because loading it would
/// send what someone typed to another server without a click.
fn settle_pictures(nodes: &mut BTreeMap<String, UiNodeSnapshot>, known: &BTreeSet<String>) {
    for node in nodes.values_mut().filter(|node| node.component == "Image") {
        let mut props = std::mem::take(&mut node.props);
        let words = |props: &Map<String, Value>, keys: &[&str]| keys.iter().filter_map(|key| props.get(*key)).map(value_to_display_string).map(|text| text.trim().to_string()).find(|text| !text.is_empty());
        let src = ["src", "url", "source", "uri"].iter().find_map(|key| props.get(*key)?.as_str()).and_then(picture_address).filter(|src| known.contains(src));
        let (width, height) = (length(props.get("width")), length(props.get("height")));
        let ratio = ["ratio", "aspectRatio", "aspect"].iter().find_map(|key| picture_ratio(props.get(*key)?))
            .or_else(|| picture_ratio(&json!(width? / height?))).unwrap_or(1.5);
        if let Some(src) = src { node.props.insert("src".into(), json!(src)); }
        node.props.insert("alt".into(), json!(words(&props, &["alt", "ariaLabel", "description", "label", "title"]).unwrap_or_default()));
        if let Some(caption) = words(&props, &["caption"]) { node.props.insert("caption".into(), json!(caption)); }
        node.props.insert("ratio".into(), num_to_json(ratio));
        node.props.insert("fit".into(), json!(if props.get("fit").and_then(Value::as_str) == Some("contain") { "contain" } else { "cover" }));
        if let Some(width) = width { node.props.insert("width".into(), num_to_json(width.clamp(24.0, 1200.0))); }
        for key in ["share", "minWidth"] { if let Some(part) = props.remove(key) { node.props.insert(key.into(), part); } }
    }
}

fn expand_surface_nodes(
    root_id: Option<&str>, base_nodes: &BTreeMap<String, UiNodeSnapshot>, data_model: &Value, acting: Option<(&str, &Value)>,
) -> Result<Projection, String> {
    validate_component_graph(base_nodes)?;
    let budget = Rc::new(Cell::new(MAX_EVAL_OPS));
    if !base_nodes.values().any(|n| n.component == GROUP || n.props.contains_key(INTERNAL_TEMPLATE_PROP)) {
        let (at, mut nodes) = (Scope::default(), BTreeMap::new());
        for (id, node) in base_nodes {
            nodes.insert(id.clone(), project_single_node(node, data_model, &at, &budget, false)?);
        }
        let sets = match acting.and_then(|(id, event)| Some((base_nodes.get(id)?, event))) {
            Some((node, event)) => run_sets(node, data_model, &at, &budget, event)?,
            None => Vec::new(),
        };
        return Ok(Projection { root: root_id.map(ToString::to_string), nodes, sets });
    }

    // These are shown only where their list or group puts them.
    let mut template_subtree_ids = BTreeSet::new();
    let mut queue: std::collections::VecDeque<String> = base_nodes.values()
        .flat_map(|n| if n.component == GROUP { node_child_ids(n) } else {
            n.props.get(INTERNAL_TEMPLATE_PROP).and_then(|t| t.get("componentId")).and_then(Value::as_str).map(str::to_string).into_iter().collect()
        }).collect();
    while let Some(id) = queue.pop_front() {
        if !template_subtree_ids.insert(id.clone()) { continue; }
        if let Some(node) = base_nodes.get(&id) {
            for child_id in node_child_ids(node) {
                if !template_subtree_ids.contains(&child_id) { queue.push_back(child_id); }
            }
        }
    }
    let outside_refs: BTreeSet<String> = base_nodes.iter()
        .filter(|(nid, node)| node.component != GROUP && !template_subtree_ids.contains(*nid))
        .flat_map(|(_, node)| node.slots.values().flatten().cloned())
        .collect();
    template_subtree_ids.retain(|id| !outside_refs.contains(id));

    struct SurfaceExpander<'a> {
        base_nodes: &'a BTreeMap<String, UiNodeSnapshot>,
        data_model: &'a Value,
        budget: &'a Rc<Cell<usize>>,
        acting: Option<(&'a str, &'a Value)>,
        sets: Vec<(String, Value)>,
        out_nodes: BTreeMap<String, UiNodeSnapshot>,
        protected_identity_paths: BTreeSet<String>,
    }

    impl<'a> SurfaceExpander<'a> {
        fn is_group(&self, id: &str) -> bool { self.base_nodes.get(id).is_some_and(|n| n.component == GROUP) }

        fn expand(&mut self, comp_id: &str, at: &Scope, instance_key: &str, depth: usize) -> Result<String, String> {
            if depth > MAX_COMPONENT_DEPTH { return Err(format!("component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH}")); }
            let inst_id = template_instance_id(comp_id, instance_key);
            if self.out_nodes.contains_key(&inst_id) { return Ok(inst_id); }
            if self.out_nodes.len() >= MAX_NODES_PER_SURFACE { return Err(format!("UI surface exceeds max {MAX_NODES_PER_SURFACE} expanded nodes")); }
            let base_nodes = self.base_nodes;
            let base = base_nodes.get(comp_id).ok_or_else(|| format!("referenced component '{comp_id}' not found"))?;
            let mut projected = project_single_node(base, self.data_model, at, self.budget, false)?;
            projected.instance_id = inst_id.clone();
            for action_ref in projected.actions.values_mut() { action_ref.instance_id = inst_id.clone(); }
            if let Some((_, event)) = self.acting.filter(|(id, _)| *id == inst_id) {
                self.sets = run_sets(base, self.data_model, at, self.budget, event)?;
            }

            projected.slots.clear();
            let from_group = base.component == "Tabs" && base.slots.get("children").is_some_and(|ids| ids.iter().any(|id| self.is_group(id)));
            for (slot_name, child_ids) in &base.slots {
                if from_group && slot_name != "children" { continue; }
                let mut expanded = Vec::with_capacity(child_ids.len());
                for child_id in child_ids { self.expand_child(child_id, at, instance_key, depth + 1, &mut expanded)?; }
                projected.slots.insert(slot_name.clone(), expanded);
            }
            if from_group {
                let tabs = projected.slots.remove("children").unwrap_or_default();
                let titles = tabs.iter().enumerate().map(|(i, id)| self.out_nodes.get(id).and_then(|n| n.props.get("title").or_else(|| n.props.get("label")))
                    .cloned().unwrap_or_else(|| json!(format!("Tab {}", i + 1)))).collect();
                projected.props.insert("tab_titles".into(), Value::Array(titles));
                projected.slots.extend(tabs.into_iter().enumerate().map(|(i, id)| (format!("tab:{i}"), vec![id])));
            }

            if let Some(tpl) = base.props.get(INTERNAL_TEMPLATE_PROP) {
                let tpl_comp_id = tpl.get("componentId").and_then(Value::as_str).ok_or_else(|| "List template missing 'componentId'".to_string())?;
                let raw_list_path = tpl.get("path").and_then(Value::as_str).ok_or_else(|| "List template missing 'path'".to_string())?;
                let abs_list_path = absolute_pointer(&at.base, raw_list_path);
                let collection = json_pointer_get(self.data_model, &abs_list_path).cloned().unwrap_or_else(|| Value::Array(Vec::new()));
                let items = collection.as_array().ok_or_else(|| format!("List template path '{abs_list_path}' does not resolve to an array"))?;
                if items.len() > MAX_NODES_PER_SURFACE {
                    return Err(format!("List at '{abs_list_path}' exceeds max {MAX_NODES_PER_SURFACE} items"));
                }
                let editable = has_editable_descendant(tpl_comp_id, self.base_nodes, &mut BTreeSet::new())?;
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
                    let item_key = nested_instance_key(instance_key, &stable_item_key(item, idx));
                    let item_at = Scope { base: absolute_pointer(&abs_list_path, &idx.to_string()), locals: at.locals.clone() };
                    self.expand_child(tpl_comp_id, &item_at, &item_key, depth + 1, &mut expanded_children)?;
                }
                projected.slots.insert("children".into(), expanded_children);
            }
            self.out_nodes.insert(inst_id.clone(), projected);
            Ok(inst_id)
        }

        /// A child as it stands in its parent. A group gives its own children instead, or none.
        fn expand_child(&mut self, child_id: &str, at: &Scope, instance_key: &str, depth: usize, out: &mut Vec<String>) -> Result<(), String> {
            if depth > MAX_COMPONENT_DEPTH { return Err(format!("component graph exceeds maximum depth of {MAX_COMPONENT_DEPTH}")); }
            let base_nodes = self.base_nodes;
            let Some(base) = base_nodes.get(child_id) else { out.push(child_id.to_string()); return Ok(()) };
            if base.component != GROUP {
                out.push(self.expand(child_id, at, instance_key, depth)?);
                return Ok(());
            }
            let children = base.slots.get("children").map_or(&[][..], Vec::as_slice);
            if let Some(when) = base.props.get("when") {
                let holds = PureEvaluator::in_scope(self.data_model, self.budget, at).resolve(when, &at.base);
                if holds.as_ref().is_err_and(|e| is_fatal_eval_error(e)) { return holds.map(|_| ()); }
                if !holds.is_ok_and(|v| is_truthy(&v)) { return Ok(()); }
            }
            let Some(list) = base.props.get("each") else {
                for child in children { self.expand_child(child, at, instance_key, depth + 1, out)?; }
                return Ok(());
            };
            let (item_name, index_name) = (map_str(&base.props, &["as"]).unwrap_or(""), map_str(&base.props, &["index"]).unwrap_or(""));
            let mut seen = BTreeSet::new();
            for (shown, (index, item, pointer)) in self.list_items(list, at)?.into_iter().enumerate() {
                let mut key = stable_item_key(&item, index);
                if !seen.insert(key.clone()) { key = format!("idx_{index}"); }
                let inner = at.with(item_name, item, pointer).with(index_name, json!(shown), None);
                let key = nested_instance_key(instance_key, &key);
                for child in children { self.expand_child(child, &inner, &key, depth + 1, out)?; }
            }
            Ok(())
        }

        /// The items of a list with their places in the data, so that a field in a row can write back.
        fn list_items(&self, list: &Value, at: &Scope) -> Result<Vec<(usize, Value, Option<String>)>, String> {
            let args = list.get("args").and_then(Value::as_object);
            if let ("filter", Some(args)) = (list.get("call").and_then(Value::as_str).unwrap_or(""), args) {
                let mut kept = Vec::new();
                for (i, (index, item, pointer)) in self.list_items(map_val(args, &["values"]), at)?.into_iter().enumerate() {
                    let inner = at.with(map_str(args, &["as"]).unwrap_or(""), item.clone(), None).with(map_str(args, &["index"]).unwrap_or(""), json!(i), None);
                    let holds = PureEvaluator::in_scope(self.data_model, self.budget, &inner).resolve(map_val(args, &["body"]), &at.base)?;
                    if is_truthy(&holds) { kept.push((index, item, pointer)); }
                }
                return Ok(kept);
            }
            let place = list.as_object().filter(|o| o.len() == 1).and_then(|o| o.get("path")).and_then(Value::as_str).and_then(|path| at.pointer(path));
            let items = match PureEvaluator::in_scope(self.data_model, self.budget, at).resolve(list, &at.base) {
                Ok(Value::Array(items)) => items,
                Err(e) if is_fatal_eval_error(&e) => return Err(e),
                _ => Vec::new(),
            };
            if items.len() > MAX_NODES_PER_SURFACE { return Err(format!("a list exceeds max {MAX_NODES_PER_SURFACE} items")); }
            Ok(items.into_iter().enumerate().map(|(i, item)| (i, item, place.as_ref().map(|p| format!("{p}/{i}")))).collect())
        }
    }

    let mut expander = SurfaceExpander {
        base_nodes, data_model, budget: &budget, acting, sets: Vec::new(),
        out_nodes: BTreeMap::new(), protected_identity_paths: BTreeSet::new(),
    };
    let expanded_root = root_id.map(|root| expander.expand(root, &Scope::default(), "", 0)).transpose()?;
    for id in base_nodes.keys() {
        if !expander.out_nodes.contains_key(id) && !template_subtree_ids.contains(id) && !expander.is_group(id) {
            expander.expand(id, &Scope::default(), "", 0)?;
        }
    }
    for node in expander.out_nodes.values() {
        for binding_path in node.bindings.values() {
            if expander.protected_identity_paths.iter().any(|id_path| overlapping_paths(binding_path, id_path)) {
                return Err(format!("ImmutableListIdentity: binding '{}' on '{}' cannot mutate protected list item identity", binding_path, node.instance_id));
            }
        }
    }
    Ok(Projection { root: expanded_root, nodes: expander.out_nodes, sets: expander.sets })
}

/// Applies edits in their order. Returns what cannot be applied yet: its field may appear, or be
/// switched on, only because of another edit.
fn apply_known_edits<'e>(stored: &StoredUiSurface, nodes: &BTreeMap<String, UiNodeSnapshot>, data_model: &mut Value, edits: Vec<&'e UiEdit>) -> Result<Vec<&'e UiEdit>, String> {
    let mut waiting = Vec::new();
    for edit in edits {
        let (instance_id, binding, value) = match edit {
            UiEdit::Set { instance_id, binding, value } => (instance_id, binding, Some(value)),
            UiEdit::Delete { instance_id, binding } => (instance_id, binding, None),
        };
        let Some(node) = nodes.get(instance_id).filter(|n| n.props.get("disabled") != Some(&Value::Bool(true))) else { waiting.push(edit); continue };
        let pointer = node.bindings.get(binding).ok_or_else(|| format!("node '{instance_id}' has no binding '{binding}'"))?;
        let Some(v) = value else { json_pointer_delete(data_model, pointer); continue };
        let single = node.component == "ChoicePicker" && binding == "value"
            && node.props.get("variant").and_then(Value::as_str) != Some("multipleSelection")
            && json_pointer_get(data_model, pointer).is_some_and(|old| !old.is_array());
        let chosen = match v { Value::Array(items) if single && items.len() == 1 => items[0].clone(), _ => v.clone() };
        // A state that is a number stays one, also when a picker or a text field gives text.
        let numeric = json_pointer_get(data_model, pointer).is_some_and(Value::is_number);
        let effective = chosen.as_str().filter(|_| numeric).and_then(|s| s.trim().parse().ok()).map_or(chosen, num_to_json);
        // A handler alone decides what changes, and it runs only for a real change.
        let handled = stored.source_nodes().get(&node.component_id).is_some_and(|base| base.props.contains_key(INTERNAL_SET_PROP));
        if !handled { json_pointer_set(data_model, pointer, effective); continue; }
        if json_pointer_get(data_model, pointer) == Some(&effective) { continue; }
        let shown = stored.shown(data_model, Some((instance_id, &effective)))?;
        for (pointer, value) in shown.sets { json_pointer_set(data_model, &pointer, value); }
    }
    Ok(waiting)
}

fn apply_edits_to_model(stored: &StoredUiSurface, data_model: &mut Value, edits: &[UiEdit]) -> Result<(), String> {
    let mut waiting = apply_known_edits(stored, &stored.current.nodes, data_model, edits.iter().collect())?;
    while !waiting.is_empty() {
        let before = waiting.len();
        let nodes = stored.shown(data_model, None)?.nodes;
        waiting = apply_known_edits(stored, &nodes, data_model, waiting)?;
        if waiting.len() < before { continue; }
        for edit in waiting {
            let (UiEdit::Set { instance_id, .. } | UiEdit::Delete { instance_id, .. }) = edit;
            if nodes.contains_key(instance_id) { return Err(format!("UI node '{instance_id}' is disabled")); }
            // Another edit hid this field again. Its text is not needed then.
            let known = stored.source_nodes().keys().any(|id| instance_id.strip_prefix(id.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with("__")));
            if !known { return Err(format!("unknown UI node '{instance_id}'")); }
        }
        break;
    }
    Ok(())
}

/// Convert a snapshot into a strictly immutable historical read-only snapshot (no actions/bindings).
pub fn to_read_only_snapshot(snapshot: &UiSnapshot) -> UiSnapshot {
    let mut ro = snapshot.clone();
    if ro.phase != "deleted" { ro.phase = "read_only".into(); }
    for node in ro.nodes.values_mut() { node.actions.clear(); node.bindings.clear(); }
    ro
}

fn trim_revisions(revisions: &mut BTreeMap<u64, UiSnapshot>) {
    while revisions.len() > MAX_STORED_REVISIONS {
        if let Some(oldest) = revisions.keys().next().copied() { revisions.remove(&oldest); } else { break; }
    }
}

fn extract_slot_ids(val: &Value) -> Vec<String> {
    match val {
        Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
        Value::Array(arr) => arr.iter().filter_map(|v| v.as_str().filter(|s| !s.trim().is_empty()).map(ToString::to_string)).collect(),
        _ => Vec::new(),
    }
}

fn normalize_component_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if SUPPORTED_COMPONENTS.contains(&trimmed) { return trimmed.to_string(); }
    match trimmed.to_ascii_lowercase().as_str() {
        "input" | "textinput" | "text_input" | "textfield" | "text_field" | "textarea" | "textbox" => "TextField",
        "select" | "dropdown" | "radiogroup" | "radio_group" | "radio" | "picker" | "choicepicker" | "choice_picker" | "segmentedcontrol" => "ChoicePicker",
        "checkbox" | "check_box" | "toggle" | "switch" => "CheckBox",
        "datetime" | "date_time" | "datepicker" | "date_picker" | "timepicker" | "datetimeinput" | "date_time_input" => "DateTimeInput",
        "slider" | "range" => "Slider",
        "container" | "box" | "stack" | "vstack" | "div" | "form" | "column" => "Column",
        "hstack" | "flex" | "row" => "Row",
        "heading" | "title" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "label" | "paragraph" | "markdown" | "text" => "Text",
        "btn" | "submit" | "button" => "Button",
        "card" | "panel" | "section" => "Card",
        "divider" | "separator" | "hr" => "Divider",
        "list" => "List", "tabs" => "Tabs", "modal" | "dialog" => "Modal", "icon" => "Icon",
        "table" | "datatable" | "data_table" => "Table",
        "chart" | "graph" | "barchart" | "bar_chart" | "linechart" | "line_chart" | "piechart" | "pie_chart" | "donutchart" | "donut_chart" => "Chart",
        "metric" | "kpi" | "stat" | "statcard" | "stat_card" => "Metric",
        "badge" | "tag" | "pill" | "chip" => "Badge",
        "image" | "img" | "picture" | "photo" => "Image",
        "progress" | "progressbar" | "progress_bar" => "Progress",
        "accordion" | "collapsible" | "disclosure" | "details" => "Accordion",
        "callout" | "alert" | "banner" | "notice" => "Callout",
        _ => trimmed,
    }.to_string()
}

fn is_value_input_component(component: &str) -> bool {
    matches!(component, "DateTimeInput" | "TextField" | "Slider" | "ChoicePicker" | "CheckBox")
}

fn normalize_a2ui_message_envelope(obj: &Map<String, Value>) -> Option<Map<String, Value>> {
    if A2UI_ENVELOPE_OPS.iter().any(|op| obj.get(*op).and_then(Value::as_object).is_some()) { return None; }
    let op = map_str(obj, &["type", "op"]).filter(|op| A2UI_ENVELOPE_OPS.contains(op))?;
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

fn alias_prop(props: &mut Map<String, Value>, obj: &Map<String, Value>, target: &str, aliases: &[&str]) {
    if props.contains_key(target) { return; }
    if let Some(v) = aliases.iter().find_map(|k| props.remove(*k)).or_else(|| aliases.iter().find_map(|k| obj.get(*k).cloned())) {
        props.insert(target.into(), v);
    }
}

fn strip_value_input_actions(component: &str, actions: &mut BTreeMap<String, UiActionRef>, props: &mut Map<String, Value>) {
    if is_value_input_component(component) {
        actions.clear();
        props.remove("trigger");
        props.remove(INTERNAL_ACTION_EVENT_PROP);
    }
}

pub(crate) fn normalize_component_name_pub(raw: &str) -> String { normalize_component_name(raw) }

const KNOWN_COMPONENT_PROPS: &[&str] = &[
    "text", "label", "placeholder", "variant", "value", "options", "required",
    "minLength", "maxLength", "min", "max", "step", "steps", "axis",
    "displayStyle", "filterable", "name", "ariaLabel", "weight", "disabled",
    "tab_titles", "enableDate", "enableTime", "direction", "justify", "align",
    "gap", "message", "prompt", "payload", "validationRegexp",
    "columns", "rows", "sortable", "searchable", "compact", "caption",
    "chartType", "title", "series", "labels", "values", "xKey", "yKey", "unit", "showLegend",
    "delta", "trend", "tone", "showPercent", "subtitle", "defaultExpanded",
    "src", "url", "alt", "ratio", "aspectRatio", "fit", "width", "height",
];

fn normalize_chart_series_props(props: &mut Map<String, Value>) {
    let x_key = map_str(props, &["xKey"]).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let y_key = map_str(props, &["yKey"]).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(Value::Array(raw_series)) = props.get("series").cloned().filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
        let normalized: Vec<Value> = raw_series.into_iter().map(|item| match item {
            Value::Object(mut o) => {
                if (o.len() == 1 && o.contains_key("path")) || o.contains_key("call") { return Value::Object(o); }
                if !o.get("label").is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())) {
                    let keys = x_key.as_deref().into_iter().chain(["name", "title", "category", "x", "key"]);
                    for k in keys {
                        match o.get(k) {
                            Some(Value::String(s)) if !s.trim().is_empty() => { o.insert("label".into(), Value::String(s.clone())); break; }
                            Some(other) if is_dynamic_expr(other) => { o.insert("label".into(), other.clone()); break; }
                            Some(v @ (Value::Number(_) | Value::Bool(_))) => { o.insert("label".into(), Value::String(v.to_string())); break; }
                            _ => {}
                        }
                    }
                }
                if !o.get("value").is_some_and(|v| !v.is_null()) {
                    let keys = y_key.as_deref().into_iter().chain(["y", "count", "amount"]);
                    if let Some(v) = keys.filter_map(|k| o.get(k).filter(|v| !v.is_null()).cloned()).next() {
                        o.insert("value".into(), v);
                    }
                }
                Value::Object(o)
            }
            other => other,
        }).collect();
        props.insert("series".into(), Value::Array(normalized));
        return;
    }
    let Some(values) = props.get("values").and_then(Value::as_array).filter(|v| !v.is_empty()) else { return };
    let labels = props.get("labels").and_then(Value::as_array);
    let series: Vec<Value> = values.iter().enumerate().map(|(idx, val)| {
        let label = labels.and_then(|ls| ls.get(idx))
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .filter(|s| !s.trim().is_empty()).unwrap_or_else(|| format!("#{}", idx + 1));
        json!({"label": label, "value": val.clone()})
    }).collect();
    props.insert("series".into(), Value::Array(series));
}

/// Every option gets a label and a value, whether it is a text, a number or an object.
fn normalize_options(props: &mut Map<String, Value>) {
    let Some(Value::Array(raw)) = props.get("options") else { return };
    let options: Vec<Value> = raw.iter().filter_map(|item| match item {
        Value::String(s) if !s.trim().is_empty() => Some(json!({"label": s, "value": s})),
        Value::Number(n) => Some(json!({"label": n.to_string(), "value": n.to_string()})),
        Value::Object(o) if is_dynamic_expr(item) && (o.contains_key("call") || o.contains_key("path")) => Some(item.clone()),
        Value::Object(o) => {
            let mut o = o.clone();
            let label = ["label", "title", "text", "name", "value"].iter().find_map(|k| o.get(*k)).filter(|v| !v.is_null())?.clone();
            let label = if is_dynamic_expr(&label) { label } else { json!(value_to_display_string(&label)) };
            let value = o.get("value").or_else(|| o.get("id")).cloned().unwrap_or_else(|| label.clone());
            o.insert("value".into(), if value.is_number() { json!(value.to_string()) } else { value });
            o.insert("label".into(), label);
            Some(Value::Object(o))
        }
        _ => None,
    }).collect();
    if !options.is_empty() { props.insert("options".into(), Value::Array(options)); }
}

fn normalize_text_variant_props(props: &mut Map<String, Value>) {
    if let Some(norm) = props.get("variant").and_then(Value::as_str).and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
        "title" => Some("h3"), "subtitle" => Some("h5"), "heading" => Some("h2"), _ => None,
    }) {
        props.insert("variant".into(), Value::String(norm.to_string()));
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
    if raw_component == GROUP {
        let props = ["when", "each", "as", "index"].iter().filter_map(|k| Some(((*k).to_string(), obj.get(*k)?.clone()))).collect();
        let children = obj.get("children").map(extract_slot_ids).unwrap_or_default();
        return Ok(UiNodeSnapshot {
            instance_id: id.clone(), component_id: id, component: GROUP.into(), props,
            slots: [("children".to_string(), children)].into_iter().collect(),
            bindings: BTreeMap::new(), actions: BTreeMap::new(), validation_errors: Vec::new(),
        });
    }
    let raw_lc = raw_component.trim().to_ascii_lowercase();
    let component = normalize_component_name(raw_component);
    validate_supported_component(&component)?;
    let mut props = obj.get("props").and_then(Value::as_object).cloned().unwrap_or_default();
    for key in KNOWN_COMPONENT_PROPS {
        if !props.contains_key(*key) { if let Some(val) = obj.get(*key) { props.insert((*key).into(), val.clone()); } }
    }
    match raw_lc.as_str() {
        "barchart" | "bar_chart" => { props.entry("chartType").or_insert_with(|| json!("bar")); }
        "linechart" | "line_chart" => { props.entry("chartType").or_insert_with(|| json!("line")); }
        "piechart" | "pie_chart" => { props.entry("chartType").or_insert_with(|| json!("pie")); }
        "donutchart" | "donut_chart" => { props.entry("chartType").or_insert_with(|| json!("donut")); }
        "heading" | "title" => { props.entry("variant").or_insert_with(|| json!("h2")); }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => { props.entry("variant").or_insert_with(|| json!(raw_lc)); }
        "textarea" => { props.entry("variant").or_insert_with(|| json!("longText")); }
        _ => {}
    }
    match component.as_str() {
        "Chart" => {
            if !props.contains_key("chartType") {
                if let Some(t) = props.remove("type").or_else(|| obj.contains_key("component").then(|| obj.get("type").cloned()).flatten()) {
                    props.insert("chartType".into(), t);
                }
            }
            // A list of series may name the fields of rows which stand beside it.
            if let Some(rows) = obj.get("data").filter(|_| props.contains_key("series")) { props.entry("data").or_insert_with(|| rows.clone()); }
            alias_prop(&mut props, obj, "series", &["data", "points"]);
            normalize_chart_series_props(&mut props);
            props.entry("chartType").or_insert_with(|| json!("bar"));
        }
        "Badge" => alias_prop(&mut props, obj, "tone", &["color"]),
        "Text" => normalize_text_variant_props(&mut props),
        "Table" => {
            alias_prop(&mut props, obj, "rows", &["data", "items"]);
            if !props.contains_key("columns") {
                if let Some(c) = ["headers", "header", "cols"].iter().find_map(|k| props.remove(*k)) { props.insert("columns".into(), c); }
            }
            if !props.contains_key("caption") { if let Some(t) = props.remove("title") { props.insert("caption".into(), t); } }
            if let Some(Value::Array(raw_cols)) = props.get("columns").cloned() {
                let norm: Vec<Value> = raw_cols.into_iter().enumerate().filter_map(|(i, item)| match item {
                    Value::String(s) if !s.trim().is_empty() => Some(json!({"key": s, "label": s})),
                    Value::Object(mut o) => {
                        let key = map_str(&o, &["key", "dataIndex", "accessorKey", "accessor", "field", "id", "name", "label", "title", "header"])
                            .map(str::to_string).unwrap_or_else(|| format!("col_{i}"));
                        let label = map_str(&o, &["label", "title", "header", "name", "key", "field"]).map(str::to_string).unwrap_or_else(|| key.clone());
                        o.insert("key".into(), Value::String(key));
                        o.insert("label".into(), Value::String(label));
                        Some(Value::Object(o))
                    }
                    _ => None,
                }).collect();
                if !norm.is_empty() { props.insert("columns".into(), Value::Array(norm)); }
            }
        }
        "ChoicePicker" => {
            alias_prop(&mut props, obj, "options", &["items"]);
            normalize_options(&mut props);
        }
        "CheckBox" => alias_prop(&mut props, obj, "value", &["checked"]),
        "Accordion" => alias_prop(&mut props, obj, "title", &["label", "summary"]),
        "Slider" if !props.contains_key("steps") => {
            if let Some(step) = props.get("step").or_else(|| obj.get("step")).and_then(Value::as_f64) {
                let (min, max) = (props.get("min").and_then(Value::as_f64).unwrap_or(0.0), props.get("max").and_then(Value::as_f64).unwrap_or(100.0));
                if step.is_finite() && min.is_finite() && max.is_finite() && step > 0.0 && max > min {
                    props.insert("steps".into(), json!(((max - min) / step).round().max(1.0) as u64));
                }
            }
        }
        "DateTimeInput" if !props.contains_key("enableDate") && !props.contains_key("enableTime") => {
            props.insert("enableDate".into(), Value::Bool(true));
        }
        "Progress" => { props.entry("max").or_insert_with(|| json!(100)); }
        _ => {}
    }
    if let Some(checks) = obj.get("checks").or_else(|| props.get("checks")).cloned().filter(Value::is_array) {
        props.remove("checks");
        props.insert(INTERNAL_CHECKS_PROP.into(), checks);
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

    let sets = take_prop(obj, &mut props, "set").filter(|v| v.as_array().is_some_and(|sets| !sets.is_empty()));
    let changes_state = sets.is_some();
    if let Some(sets) = sets { props.insert(INTERNAL_SET_PROP.into(), sets); }

    let mut actions = BTreeMap::new();
    if let Some(raw_actions) = obj.get("actions").and_then(Value::as_object) {
        for (a_name, a_val) in raw_actions {
            if let Ok(a_ref) = serde_json::from_value::<UiActionRef>(a_val.clone()) {
                actions.insert(a_name.clone(), a_ref);
            } else if let Some(action_id) = a_val.as_str() {
                actions.insert(a_name.clone(), UiActionRef { instance_id: id.clone(), action_id: action_id.to_string(), local: false });
            }
        }
    }
    let action_id_val = take_prop(obj, &mut props, "action_id");
    let action_val = take_prop(obj, &mut props, "action")
        .or_else(|| take_prop(obj, &mut props, "onClick"))
        .or_else(|| take_prop(obj, &mut props, "onPress"))
        .or_else(|| take_prop(obj, &mut props, "onSubmit"));
    if let Some(action_id) = action_id_val.as_ref().or(action_val.as_ref()).and_then(Value::as_str) {
        actions.entry("action".into()).or_insert(UiActionRef { instance_id: id.clone(), action_id: action_id.to_string(), local: false });
    } else if let Some(action_obj) = action_val.as_ref().and_then(Value::as_object) {
        let action_name = action_obj.get("event").and_then(|e| e.get("name")).and_then(Value::as_str).unwrap_or("action");
        actions.entry("action".into()).or_insert(UiActionRef { instance_id: id.clone(), action_id: action_name.to_string(), local: false });
        props.insert(INTERNAL_ACTION_EVENT_PROP.into(), Value::Object(action_obj.clone()));
    }
    if component == "Button" && actions.is_empty() {
        actions.insert("action".into(), UiActionRef { instance_id: id.clone(), action_id: id.clone(), local: changes_state });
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

    fn shown(&self, data_model: &Value, acting: Option<(&str, &Value)>) -> Result<Projection, String> {
        project_surface_nodes(self.source_root(), self.source_nodes(), &self.pictures, data_model, acting)
    }

    fn record_revision(&mut self, rev: u64, snap: &UiSnapshot) {
        push_revision(&mut self.revisions, &mut self.live_revisions, rev, snap);
    }
}

fn load_surface_record(store: &Store, conversation_id: &str, surface_id: &str) -> Result<(String, Option<StoredUiSurface>), String> {
    let key = surface_storage_key(conversation_id, surface_id);
    let mut rec = store.get_module_record::<StoredUiSurface>(KIND_UI_SURFACE, &key).map_err(|e| e.to_string())?;
    if let Some(stored) = &mut rec {
        for shown in std::iter::once(&mut stored.current).chain(stored.revisions.values_mut()).chain(stored.live_revisions.values_mut()) { settle_older(&mut shown.nodes); }
    }
    Ok((key, rec))
}

const SURFACE_MOVED_ON: &str = "revision conflict";

/// Which version of a surface a change was worked out from.
#[derive(Debug, PartialEq, Deserialize)]
struct SurfaceVersion { identity: UiSurfaceIdentity, revision: u64 }

fn version_of(stored: &StoredUiSurface) -> SurfaceVersion {
    SurfaceVersion { identity: stored.current.identity.clone(), revision: stored.current.revision }
}

/// A click and an arriving reply can change one surface at the same time. Nobody writes over a version
/// that they have not read: whoever comes second reads again and counts from there.
fn put_surface(tx: &nola_store::StoreTx<'_>, key: &str, read: Option<&SurfaceVersion>, next: &StoredUiSurface) -> Result<(), nola_store::StoreError> {
    #[derive(Deserialize)]
    struct Current { current: SurfaceVersion }
    let now = tx.get_module_record::<Current>(KIND_UI_SURFACE, key)?.map(|row| row.current);
    if now.as_ref() != read { return Err(nola_store::StoreError::Other(SURFACE_MOVED_ON.into())); }
    tx.put_module_record(KIND_UI_SURFACE, key, next)
}

fn until_written<T>(mut change: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut result = change();
    for _ in 1..8 {
        if !result.as_ref().is_err_and(|e| e.ends_with(SURFACE_MOVED_ON)) { break; }
        result = change();
    }
    result
}

fn load_active_surface(
    store: &Store, identity: &UiSurfaceIdentity, expected_rev: Option<u64>, deleted_err: &str, check_owner: bool,
) -> Result<(String, StoredUiSurface), String> {
    let (key, stored_opt) = load_surface_record(store, &identity.owner.conversation_id, &identity.surface_id)?;
    let stored = stored_opt.ok_or_else(|| "UI surface not found".to_string())?;
    if check_owner && stored.current.identity.owner != identity.owner { return Err("UI surface owner mismatch".into()); }
    if stored.current.phase == "deleted" { return Err(deleted_err.into()); }
    if stored.current.identity.generation != identity.generation {
        return Err(format!("generation conflict: expected {}, actual {}", identity.generation, stored.current.identity.generation));
    }
    if let Some(expected) = expected_rev.filter(|r| *r != stored.current.revision) {
        return Err(format!("revision conflict: expected {expected}, actual {}", stored.current.revision));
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

/// `read` is the version that the nodes and the data were taken from, if they were.
#[allow(clippy::too_many_arguments)]
fn upsert_ui_surface_with_options(
    store: &Store, owner: UiSurfaceOwner, surface_id: &str, summary: &str,
    root_instance_id: Option<String>, mut raw_nodes: BTreeMap<String, UiNodeSnapshot>,
    mut data_model: Value, send_data_model: bool, pictures: BTreeSet<String>, read: Option<Option<SurfaceVersion>>,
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
    let version = existing.as_ref().map(version_of);
    if read.is_some_and(|read| read != version) { return Err(SURFACE_MOVED_ON.into()); }
    if existing.as_ref().is_none_or(|prev| prev.current.phase == "deleted") {
        let active_count = list_conversation_surfaces(store, &owner.conversation_id).into_iter().filter(|s| s.phase != "deleted").count();
        if active_count >= MAX_ACTIVE_SURFACES_PER_CONVERSATION {
            return Err(format!("conversation '{}' already has the maximum {} active UI surfaces", owner.conversation_id, MAX_ACTIVE_SURFACES_PER_CONVERSATION));
        }
    }

    let mut kept = BTreeSet::new();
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
            if same_run {
                // The next part of a reply that is still arriving repeats the state it began with.
                for key in &prev.kept {
                    if let (Some(value), Some(slot)) = (prev.data_model.get(key), data_model.get_mut(key)) { *slot = value.clone(); }
                }
                kept = prev.kept;
            }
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
    let Projection { root: projected_root, nodes: projected, .. } = project_surface_nodes(root_instance_id.as_deref(), &raw_nodes, &pictures, &data_model, None)?;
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
        for map in [&mut revisions, &mut live_revisions] {
            map.retain(|_, s| s.identity.owner.originating_run_id != owner.originating_run_id);
            while map.len() > 1 {
                if let Some(oldest) = map.keys().next().copied() { map.remove(&oldest); } else { break; }
            }
        }
    }

    push_revision(&mut revisions, &mut live_revisions, revision, &snapshot);
    let stored = StoredUiSurface {
        storage_key: key.clone(), conversation_id: owner.conversation_id, surface_id: surface_id.to_string(),
        current: snapshot.clone(), data_model, revisions, updated_at_ms: now_ms(),
        base_nodes: raw_nodes, base_root_id: root_instance_id, send_data_model, live_revisions, kept, local_revision: None, pictures,
    };
    store.with_write_tx(|tx| put_surface(tx, &key, version.as_ref(), &stored)).map_err(|e| e.to_string())?;
    Ok(snapshot)
}

/// An interface that is only looked at and never saved.
pub(crate) fn draw_unsaved(spec: &Value) -> Result<UiSnapshot, String> {
    let (root, mut nodes) = build_nodes_from_spec(spec)?;
    let mut data_model = spec.get("data_model").cloned().unwrap_or_else(|| json!({}));
    let mut pictures = BTreeSet::new();
    collect_picture_addresses(spec, &mut pictures);
    auto_bind_unbound_input_nodes(&mut nodes, &mut data_model);
    let Projection { root, nodes, .. } = project_surface_nodes(root.as_deref(), &nodes, &pictures, &data_model, None)?;
    Ok(UiSnapshot {
        identity: UiSurfaceIdentity {
            owner: UiSurfaceOwner {
                authority_id: String::new(), conversation_id: String::new(), participant_id: String::new(), context_id: String::new(),
                originating_run_id: String::new(), message_id: String::new(), part_id: String::new(),
            },
            surface_id: String::new(), generation: 1,
        },
        revision: 1, catalog_id: DEFAULT_CATALOG_ID.into(), catalog_digest: catalog_digest(),
        phase: "ready".into(), root_instance_id: root, nodes, summary: String::new(),
    })
}

pub fn apply_a2ui_messages(store: &Store, owner: UiSurfaceOwner, messages: &[Value]) -> Result<Option<UiSnapshot>, String> {
    until_written(|| try_apply_a2ui_messages(store, owner.clone(), messages))
}

fn try_apply_a2ui_messages(store: &Store, mut owner: UiSurfaceOwner, messages: &[Value]) -> Result<Option<UiSnapshot>, String> {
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
        read: Option<Option<SurfaceVersion>>,
        pictures: BTreeSet<String>,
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
            let existing = load_surface_record(store, conv_id, sid)?.1;
            self.read = Some(existing.as_ref().map(version_of));
            if let Some(prev) = existing {
                self.base_nodes = if prev.base_nodes.is_empty() { prev.current.nodes } else { prev.base_nodes };
                self.root_id = prev.base_root_id.or(prev.current.root_instance_id);
                self.data_model = prev.data_model;
                self.send_data_model = prev.send_data_model;
                self.summary = prev.current.summary;
                self.pictures.extend(prev.pictures);
            }
            self.loaded = true;
            Ok(())
        }
    }
    let mut b = Batch {
        sid: None, base_nodes: BTreeMap::new(), root_id: None, data_model: json!({}),
        send_data_model: false, summary: "Interactive UI Surface".into(), deleted: false, loaded: false, read: None, pictures: BTreeSet::new(),
    };

    for msg in messages {
        collect_picture_addresses(msg, &mut b.pictures);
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
    Ok(Some(upsert_ui_surface_with_options(store, owner, &sid, &b.summary, b.root_id, b.base_nodes, b.data_model, b.send_data_model, b.pictures, b.read)?))
}

pub fn list_conversation_surfaces(store: &Store, conversation_id: &str) -> Vec<UiSnapshot> {
    let prefix = format!("{conversation_id}::");
    store
        .list_module_records_with_prefix::<StoredUiSurface>(KIND_UI_SURFACE, &prefix)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.conversation_id == conversation_id)
        .map(|mut s| { settle_older(&mut s.current.nodes); s.current })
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
    let (_, stored) = load_active_surface(store, &input.identity, Some(input.expected_surface_revision), "cannot preview a deleted UI surface", false)?;
    let mut draft_model = stored.data_model.clone();
    apply_edits_to_model(&stored, &mut draft_model, &input.edits)?;
    let shown = stored.shown(&draft_model, None)?;
    let mut snapshot = stored.current.clone();
    snapshot.root_instance_id = shown.root;
    snapshot.nodes = shown.nodes;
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
    // Only a click that changes the state alone may count from a newer version. Anything that is sent needs the version the person saw.
    if interaction.action.as_ref().is_some_and(|a| a.local) { return until_written(|| try_commit_ui_submission(store, interaction, queue)); }
    try_commit_ui_submission(store, interaction, queue)
}

fn try_commit_ui_submission(
    store: &Store, interaction: &UiInteraction, queue: Option<(&str, &str)>,
) -> Result<CommittedInteraction, String> {
    let interaction_bytes = serde_json::to_vec(interaction).map_or(0, |v| v.len());
    if interaction_bytes > MAX_INTERACTION_PAYLOAD_BYTES {
        return Err(format!("UI interaction payload exceeds {} byte budget ({} bytes)", MAX_INTERACTION_PAYLOAD_BYTES, interaction_bytes));
    }

    // A click that only changes the state counts from the state as it is now. While a reply arrives,
    // the surface is often one revision ahead of what the person saw.
    let claims_local = interaction.action.as_ref().is_some_and(|a| a.local);
    let expected = (!claims_local).then_some(interaction.expected_surface_revision);
    let (key, mut stored) = load_active_surface(store, &interaction.identity, expected, "cannot interact with a deleted UI surface", true)?;
    let revision = stored.current.revision;
    let mut next_model = stored.data_model.clone();
    apply_edits_to_model(&stored, &mut next_model, &interaction.edits)?;
    if stored.send_data_model && !next_model.is_object() {
        return Err("sendDataModel requires data_model to remain a JSON object".into());
    }

    let acting = interaction.action.as_ref().map(|a| (a.instance_id.as_str(), &Value::Null));
    let Projection { root: mut projected_root, nodes: mut projected_nodes, sets } =
        stored.shown(&next_model, acting)?;
    let mut local = false;
    if let Some(ref act) = interaction.action {
        let target_node = projected_nodes.get(&act.instance_id)
            .ok_or_else(|| format!("action '{}' not found on node '{}'", act.action_id, act.instance_id))?;
        if target_node.props.get("disabled") == Some(&Value::Bool(true)) {
            return Err(format!("UI node '{}' is disabled", act.instance_id));
        }
        local = target_node.actions.values().find(|a| a.action_id == act.action_id)
            .ok_or_else(|| format!("action '{}' not found on node '{}'", act.action_id, act.instance_id))?.local;
    }
    if claims_local && !local && revision != interaction.expected_surface_revision {
        return Err(format!("revision conflict: expected {}, actual {revision}", interaction.expected_surface_revision));
    }
    if interaction.action.is_some() && !local {
        let source_nodes = stored.source_nodes();
        let all_errors: Vec<String> = projected_nodes.values()
            .filter(|n| is_value_input_component(&n.component)
                || source_nodes.get(&n.component_id).is_some_and(|src| src.props.contains_key(INTERNAL_CHECKS_PROP)))
            .flat_map(|n| n.validation_errors.iter().cloned())
            .collect();
        if !all_errors.is_empty() { return Err(format!("validation failed: {}", all_errors.join("; "))); }
    }
    // What is sent is what the person saw when they clicked, not what the click changed.
    let clicked_nodes = (!local && !sets.is_empty()).then(|| projected_nodes.clone());
    if !sets.is_empty() {
        for (pointer, value) in sets { json_pointer_set(&mut next_model, &pointer, value); }
        let shown = stored.shown(&next_model, None)?;
        (projected_root, projected_nodes) = (shown.root, shown.nodes);
    }
    let payload_size = serde_json::to_vec(&json!({ "nodes": &projected_nodes, "data_model": &next_model })).map_or(0, |v| v.len());
    if payload_size > MAX_SURFACE_PAYLOAD_BYTES {
        return Err(format!("UI surface serialized payload exceeds {MAX_SURFACE_PAYLOAD_BYTES} byte budget ({payload_size} bytes)"));
    }

    let action_id = interaction.action.as_ref().filter(|_| !local).map(|a| a.action_id.clone());
    if let (Some(before), Some(after)) = (stored.data_model.as_object(), next_model.as_object()) {
        stored.kept.extend(after.iter().filter(|(key, value)| before.get(*key) != Some(*value)).map(|(key, _)| key.clone()));
    }
    let next_rev = revision + 1;
    // Many clicks on a counter are not many versions of the surface.
    if let Some(last) = stored.local_revision.take().filter(|_| local) {
        stored.revisions.remove(&last);
        stored.live_revisions.remove(&last);
    }
    if local { stored.local_revision = Some(next_rev); }
    stored.current.revision = next_rev;
    stored.current.root_instance_id = projected_root;
    stored.current.nodes = projected_nodes;
    stored.data_model = next_model;
    let snap_for_rev = stored.current.clone();
    stored.record_revision(next_rev, &snap_for_rev);
    stored.updated_at_ms = now_ms();
    let mut shared_model = stored.data_model.clone();
    if let Some(model) = shared_model.as_object_mut() { model.remove(CONSTANTS_KEY); }
    let a2ui_client_data_model = (stored.send_data_model && action_id.is_some()).then(|| json!({
        "version": "v0.9", "surfaces": { stored.surface_id.clone(): shared_model.clone() }
    }));

    let submission_text = interaction.action.as_ref().filter(|_| !local).map(|action| {
        let nodes = clicked_nodes.as_ref().unwrap_or(&stored.current.nodes);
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
            // What the person filled in, by the names they saw. The rest of the state goes along unseen.
            for key in shared_model.as_object().into_iter().flatten().map(|(key, _)| key) {
                let path = format!("/{}", key.replace('~', "~0").replace('/', "~1"));
                let mut fields: Vec<_> = nodes.values().filter_map(|n| {
                    let bound = n.bindings.get("value")?;
                    let inside = bound.strip_prefix(&path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                    inside.then(|| (bound, n.props.get("label").and_then(Value::as_str).unwrap_or(bound.rsplit('/').next().unwrap_or(key))))
                }).collect();
                fields.dedup_by(|a, b| a.0 == b.0);
                for (bound, label) in fields {
                    let display = json_pointer_get(&shared_model, bound).map(value_to_display_string).unwrap_or_default();
                    if !display.trim().is_empty() { lines.push(format!("{label}: {display}")); }
                }
            }
        }
        lines.join("\n")
    });
    let summary = submission_text.clone().unwrap_or_else(|| stored.current.summary.clone());
    let committed = CommittedInteraction { submission_text, snapshot: stored.current.clone(), data_model: shared_model, action_id, summary, a2ui_client_data_model };
    store.with_write_tx(|tx| {
        put_surface(tx, &key, Some(&SurfaceVersion { identity: interaction.identity.clone(), revision }), &stored)?;
        // A local click has no text, so it never enters the queue of the model.
        if let (Some((queue_key, command_id)), Some(text)) = (queue, committed.submission_text.as_ref()) {
            let mut entries = tx.get_kv(queue_key)?.unwrap_or_else(|| json!([]));
            let fifo = entries.as_array_mut().ok_or_else(|| nola_store::StoreError::Other("invalid command queue".into()))?;
            if command_id.is_empty() || fifo.iter().any(|e| e["command_id"] == command_id) {
                return Err(nola_store::StoreError::Other("invalid or duplicate submission id".into()));
            }
            let message_id = format!("ui:{command_id}:user");
            let item = json!({"type":"ui_action","id":message_id,"action":{"action_id":committed.action_id,"summary":text,"surface":{"identity":interaction.identity,"revision":next_rev}}});
            let payload = json!({"type":"submission","submission":{"type":"user_input","submission_id":command_id,"items":[item]}});
            fifo.push(json!({"session_id":interaction.identity.owner.conversation_id,"kind":"user_input","command_id":command_id,"user_message_id":message_id,"submission_text":text,
                "model_action":committed.model_action(),"payload_json":payload.to_string()}));
            tx.set_kv(queue_key, &entries)?;
        }
        Ok(())
    }).map_err(|e| e.to_string())?;
    Ok(committed)
}

pub fn delete_ui_surface(store: &Store, conversation_id: &str, surface_id: &str) -> Result<Option<UiSnapshot>, String> {
    until_written(|| try_delete_ui_surface(store, conversation_id, surface_id))
}

fn try_delete_ui_surface(store: &Store, conversation_id: &str, surface_id: &str) -> Result<Option<UiSnapshot>, String> {
    let (key, Some(mut stored)) = load_surface_record(store, conversation_id, surface_id)? else { return Ok(None); };
    let read = version_of(&stored);
    stored.current.revision += 1;
    stored.current.phase = "deleted".into();
    stored.current.root_instance_id = None;
    stored.current.nodes.clear();
    stored.base_nodes.clear();
    stored.base_root_id = None;
    let del_snap = stored.current.clone();
    stored.record_revision(del_snap.revision, &del_snap);
    stored.updated_at_ms = now_ms();
    store.with_write_tx(|tx| put_surface(tx, &key, Some(&read), &stored)).map_err(|e| e.to_string())?;
    Ok(Some(stored.current))
}

pub fn render_ui_surface_for_owner(store: &Store, mut owner: UiSurfaceOwner, args: &Value) -> Result<Option<UiSnapshot>, String> {
    if let Some(msgs) = args.get("messages").and_then(Value::as_array) { return apply_a2ui_messages(store, owner, msgs); }
    if A2UI_ENVELOPE_OPS.iter().any(|op| args.get(*op).is_some()) { return apply_a2ui_messages(store, owner, std::slice::from_ref(args)); }
    let a = Args(args);
    let surface_id = a.str_any_trimmed(&["surface_id", "surfaceId", "id"]).map(str::to_string)
        .unwrap_or_else(|| format!("surface-{}", &new_id()[..8]));
    owner.part_id = format!("part-{surface_id}");
    let data_model = args.get("data_model").or_else(|| args.get("dataModel")).or_else(|| args.get("data")).cloned().unwrap_or_else(|| json!({}));
    let (root_id, nodes) = build_nodes_from_spec(args)?;
    let mut pictures = BTreeSet::new();
    collect_picture_addresses(args, &mut pictures);
    until_written(|| upsert_ui_surface_with_options(
        store, owner.clone(), &surface_id, a.str_or("summary", "Interactive UI Surface"), root_id.clone(), nodes.clone(), data_model.clone(),
        a.bool_any(&["sendDataModel", "send_data_model"], false), pictures.clone(), None,
    )).map(Some)
}
