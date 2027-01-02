// SPDX-License-Identifier: AGPL-3.0-only
//! Streaming Fault-Tolerant JSX/MDX-like Intelligent UI Compiler.
//!
//! Incrementally extracts inline ```` ```nola-ui ```` / ```` ```a2ui ```` fenced blocks from
//! assistant markdown streams without leaking fence markers or partial JSX into visible prose,
//! and compiles partial or complete JSX trees into authoritative A2UI surface specs
//! with deterministic node IDs (Anti Snap-back) and reactive pure-function bindings.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

mod expr;
mod jsx;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::a2ui::{normalize_component_name_pub, GROUP, SUPPORTED_COMPONENTS};
use expr::{call, options_list, Handler, Scanner, EVENT};
use jsx::{merge_state, JsxElement, JsxNode, JsxParser};

const DEFAULT_THROTTLE_BYTES: usize = 72;
const DEFAULT_THROTTLE_INTERVAL_MS: u64 = 100;
const MAX_JSX_DEPTH: usize = 32;
const MAX_JSX_NODES: usize = 512;
const MAX_UI_FENCE_BYTES: usize = 256 * 1024;
const MAX_FENCE_LINE_BYTES: usize = 4 * 1024;

/// A compiled UI surface update emitted during or at the end of a fenced UI block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamingUiUpdate {
    pub surface_id: String,
    pub spec: Value,
    pub is_final: bool,
    #[serde(default)]
    pub is_delete: bool,
}

/// Output produced by feeding a text delta (or finishing) into `StreamingUiCompiler`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamingUiOutput {
    /// Clean assistant markdown prose outside `nola-ui` / `a2ui` fences.
    pub visible_text_delta: String,
    /// Zero or more compiled A2UI surface updates ready for `a2ui::render_ui_surface_for_owner`
    /// (or `a2ui::delete_ui_surface` when `is_delete` is `true`).
    pub updates: Vec<StreamingUiUpdate>,
}

enum FenceState {
    Outside {
        at_line_start: bool,
        pending: String,
    },
    InMarkdownFence {
        fence_char: u8,
        fence_len: usize,
        at_line_start: bool,
        line_buf: String,
    },
    Inside {
        fence_len: usize,
        surface_id: String,
        has_explicit_surface_id: bool,
        buffer: String,
        closing_buf: String,
        at_line_start: bool,
        last_compiled_len: usize,
        last_compiled_at: Option<Instant>,
        last_emitted_spec: Option<Value>,
        truncated: bool,
    },
}

impl FenceState {
    fn outside() -> Self {
        Self::Outside { at_line_start: true, pending: String::new() }
    }

    fn inside(fence_len: usize, surface_id: String, has_explicit_surface_id: bool) -> Self {
        Self::Inside {
            fence_len,
            surface_id,
            has_explicit_surface_id,
            buffer: String::new(),
            closing_buf: String::new(),
            at_line_start: true,
            last_compiled_len: 0,
            last_compiled_at: None,
            last_emitted_spec: None,
            truncated: false,
        }
    }
}

#[derive(Default)]
struct VisibleFilter {
    trailing_newlines: usize,
    just_closed_ui_fence: bool,
}

impl VisibleFilter {
    fn flush_buf(&mut self, out: &mut String, buf: &mut String) {
        self.push_str(out, buf);
        buf.clear();
    }
    fn push_str(&mut self, out: &mut String, text: &str) {
        if self.just_closed_ui_fence
            && text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            && text.contains('\n')
        {
            for ch in text.chars() {
                if ch == '\n' && self.trailing_newlines < 2 {
                    out.push('\n');
                    self.trailing_newlines += 1;
                }
            }
            return;
        }
        for ch in text.chars() {
            self.push_char(out, ch);
        }
    }

    fn push_char(&mut self, out: &mut String, ch: char) {
        if self.just_closed_ui_fence {
            if matches!(ch, '\r' | '\n') {
                if self.trailing_newlines < 2 {
                    out.push(ch);
                    if ch == '\n' {
                        self.trailing_newlines += 1;
                    }
                }
                return;
            }
            self.just_closed_ui_fence = false;
        }
        out.push(ch);
        if ch == '\n' {
            self.trailing_newlines = self.trailing_newlines.saturating_add(1);
        } else if ch != '\r' {
            self.trailing_newlines = 0;
        }
    }
}

/// Incremental stream processor that strips ```` ```nola-ui ```` / ```` ```a2ui ```` blocks from
/// assistant text deltas and compiles them into progressively growing A2UI surface specs.
pub struct StreamingUiCompiler {
    state: FenceState,
    next_surface_index: usize,
    min_delta_bytes: usize,
    min_interval: Duration,
    surface_prefix: String,
    visible: VisibleFilter,
}

