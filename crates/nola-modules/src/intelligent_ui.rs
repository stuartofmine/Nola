// SPDX-License-Identifier: AGPL-3.0-only
//! Streaming Fault-Tolerant JSX/MDX-like Intelligent UI Compiler.
//!
//! Incrementally extracts inline ```` ```nola-ui ```` / ```` ```a2ui ```` fenced blocks from
//! assistant markdown streams without leaking fence markers or partial JSX into visible prose,
//! and compiles partial or complete JSX trees into authoritative A2UI surface specs
//! with deterministic node IDs (Anti Snap-back) and reactive pure-function bindings.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::a2ui::{normalize_component_name_pub, SUPPORTED_COMPONENTS, SUPPORTED_PURE_FUNCTIONS};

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

    pub fn with_throttle_bytes(min_delta_bytes: usize) -> Self {
        Self {
            min_delta_bytes,
            min_interval: Duration::ZERO,
            ..Self::new()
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
            let interval_ok = self.min_interval.is_zero()
                || last_compiled_at.is_none_or(|t| t.elapsed() >= self.min_interval);
            if grew > 0 && grew >= self.min_delta_bytes && interval_ok {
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
// Fault-Tolerant JSX/MDX-like AST & Compiler
// ============================================================================

#[derive(Debug, Clone)]
enum JsxNode {
    Element(JsxElement),
    Text(String),
    Expr(Value),
}

#[derive(Debug, Clone)]
struct JsxElement {
    tag: String,
    props: Map<String, Value>,
    children: Vec<JsxNode>,
}

fn is_a2ui_expr_obj(obj: &Map<String, Value>) -> bool {
    (obj.len() == 1 && obj.contains_key("path")) || obj.contains_key("call")
}

fn combine_inline_parts(mut parts: Vec<Value>) -> Option<Value> {
    while let Some(Value::String(s)) = parts.first_mut() {
        let t = s.trim_start().to_string();
        if t.is_empty() {
            parts.remove(0);
        } else {
            *s = t;
            break;
        }
    }
    while let Some(Value::String(s)) = parts.last_mut() {
        let t = s.trim_end().to_string();
        if t.is_empty() {
            parts.pop();
        } else {
            *s = t;
            break;
        }
    }
    match parts.len() {
        0 => None,
        1 => Some(parts.remove(0)),
        _ if parts.iter().all(Value::is_string) => Some(Value::String(
            parts.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        )),
        _ => Some(json!({ "call": "concat", "args": { "values": parts } })),
    }
}

fn normalize_inline_text(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return (!raw.contains('\n')).then(|| " ".to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut prev_ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Compile partial or complete lightweight JSX/MDX UI source into a valid A2UI
/// JSON payload (`surface_id`, `summary`, `root_id`, `sendDataModel`, `components`, `data_model`)
/// that can be passed directly to `a2ui::render_ui_surface_for_owner`.
pub fn compile_inline_jsx_to_a2ui_spec(
    surface_id: &str,
    source: &str,
    is_final: bool,
) -> Result<Value, String> {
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

    let mut parser = JsxParser::new(trimmed, is_final);
    let mut data_model = Map::new();
    let mut ui_roots = Vec::new();
    for node in parser.parse_nodes(0) {
        if let JsxNode::Element(el) = node {
            if el.tag.eq_ignore_ascii_case("State") {
                merge_state_element(&el, &mut data_model);
            } else {
                ui_roots.push(el);
            }
        }
    }
    if ui_roots.is_empty() {
        return Err("no valid UI components parsed yet".into());
    }

    // Handle `<DeleteSurface id="budget" />` / `<DeleteSurface surface_id="budget" />`.
    if let Some(del_el) = ui_roots.iter().find(|el| el.tag.eq_ignore_ascii_case("DeleteSurface")) {
        if !is_final {
            return Err("DeleteSurface deferred until fence close".into());
        }
        let target_id = ["id", "surface_id", "surfaceId"]
            .iter()
            .find_map(|k| del_el.props.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                (has_explicit_fence_id && !default_surface_id.trim().is_empty())
                    .then(|| default_surface_id.trim().to_string())
            })
            .ok_or_else(|| "DeleteSurface requires an id or surface_id attribute".to_string())?;
        return Ok(StreamingUiUpdate {
            surface_id: target_id.clone(),
            spec: json!({ "surface_id": target_id, "delete": true }),
            is_final: true,
            is_delete: true,
        });
    }

    // Allow root tag `surface_id="..."` or `surfaceId="..."` to override the surface ID.
    let mut effective_surface_id = default_surface_id.to_string();
    if let Some(first) = ui_roots.first_mut() {
        let from_root = first
            .props
            .remove("surface_id")
            .or_else(|| first.props.remove("surfaceId"))
            .and_then(|v| v.as_str().map(str::trim).map(str::to_string))
            .filter(|s| !s.is_empty());
        first.props.remove("surfaceId");
        if let Some(id) = from_root {
            effective_surface_id = id;
        }
    }

    let mut compiler = A2uiEmitter {
        components: Vec::new(),
        used_ids: BTreeSet::new(),
        next_auto_id: 0,
        data_model,
        summary: None,
    };

    let root_id = if ui_roots.len() == 1 {
        compiler.emit_element(ui_roots.into_iter().next().unwrap(), true)
    } else {
        let child_ids = compiler.emit_elements(ui_roots);
        compiler.wrap_column(child_ids, Some("root"))
    }
    .ok_or_else(|| "compiled UI surface produced no root component".to_string())?;

    let summary = compiler
        .summary
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Interactive UI".to_string());

    let has_value_input = compiler.components.iter().any(|c| {
        c.get("component").and_then(Value::as_str).is_some_and(|name| {
            matches!(name, "TextField" | "ChoicePicker" | "Slider" | "CheckBox" | "DateTimeInput")
        })
    });
    let send_data_model = !compiler.data_model.is_empty() || has_value_input;

    let spec = json!({
        "surface_id": effective_surface_id,
        "summary": summary,
        "root_id": root_id,
        "sendDataModel": send_data_model,
        "components": compiler.components,
        "data_model": Value::Object(compiler.data_model),
    });

    Ok(StreamingUiUpdate {
        surface_id: effective_surface_id,
        spec,
        is_final,
        is_delete: false,
    })
}

fn merge_state_element(el: &JsxElement, data_model: &mut Map<String, Value>) {
    let raw: String = el
        .children
        .iter()
        .filter_map(|c| match c {
            JsxNode::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    let body = raw.trim();
    if body.is_empty() {
        return;
    }
    if let Ok(Value::Object(obj)) =
        serde_json::from_str::<Value>(body).or_else(|_| parse_expr_to_a2ui(body))
    {
        data_model.extend(obj);
    }
}

fn rename_first_prop(props: &mut Map<String, Value>, dst: &str, aliases: &[&str]) {
    if props.contains_key(dst) {
        return;
    }
    for alias in aliases {
        if let Some(v) = props.remove(*alias) {
            props.insert(dst.into(), v);
            break;
        }
    }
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
        if let Some(clean) = preferred.map(str::trim).filter(|s| !s.is_empty()).map(sanitize_id) {
            if !clean.is_empty() && self.used_ids.insert(clean.clone()) {
                return clean;
            }
        }
        loop {
            let candidate = format!("n_{}", self.next_auto_id);
            self.next_auto_id += 1;
            if self.used_ids.insert(candidate.clone()) {
                return candidate;
            }
        }
    }

    fn emit_elements(&mut self, els: Vec<JsxElement>) -> Vec<String> {
        els.into_iter().filter_map(|el| self.emit_element(el, false)).collect()
    }

    fn emit_node_elements(&mut self, nodes: Vec<JsxNode>) -> Vec<String> {
        nodes
            .into_iter()
            .filter_map(|n| match n {
                JsxNode::Element(el) => self.emit_element(el, false),
                _ => None,
            })
            .collect()
    }

    fn emit_text_component(&mut self, id_hint: &str, text: Value) -> String {
        let tid = self.alloc_id(Some(id_hint));
        self.components.push(json!({ "id": tid, "component": "Text", "text": text }));
        tid
    }

    fn wrap_column(&mut self, mut ids: Vec<String>, id_hint: Option<&str>) -> Option<String> {
        match ids.len() {
            0 => None,
            1 => Some(ids.remove(0)),
            _ => {
                let cid = self.alloc_id(id_hint);
                self.components.push(json!({ "id": cid, "component": "Column", "children": ids }));
                Some(cid)
            }
        }
    }

    fn emit_single_slot(
        &mut self,
        els: Vec<JsxElement>,
        inline_fallback: Option<Value>,
        text_hint: &str,
        col_hint: &str,
    ) -> Option<String> {
        let mut child_ids = self.emit_elements(els);
        if child_ids.is_empty() {
            if let Some(val) = inline_fallback {
                child_ids.push(self.emit_text_component(text_hint, val));
            }
        }
        self.wrap_column(child_ids, Some(col_hint))
    }

    fn emit_element(&mut self, mut el: JsxElement, is_root: bool) -> Option<String> {
        if self.components.len() >= MAX_JSX_NODES {
            return None;
        }
        if el.tag.eq_ignore_ascii_case("State") {
            merge_state_element(&el, &mut self.data_model);
            return None;
        }
        if el.tag.eq_ignore_ascii_case("Fragment") {
            let child_ids = self.emit_node_elements(el.children);
            return self.wrap_column(child_ids, is_root.then_some("root"));
        }

        let raw_tag_lc = el.tag.trim().to_ascii_lowercase();
        let normalized = normalize_component_name_pub(&el.tag);
        let component = if SUPPORTED_COMPONENTS.contains(&normalized.as_str()) {
            normalized
        } else {
            "Column".to_string()
        };

        // Extract root-level dataModel/data_model (and `data` on non-Chart/Table roots)
        // only when the value is a plain JSON object (not an A2UI expression).
        if is_root {
            let data_keys: &[&str] = if matches!(component.as_str(), "Chart" | "Table") {
                &["dataModel", "data_model"]
            } else {
                &["dataModel", "data_model", "data"]
            };
            for &key in data_keys {
                if el.props.get(key).and_then(Value::as_object).is_some_and(|o| !is_a2ui_expr_obj(o))
                {
                    if let Some(Value::Object(obj)) = el.props.remove(key) {
                        self.data_model.extend(obj);
                    }
                }
            }
            if let Some(s) = el.props.remove("summary").and_then(|v| v.as_str().map(str::to_string))
            {
                self.summary = Some(s);
            }
        }

        // Preserve semantic defaults on component aliases
        let semantic_default = match raw_tag_lc.as_str() {
            "barchart" | "bar_chart" => Some(("chartType", "bar")),
            "linechart" | "line_chart" => Some(("chartType", "line")),
            "piechart" | "pie_chart" => Some(("chartType", "pie")),
            "donutchart" | "donut_chart" => Some(("chartType", "donut")),
            "heading" | "title" => Some(("variant", "h2")),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Some(("variant", raw_tag_lc.as_str())),
            "textarea" => Some(("variant", "longText")),
            _ => None,
        };
        if let Some((k, v)) = semantic_default {
            el.props.entry(k).or_insert_with(|| json!(v));
        }

        // Normalize common LLM prop aliases
        let renames: &[(&str, &[&str])] = match component.as_str() {
            "Chart" => &[("chartType", &["type"]), ("series", &["data", "points"])],
            "Table" => &[
                ("columns", &["headers", "header", "cols"]),
                ("rows", &["data", "items"]),
                ("caption", &["title"]),
            ],
            "ChoicePicker" => &[("options", &["items"])],
            "CheckBox" => &[("value", &["checked"])],
            "Accordion" => &[("title", &["label", "summary"])],
            "Badge" => &[("tone", &["color"])],
            "Button" if !el.props.contains_key("action_id") => {
                &[("action", &["onClick", "onPress", "onSubmit"])]
            }
            _ => &[],
        };
        for &(dst, aliases) in renames {
            rename_first_prop(&mut el.props, dst, aliases);
        }
        if component == "Text" {
            if let Some(norm) = el.props.get("variant").and_then(Value::as_str).and_then(|v| {
                match v.trim().to_ascii_lowercase().as_str() {
                    "title" => Some("h3"),
                    "subtitle" => Some("h5"),
                    "heading" => Some("h2"),
                    _ => None,
                }
            }) {
                el.props.insert("variant".into(), Value::String(norm.to_string()));
            }
        }

        // Unwrap `bind={data.x}` (compiled to `{"path": "/x"}`) into a string pointer `"/x"`
        if let Some(path) = el
            .props
            .get("bind")
            .and_then(Value::as_object)
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("path"))
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            el.props.insert("bind".into(), Value::String(path));
        }

        let explicit_id = el.props.remove("id").and_then(|v| v.as_str().map(str::to_string));
        let id = self.alloc_id(explicit_id.as_deref());

        if self.summary.is_none() {
            self.summary = ["title", "label", "text", "caption"].iter().find_map(|k| {
                let s = el.props.get(*k).and_then(Value::as_str)?.trim();
                (!s.is_empty()).then(|| s.chars().take(80).collect())
            });
        }

        let mut inline_parts = Vec::new();
        let mut element_children = Vec::new();
        for child in el.children {
            match child {
                JsxNode::Text(t) => {
                    if let Some(norm) = normalize_inline_text(&t) {
                        inline_parts.push(Value::String(norm));
                    }
                }
                JsxNode::Expr(expr_val) => inline_parts.push(expr_val),
                JsxNode::Element(cel) if cel.tag.eq_ignore_ascii_case("State") => {
                    merge_state_element(&cel, &mut self.data_model);
                }
                JsxNode::Element(cel) => element_children.push(cel),
            }
        }
        let combined_inline = combine_inline_parts(inline_parts);

        if self.summary.is_none() {
            if let Some(Value::String(ref txt)) = combined_inline {
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    self.summary = Some(trimmed.chars().take(80).collect());
                }
            }
        }

        let mut comp_obj = Map::new();
        comp_obj.insert("id".into(), Value::String(id.clone()));
        comp_obj.insert("component".into(), Value::String(component.clone()));

        match component.as_str() {
            "Text" | "Badge" => {
                if let Some(val) = combined_inline {
                    el.props.entry("text".to_string()).or_insert(val);
                }
            }
            "Callout" => {
                if let Some(val) = combined_inline {
                    el.props.entry("text".to_string()).or_insert(val);
                }
                let child_ids = self.emit_elements(element_children);
                if let Some(cid) = self.wrap_column(child_ids, Some(&format!("{id}_body"))) {
                    comp_obj.insert("child".into(), Value::String(cid));
                }
            }
            "Modal" | "Card" | "Accordion" => {
                let (slot_key, col_suffix) =
                    if component == "Modal" { ("content", "content") } else { ("child", "body") };
                if let Some(cid) = self.emit_single_slot(
                    element_children,
                    combined_inline,
                    &format!("{id}_text"),
                    &format!("{id}_{col_suffix}"),
                ) {
                    comp_obj.insert(slot_key.into(), Value::String(cid));
                }
            }
            "Button" => {
                let child_id = if let Some(first_el) = element_children.into_iter().next() {
                    self.emit_element(first_el, false)
                } else {
                    combined_inline
                        .or_else(|| el.props.get("label").or_else(|| el.props.get("text")).cloned())
                        .map(|val| self.emit_text_component(&format!("{id}_label"), val))
                };
                if let Some(cid) = child_id {
                    comp_obj.insert("child".into(), Value::String(cid));
                }
            }
            "Tabs" => {
                let mut tabs_arr = Vec::new();
                for (idx, mut cel) in element_children.into_iter().enumerate() {
                    let default_title = format!("Tab {}", idx + 1);
                    if cel.tag.eq_ignore_ascii_case("Tab") {
                        let title = cel
                            .props
                            .remove("title")
                            .or_else(|| cel.props.remove("label"))
                            .unwrap_or_else(|| Value::String(default_title));
                        let tab_children = self.emit_node_elements(cel.children);
                        if let Some(cid) =
                            self.wrap_column(tab_children, Some(&format!("{id}_tab_{idx}")))
                        {
                            tabs_arr.push(json!({ "title": title, "child": cid }));
                        }
                    } else if let Some(cid) = self.emit_element(cel, false) {
                        tabs_arr.push(json!({ "title": default_title, "child": cid }));
                    }
                }
                if !tabs_arr.is_empty() {
                    comp_obj.insert("tabs".into(), Value::Array(tabs_arr));
                }
            }
            "Column" | "Row" | "List" => {
                let child_ids = self.emit_elements(element_children);
                comp_obj.insert(
                    "children".into(),
                    Value::Array(child_ids.into_iter().map(Value::String).collect()),
                );
            }
            _ => {}
        }

        for top_key in ["bind", "action", "action_id", "checks"] {
            if let Some(v) = el.props.remove(top_key) {
                comp_obj.insert(top_key.into(), v);
            }
        }
        if !el.props.is_empty() {
            comp_obj.insert("props".into(), Value::Object(el.props));
        }

        self.components.push(Value::Object(comp_obj));
        Some(id)
    }
}

// ============================================================================
// Shared Scanner Primitives
// ============================================================================

struct Scanner<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Scanner<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn skip_line_comment(&mut self) {
        if let Some(nl) = self.rest().find('\n') {
            self.pos += nl + 1;
        } else {
            self.pos = self.src.len();
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            self.skip_ws();
            if self.rest().starts_with("//") {
                self.pos += 2;
                self.skip_line_comment();
            } else if self.rest().starts_with("/*") {
                self.pos += 2;
                if let Some(end) = self.rest().find("*/") {
                    self.pos += end + 2;
                } else {
                    self.pos = self.src.len();
                }
            } else {
                break;
            }
        }
    }

    fn eat(&mut self, token: &str) -> bool {
        self.skip_ws_and_comments();
        if self.rest().starts_with(token) {
            self.pos += token.len();
            true
        } else {
            false
        }
    }

    fn take_while(&mut self, pred: impl Fn(char) -> bool) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(&pred) {
            self.bump();
        }
        &self.src[start..self.pos]
    }

    fn parse_quoted_string(&mut self) -> Option<String> {
        let quote = self.bump()?;
        let mut out = String::new();
        while let Some(c) = self.bump() {
            if c == '\\' {
                push_escape(&mut out, self.bump()?, false);
            } else if c == quote {
                return Some(out);
            } else {
                out.push(c);
            }
        }
        None
    }
}

