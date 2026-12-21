// SPDX-License-Identifier: Apache-2.0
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

use crate::a2ui::{
    normalize_component_name_pub, SUPPORTED_COMPONENTS, SUPPORTED_PURE_FUNCTIONS,
};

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

/// Incremental stream processor that strips ```` ```nola-ui ```` / ```` ```a2ui ```` blocks from
/// assistant text deltas and compiles them into progressively growing A2UI surface specs.
pub struct StreamingUiCompiler {
    state: FenceState,
    next_surface_index: usize,
    min_delta_bytes: usize,
    min_interval: Duration,
    surface_prefix: String,
    trailing_newlines: usize,
    just_closed_ui_fence: bool,
}

impl Default for StreamingUiCompiler {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingUiCompiler {
    pub fn new() -> Self {
        Self {
            state: FenceState::Outside {
                at_line_start: true,
                pending: String::new(),
            },
            next_surface_index: 1,
            min_delta_bytes: DEFAULT_THROTTLE_BYTES,
            min_interval: Duration::from_millis(DEFAULT_THROTTLE_INTERVAL_MS),
            surface_prefix: "inline_ui".to_string(),
            trailing_newlines: 0,
            just_closed_ui_fence: false,
        }
    }

    pub fn with_throttle_bytes(min_delta_bytes: usize) -> Self {
        Self {
            state: FenceState::Outside {
                at_line_start: true,
                pending: String::new(),
            },
            next_surface_index: 1,
            min_delta_bytes,
            min_interval: Duration::ZERO,
            surface_prefix: "inline_ui".to_string(),
            trailing_newlines: 0,
            just_closed_ui_fence: false,
        }
    }

    pub fn with_surface_prefix(prefix: impl Into<String>) -> Self {
        let raw = prefix.into();
        let clean: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .collect();
        let surface_prefix = if clean.is_empty() {
            "inline_ui".to_string()
        } else {
            clean
        };
        Self {
            state: FenceState::Outside {
                at_line_start: true,
                pending: String::new(),
            },
            next_surface_index: 1,
            min_delta_bytes: DEFAULT_THROTTLE_BYTES,
            min_interval: Duration::from_millis(DEFAULT_THROTTLE_INTERVAL_MS),
            surface_prefix,
            trailing_newlines: 0,
            just_closed_ui_fence: false,
        }
    }