impl Default for StreamingUiCompiler {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingUiCompiler {
    pub fn new() -> Self {
        Self {
            state: FenceState::outside(),
            next_surface_index: 1,
            min_delta_bytes: DEFAULT_THROTTLE_BYTES,
            min_interval: Duration::from_millis(DEFAULT_THROTTLE_INTERVAL_MS),
            surface_prefix: "inline_ui".to_string(),
            visible: VisibleFilter::default(),
        }
    }

    pub fn with_surface_prefix(prefix: impl Into<String>) -> Self {
        let clean = sanitize_id(&prefix.into());
        Self {
            surface_prefix: if clean.is_empty() {
                "inline_ui".to_string()
            } else {
                clean
            },
            ..Self::new()
        }
    }

    /// Returns the `surface_id` of the currently streaming fenced UI block, if any.
    pub fn active_surface_id(&self) -> Option<&str> {
        match &self.state {
            FenceState::Inside { surface_id, .. } => Some(surface_id.as_str()),
            _ => None,
        }
    }

    /// Number of inline UI surfaces started so far in this stream.
    pub fn surface_count(&self) -> usize {
        self.next_surface_index.saturating_sub(1)
    }

    /// Process an incremental chunk of assistant text.
    pub fn push_delta(&mut self, delta: &str) -> StreamingUiOutput {
        let mut out = StreamingUiOutput::default();
        if delta.is_empty() {
            return out;
        }

        for ch in delta.chars() {
            let mut closed_ui_fence = false;
            let transition = match &mut self.state {
                FenceState::Outside { at_line_start, pending } => {
                    if *at_line_start {
                        pending.push(ch);
                        if ch == '\n' {
                            if let Some((fence_len, explicit_id)) = parse_open_ui_fence(pending) {
                                let idx = self.next_surface_index;
                                self.next_surface_index += 1;
                                let (sid, has_explicit) = match explicit_id {
                                    Some(id) => (id, true),
                                    None => (format!("{}_{idx}", self.surface_prefix), false),
                                };
                                Some(FenceState::inside(fence_len, sid, has_explicit))
                            } else if let Some((fence_char, fence_len)) =
                                parse_open_markdown_fence(pending)
                            {
                                self.visible.flush_buf(&mut out.visible_text_delta, pending);
                                Some(FenceState::InMarkdownFence {
                                    fence_char,
                                    fence_len,
                                    at_line_start: true,
                                    line_buf: String::new(),
                                })
                            } else {
                                self.visible.flush_buf(&mut out.visible_text_delta, pending);
                                None
                            }
                        } else if pending.len() > MAX_FENCE_LINE_BYTES
                            || !is_any_open_fence_prefix(pending)
                        {
                            self.visible.flush_buf(&mut out.visible_text_delta, pending);
                            *at_line_start = false;
                            None
                        } else {
                            None
                        }
                    } else {
                        self.visible.push_char(&mut out.visible_text_delta, ch);
                        if ch == '\n' {
                            *at_line_start = true;
                        }
                        None
                    }
                }
                FenceState::InMarkdownFence { fence_char, fence_len, at_line_start, line_buf } => {
                    self.visible.push_char(&mut out.visible_text_delta, ch);
                    if !*at_line_start {
                        if ch == '\n' {
                            *at_line_start = true;
                            line_buf.clear();
                        }
                        None
                    } else if ch == '\n' {
                        let closed = is_complete_close_fence_char(line_buf, *fence_char, *fence_len);
                        line_buf.clear();
                        closed.then(FenceState::outside)
                    } else {
                        if line_buf.len() < MAX_FENCE_LINE_BYTES {
                            line_buf.push(ch);
                        }
                        if !is_close_fence_prefix_char(line_buf, *fence_char) {
                            line_buf.clear();
                            *at_line_start = false;
                        }
                        None
                    }
                }
                FenceState::Inside {
                    fence_len,
                    surface_id,
                    has_explicit_surface_id,
                    buffer,
                    closing_buf,
                    at_line_start,
                    truncated,
                    ..
                } => {
                    if !*at_line_start {
                        let mut buf = [0u8; 4];
                        append_bounded(buffer, ch.encode_utf8(&mut buf), truncated);
                        if ch == '\n' {
                            *at_line_start = true;
                        }
                        None
                    } else {
                        closing_buf.push(ch);
                        if ch == '\n' {
                            if is_complete_close_fence_char(closing_buf, b'`', *fence_len) {
                                if let Ok(update) = compile_inline_jsx_update(
                                    surface_id,
                                    *has_explicit_surface_id,
                                    buffer,
                                    true,
                                ) {
                                    out.updates.push(update);
                                }
                                closed_ui_fence = true;
                                Some(FenceState::outside())
                            } else {
                                flush_bounded(buffer, closing_buf, truncated);
                                None
                            }
                        } else if closing_buf.len() > MAX_FENCE_LINE_BYTES
                            || !is_close_fence_prefix_char(closing_buf, b'`')
                        {
                            flush_bounded(buffer, closing_buf, truncated);
                            *at_line_start = false;
                            None
                        } else {
                            None
                        }
                    }
                }
            };

            if let Some(next_state) = transition {
                self.state = next_state;
                if closed_ui_fence {
                    self.visible.just_closed_ui_fence = true;
                }
            }
        }

        // Emit a throttled partial update if still inside a fence.
        if let FenceState::Inside {
            surface_id,
            has_explicit_surface_id,
            buffer,
            last_compiled_len,
            last_compiled_at,
            last_emitted_spec,
            ..
        } = &mut self.state
        {
            let grew = buffer.len().saturating_sub(*last_compiled_len);
            let waited = |interval: Duration| last_compiled_at.is_none_or(|t| t.elapsed() >= interval);
            // A control that is complete is shown at once, so that it can be used while the rest arrives.
            let complete = buffer.trim_end().ends_with(['>', ';']) && waited(self.min_interval / 3);
            if grew > 0 && (complete || grew >= self.min_delta_bytes && waited(self.min_interval)) {
                *last_compiled_len = buffer.len();
                *last_compiled_at = Some(Instant::now());
                if let Ok(update) =
                    compile_inline_jsx_update(surface_id, *has_explicit_surface_id, buffer, false)
                {
                    *surface_id = update.surface_id.clone();
                    if last_emitted_spec.as_ref() != Some(&update.spec) {
                        *last_emitted_spec = Some(update.spec.clone());
                        out.updates.push(update);
                    }
                }
            }
        }

        out
    }