fn push_escape(out: &mut String, esc: char, is_template: bool) {
    match esc {
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        '\\' => out.push('\\'),
        '"' if !is_template => out.push('"'),
        '\'' if !is_template => out.push('\''),
        '`' if is_template => out.push('`'),
        '$' if is_template => out.push('$'),
        other => {
            out.push('\\');
            out.push(other);
        }
    }
}

// ============================================================================
// Fault-Tolerant Streaming JSX Lexer / Parser
// ============================================================================

struct JsxParser<'a> {
    sc: Scanner<'a>,
    is_final: bool,
    node_count: usize,
}

impl<'a> JsxParser<'a> {
    fn new(src: &'a str, is_final: bool) -> Self {
        Self {
            sc: Scanner::new(src),
            is_final,
            node_count: 0,
        }
    }

    fn parse_nodes(&mut self, depth: usize) -> Vec<JsxNode> {
        let mut nodes = Vec::new();
        if depth > MAX_JSX_DEPTH {
            return nodes;
        }
        while self.sc.pos < self.sc.src.len() && self.node_count < MAX_JSX_NODES {
            let rest = self.sc.rest();
            if rest.starts_with("</") {
                break;
            }
            if let Some(end_tok) = rest
                .starts_with("<!--")
                .then_some("-->")
                .or_else(|| rest.starts_with("{/*").then_some("*/}"))
            {
                if let Some(end) = rest.find(end_tok) {
                    self.sc.pos += end + end_tok.len();
                } else {
                    self.sc.pos = self.sc.src.len();
                }
                continue;
            }
            match self.sc.peek() {
                Some('{') => {
                    let Some(expr_src) = self.parse_braced_expr() else {
                        break;
                    };
                    if !expr_src.is_empty() {
                        if let Ok(val) = parse_expr_to_a2ui(&expr_src) {
                            self.node_count += 1;
                            nodes.push(JsxNode::Expr(val));
                        }
                    }
                }
                Some('<') => {
                    let save = self.sc.pos;
                    if let Some(el) = self.parse_element(depth) {
                        nodes.push(JsxNode::Element(el));
                    } else {
                        if self.sc.pos == save {
                            self.sc.bump();
                        }
                        break;
                    }
                }
                _ => {
                    let text = self.sc.take_while(|ch| ch != '<' && ch != '{');
                    if !text.is_empty() && (!text.trim().is_empty() || !text.contains('\n')) {
                        nodes.push(JsxNode::Text(text.to_string()));
                    }
                }
            }
        }
        nodes
    }