    /// Returns the `surface_id` of the currently streaming fenced UI block, if any.
    pub fn active_surface_id(&self) -> Option<&str> {
        match &self.state {
            FenceState::Inside { surface_id, .. } => Some(surface_id.as_str()),
            FenceState::Outside { .. } | FenceState::InMarkdownFence { .. } => None,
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
                FenceState::Outside {
                    at_line_start,
                    pending,
                } => {
                    if *at_line_start {
                        pending.push(ch);
                        if ch == '\n' {
                            if let Some((fence_len, explicit_id)) = parse_open_ui_fence(pending) {
                                let idx = self.next_surface_index;
                                self.next_surface_index += 1;
                                let (surface_id, has_explicit_surface_id) = match explicit_id {
                                    Some(id) => (id, true),
                                    None => (format!("{}_{idx}", self.surface_prefix), false),
                                };
                                Some(FenceState::Inside {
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
                                })
                            } else if let Some((fence_char, fence_len)) =
                                parse_open_markdown_fence(pending)
                            {
                                emit_visible_str(
                                    &mut out.visible_text_delta,
                                    pending,
                                    &mut self.trailing_newlines,
                                    &mut self.just_closed_ui_fence,
                                );
                                pending.clear();
                                Some(FenceState::InMarkdownFence {
                                    fence_char,
                                    fence_len,
                                    at_line_start: true,
                                    line_buf: String::new(),
                                })
                            } else {
                                emit_visible_str(
                                    &mut out.visible_text_delta,
                                    pending,
                                    &mut self.trailing_newlines,
                                    &mut self.just_closed_ui_fence,
                                );
                                pending.clear();
                                *at_line_start = true;
                                None
                            }
                        } else if pending.len() > MAX_FENCE_LINE_BYTES
                            || !is_any_open_fence_prefix(pending)
                        {
                            emit_visible_str(
                                &mut out.visible_text_delta,
                                pending,
                                &mut self.trailing_newlines,
                                &mut self.just_closed_ui_fence,
                            );
                            pending.clear();
                            *at_line_start = false;
                            None
                        } else {
                            None
                        }
                    } else {
                        let mut buf = [0u8; 4];
                        emit_visible_str(
                            &mut out.visible_text_delta,
                            ch.encode_utf8(&mut buf),
                            &mut self.trailing_newlines,
                            &mut self.just_closed_ui_fence,
                        );
                        if ch == '\n' {
                            *at_line_start = true;
                        }
                        None
                    }
                }
                FenceState::InMarkdownFence {
                    fence_char,
                    fence_len,
                    at_line_start,
                    line_buf,
                } => {
                    let mut buf = [0u8; 4];
                    emit_visible_str(
                        &mut out.visible_text_delta,
                        ch.encode_utf8(&mut buf),
                        &mut self.trailing_newlines,
                        &mut self.just_closed_ui_fence,
                    );
                    if *at_line_start {
                        if ch == '\n' {
                            let closed = is_complete_close_fence_char(
                                line_buf,
                                *fence_char,
                                *fence_len,
                            );
                            line_buf.clear();
                            *at_line_start = true;
                            if closed {
                                Some(FenceState::Outside {
                                    at_line_start: true,
                                    pending: String::new(),
                                })
                            } else {
                                None
                            }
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
                    } else {
                        if ch == '\n' {
                            *at_line_start = true;
                            line_buf.clear();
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
                    if *at_line_start {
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
                                Some(FenceState::Outside {
                                    at_line_start: true,
                                    pending: String::new(),
                                })
                            } else {
                                append_bounded(buffer, closing_buf, truncated);
                                closing_buf.clear();
                                *at_line_start = true;
                                None
                            }
                        } else if closing_buf.len() > MAX_FENCE_LINE_BYTES
                            || !is_close_fence_prefix_char(closing_buf, b'`')
                        {
                            append_bounded(buffer, closing_buf, truncated);
                            closing_buf.clear();
                            *at_line_start = false;
                            None
                        } else {
                            None
                        }
                    } else {
                        if !*truncated {
                            if buffer.len().saturating_add(ch.len_utf8()) <= MAX_UI_FENCE_BYTES {
                                buffer.push(ch);
                            } else {
                                *truncated = true;
                            }
                        }
                        if ch == '\n' {
                            *at_line_start = true;
                        }
                        None
                    }
                }
            };

            if let Some(next_state) = transition {
                self.state = next_state;
                if closed_ui_fence {
                    self.just_closed_ui_fence = true;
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
        let prev = std::mem::replace(
            &mut self.state,
            FenceState::Outside {
                at_line_start: true,
                pending: String::new(),
            },
        );
        match prev {
            FenceState::Outside { pending, .. } => {
                if !pending.is_empty() {
                    emit_visible_str(
                        &mut out.visible_text_delta,
                        &pending,
                        &mut self.trailing_newlines,
                        &mut self.just_closed_ui_fence,
                    );
                }
            }
            FenceState::InMarkdownFence { .. } => {}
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
                self.just_closed_ui_fence = true;
            }
        }
        out
    }
}

fn emit_visible_str(
    out: &mut String,
    text: &str,
    trailing_newlines: &mut usize,
    just_closed_ui_fence: &mut bool,
) {
    if *just_closed_ui_fence
        && text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        && text.contains('\n')
    {
        for ch in text.chars() {
            if ch == '\n' && *trailing_newlines < 2 {
                out.push('\n');
                *trailing_newlines += 1;
            }
        }
        return;
    }
    for ch in text.chars() {
        if *just_closed_ui_fence {
            if ch == '\r' {
                if *trailing_newlines < 2 {
                    out.push(ch);
                }
                continue;
            }
            if ch == '\n' {
                if *trailing_newlines < 2 {
                    out.push('\n');
                    *trailing_newlines += 1;
                }
                continue;
            }
            *just_closed_ui_fence = false;
        }
        out.push(ch);
        if ch == '\n' {
            *trailing_newlines = trailing_newlines.saturating_add(1);
        } else if ch != '\r' {
            *trailing_newlines = 0;
        }
    }
}

fn append_bounded(buffer: &mut String, chunk: &str, truncated: &mut bool) {
    if *truncated {
        return;
    }
    if buffer.len().saturating_add(chunk.len()) <= MAX_UI_FENCE_BYTES {
        buffer.push_str(chunk);
    } else {
        *truncated = true;
    }
}

fn is_any_open_fence_prefix(s: &str) -> bool {
    let stripped = strip_up_to_3_spaces(s);
    if stripped.is_empty() {
        return true;
    }
    let first = stripped.as_bytes()[0];
    if first != b'`' && first != b'~' {
        return false;
    }
    let run = stripped.bytes().take_while(|&b| b == first).count();
    if run < 3 {
        return stripped.len() == run;
    }
    if first == b'`' {
        // CommonMark: backtick fence info string cannot contain backticks
        !stripped[run..].as_bytes().contains(&b'`')
    } else {
        true
    }
}

/// Parse a complete opening UI fence line (e.g. ```` ```nola-ui ````, ```` ````NOLA-UI id="budget" ````,
/// ```` ```a2ui surface_id="budget" ````). Returns `Some((fence_len, explicit_surface_id))` if the
/// line opens an inline UI fence, or `None` otherwise.
fn parse_open_ui_fence(s: &str) -> Option<(usize, Option<String>)> {
    let line = s.trim_end_matches(['\r', '\n']);
    let stripped = strip_up_to_3_spaces(line);
    let backticks = stripped.bytes().take_while(|&b| b == b'`').count();
    if backticks < 3 {
        return None;
    }
    let after = stripped[backticks..].trim_start_matches([' ', '\t']);
    if after.as_bytes().contains(&b'`') {
        return None;
    }
    let lower = after.to_ascii_lowercase();
    let rest = ["nola-ui", "a2ui"].iter().find_map(|target| {
        if lower.starts_with(target) {
            let r = &after[target.len()..];
            if r.is_empty() || r.starts_with([' ', '\t']) {
                return Some(r.trim());
            }
        }
        None
    })?;
    if rest.is_empty() {
        return Some((backticks, None));
    }
    Some((backticks, extract_fence_surface_id(rest)))
}

/// Parse a complete opening ordinary Markdown code fence line (3+ backticks or 3+ tildes).
fn parse_open_markdown_fence(s: &str) -> Option<(u8, usize)> {
    let line = s.trim_end_matches(['\r', '\n']);
    let stripped = strip_up_to_3_spaces(line);
    let first = *stripped.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let run = stripped.bytes().take_while(|&b| b == first).count();
    if run < 3 {
        return None;
    }
    if first == b'`' && stripped[run..].as_bytes().contains(&b'`') {
        return None;
    }
    Some((first, run))
}

fn extract_fence_surface_id(info: &str) -> Option<String> {
    let bytes = info.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-'))
        {
            i += 1;
        }
        let key = &info[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }
        i += 1; // '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let v = &info[val_start..i];
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &info[val_start..i]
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
        return false;
    }
    if run < 3 {
        return stripped.len() == run;
    }
    stripped[run..].chars().all(|c| matches!(c, ' ' | '\t' | '\r'))
}

fn is_complete_close_fence_char(s: &str, fence_char: u8, min_len: usize) -> bool {
    let line = s.trim_end_matches(['\r', '\n']);
    let stripped = strip_up_to_3_spaces(line);
    let run = stripped.bytes().take_while(|&b| b == fence_char).count();
    run >= min_len && stripped[run..].trim().is_empty()
}

fn strip_up_to_3_spaces(s: &str) -> &str {
    let spaces = s.bytes().take(3).take_while(|&b| b == b' ').count();
    &s[spaces..]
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

fn is_a2ui_expr_obj(obj: &Map<String, Value>) -> bool {
    (obj.len() == 1 && obj.contains_key("path")) || obj.contains_key("call")
}

fn combine_inline_parts(mut parts: Vec<Value>) -> Option<Value> {
    // Trim leading whitespace on first string part and trailing whitespace on last string part
    while let Some(Value::String(s)) = parts.first_mut() {
        let trimmed = s.trim_start().to_string();
        if trimmed.is_empty() {
            parts.remove(0);
        } else {
            *s = trimmed;
            break;
        }
    }
    while let Some(Value::String(s)) = parts.last_mut() {
        let trimmed = s.trim_end().to_string();
        if trimmed.is_empty() {
            parts.pop();
        } else {
            *s = trimmed;
            break;
        }
    }
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return Some(parts.remove(0));
    }
    if parts.iter().all(Value::is_string) {
        let joined: String = parts
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        return Some(Value::String(joined));
    }
    Some(json!({ "call": "concat", "args": { "values": parts } }))
}

fn normalize_inline_text(raw: &str) -> Option<String> {
    // If purely whitespace with a newline (JSX indentation), skip it.
    if raw.trim().is_empty() {
        if raw.contains('\n') {
            return None;
        }
        return Some(" ".to_string());
    }
    // Collapse newline + indentation runs to a single space while preserving single spaces around `{expr}`.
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
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

#[derive(Debug, Clone)]
struct JsxElement {
    tag: String,
    props: Map<String, Value>,
    children: Vec<JsxNode>,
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
    let nodes = parser.parse_nodes(0);

    let mut data_model = Map::new();
    let mut ui_roots: Vec<JsxElement> = Vec::new();

    for node in nodes {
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
    if let Some(del_el) = ui_roots
        .iter()
        .find(|el| el.tag.eq_ignore_ascii_case("DeleteSurface"))
    {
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
                if has_explicit_fence_id && !default_surface_id.trim().is_empty() {
                    Some(default_surface_id.trim().to_string())
                } else {
                    None
                }
            })
            .ok_or_else(|| "DeleteSurface requires an id or surface_id attribute".to_string())?;
        return Ok(StreamingUiUpdate {
            surface_id: target_id.clone(),
            spec: json!({
                "surface_id": target_id,
                "delete": true,
            }),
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
        // Strip the alternate alias if both were somehow present.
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
        let root_el = ui_roots.into_iter().next().unwrap();
        compiler.emit_element(root_el, true)
    } else {
        let mut child_ids = Vec::with_capacity(ui_roots.len());
        for el in ui_roots {
            if let Some(cid) = compiler.emit_element(el, false) {
                child_ids.push(cid);
            }
        }
        if child_ids.is_empty() {
            None
        } else {
            let rid = compiler.alloc_id(Some("root"));
            compiler.components.push(json!({
                "id": rid,
                "component": "Column",
                "children": child_ids,
            }));
            Some(rid)
        }
    };

    let root_id = root_id.ok_or_else(|| "compiled UI surface produced no root component".to_string())?;
    let summary = compiler
        .summary
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Interactive UI".to_string());

    let has_value_input = compiler.components.iter().any(|c| {
        c.get("component").and_then(Value::as_str).is_some_and(|name| {
            matches!(
                name,
                "TextField" | "ChoicePicker" | "Slider" | "CheckBox" | "DateTimeInput"
            )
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
    let mut raw = String::new();
    for child in &el.children {
        if let JsxNode::Text(t) = child {
            raw.push_str(t);
        }
    }
    let body = raw.trim();
    if body.is_empty() {
        return;
    }
    if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(body) {
        data_model.extend(obj);
        return;
    }
    if let Ok(Value::Object(obj)) = parse_expr_to_a2ui(body) {
        data_model.extend(obj);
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
        if let Some(raw) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
            let clean: String = raw
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect();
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

    fn emit_element(&mut self, mut el: JsxElement, is_root: bool) -> Option<String> {
        if self.components.len() >= MAX_JSX_NODES {
            return None;
        }
        if el.tag.eq_ignore_ascii_case("State") {
            merge_state_element(&el, &mut self.data_model);
            return None;
        }
        if el.tag.eq_ignore_ascii_case("Fragment") {
            let mut child_ids = Vec::new();
            for child in el.children {
                if let JsxNode::Element(cel) = child {
                    if let Some(cid) = self.emit_element(cel, false) {
                        child_ids.push(cid);
                    }
                }
            }
            if child_ids.len() == 1 {
                return child_ids.into_iter().next();
            }
            if child_ids.is_empty() {
                return None;
            }
            let id = self.alloc_id(if is_root { Some("root") } else { None });
            self.components.push(json!({
                "id": id,
                "component": "Column",
                "children": child_ids,
            }));
            return Some(id);
        }

        let raw_tag_lc = el.tag.trim().to_ascii_lowercase();
        let normalized = normalize_component_name_pub(&el.tag);
        let component = if SUPPORTED_COMPONENTS.contains(&normalized.as_str()) {
            normalized
        } else {
            "Column".to_string()
        };

        // Extract root-level dataModel/data_model (and `data` only on non-Chart/Table roots)
        // ONLY when the value is a plain JSON object (not an A2UI expression like {"path":...} / {"call":...}).
        if is_root {
            for data_key in ["dataModel", "data_model"] {
                let is_plain_obj = el
                    .props
                    .get(data_key)
                    .and_then(Value::as_object)
                    .is_some_and(|o| !is_a2ui_expr_obj(o));
                if is_plain_obj {
                    if let Some(Value::Object(obj)) = el.props.remove(data_key) {
                        self.data_model.extend(obj);
                    }
                }
            }
            if !matches!(component.as_str(), "Chart" | "Table") {
                let is_plain_obj = el
                    .props
                    .get("data")
                    .and_then(Value::as_object)
                    .is_some_and(|o| !is_a2ui_expr_obj(o));
                if is_plain_obj {
                    if let Some(Value::Object(obj)) = el.props.remove("data") {
                        self.data_model.extend(obj);
                    }
                }
            }
            if let Some(s) = el
                .props
                .remove("summary")
                .and_then(|v| v.as_str().map(str::to_string))
            {
                self.summary = Some(s);
            }
        }

        // Preserve semantic defaults on component aliases
        match raw_tag_lc.as_str() {
            "barchart" | "bar_chart" => {
                el.props.entry("chartType").or_insert_with(|| json!("bar"));
            }
            "linechart" | "line_chart" => {
                el.props.entry("chartType").or_insert_with(|| json!("line"));
            }
            "piechart" | "pie_chart" => {
                el.props.entry("chartType").or_insert_with(|| json!("pie"));
            }
            "donutchart" | "donut_chart" => {
                el.props.entry("chartType").or_insert_with(|| json!("donut"));
            }
            "heading" | "title" => {
                el.props.entry("variant").or_insert_with(|| json!("h2"));
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                el.props.entry("variant").or_insert_with(|| json!(raw_tag_lc));
            }
            "textarea" => {
                el.props.entry("variant").or_insert_with(|| json!("longText"));
            }
            _ => {}
        }

        // Normalize common LLM prop aliases
        match component.as_str() {
            "Chart" => {
                if !el.props.contains_key("chartType") {
                    if let Some(t) = el.props.remove("type") {
                        el.props.insert("chartType".into(), t);
                    }
                }
                if !el.props.contains_key("series") {
                    if let Some(s) = el.props.remove("data").or_else(|| el.props.remove("points")) {
                        el.props.insert("series".into(), s);
                    }
                }
            }
            "Table" => {
                if !el.props.contains_key("rows") {
                    if let Some(r) = el.props.remove("data").or_else(|| el.props.remove("items")) {
                        el.props.insert("rows".into(), r);
                    }
                }
            }
            "ChoicePicker" => {
                if !el.props.contains_key("options") {
                    if let Some(o) = el.props.remove("items") {
                        el.props.insert("options".into(), o);
                    }
                }
            }
            "CheckBox" => {
                if !el.props.contains_key("value") {
                    if let Some(c) = el.props.remove("checked") {
                        el.props.insert("value".into(), c);
                    }
                }
            }
            "Accordion" => {
                if !el.props.contains_key("title") {
                    if let Some(t) = el.props.remove("label").or_else(|| el.props.remove("summary")) {
                        el.props.insert("title".into(), t);
                    }
                }
            }
            "Badge" => {
                if !el.props.contains_key("tone") {
                    if let Some(c) = el.props.remove("color") {
                        el.props.insert("tone".into(), c);
                    }
                }
            }
            "Text" => {
                if let Some(v) = el.props.get("variant").and_then(Value::as_str) {
                    let mapped = match v.trim().to_ascii_lowercase().as_str() {
                        "title" => Some("h3"),
                        "subtitle" => Some("h5"),
                        "heading" => Some("h2"),
                        _ => None,
                    };
                    if let Some(norm) = mapped {
                        el.props.insert("variant".into(), Value::String(norm.to_string()));
                    }
                }
            }
            "Button" => {
                if !el.props.contains_key("action") && !el.props.contains_key("action_id") {
                    if let Some(a) = el
                        .props
                        .remove("onClick")
                        .or_else(|| el.props.remove("onPress"))
                        .or_else(|| el.props.remove("onSubmit"))
                    {
                        el.props.insert("action".into(), a);
                    }
                }
            }
            _ => {}
        }

        // Unwrap `bind={data.x}` (compiled to `{"path": "/x"}`) into a string pointer `"/x"`
        if let Some(bind_val) = el.props.get("bind").cloned() {
            if let Some(path) = bind_val
                .as_object()
                .filter(|o| o.len() == 1)
                .and_then(|o| o.get("path"))
                .and_then(Value::as_str)
            {
                el.props.insert("bind".into(), Value::String(path.to_string()));
            }
        }

        let explicit_id = el
            .props
            .remove("id")
            .and_then(|v| v.as_str().map(str::to_string));

        let id = self.alloc_id(explicit_id.as_deref());

        // Capture a human-readable summary if none was explicitly provided
        if self.summary.is_none() {
            for k in ["title", "label", "text", "caption"] {
                if let Some(s) = el.props.get(k).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        self.summary = Some(trimmed.chars().take(80).collect());
                        break;
                    }
                }
            }
        }

        // Collect inline text/expr children and element children
        let mut inline_parts: Vec<Value> = Vec::new();
        let mut element_children = Vec::new();
        for child in el.children {
            match child {
                JsxNode::Text(t) => {
                    if let Some(norm) = normalize_inline_text(&t) {
                        inline_parts.push(Value::String(norm));
                    }
                }
                JsxNode::Expr(expr_val) => {
                    inline_parts.push(expr_val);
                }
                JsxNode::Element(cel) => {
                    if cel.tag.eq_ignore_ascii_case("State") {
                        merge_state_element(&cel, &mut self.data_model);
                    } else {
                        element_children.push(cel);
                    }
                }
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
                let mut child_ids = Vec::new();
                for cel in element_children {
                    if let Some(cid) = self.emit_element(cel, false) {
                        child_ids.push(cid);
                    }
                }
                if child_ids.len() == 1 {
                    comp_obj.insert("child".into(), Value::String(child_ids.remove(0)));
                } else if child_ids.len() > 1 {
                    let body_id = self.alloc_id(Some(&format!("{id}_body")));
                    self.components.push(json!({
                        "id": body_id,
                        "component": "Column",
                        "children": child_ids,
                    }));
                    comp_obj.insert("child".into(), Value::String(body_id));
                }
            }
            "Modal" => {
                let mut child_ids = Vec::new();
                for cel in element_children {
                    if let Some(cid) = self.emit_element(cel, false) {
                        child_ids.push(cid);
                    }
                }
                if child_ids.is_empty() {
                    if let Some(val) = combined_inline {
                        let txt_id = self.alloc_id(Some(&format!("{id}_text")));
                        self.components.push(json!({
                            "id": txt_id,
                            "component": "Text",
                            "text": val,
                        }));
                        child_ids.push(txt_id);
                    }
                }
                if child_ids.len() == 1 {
                    comp_obj.insert("content".into(), Value::String(child_ids.remove(0)));
                } else if child_ids.len() > 1 {
                    let body_id = self.alloc_id(Some(&format!("{id}_content")));
                    self.components.push(json!({
                        "id": body_id,
                        "component": "Column",
                        "children": child_ids,
                    }));
                    comp_obj.insert("content".into(), Value::String(body_id));
                }
            }
            "Button" => {
                let mut child_id = None;
                if let Some(first_el) = element_children.into_iter().next() {
                    child_id = self.emit_element(first_el, false);
                } else {
                    let btn_val = combined_inline.or_else(|| {
                        el.props
                            .get("label")
                            .or_else(|| el.props.get("text"))
                            .cloned()
                    });
                    if let Some(val) = btn_val {
                        let lbl_id = self.alloc_id(Some(&format!("{id}_label")));
                        self.components.push(json!({
                            "id": lbl_id,
                            "component": "Text",
                            "text": val,
                        }));
                        child_id = Some(lbl_id);
                    }
                }
                if let Some(cid) = child_id {
                    comp_obj.insert("child".into(), Value::String(cid));
                }
            }
            "Card" | "Accordion" => {
                let mut child_ids = Vec::new();
                for cel in element_children {
                    if let Some(cid) = self.emit_element(cel, false) {
                        child_ids.push(cid);
                    }
                }
                if child_ids.is_empty() {
                    if let Some(val) = combined_inline {
                        let txt_id = self.alloc_id(Some(&format!("{id}_text")));
                        self.components.push(json!({
                            "id": txt_id,
                            "component": "Text",
                            "text": val,
                        }));
                        child_ids.push(txt_id);
                    }
                }
                if child_ids.len() == 1 {
                    comp_obj.insert("child".into(), Value::String(child_ids.remove(0)));
                } else if child_ids.len() > 1 {
                    let body_id = self.alloc_id(Some(&format!("{id}_body")));
                    self.components.push(json!({
                        "id": body_id,
                        "component": "Column",
                        "children": child_ids,
                    }));
                    comp_obj.insert("child".into(), Value::String(body_id));
                }
            }
            "Tabs" => {
                let mut tabs_arr = Vec::new();
                for (idx, mut cel) in element_children.into_iter().enumerate() {
                    if cel.tag.eq_ignore_ascii_case("Tab") {
                        let title = cel
                            .props
                            .remove("title")
                            .or_else(|| cel.props.remove("label"))
                            .unwrap_or_else(|| Value::String(format!("Tab {}", idx + 1)));
                        let mut tab_children = Vec::new();
                        for sub in cel.children {
                            if let JsxNode::Element(sub_el) = sub {
                                if let Some(cid) = self.emit_element(sub_el, false) {
                                    tab_children.push(cid);
                                }
                            }
                        }
                        let child_id = if tab_children.len() == 1 {
                            Some(tab_children.remove(0))
                        } else if tab_children.len() > 1 {
                            let col_id = self.alloc_id(Some(&format!("{id}_tab_{idx}")));
                            self.components.push(json!({
                                "id": col_id,
                                "component": "Column",
                                "children": tab_children,
                            }));
                            Some(col_id)
                        } else {
                            None
                        };
                        if let Some(cid) = child_id {
                            tabs_arr.push(json!({ "title": title, "child": cid }));
                        }
                    } else if let Some(cid) = self.emit_element(cel, false) {
                        tabs_arr.push(json!({ "title": format!("Tab {}", idx + 1), "child": cid }));
                    }
                }
                if !tabs_arr.is_empty() {
                    comp_obj.insert("tabs".into(), Value::Array(tabs_arr));
                }
            }
            "Column" | "Row" | "List" => {
                let mut child_ids = Vec::new();
                for cel in element_children {
                    if let Some(cid) = self.emit_element(cel, false) {
                        child_ids.push(cid);
                    }
                }
                comp_obj.insert(
                    "children".into(),
                    Value::Array(child_ids.into_iter().map(Value::String).collect()),
                );
            }
            _ => {
                // Any other component with unexpected child elements: ignore cleanly
            }
        }

        // Promote bind/action/action_id to top-level component fields; remaining props go into `props`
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
// Fault-Tolerant Streaming JSX Lexer / Parser
// ============================================================================

struct JsxParser<'a> {
    src: &'a str,
    pos: usize,
    is_final: bool,
    node_count: usize,
}

impl<'a> JsxParser<'a> {
    fn new(src: &'a str, is_final: bool) -> Self {
        Self {
            src,
            pos: 0,
            is_final,
            node_count: 0,
        }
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
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn parse_nodes(&mut self, depth: usize) -> Vec<JsxNode> {
        let mut nodes = Vec::new();
        if depth > MAX_JSX_DEPTH {
            return nodes;
        }
        while self.pos < self.src.len() && self.node_count < MAX_JSX_NODES {
            if self.rest().starts_with("</") {
                break;
            }
            if self.rest().starts_with("<!--") {
                if let Some(end) = self.rest().find("-->") {
                    self.pos += end + 3;
                } else {
                    self.pos = self.src.len();
                }
                continue;
            }
            if self.rest().starts_with("{/*") {
                if let Some(end) = self.rest().find("*/}") {
                    self.pos += end + 3;
                } else {
                    self.pos = self.src.len();
                }
                continue;
            }
            if self.peek() == Some('{') {
                if let Some(expr_src) = self.parse_braced_expr() {
                    if !expr_src.is_empty() {
                        if let Ok(val) = parse_expr_to_a2ui(&expr_src) {
                            self.node_count += 1;
                            nodes.push(JsxNode::Expr(val));
                        }
                    }
                    continue;
                } else {
                    // Truncated `{...` at EOF during streaming: stop cleanly
                    break;
                }
            }
            if self.peek() == Some('<') {
                let save = self.pos;
                if let Some(el) = self.parse_element(depth) {
                    nodes.push(JsxNode::Element(el));
                } else {
                    // Truncated or malformed tag at EOF during streaming: stop cleanly
                    if self.pos == save {
                        self.bump();
                    }
                    break;
                }
            } else {
                let start = self.pos;
                while let Some(ch) = self.peek() {
                    if ch == '<' || ch == '{' {
                        break;
                    }
                    self.bump();
                }
                let text = &self.src[start..self.pos];
                if !text.is_empty() && (!text.trim().is_empty() || !text.contains('\n')) {
                    nodes.push(JsxNode::Text(text.to_string()));
                }
            }
        }
        nodes
    }

    fn parse_element(&mut self, depth: usize) -> Option<JsxElement> {
        if self.node_count >= MAX_JSX_NODES {
            return None;
        }
        if self.bump() != Some('<') {
            return None;
        }
        // JSX Fragment shorthand `<>...</>`
        if self.peek() == Some('>') {
            self.bump();
            self.node_count += 1;
            let children = self.parse_nodes(depth + 1);
            if self.rest().starts_with("</") {
                self.consume_closing_tag();
            }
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
            self.skip_ws();
            if self.pos >= self.src.len() {
                // Truncated inside opening tag during streaming: discard incomplete tag
                return None;
            }
            if self.rest().starts_with("{/*") {
                if let Some(end) = self.rest().find("*/}") {
                    self.pos += end + 3;
                    continue;
                } else {
                    return None;
                }
            }
            if self.rest().starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.peek() == Some('>') {
                self.bump();
                break;
            }
            let Some(attr_name) = self.parse_ident() else {
                // Unexpected token inside opening tag; advance to avoid infinite loop
                if !self.is_final {
                    return None;
                }
                self.bump();
                continue;
            };
            self.skip_ws();
            if self.peek() == Some('=') {
                self.bump();
                self.skip_ws();
                match self.peek() {
                    Some('"') | Some('\'') => {
                        if let Some(s) = self.parse_quoted_string() {
                            props.insert(attr_name, Value::String(s));
                        } else {
                            return None;
                        }
                    }
                    Some('{') => {
                        if let Some(expr_src) = self.parse_braced_expr() {
                            if let Ok(val) = parse_expr_to_a2ui(&expr_src) {
                                props.insert(attr_name, val);
                            }
                        } else {
                            // Truncated expression brace during streaming
                            return None;
                        }
                    }
                    _ => {
                        let val_str = self.parse_unquoted_attr();
                        if !val_str.is_empty() {
                            if let Ok(val) = parse_expr_to_a2ui(&val_str) {
                                props.insert(attr_name, val);
                            } else {
                                props.insert(attr_name, Value::String(val_str));
                            }
                        }
                    }
                }
            } else {
                // Boolean shorthand prop (e.g. `sortable`, `searchable`)
                props.insert(attr_name, Value::Bool(true));
            }
        }

        let mut children = Vec::new();
        if !self_closing {
            if tag.eq_ignore_ascii_case("State") {
                // Read raw content until </State>
                if let Some(close_idx) = find_closing_tag_ci(self.rest(), "State") {
                    let body = &self.rest()[..close_idx];
                    if !body.trim().is_empty() {
                        children.push(JsxNode::Text(body.to_string()));
                    }
                    self.pos += close_idx;
                    self.consume_closing_tag();
                } else {
                    // Unclosed <State> during streaming: consume to EOF and skip incomplete state
                    self.pos = self.src.len();
                }
            } else {
                children = self.parse_nodes(depth + 1);
                if self.rest().starts_with("</") {
                    self.consume_closing_tag();
                }
                // If EOF without closing tag, auto-close cleanly!
            }
        }

        Some(JsxElement {
            tag,
            props,
            children,
        })
    }

    fn consume_closing_tag(&mut self) {
        if self.rest().starts_with("</") {
            self.pos += 2;
            while let Some(c) = self.bump() {
                if c == '>' {
                    break;
                }
            }
        }
    }

    fn parse_ident(&mut self) -> Option<String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.') {
                self.bump();
            } else {
                break;
            }
        }
        if self.pos == start {
            None
        } else {
            Some(self.src[start..self.pos].to_string())
        }
    }

    fn parse_quoted_string(&mut self) -> Option<String> {
        let quote = self.bump()?;
        let mut out = String::new();
        while let Some(c) = self.bump() {
            if c == '\\' {
                if let Some(esc) = self.bump() {
                    match esc {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '\\' => out.push('\\'),
                        '"' => out.push('"'),
                        '\'' => out.push('\''),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                } else {
                    return None;
                }
            } else if c == quote {
                return Some(out);
            } else {
                out.push(c);
            }
        }
        // Unclosed quote at EOF: return None during streaming so the incomplete tag isn't emitted
        None
    }

    fn parse_braced_expr(&mut self) -> Option<String> {
        #[derive(PartialEq, Eq)]
        enum BraceCtx {
            Brace,
            Template,
        }
        if self.bump() != Some('{') {
            return None;
        }
        let start = self.pos;
        let mut stack = vec![BraceCtx::Brace];
        let mut in_quote: Option<char> = None;
        let mut escaped = false;

        while let Some(c) = self.bump() {
            if let Some(q) = in_quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    in_quote = None;
                }
                continue;
            }
            if stack.last() == Some(&BraceCtx::Template) {
                if c == '\\' {
                    self.bump()?;
                } else if c == '`' {
                    stack.pop();
                } else if c == '$' && self.peek() == Some('{') {
                    self.bump();
                    stack.push(BraceCtx::Brace);
                }
                continue;
            }
            match c {
                '"' | '\'' => in_quote = Some(c),
                '`' => stack.push(BraceCtx::Template),
                '/' if self.peek() == Some('/') => {
                    while let Some(nc) = self.bump() {
                        if nc == '\n' {
                            break;
                        }
                    }
                }
                '/' if self.peek() == Some('*') => {
                    self.bump();
                    if let Some(end) = self.rest().find("*/") {
                        self.pos += end + 2;
                    } else {
                        return None;
                    }
                }
                '{' => stack.push(BraceCtx::Brace),
                '}' => {
                    stack.pop();
                    if stack.is_empty() {
                        let end = self.pos - 1;
                        return Some(self.src[start..end].trim().to_string());
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn parse_unquoted_attr(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || c == '>' || c == '/' {
                break;
            }
            self.bump();
        }
        self.src[start..self.pos].to_string()
    }
}

fn find_closing_tag_ci(haystack: &str, tag: &str) -> Option<usize> {
    let needle = format!("</{}", tag.to_ascii_lowercase());
    let lower = haystack.to_ascii_lowercase();
    lower.find(&needle)
}

// ============================================================================
// Reactive Expression & Relaxed JS-Literal Parser -> A2UI AST
// ============================================================================

fn parse_expr_to_a2ui(src: &str) -> Result<Value, String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("empty expression".into());
    }
    let mut parser = ExprParser::new(trimmed);
    let val = parser.parse_ternary(0)?;
    parser.skip_ws();
    if parser.pos < parser.src.len() {
        return Err(format!("unexpected trailing token in expression: '{}'", parser.rest()));
    }
    Ok(val)
}

struct ExprParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> ExprParser<'a> {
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
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn skip_ws(&mut self) {
        loop {
            while let Some(c) = self.peek() {
                if c.is_whitespace() {
                    self.bump();
                } else {
                    break;
                }
            }
            if self.rest().starts_with("//") {
                self.pos += 2;
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                }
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
        self.skip_ws();
        if self.rest().starts_with(token) {
            self.pos += token.len();
            true
        } else {
            false
        }
    }

    fn parse_ternary(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        let cond = self.parse_or(depth)?;
        self.skip_ws();
        if self.eat("?") {
            let then_branch = self.parse_ternary(depth + 1)?;
            if !self.eat(":") {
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

    fn parse_or(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_and(depth)?;
        while self.eat("||") {
            let right = self.parse_and(depth)?;
            left = json!({ "call": "or", "args": { "values": [left, right] } });
        }
        Ok(left)
    }

    fn parse_and(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_equality(depth)?;
        while self.eat("&&") {
            let right = self.parse_equality(depth)?;
            left = json!({ "call": "and", "args": { "values": [left, right] } });
        }
        Ok(left)
    }

    fn parse_equality(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_comparison(depth)?;
        loop {
            if self.eat("===") || self.eat("==") {
                let right = self.parse_comparison(depth)?;
                left = json!({ "call": "eq", "args": { "a": left, "b": right } });
            } else if self.eat("!==") || self.eat("!=") {
                let right = self.parse_comparison(depth)?;
                left = json!({ "call": "ne", "args": { "a": left, "b": right } });
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_comparison(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_additive(depth)?;
        loop {
            if self.eat(">=") {
                let right = self.parse_additive(depth)?;
                left = json!({ "call": "gte", "args": { "a": left, "b": right } });
            } else if self.eat("<=") {
                let right = self.parse_additive(depth)?;
                left = json!({ "call": "lte", "args": { "a": left, "b": right } });
            } else if self.eat(">") {
                let right = self.parse_additive(depth)?;
                left = json!({ "call": "gt", "args": { "a": left, "b": right } });
            } else if self.eat("<") {
                let right = self.parse_additive(depth)?;
                left = json!({ "call": "lt", "args": { "a": left, "b": right } });
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_additive(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_multiplicative(depth)?;
        loop {
            if self.eat("+") {
                let right = self.parse_multiplicative(depth)?;
                left = json!({ "call": "add", "args": { "a": left, "b": right } });
            } else if self.eat("-") {
                let right = self.parse_multiplicative(depth)?;
                left = json!({ "call": "sub", "args": { "a": left, "b": right } });
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self, depth: usize) -> Result<Value, String> {
        let mut left = self.parse_unary(depth)?;
        loop {
            if self.eat("*") {
                let right = self.parse_unary(depth)?;
                left = json!({ "call": "mul", "args": { "a": left, "b": right } });
            } else if self.eat("/") {
                let right = self.parse_unary(depth)?;
                left = json!({ "call": "div", "args": { "a": left, "b": right } });
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.skip_ws();
        if self.eat("!") {
            let inner = self.parse_unary(depth + 1)?;
            return Ok(json!({ "call": "not", "args": { "value": inner } }));
        }
        if self.eat("-") {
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
        self.skip_ws();
        let ch = self.peek().ok_or_else(|| "unexpected end of expression".to_string())?;
        match ch {
            '(' => {
                self.bump();
                let inner = self.parse_ternary(depth + 1)?;
                if !self.eat(")") {
                    return Err("expected ')'".into());
                }
                Ok(inner)
            }
            '[' => self.parse_array(depth + 1),
            '{' => self.parse_object(depth + 1),
            '"' | '\'' => self.parse_string().map(Value::String),
            '`' => self.parse_template_literal(depth + 1),
            '0'..='9' => self.parse_number(),
            '/' => self.parse_pointer_literal(),
            c if c.is_ascii_alphabetic() || c == '_' || c == '$' => self.parse_ident_or_call(depth),
            other => Err(format!("unexpected character '{other}' in expression")),
        }
    }

    fn parse_template_literal(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        if self.bump() != Some('`') {
            return Err("expected '`'".into());
        }
        let mut parts: Vec<Value> = Vec::new();
        let mut lit = String::new();
        while let Some(c) = self.bump() {
            if c == '\\' {
                let esc = self.bump().ok_or_else(|| "unterminated escape in template literal".to_string())?;
                match esc {
                    'n' => lit.push('\n'),
                    'r' => lit.push('\r'),
                    't' => lit.push('\t'),
                    '\\' => lit.push('\\'),
                    '`' => lit.push('`'),
                    '$' => lit.push('$'),
                    other => {
                        lit.push('\\');
                        lit.push(other);
                    }
                }
            } else if c == '`' {
                if !lit.is_empty() {
                    parts.push(Value::String(lit));
                }
                return if parts.is_empty() {
                    Ok(Value::String(String::new()))
                } else if parts.len() == 1 && parts[0].is_string() {
                    Ok(parts.remove(0))
                } else {
                    Ok(json!({ "call": "concat", "args": { "values": parts } }))
                };
            } else if c == '$' && self.peek() == Some('{') {
                self.bump(); // '{'
                if !lit.is_empty() {
                    parts.push(Value::String(std::mem::take(&mut lit)));
                }
                let expr = self.parse_ternary(depth + 1)?;
                if !self.eat("}") {
                    return Err("expected '}' in template literal interpolation".into());
                }
                parts.push(expr);
            } else {
                lit.push(c);
            }
        }
        Err("unterminated template literal".into())
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.bump(); // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.eat("]") {
                break;
            }
            items.push(self.parse_ternary(depth)?);
            self.skip_ws();
            if self.eat(",") {
                continue;
            }
            if self.eat("]") {
                break;
            }
            return Err("expected ',' or ']' in array".into());
        }
        Ok(Value::Array(items))
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.bump(); // '{'
        let mut map = Map::new();
        loop {
            self.skip_ws();
            if self.eat("}") {
                break;
            }
            let key = match self.peek() {
                Some('"') | Some('\'') => self.parse_string()?,
                _ => self.parse_object_key_ident()?,
            };
            if !self.eat(":") {
                return Err(format!("expected ':' after object key '{key}'"));
            }
            let val = self.parse_ternary(depth)?;
            map.insert(key, val);
            self.skip_ws();
            if self.eat(",") {
                continue;
            }
            if self.eat("}") {
                break;
            }
            return Err("expected ',' or '}' in object".into());
        }
        Ok(Value::Object(map))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self.bump().ok_or_else(|| "expected quote".to_string())?;
        let mut out = String::new();
        while let Some(c) = self.bump() {
            if c == '\\' {
                let esc = self.bump().ok_or_else(|| "unterminated escape".to_string())?;
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else if c == quote {
                return Ok(out);
            } else {
                out.push(c);
            }
        }
        Err("unterminated string literal".into())
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E') {
                self.bump();
            } else if matches!(c, '+' | '-')
                && self.pos > start
                && matches!(self.src.as_bytes()[self.pos - 1], b'e' | b'E')
            {
                self.bump();
            } else {
                break;
            }
        }
        let slice = &self.src[start..self.pos];
        if let Ok(i) = slice.parse::<i64>() {
            return Ok(json!(i));
        }
        let f = slice
            .parse::<f64>()
            .map_err(|_| format!("invalid number '{slice}'"))?;
        Ok(json!(f))
    }

    fn parse_pointer_literal(&mut self) -> Result<Value, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.') {
                self.bump();
            } else {
                break;
            }
        }
        Ok(json!({ "path": &self.src[start..self.pos] }))
    }

    fn parse_raw_ident(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '$') {
                self.bump();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err("expected identifier".into());
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_object_key_ident(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '$') {
                self.bump();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err("expected object key".into());
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_call_args(&mut self, fn_name: &str, depth: usize) -> Result<Vec<Value>, String> {
        let mut args = Vec::new();
        loop {
            self.skip_ws();
            if self.eat(")") {
                break;
            }
            args.push(self.parse_ternary(depth + 1)?);
            self.skip_ws();
            if self.eat(",") {
                continue;
            }
            if self.eat(")") {
                break;
            }
            return Err(format!("expected ',' or ')' in call to '{fn_name}'"));
        }
        Ok(args)
    }

    fn parse_ident_or_call(&mut self, depth: usize) -> Result<Value, String> {
        let ident = self.parse_raw_ident()?;
        match ident.as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" | "undefined" => return Ok(Value::Null),
            _ => {}
        }

        // Check for `Math.round/min/max/floor/ceil/abs(...)`
        if ident == "Math" && self.eat(".") {
            let method = self.parse_raw_ident()?;
            self.skip_ws();
            if self.eat("(") {
                let args = self.parse_call_args(&format!("Math.{method}"), depth)?;
                return match method.as_str() {
                    "round" | "min" | "max" | "floor" | "ceil" | "abs" => {
                        Ok(build_pure_call(&method, args))
                    }
                    other => Err(format!("unsupported Math method 'Math.{other}'")),
                };
            }
            return Ok(json!({ "path": format!("/Math/{method}") }));
        }

        // Check for function call `fn(arg1, arg2, ...)`
        self.skip_ws();
        if self.eat("(") {
            let args = self.parse_call_args(&ident, depth)?;
            return Ok(build_pure_call(&ident, args));
        }

        // Check for member path (`data.amount`, `state.user.name`, etc.)
        let mut segments = vec![ident];
        while self.eat(".") {
            segments.push(self.parse_raw_ident()?);
        }
        let path = if matches!(segments[0].as_str(), "data" | "state" | "model") && segments.len() > 1 {
            format!("/{}", segments[1..].join("/"))
        } else {
            format!("/{}", segments.join("/"))
        };
        Ok(json!({ "path": path }))
    }
}

fn build_pure_call(name: &str, args: Vec<Value>) -> Value {
    // If single object arg is passed and looks like named args, use it directly
    if args.len() == 1 {
        if let Value::Object(ref obj) = args[0] {
            if !obj.contains_key("path") && !obj.contains_key("call") {
                return json!({ "call": name, "args": args[0] });
            }
        }
    }

    let mut arg_map = Map::new();
    match name {
        "add" | "sub" | "mul" | "div" | "min" | "max" => {
            if args.len() == 2 {
                arg_map.insert("a".into(), args[0].clone());
                arg_map.insert("b".into(), args[1].clone());
            } else {
                arg_map.insert("values".into(), Value::Array(args));
            }
        }
        "round" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(d) = args.get(1) {
                arg_map.insert("decimals".into(), d.clone());
            }
        }
        "floor" | "ceil" | "abs" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
        }
        "clamp" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(lo) = args.get(1) {
                arg_map.insert("min".into(), lo.clone());
            }
            if let Some(hi) = args.get(2) {
                arg_map.insert("max".into(), hi.clone());
            }
        }
        "percent" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(t) = args.get(1) {
                arg_map.insert("total".into(), t.clone());
            }
        }
        "sum" | "avg" | "count" => {
            if args.len() == 1 {
                arg_map.insert("values".into(), args[0].clone());
            } else if args.len() == 2 && args[1].is_string() {
                arg_map.insert("values".into(), args[0].clone());
                arg_map.insert("field".into(), args[1].clone());
            } else {
                arg_map.insert("values".into(), Value::Array(args));
            }
        }
        "eq" | "ne" | "gt" | "gte" | "lt" | "lte" => {
            if let Some(a) = args.first() {
                arg_map.insert("a".into(), a.clone());
            }
            if let Some(b) = args.get(1) {
                arg_map.insert("b".into(), b.clone());
            }
        }
        "if" => {
            if let Some(c) = args.first() {
                arg_map.insert("cond".into(), c.clone());
            }
            if let Some(t) = args.get(1) {
                arg_map.insert("then".into(), t.clone());
            }
            if let Some(e) = args.get(2) {
                arg_map.insert("else".into(), e.clone());
            }
        }
        "concat" => {
            arg_map.insert("values".into(), Value::Array(args));
        }
        "and" | "or" => {
            arg_map.insert("values".into(), Value::Array(args));
        }
        "not" | "required" | "email" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
        }
        "formatCurrency" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(c) = args.get(1) {
                arg_map.insert("currency".into(), c.clone());
            }
            if let Some(d) = args.get(2) {
                arg_map.insert("decimals".into(), d.clone());
            }
        }
        "formatNumber" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(d) = args.get(1) {
                arg_map.insert("decimals".into(), d.clone());
            }
        }
        "formatString" => {
            if let Some(t) = args.first() {
                arg_map.insert("template".into(), t.clone());
            }
            if args.len() > 1 {
                arg_map.insert("values".into(), Value::Array(args[1..].to_vec()));
            }
        }
        "formatDate" => {
            if let Some(v) = args.first() {
                arg_map.insert("value".into(), v.clone());
            }
            if let Some(f) = args.get(1) {
                arg_map.insert("format".into(), f.clone());
            }
        }
        "pluralize" => {
            if let Some(c) = args.first() {
                arg_map.insert("count".into(), c.clone());
            }
            if let Some(one) = args.get(1) {
                arg_map.insert("one".into(), one.clone());
            }
            if let Some(other) = args.get(2) {
                arg_map.insert("other".into(), other.clone());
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
    json!({ "call": name, "args": Value::Object(arg_map) })
}