    /// Flush any buffered trailing text or unclosed UI fence at the end of the assistant stream.
    pub fn finish(&mut self) -> StreamingUiOutput {
        let mut out = StreamingUiOutput::default();
        match std::mem::replace(&mut self.state, FenceState::outside()) {
            FenceState::Outside { pending, .. } if !pending.is_empty() => {
                self.visible.push_str(&mut out.visible_text_delta, &pending);
            }
            FenceState::Inside {
                fence_len,
                surface_id,
                has_explicit_surface_id,
                mut buffer,
                closing_buf,
                mut truncated,
                ..
            } => {
                if !is_complete_close_fence_char(&closing_buf, b'`', fence_len) {
                    append_bounded(&mut buffer, &closing_buf, &mut truncated);
                }
                if let Ok(update) =
                    compile_inline_jsx_update(&surface_id, has_explicit_surface_id, &buffer, true)
                {
                    out.updates.push(update);
                }
                self.visible.just_closed_ui_fence = true;
            }
            _ => {}
        }
        out
    }
}

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect()
}

fn append_bounded(buffer: &mut String, chunk: &str, truncated: &mut bool) {
    if !*truncated {
        if buffer.len().saturating_add(chunk.len()) <= MAX_UI_FENCE_BYTES {
            buffer.push_str(chunk);
        } else {
            *truncated = true;
        }
    }
}

fn flush_bounded(buffer: &mut String, chunk: &mut String, truncated: &mut bool) {
    append_bounded(buffer, chunk, truncated);
    chunk.clear();
}

fn strip_up_to_3_spaces(s: &str) -> &str {
    let spaces = s.bytes().take(3).take_while(|&b| b == b' ').count();
    &s[spaces..]
}

fn is_any_open_fence_prefix(s: &str) -> bool {
    let stripped = strip_up_to_3_spaces(s);
    let Some(&first) = stripped.as_bytes().first() else {
        return true;
    };
    if first != b'`' && first != b'~' {
        return false;
    }
    let run = stripped.bytes().take_while(|&b| b == first).count();
    if run < 3 {
        stripped.len() == run
    } else {
        first != b'`' || !stripped[run..].as_bytes().contains(&b'`')
    }
}

fn parse_open_markdown_fence(s: &str) -> Option<(u8, usize)> {
    let stripped = strip_up_to_3_spaces(s.trim_end_matches(['\r', '\n']));
    let first = *stripped.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let run = stripped.bytes().take_while(|&b| b == first).count();
    if run < 3 || (first == b'`' && stripped[run..].as_bytes().contains(&b'`')) {
        return None;
    }
    Some((first, run))
}

/// Parse a complete opening UI fence line (e.g. ```` ```nola-ui ````, ```` ````NOLA-UI id="budget" ````,
/// ```` ```a2ui surface_id="budget" ````). Returns `Some((fence_len, explicit_surface_id))` if the
/// line opens an inline UI fence, or `None` otherwise.
fn parse_open_ui_fence(s: &str) -> Option<(usize, Option<String>)> {
    let (ch, backticks) = parse_open_markdown_fence(s)?;
    if ch != b'`' {
        return None;
    }
    let stripped = strip_up_to_3_spaces(s.trim_end_matches(['\r', '\n']));
    let after = stripped[backticks..].trim_start_matches([' ', '\t']);
    let lower = after.to_ascii_lowercase();
    let rest = ["nola-ui", "a2ui"].iter().find_map(|target| {
        lower.starts_with(target).then(|| &after[target.len()..]).filter(|r| {
            r.is_empty() || r.starts_with([' ', '\t'])
        })
    })?;
    let rest = rest.trim();
    Some((backticks, (!rest.is_empty()).then(|| extract_fence_surface_id(rest)).flatten()))
}