    fn parse_element(&mut self, depth: usize) -> Option<JsxElement> {
        if self.node_count >= MAX_JSX_NODES || self.sc.bump() != Some('<') {
            return None;
        }
        // JSX Fragment shorthand `<>...</>`
        if self.sc.peek() == Some('>') {
            self.sc.bump();
            self.node_count += 1;
            let children = self.parse_nodes(depth + 1);
            self.consume_closing_tag();
            return Some(JsxElement {
                tag: "Fragment".to_string(),
                props: Map::new(),
                children,
            });
        }
        let tag = self.parse_ident()?;
        self.node_count += 1;
        let mut props = Map::new();
        let mut self_closing = false;

        loop {
            self.sc.skip_ws();
            if self.sc.pos >= self.sc.src.len() {
                return None;
            }
            if self.sc.rest().starts_with("{/*") {
                let end = self.sc.rest().find("*/}")?;
                self.sc.pos += end + 3;
                continue;
            }
            if self.sc.rest().starts_with("/>") {
                self.sc.pos += 2;
                self_closing = true;
                break;
            }
            if self.sc.peek() == Some('>') {
                self.sc.bump();
                break;
            }
            let Some(attr_name) = self.parse_ident() else {
                if !self.is_final {
                    return None;
                }
                self.sc.bump();
                continue;
            };
            self.sc.skip_ws();
            if self.sc.peek() == Some('=') {
                self.sc.bump();
                self.sc.skip_ws();
                match self.sc.peek() {
                    Some('"') | Some('\'') => {
                        props.insert(attr_name, Value::String(self.sc.parse_quoted_string()?));
                    }
                    Some('{') => {
                        let expr_src = self.parse_braced_expr()?;
                        if let Ok(val) = parse_expr_to_a2ui(&expr_src) {
                            props.insert(attr_name, val);
                        }
                    }
                    _ => {
                        let val_str =
                            self.sc.take_while(|c| !c.is_whitespace() && c != '>' && c != '/');
                        if !val_str.is_empty() {
                            let val = parse_expr_to_a2ui(val_str)
                                .unwrap_or_else(|_| Value::String(val_str.to_string()));
                            props.insert(attr_name, val);
                        }
                    }
                }
            } else {
                props.insert(attr_name, Value::Bool(true));
            }
        }

        let mut children = Vec::new();
        if !self_closing {
            if tag.eq_ignore_ascii_case("State") {
                if let Some(close_idx) = self.sc.rest().to_ascii_lowercase().find("</state") {
                    let body = &self.sc.rest()[..close_idx];
                    if !body.trim().is_empty() {
                        children.push(JsxNode::Text(body.to_string()));
                    }
                    self.sc.pos += close_idx;
                    self.consume_closing_tag();
                } else {
                    self.sc.pos = self.sc.src.len();
                }
            } else {
                children = self.parse_nodes(depth + 1);
                self.consume_closing_tag();
            }
        }

        Some(JsxElement { tag, props, children })
    }