fn extract_fence_surface_id(info: &str) -> Option<String> {
    let mut sc = Scanner::new(info);
    while sc.pos < sc.src.len() {
        sc.skip_ws();
        let key = sc.take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        sc.skip_ws();
        if sc.peek() != Some('=') {
            sc.take_while(|c| !c.is_whitespace());
            continue;
        }
        sc.bump();
        sc.skip_ws();
        let val = match sc.peek() {
            Some(q @ ('"' | '\'')) => {
                sc.bump();
                let v = sc.take_while(|c| c != q);
                sc.bump();
                v
            }
            _ => sc.take_while(|c| !c.is_whitespace()),
        };
        if matches!(key, "id" | "surface_id" | "surfaceId") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn is_close_fence_prefix_char(s: &str, fence_char: u8) -> bool {
    let stripped = strip_up_to_3_spaces(s);
    if stripped.is_empty() {
        return true;
    }
    let run = stripped.bytes().take_while(|&b| b == fence_char).count();
    if run == 0 {
        false
    } else if run < 3 {
        stripped.len() == run
    } else {
        stripped[run..].chars().all(|c| matches!(c, ' ' | '\t' | '\r'))
    }
}

fn is_complete_close_fence_char(s: &str, fence_char: u8, min_len: usize) -> bool {
    let stripped = strip_up_to_3_spaces(s.trim_end_matches(['\r', '\n']));
    let run = stripped.bytes().take_while(|&b| b == fence_char).count();
    run >= min_len && stripped[run..].trim().is_empty()
}

// ============================================================================
// Elements -> A2UI components
// ============================================================================

/// Puts the parts of one line of text together and drops the blanks at both ends.
fn combine_inline_parts(mut parts: Vec<Value>) -> Option<Value> {
    while let Some(Value::String(s)) = parts.first_mut() {
        *s = s.trim_start().to_string();
        if !s.is_empty() { break; }
        parts.remove(0);
    }
    while let Some(Value::String(s)) = parts.last_mut() {
        *s = s.trim_end().to_string();
        if !s.is_empty() { break; }
        parts.pop();
    }
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ if parts.iter().all(Value::is_string) => Some(json!(parts.iter().filter_map(Value::as_str).collect::<String>())),
        _ => Some(call("concat", json!({ "values": parts }))),
    }
}

fn normalize_inline_text(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return (!raw.contains('\n')).then(|| " ".to_string());
    }
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if !ch.is_whitespace() { out.push(ch); } else if !out.ends_with(' ') { out.push(' '); }
    }
    Some(out)
}

/// The text inside `<Text>…</Text>`, also what stands in `<b>` or under a condition.
fn inline_parts(nodes: Vec<JsxNode>) -> Vec<Value> {
    nodes.into_iter().filter_map(|node| match node {
        JsxNode::Text(t) => normalize_inline_text(&t).map(Value::String),
        JsxNode::Expr(value) => Some(value),
        JsxNode::Element(el) if el.tag.eq_ignore_ascii_case("br") => Some(json!("\n")),
        JsxNode::Element(el) => combine_inline_parts(inline_parts(el.children)),
        JsxNode::Group { rule, children } => {
            let text = combine_inline_parts(inline_parts(children))?;
            Some(match rule.get("when") {
                Some(when) => call("if", json!({ "cond": when, "then": text, "else": "" })),
                None => {
                    let list = call("map", json!({ "values": rule["each"], "as": rule["as"], "index": rule["index"], "body": text }));
                    call("concat", json!({ "values": list }))
                }
            })
        }
    }).collect()
}

/// Is there something to lay out, or only text?
fn has_elements(nodes: &[JsxNode]) -> bool {
    nodes.iter().any(|node| match node {
        JsxNode::Element(_) => true,
        JsxNode::Group { children, .. } => has_elements(children),
        _ => false,
    })
}

fn has_group(nodes: &[JsxNode]) -> bool {
    nodes.iter().any(|node| matches!(node, JsxNode::Group { .. }))
}

/// `<option value="a">A</option>` and the like, as the entries of a picker.
fn option_entries(nodes: Vec<JsxNode>) -> Vec<(bool, Value)> {
    nodes.into_iter().filter_map(|node| match node {
        JsxNode::Element(el) => {
            let text = combine_inline_parts(inline_parts(el.children));
            let label = ["label", "text"].iter().find_map(|k| el.props.get(*k).cloned()).or(text);
            let value = el.props.get("value").cloned().or_else(|| label.clone())?;
            Some((false, json!({ "label": label.unwrap_or_else(|| value.clone()), "value": value })))
        }
        JsxNode::Group { rule, children } if rule.contains_key("each") => {
            let (_, body) = option_entries(children).into_iter().next()?;
            Some((true, call("map", json!({ "values": rule["each"], "as": rule["as"], "index": rule["index"], "body": body }))))
        }
        _ => None,
    }).collect()
}

/// Compile partial or complete lightweight JSX/MDX UI source into a valid A2UI
/// JSON payload (`surface_id`, `summary`, `root_id`, `sendDataModel`, `components`, `data_model`)
/// that can be passed directly to `a2ui::render_ui_surface_for_owner`.
pub fn compile_inline_jsx_to_a2ui_spec(surface_id: &str, source: &str, is_final: bool) -> Result<Value, String> {
    compile_inline_jsx_update(surface_id, true, source, is_final).map(|u| u.spec)
}

fn compile_inline_jsx_update(
    default_surface_id: &str,
    has_explicit_fence_id: bool,
    source: &str,
    is_final: bool,
) -> Result<StreamingUiUpdate, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("empty inline UI source".into());
    }
    let mut data_model = Map::new();
    let mut ui_roots = JsxParser::new(trimmed, is_final).parse_source(&mut data_model);
    if ui_roots.is_empty() {
        return Err("no valid UI components parsed yet".into());
    }

    // `<DeleteSurface id="budget" />`
    if let Some(del_el) = ui_roots.iter().find(|el| el.tag.eq_ignore_ascii_case("DeleteSurface")) {
        if !is_final {
            return Err("DeleteSurface deferred until fence close".into());
        }
        let target_id = ["id", "surface_id", "surfaceId"]
            .iter()
            .find_map(|k| del_el.props.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| Some(default_surface_id.trim()).filter(|id| has_explicit_fence_id && !id.is_empty()))
            .ok_or_else(|| "DeleteSurface requires an id or surface_id attribute".to_string())?
            .to_string();
        return Ok(StreamingUiUpdate {
            surface_id: target_id.clone(),
            spec: json!({ "surface_id": target_id, "delete": true }),
            is_final: true,
            is_delete: true,
        });
    }

    // The root element may name the surface that it replaces.
    let mut surface_id = default_surface_id.to_string();
    for key in ["surfaceId", "surface_id"] {
        if let Some(id) = ui_roots[0].props.remove(key).as_ref().and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            surface_id = id.to_string();
        }
    }

    let mut emitter = A2uiEmitter { components: Vec::new(), used_ids: BTreeSet::new(), next_auto_id: 0, data_model, summary: None };
    let root_id = if ui_roots.len() == 1 {
        emitter.emit_element(ui_roots.remove(0), true)
    } else {
        let child_ids = ui_roots.into_iter().filter_map(|el| emitter.emit_element(el, false)).collect();
        emitter.wrap_column(child_ids, "root")
    }
    .ok_or_else(|| "compiled UI surface produced no root component".to_string())?;

    let summary = emitter.summary.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "Interactive UI".to_string());
    let has_value_input = emitter.components.iter().any(|c| c["component"].as_str().is_some_and(is_value_input));
    let send_data_model = !emitter.data_model.is_empty() || has_value_input;
    Ok(StreamingUiUpdate {
        spec: json!({
            "surface_id": surface_id,
            "summary": summary,
            "root_id": root_id,
            "sendDataModel": send_data_model,
            "components": emitter.components,
            "data_model": Value::Object(emitter.data_model),
        }),
        surface_id,
        is_final,
        is_delete: false,
    })
}

fn is_value_input(component: &str) -> bool {
    matches!(component, "TextField" | "ChoicePicker" | "Slider" | "CheckBox" | "DateTimeInput")
}

fn rename_first_prop(props: &mut Map<String, Value>, dst: &str, aliases: &[&str]) {
    if props.contains_key(dst) { return; }
    if let Some(value) = aliases.iter().find_map(|alias| props.remove(*alias)) {
        props.insert(dst.into(), value);
    }
}

/// `<input type="range">` and its relatives.
fn html_input(kind: &str) -> &'static str {
    match kind {
        "range" => "Slider",
        "checkbox" => "CheckBox",
        "date" | "time" | "datetime-local" => "DateTimeInput",
        _ => "TextField",
    }
}

fn path_of(value: &Value) -> Option<&str> {
    value.as_object().filter(|o| o.len() == 1)?.get("path")?.as_str()
}

/// Is this what the person chose, as it is?
fn is_event_value(value: &Value) -> bool {
    value["path"] == EVENT || (value["call"] == "number" && value["args"]["value"]["path"] == EVENT)
}

struct A2uiEmitter {
    components: Vec<Value>,
    used_ids: BTreeSet<String>,
    next_auto_id: usize,
    data_model: Map<String, Value>,
    summary: Option<String>,
}