    fn consume_closing_tag(&mut self) {
        if self.sc.rest().starts_with("</") {
            self.sc.pos += self.sc.rest().find('>').map_or(self.sc.rest().len(), |i| i + 1);
        }
    }

    fn parse_ident(&mut self) -> Option<String> {
        let s = self
            .sc
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'));
        (!s.is_empty()).then(|| s.to_string())
    }

    fn parse_braced_expr(&mut self) -> Option<String> {
        #[derive(PartialEq, Eq)]
        enum BraceCtx {
            Brace,
            Template,
        }
        if self.sc.bump() != Some('{') {
            return None;
        }
        let start = self.sc.pos;
        let mut stack = vec![BraceCtx::Brace];

        while let Some(c) = self.sc.peek() {
            if stack.last() == Some(&BraceCtx::Template) {
                self.sc.bump();
                if c == '\\' {
                    self.sc.bump()?;
                } else if c == '`' {
                    stack.pop();
                } else if c == '$' && self.sc.peek() == Some('{') {
                    self.sc.bump();
                    stack.push(BraceCtx::Brace);
                }
                continue;
            }
            match c {
                '"' | '\'' => {
                    self.sc.parse_quoted_string()?;
                }
                '`' => {
                    self.sc.bump();
                    stack.push(BraceCtx::Template);
                }
                '/' if self.sc.rest().starts_with("//") => self.sc.skip_line_comment(),
                '/' if self.sc.rest().starts_with("/*") => {
                    self.sc.pos += 2;
                    let end = self.sc.rest().find("*/")?;
                    self.sc.pos += end + 2;
                }
                '{' => {
                    self.sc.bump();
                    stack.push(BraceCtx::Brace);
                }
                '}' => {
                    self.sc.bump();
                    stack.pop();
                    if stack.is_empty() {
                        return Some(self.sc.src[start..self.sc.pos - 1].trim().to_string());
                    }
                }
                _ => {
                    self.sc.bump();
                }
            }
        }
        None
    }
}