impl A2uiEmitter {
    fn alloc_id(&mut self, preferred: Option<&str>) -> String {
        if let Some(clean) = preferred.map(sanitize_id).filter(|id| !id.is_empty()) {
            if self.used_ids.insert(clean.clone()) { return clean; }
        }
        loop {
            let candidate = format!("n_{}", self.next_auto_id);
            self.next_auto_id += 1;
            if self.used_ids.insert(candidate.clone()) { return candidate; }
        }
    }

    fn emit_text(&mut self, id_hint: Option<&str>, text: Value, variant: Option<&str>) -> String {
        let id = self.alloc_id(id_hint);
        let mut component = json!({ "id": id, "component": "Text", "text": text });
        if let Some(variant) = variant { component["variant"] = json!(variant); }
        self.components.push(component);
        id
    }

    /// The children of a container in their order. Text between them is text, not lost.
    fn emit_children(&mut self, nodes: Vec<JsxNode>, text_hint: Option<&str>) -> Vec<String> {
        let (mut ids, mut inline) = (Vec::new(), Vec::new());
        for node in nodes {
            if !has_elements(std::slice::from_ref(&node)) {
                inline.push(node);
                continue;
            }
            self.flush_text(&mut inline, &mut ids, text_hint);
            match node {
                JsxNode::Element(el) => ids.extend(self.emit_element(el, false)),
                JsxNode::Group { mut rule, children } => {
                    let id = self.alloc_id(None);
                    // `<>…</>` under a condition is only its children.
                    let children = children.into_iter().flat_map(|child| match child {
                        JsxNode::Element(el) if el.tag == "Fragment" => el.children,
                        child => vec![child],
                    }).collect();
                    let children = self.emit_children(children, None);
                    rule.extend([("id".to_string(), json!(id)), ("component".into(), json!(GROUP)), ("children".into(), json!(children))]);
                    self.components.push(Value::Object(rule));
                    ids.push(id);
                }
                _ => {}
            }
        }
        self.flush_text(&mut inline, &mut ids, text_hint);
        ids
    }

    fn flush_text(&mut self, inline: &mut Vec<JsxNode>, ids: &mut Vec<String>, hint: Option<&str>) {
        if let Some(text) = combine_inline_parts(inline_parts(std::mem::take(inline))) {
            ids.push(self.emit_text(hint, text, None));
        }
    }

    /// One place for several children, or for some that come and go.
    fn wrap_column(&mut self, mut ids: Vec<String>, id_hint: &str) -> Option<String> {
        let is_group = |id: &String| self.components.iter().any(|c| c["id"] == *id && c["component"] == GROUP);
        match ids.len() {
            0 => None,
            1 if !is_group(&ids[0]) => ids.pop(),
            _ => {
                let id = self.alloc_id(Some(id_hint));
                self.components.push(json!({ "id": id, "component": "Column", "children": ids }));
                Some(id)
            }
        }
    }

    /// A control that only stores what the person chose needs a binding and no handler. With any other
    /// handler the handler alone decides what changes, as in React.
    fn bind_control(&mut self, id: &str, component: &str, props: &mut Map<String, Value>, mut handler: Handler) -> Vec<Value> {
        let bound = props.get("bind").or_else(|| props.get("value")).and_then(path_of).map(str::to_string);
        if handler.sets.is_empty() { return Vec::new(); }
        let target = bound.clone().or_else(|| {
            handler.sets.iter().find(|set| is_event_value(&set["value"]))?["path"].as_str().map(str::to_string)
        });
        let plain = target.as_ref().is_some_and(|target| handler.sets.iter().all(|set| {
            let path = set["path"].as_str().unwrap_or("");
            if set.get("when").is_some() { return false; }
            if path == target { return is_event_value(&set["value"]) || component == "CheckBox" && set["value"]["call"] == "not"; }
            // `setForm({ ...form, name: value })` writes the field that is already bound.
            let parts = set["value"]["args"]["parts"].as_array();
            target.strip_prefix(path).and_then(|rest| rest.strip_prefix('/')).is_some_and(|field| {
                set["value"]["call"] == "merge" && parts.is_some_and(|p| p.len() == 2 && p[0]["path"] == path
                    && p[1].as_object().is_some_and(|o| o.len() == 1 && o.get(field).is_some_and(is_event_value)))
            })
        }));
        if bound.is_none() {
            // `<Slider onChange={setN}/>` starts where the state is. Without a state it keeps its own value.
            let own = ["value", "defaultValue", "defaultChecked"].iter().filter_map(|k| props.remove(*k)).next();
            let target = target.unwrap_or_else(|| {
                let start = own.or_else(|| props.get("min").cloned()).unwrap_or_else(|| match component {
                    "CheckBox" => json!(false), "Slider" => json!(0), "ChoicePicker" => json!([]), _ => json!(""),
                });
                self.data_model.entry(id).or_insert(start);
                handler.sets.insert(0, json!({ "path": format!("/{id}"), "value": { "path": EVENT } }));
                format!("/{id}")
            });
            props.insert("bind".into(), json!(target));
        }
        if plain { Vec::new() } else { handler.sets }
    }