// ============================================================================
// Reactive Expression & Relaxed JS-Literal Parser -> A2UI AST
// ============================================================================

fn parse_expr_to_a2ui(src: &str) -> Result<Value, String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("empty expression".into());
    }
    let mut parser = ExprParser { sc: Scanner::new(trimmed) };
    let val = parser.parse_ternary(0)?;
    parser.sc.skip_ws_and_comments();
    if parser.sc.pos < parser.sc.src.len() {
        return Err(format!("unexpected trailing token in expression: '{}'", parser.sc.rest()));
    }
    Ok(val)
}

struct ExprParser<'a> {
    sc: Scanner<'a>,
}

impl<'a> ExprParser<'a> {
    fn parse_ternary(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        let cond = self.parse_or(depth)?;
        if self.sc.eat("?") {
            let then_branch = self.parse_ternary(depth + 1)?;
            if !self.sc.eat(":") {
                return Err("expected ':' in ternary expression".into());
            }
            let else_branch = self.parse_ternary(depth + 1)?;
            Ok(json!({
                "call": "if",
                "args": { "cond": cond, "then": then_branch, "else": else_branch }
            }))
        } else {
            Ok(cond)
        }
    }

    fn parse_logical(
        &mut self,
        depth: usize,
        op: &str,
        call: &str,
        next: fn(&mut Self, usize) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let mut left = next(self, depth)?;
        while self.sc.eat(op) {
            let right = next(self, depth)?;
            left = json!({ "call": call, "args": { "values": [left, right] } });
        }
        Ok(left)
    }