    fn emit_element(&mut self, mut el: JsxElement, is_root: bool) -> Option<String> {
        if self.components.len() >= MAX_JSX_NODES { return None; }
        let tag = el.tag.trim().to_ascii_lowercase();
        if tag == "state" {
            merge_state(&el, &mut self.data_model);
            return None;
        }
        if tag == "fragment" {
            let ids = self.emit_children(el.children, None);
            let id = self.alloc_id(Some(if is_root { "root" } else { "" }));
            let id = match ids.as_slice() {
                [] => return None,
                [only] if !self.components.iter().any(|c| c["id"] == *only && c["component"] == GROUP) => return Some(only.clone()),
                _ => id,
            };
            self.components.push(json!({ "id": id, "component": "Column", "children": ids }));
            return Some(id);
        }
        // Nothing to show: a spacer is what the gap is for.
        if matches!(tag.as_str(), "br" | "spacer" | "script" | "style") { return None; }

        let component = match tag.as_str() {
            "input" => html_input(el.props.get("type").and_then(Value::as_str).unwrap_or("text")).to_string(),
            "p" | "span" | "strong" | "b" | "em" | "i" | "small" | "code" | "li" | "pre" => "Text".to_string(),
            "ul" | "ol" => "List".to_string(),
            "grid" => "Row".to_string(),
            _ => Some(normalize_component_name_pub(&el.tag)).filter(|name| SUPPORTED_COMPONENTS.contains(&name.as_str()))
                .unwrap_or_else(|| "Column".to_string()),
        };

        if is_root {
            // Data on the root element, when it is data and not an expression.
            let data_keys: &[&str] = if matches!(component.as_str(), "Chart" | "Table") { &["dataModel", "data_model"] } else { &["dataModel", "data_model", "data"] };
            for &key in data_keys {
                if el.props.get(key).is_some_and(|v| v.is_object() && path_of(v).is_none() && v.get("call").is_none()) {
                    if let Some(Value::Object(obj)) = el.props.remove(key) { self.data_model.extend(obj); }
                }
            }
            if let Some(s) = el.props.remove("summary").and_then(|v| v.as_str().map(str::to_string)) { self.summary = Some(s); }
        }

        let semantic_default = match tag.as_str() {
            "barchart" | "bar_chart" => Some(("chartType", "bar")),
            "linechart" | "line_chart" => Some(("chartType", "line")),
            "piechart" | "pie_chart" => Some(("chartType", "pie")),
            "donutchart" | "donut_chart" => Some(("chartType", "donut")),
            "heading" | "title" => Some(("variant", "h2")),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(("variant", tag.as_str())),
            "small" => Some(("variant", "caption")),
            "strong" | "b" => Some(("weight", "bold")),
            "textarea" => Some(("variant", "longText")),
            _ => None,
        };
        if let Some((k, v)) = semantic_default {
            el.props.entry(k).or_insert_with(|| json!(v));
        }

        let renames: &[(&str, &[&str])] = match component.as_str() {
            "Chart" => &[("chartType", &["type"]), ("series", &["data", "points"])],
            "Table" => &[("columns", &["headers", "header", "cols"]), ("rows", &["data", "items"]), ("caption", &["title"])],
            "ChoicePicker" => &[("options", &["items"])],
            "CheckBox" => &[("value", &["checked"])],
            "Accordion" => &[("title", &["label", "summary"])],
            "Badge" => &[("tone", &["color"])],
            "Image" => &[("fit", &["objectFit"])],
            "Button" if !el.props.contains_key("action_id") => &[("action", &["onClick", "onPress", "onSubmit"])],
            _ => &[],
        };
        for &(dst, aliases) in renames { rename_first_prop(&mut el.props, dst, aliases); }
        if component == "Text" {
            let named = match el.props.get("variant").and_then(Value::as_str).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
                Some("title") => Some("h3"),
                Some("subtitle") => Some("h5"),
                Some("heading") => Some("h2"),
                _ => None,
            };
            if let Some(variant) = named { el.props.insert("variant".into(), json!(variant)); }
        }

        let explicit_id = el.props.remove("id").and_then(|v| v.as_str().map(str::to_string));
        el.props.remove("key");
        let id = self.alloc_id(explicit_id.as_deref());

        // What a click or a change does.
        let mut sets = Vec::new();
        for (_, handler) in std::mem::take(&mut el.handlers) {
            if is_value_input(&component) {
                sets.extend(self.bind_control(&id, &component, &mut el.props, handler));
            } else if component == "Button" {
                sets.extend(handler.sets);
                if let Some(action) = handler.action { el.props.entry("action").or_insert(json!(action)); }
                if let Some(message) = handler.message { el.props.entry("message").or_insert(message); }
            }
        }
        if let Some(path) = el.props.get("bind").and_then(path_of).map(str::to_string) {
            el.props.insert("bind".into(), json!(path));
        }

        let text_of = |value: &Value| value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(80).collect::<String>());
        if self.summary.is_none() {
            self.summary = ["title", "label", "text", "caption"].iter().find_map(|k| text_of(el.props.get(*k)?));
        }

        let mut comp = Map::new();
        comp.insert("id".into(), json!(id));
        comp.insert("component".into(), json!(component));
        let children = std::mem::take(&mut el.children);
        if self.summary.is_none() && !has_elements(&children) {
            self.summary = combine_inline_parts(inline_parts(children.clone())).as_ref().and_then(text_of);
        }

        match component.as_str() {
            "Text" | "Badge" | "Metric" => {
                let key = if component == "Metric" { "value" } else { "text" };
                if let Some(text) = combine_inline_parts(inline_parts(children)) {
                    el.props.entry(key).or_insert(text);
                }
            }
            "Callout" => {
                let (plain, elements): (Vec<_>, Vec<_>) = children.into_iter().partition(|n| !has_elements(std::slice::from_ref(n)));
                if let Some(text) = combine_inline_parts(inline_parts(plain)) {
                    el.props.entry("text").or_insert(text);
                }
                let ids = self.emit_children(elements, None);
                if let Some(body) = self.wrap_column(ids, &format!("{id}_body")) { comp.insert("child".into(), json!(body)); }
            }
            "Modal" | "Card" | "Accordion" => {
                let (slot, suffix) = if component == "Modal" { ("content", "content") } else { ("child", "body") };
                let mut ids = Vec::new();
                if component == "Card" {
                    // A card has no title of its own.
                    for (key, variant) in [("title", "h3"), ("subtitle", "caption"), ("description", "caption")] {
                        if let Some(text) = el.props.remove(key) { ids.push(self.emit_text(None, text, Some(variant))); }
                    }
                }
                ids.extend(self.emit_children(children, Some(&format!("{id}_text"))));
                if let Some(body) = self.wrap_column(ids, &format!("{id}_{suffix}")) { comp.insert(slot.into(), json!(body)); }
            }
            "Button" => {
                let child = if has_elements(&children) {
                    let ids = self.emit_children(children, None);
                    self.wrap_column(ids, &format!("{id}_label"))
                } else {
                    combine_inline_parts(inline_parts(children))
                        .or_else(|| el.props.get("label").or_else(|| el.props.get("text")).cloned())
                        .map(|text| self.emit_text(Some(&format!("{id}_label")), text, None))
                };
                if let Some(child) = child { comp.insert("child".into(), json!(child)); }
            }
            "ChoicePicker" => {
                let entries = option_entries(children);
                if !entries.is_empty() { el.props.entry("options").or_insert(options_list(entries)); }
            }
            "Tabs" => self.emit_tabs(&id, children, &mut comp),
            "Column" | "Row" | "List" => {
                let ids = self.emit_children(children, None);
                comp.insert("children".into(), json!(ids));
            }
            _ => {}
        }

        if !sets.is_empty() { comp.insert("set".into(), Value::Array(sets)); }
        for key in ["bind", "action", "action_id", "checks"] {
            if let Some(v) = el.props.remove(key) { comp.insert(key.into(), v); }
        }
        if !el.props.is_empty() { comp.insert("props".into(), Value::Object(el.props)); }
        self.components.push(Value::Object(comp));
        Some(id)
    }

    fn emit_tabs(&mut self, id: &str, children: Vec<JsxNode>, comp: &mut Map<String, Value>) {
        // Tabs that come from a list get their titles when they are shown.
        if has_group(&children) {
            let children = self.emit_children(children, None);
            comp.insert("children".into(), json!(children));
            return;
        }
        let mut tabs = Vec::new();
        for (index, node) in children.into_iter().filter(|n| matches!(n, JsxNode::Element(_))).enumerate() {
            let JsxNode::Element(mut el) = node else { continue };
            let fallback = json!(format!("Tab {}", index + 1));
            if el.tag.eq_ignore_ascii_case("Tab") {
                let title = el.props.remove("title").or_else(|| el.props.remove("label")).unwrap_or(fallback);
                let ids = self.emit_children(el.children, None);
                if let Some(child) = self.wrap_column(ids, &format!("{id}_tab_{index}")) { tabs.push(json!({ "title": title, "child": child })); }
            } else if let Some(child) = self.emit_element(el, false) {
                tabs.push(json!({ "title": fallback, "child": child }));
            }
        }
        if !tabs.is_empty() { comp.insert("tabs".into(), Value::Array(tabs)); }
    }
}