    fn parse_binop(
        &mut self,
        depth: usize,
        ops: &[(&str, &str)],
        next: fn(&mut Self, usize) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let mut left = next(self, depth)?;
        'outer: loop {
            for &(tok, call) in ops {
                if self.sc.eat(tok) {
                    let right = next(self, depth)?;
                    left = json!({ "call": call, "args": { "a": left, "b": right } });
                    continue 'outer;
                }
            }
            break;
        }
        Ok(left)
    }

    fn parse_or(&mut self, d: usize) -> Result<Value, String> {
        self.parse_logical(d, "||", "or", Self::parse_and)
    }
    fn parse_and(&mut self, d: usize) -> Result<Value, String> {
        self.parse_logical(d, "&&", "and", Self::parse_equality)
    }
    fn parse_equality(&mut self, d: usize) -> Result<Value, String> {
        self.parse_binop(d, &[("===", "eq"), ("==", "eq"), ("!==", "ne"), ("!=", "ne")], Self::parse_comparison)
    }
    fn parse_comparison(&mut self, d: usize) -> Result<Value, String> {
        self.parse_binop(d, &[(">=", "gte"), ("<=", "lte"), (">", "gt"), ("<", "lt")], Self::parse_additive)
    }
    fn parse_additive(&mut self, d: usize) -> Result<Value, String> {
        self.parse_binop(d, &[("+", "add"), ("-", "sub")], Self::parse_multiplicative)
    }
    fn parse_multiplicative(&mut self, d: usize) -> Result<Value, String> {
        self.parse_binop(d, &[("*", "mul"), ("/", "div")], Self::parse_unary)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        if self.sc.eat("!") {
            let inner = self.parse_unary(depth + 1)?;
            return Ok(json!({ "call": "not", "args": { "value": inner } }));
        }
        if self.sc.eat("-") {
            let inner = self.parse_unary(depth + 1)?;
            if let Some(n) = inner.as_f64() {
                if n.fract() == 0.0 && (-n) >= (i64::MIN as f64) && (-n) <= (i64::MAX as f64) {
                    return Ok(json!((-n) as i64));
                }
                return Ok(json!(-n));
            }
            return Ok(json!({ "call": "sub", "args": { "a": 0, "b": inner } }));
        }
        self.parse_primary(depth)
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.sc.skip_ws_and_comments();
        let ch = self.sc.peek().ok_or_else(|| "unexpected end of expression".to_string())?;
        match ch {
            '(' => {
                self.sc.bump();
                let inner = self.parse_ternary(depth + 1)?;
                if !self.sc.eat(")") {
                    return Err("expected ')'".into());
                }
                Ok(inner)
            }
            '[' => {
                self.sc.bump();
                self.parse_delimited_values("]", depth + 1, "array").map(Value::Array)
            }
            '{' => self.parse_object(depth + 1),
            '"' | '\'' => self
                .sc
                .parse_quoted_string()
                .map(Value::String)
                .ok_or_else(|| "unterminated string literal".to_string()),
            '`' => self.parse_template_literal(depth + 1),
            '0'..='9' => self.parse_number(),
            '/' => {
                let path = self
                    .sc
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'));
                Ok(json!({ "path": path }))
            }
            c if c.is_ascii_alphabetic() || c == '_' || c == '$' => self.parse_ident_or_call(depth),
            other => Err(format!("unexpected character '{other}' in expression")),
        }
    }

    fn parse_delimited_values(
        &mut self,
        close: &str,
        depth: usize,
        ctx: &str,
    ) -> Result<Vec<Value>, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        let mut items = Vec::new();
        while !self.sc.eat(close) {
            items.push(self.parse_ternary(depth)?);
            if self.sc.eat(",") {
                continue;
            }
            if self.sc.eat(close) {
                break;
            }
            return Err(format!("expected ',' or '{close}' in {ctx}"));
        }
        Ok(items)
    }

    fn parse_template_literal(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        if self.sc.bump() != Some('`') {
            return Err("expected '`'".into());
        }
        let mut parts = Vec::new();
        let mut lit = String::new();
        while let Some(c) = self.sc.bump() {
            if c == '\\' {
                let esc = self
                    .sc
                    .bump()
                    .ok_or_else(|| "unterminated escape in template literal".to_string())?;
                push_escape(&mut lit, esc, true);
            } else if c == '`' {
                if !lit.is_empty() {
                    parts.push(Value::String(lit));
                }
                return Ok(match parts.len() {
                    0 => Value::String(String::new()),
                    1 if parts[0].is_string() => parts.remove(0),
                    _ => json!({ "call": "concat", "args": { "values": parts } }),
                });
            } else if c == '$' && self.sc.peek() == Some('{') {
                self.sc.bump();
                if !lit.is_empty() {
                    parts.push(Value::String(std::mem::take(&mut lit)));
                }
                parts.push(self.parse_ternary(depth + 1)?);
                if !self.sc.eat("}") {
                    return Err("expected '}' in template literal interpolation".into());
                }
            } else {
                lit.push(c);
            }
        }
        Err("unterminated template literal".into())
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.sc.bump(); // '{'
        let mut map = Map::new();
        while !self.sc.eat("}") {
            self.sc.skip_ws_and_comments();
            let key = match self.sc.peek() {
                Some('"') | Some('\'') => self
                    .sc
                    .parse_quoted_string()
                    .ok_or_else(|| "unterminated string literal".to_string())?,
                _ => {
                    let k = self
                        .sc
                        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '$'));
                    if k.is_empty() {
                        return Err("expected object key".into());
                    }
                    k.to_string()
                }
            };
            if !self.sc.eat(":") {
                return Err(format!("expected ':' after object key '{key}'"));
            }
            map.insert(key, self.parse_ternary(depth)?);
            if self.sc.eat(",") {
                continue;
            }
            if self.sc.eat("}") {
                break;
            }
            return Err("expected ',' or '}' in object".into());
        }
        Ok(Value::Object(map))
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        let start = self.sc.pos;
        while let Some(c) = self.sc.peek() {
            if c.is_ascii_digit()
                || matches!(c, '.' | 'e' | 'E')
                || (matches!(c, '+' | '-')
                    && self.sc.pos > start
                    && matches!(self.sc.src.as_bytes()[self.sc.pos - 1], b'e' | b'E'))
            {
                self.sc.bump();
            } else {
                break;
            }
        }
        let slice = &self.sc.src[start..self.sc.pos];
        if let Ok(i) = slice.parse::<i64>() {
            return Ok(json!(i));
        }
        slice.parse::<f64>().map(|f| json!(f)).map_err(|_| format!("invalid number '{slice}'"))
    }

    fn parse_raw_ident(&mut self) -> Result<String, String> {
        let s = self.sc.take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'));
        if s.is_empty() {
            Err("expected identifier".into())
        } else {
            Ok(s.to_string())
        }
    }

    fn parse_ident_or_call(&mut self, depth: usize) -> Result<Value, String> {
        let ident = self.parse_raw_ident()?;
        match ident.as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" | "undefined" => return Ok(Value::Null),
            _ => {}
        }

        if ident == "Math" && self.sc.eat(".") {
            let method = self.parse_raw_ident()?;
            if self.sc.eat("(") {
                let args = self.parse_delimited_values(")", depth + 1, &format!("call to 'Math.{method}'"))?;
                return match method.as_str() {
                    "round" | "min" | "max" | "floor" | "ceil" | "abs" => {
                        Ok(build_pure_call(&method, args))
                    }
                    other => Err(format!("unsupported Math method 'Math.{other}'")),
                };
            }
            return Ok(json!({ "path": format!("/Math/{method}") }));
        }

        if self.sc.eat("(") {
            let args = self.parse_delimited_values(")", depth + 1, &format!("call to '{ident}'"))?;
            return Ok(build_pure_call(&ident, args));
        }

        let mut segments = vec![ident];
        while self.sc.eat(".") {
            segments.push(self.parse_raw_ident()?);
        }
        let path = if matches!(segments[0].as_str(), "data" | "state" | "model") && segments.len() > 1
        {
            format!("/{}", segments[1..].join("/"))
        } else {
            format!("/{}", segments.join("/"))
        };
        Ok(json!({ "path": path }))
    }
}

fn build_pure_call(name: &str, args: Vec<Value>) -> Value {
    if args.len() == 1 {
        if let Value::Object(ref obj) = args[0] {
            if !obj.contains_key("path") && !obj.contains_key("call") {
                return json!({ "call": name, "args": args[0] });
            }
        }
    }

    let mut arg_map = Map::new();
    let positional_keys: Option<&[&str]> = match name {
        "round" | "formatNumber" => Some(&["value", "decimals"]),
        "floor" | "ceil" | "abs" | "not" | "required" | "email" => Some(&["value"]),
        "clamp" => Some(&["value", "min", "max"]),
        "percent" => Some(&["value", "total"]),
        "eq" | "ne" | "gt" | "gte" | "lt" | "lte" => Some(&["a", "b"]),
        "if" => Some(&["cond", "then", "else"]),
        "formatCurrency" => Some(&["value", "currency", "decimals"]),
        "formatDate" => Some(&["value", "format"]),
        "pluralize" => Some(&["count", "one", "other"]),
        _ => None,
    };

    if let Some(keys) = positional_keys {
        for (k, v) in keys.iter().zip(args) {
            arg_map.insert((*k).into(), v);
        }
    } else {
        match name {
            "add" | "sub" | "mul" | "div" | "min" | "max" if args.len() == 2 => {
                arg_map.insert("a".into(), args[0].clone());
                arg_map.insert("b".into(), args[1].clone());
            }
            "sum" | "avg" | "count" if args.len() == 1 => {
                arg_map.insert("values".into(), args[0].clone());
            }
            "sum" | "avg" | "count" if args.len() == 2 && args[1].is_string() => {
                arg_map.insert("values".into(), args[0].clone());
                arg_map.insert("field".into(), args[1].clone());
            }
            "add" | "sub" | "mul" | "div" | "min" | "max" | "sum" | "avg" | "count" | "concat"
            | "and" | "or" => {
                arg_map.insert("values".into(), Value::Array(args));
            }
            "formatString" => {
                if let Some(t) = args.first() {
                    arg_map.insert("template".into(), t.clone());
                }
                if args.len() > 1 {
                    arg_map.insert("values".into(), Value::Array(args[1..].to_vec()));
                }
            }
            _ => {
                let _ = SUPPORTED_PURE_FUNCTIONS;
                if let Some(v) = args.first() {
                    arg_map.insert("value".into(), v.clone());
                }
                if args.len() > 1 {
                    arg_map.insert("values".into(), Value::Array(args));
                }
            }
        }
    }
    json!({ "call": name, "args": Value::Object(arg_map) })
}
