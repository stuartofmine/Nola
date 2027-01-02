// SPDX-License-Identifier: AGPL-3.0-only
//! Full interactive crossterm terminal UI for Nola v2 with:
//! - Fullscreen alternate-screen scrollable viewport (with automatic non-TTY line fallback)
//! - Non-blocking background `AgentEngine` worker + per-turn model and reasoning settings,
//!   `/guide` inbox steering, and instant `Esc`/`Ctrl+C` interruptible cancellation
//! - Clean ANSI Markdown rendering, toggleable dimmed reasoning (`/verbose`),
//!   interactive Approval (with durable session grants) & `ask_user` modals
//! - File/image attachments (`/attach`, `@<path>`, `/paste`), Tab completion,
//!   command history, EN/ZH-Hans i18n, and full 35+ slash command parity.

use crate::reply_order::{reply_pieces, ReplyPiece};
use crate::reply_writer::ReplyWriter;
use crate::turn_context::ChatAgent;
use crate::json_args::JsonValueExt;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use crossterm::style::{Attribute, SetAttribute};
use crossterm::terminal::{
    self, disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::QueueableCommand;
use nola_engine::{
    compact_session_now, is_plan_mode, load_session_todos,
    load_session_usage, register_planning_tools, register_subagent_tools,
    AgentEvent, AgentRunConfig, AgentRunResult, ApprovalCallback, EffectivePolicy,
    ForceToolSet, HttpModelCaller, ModelCaller, PlanningState, SubagentManager,
    SubagentTaskSnapshot, TaskStatus, TodoItem, ToolCallRecord, ToolCallStatus,
};
use nola_llm::{CallParams, LlmClient, LlmError, PrivacyRedactor};
use nola_modules::command_lists;
use nola_modules::local_models_plugins::find_binary_on_path;
use nola_modules::{
    bots::BotRecord, built_in_role_templates, index_data_source, ExtendedGoalRecord, GoalWorker, ModulesSuite, RoomRuntime,
};
use nola_store::Store;
use nola_tools::{
    binary_docs, SandboxMode, ToolContext, ToolRegistry,
};
use nola_types::commands::{find_slash_command, slash_commands, SlashCommand, TERMINAL};
use nola_types::{
    new_id, now_ms, sha256_hex, ExpertPeer, GoalStatus,
    HistoryMessage, HostCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse, PermissionProfile,
    Session, StructuredModelRequest, TokenUsage, ToolModelPayload,
    reveal::reveal_step,
};
use serde_json::{json, Value};

use crate::config::{
    load_active_config,
    fallback_resolver, AppliedConfig,
};

pub(crate) mod i18n;
mod dispatch;
mod markdown;
pub(crate) mod reply_printer;
mod skills;
mod theme;
use i18n::TuiLocale;
use markdown::{render_markdown, wrap, Lines, LiveMarkdown};

const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone)]
pub struct TuiLaunchOptions {
    pub db_path: PathBuf,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub permission_profile: Option<PermissionProfile>,
    pub network_policy: Option<String>,
    pub yes: bool,
    pub resume: bool,
    pub session_id: Option<String>,
    pub lang: Option<String>,
}

// ============================================================================
// Model caller with per-step usage reporting
// ============================================================================

struct TuiModelCaller {
    inner: HttpModelCaller,
    last_step_usage: Arc<Mutex<Option<TokenUsage>>>,
}

impl TuiModelCaller {
    fn record_usage(&self, usage: &TokenUsage) {
        if usage.input_tokens > 0 || usage.cache_read_tokens > 0 {
            if let Ok(mut guard) = self.last_step_usage.lock() { *guard = Some(usage.clone()); }
        }
    }
}

impl ModelCaller for TuiModelCaller {
    fn expert_route(&self, store: &Store, parent: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
        self.inner.expert_route(store, parent, selection)
    }

    fn discloses_externally(&self, route: &ModelRouteConfig) -> bool { self.inner.discloses_externally(route) }
    fn renew_credentials(&self, store: &Store, route: &mut ModelRouteConfig) { self.inner.renew_credentials(store, route) }

    fn call(
        &self, route: &ModelRouteConfig, req: &StructuredModelRequest, stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let resp = self.inner.call(route, req, stream, on_delta)?;
        self.record_usage(&resp.usage);
        Ok(resp)
    }

    fn call_cancellable(
        &self, route: &ModelRouteConfig, req: &StructuredModelRequest, call_params: &CallParams,
        stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let resp = self.inner.call_cancellable(route, req, call_params, stream, on_delta)?;
        self.record_usage(&resp.usage);
        Ok(resp)
    }
}

// ============================================================================
// Terminal Guards, Panic Hook & OSC 52 Clipboard
// ============================================================================

fn restore_terminal_best_effort() {
    let mut out = io::stdout();
    let _ = out.queue(Show).and_then(|o| o.queue(DisableBracketedPaste)).and_then(|o| o.queue(DisableFocusChange))
        .and_then(|o| o.queue(DisableMouseCapture)).and_then(|o| o.queue(LeaveAlternateScreen))
        .and_then(|o| o.flush());
    let _ = disable_raw_mode();
}

type BoxedPanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync + 'static>;

/// Scoped panic hook that restores terminal state BEFORE delegating to the original hook.
struct ScopedTerminalPanicHook {
    active: Arc<AtomicBool>,
    prev_hook: Arc<Mutex<Option<BoxedPanicHook>>>,
}

impl ScopedTerminalPanicHook {
    fn install() -> Self {
        let prev = std::panic::take_hook();
        let active = Arc::new(AtomicBool::new(true));
        let prev_hook: Arc<Mutex<Option<BoxedPanicHook>>> = Arc::new(Mutex::new(Some(prev)));
        let ui_thread = std::thread::current().id();
        let (hook_active, hook_prev) = (Arc::clone(&active), Arc::clone(&prev_hook));
        std::panic::set_hook(Box::new(move |info| {
            // Only tear down the alternate screen / raw mode when the TUI UI thread itself panics.
            // Background worker panics (including those caught by `catch_unwind`) must never corrupt
            // the live interactive terminal session.
            if std::thread::current().id() == ui_thread {
                if hook_active.load(Ordering::Acquire) { restore_terminal_best_effort(); }
                if let Ok(guard) = hook_prev.lock() { if let Some(ref orig) = *guard { orig(info); } }
            }
        }));
        Self { active, prev_hook }
    }
}

impl Drop for ScopedTerminalPanicHook {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        if !std::thread::panicking() {
            if let Ok(mut guard) = self.prev_hook.lock() {
                if let Some(prev) = guard.take() { std::panic::set_hook(prev); }
            }
        }
    }
}

fn encode_osc52_clipboard(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", encode_base64(text.as_bytes()))
}

struct InteractiveTerminalGuard {
    active: bool,
    mouse_capture: bool,
    _panic_hook: ScopedTerminalPanicHook,
}

impl InteractiveTerminalGuard {
    fn enter_with_mouse(mouse_capture: bool) -> io::Result<Self> {
        let _ = theme::has_light_background();
        let _panic_hook = ScopedTerminalPanicHook::install();
        enable_raw_mode()?;
        // Construct guard immediately after enable_raw_mode() so any partial-init failure
        // invokes Drop -> restore_terminal_best_effort() instead of leaving the shell in raw mode.
        let guard = Self { active: true, mouse_capture, _panic_hook };
        let mut out = io::stdout();
        out.queue(EnterAlternateScreen)?;
        if mouse_capture { out.queue(EnableMouseCapture)?; }
        out.queue(EnableBracketedPaste)?.queue(EnableFocusChange)?.queue(Hide)?.flush()?;
        Ok(guard)
    }

    fn set_mouse_capture(&mut self, enabled: bool) -> io::Result<()> {
        self.mouse_capture = enabled;
        if self.active {
            let mut out = io::stdout();
            if enabled { out.queue(EnableMouseCapture)?; } else { out.queue(DisableMouseCapture)?; }
            out.flush()?;
        }
        Ok(())
    }

    fn suspend(&mut self) {
        if self.active {
            restore_terminal_best_effort();
            self.active = false;
        }
    }
}

impl Drop for InteractiveTerminalGuard {
    fn drop(&mut self) { self.suspend(); }
}

struct RawModeGuard { active: bool }

impl RawModeGuard {
    fn enter() -> Option<Self> {
        if !io::stdin().is_terminal() {
            return None;
        }
        let _ = theme::has_light_background();
        enable_raw_mode().is_ok().then_some(Self { active: true })
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        if self.active { let _ = disable_raw_mode(); self.active = false; }
    }
}

// ============================================================================
// Slash Command Parsing & Tab Completion
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedInput {
    Empty,
    LiteralPrompt(String),
    Slash { cmd: String, arg: String },
    /// `!git status` runs a command on this computer.
    Shell(String),
}

fn parse_user_input(raw: &str) -> ParsedInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return ParsedInput::Empty; }
    if let Some(escaped) = trimmed.strip_prefix("//") { return ParsedInput::LiteralPrompt(format!("/{escaped}")); }
    if let Some(escaped) = trimmed.strip_prefix("!!") { return ParsedInput::LiteralPrompt(format!("!{escaped}")); }
    if let Some(command) = trimmed.strip_prefix('!').map(str::trim).filter(|c| !c.is_empty()) { return ParsedInput::Shell(command.to_owned()); }
    if trimmed.starts_with('/') {
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        if cmd.len() > 1 && !cmd[1..].contains('/') {
            let arg = parts.next().unwrap_or("").trim().to_string();
            return ParsedInput::Slash { cmd, arg };
        }
    }
    ParsedInput::LiteralPrompt(trimmed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CompletionResult {
    replacement: Option<(usize, usize, String)>,
    candidates: Vec<String>,
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else { return String::new(); };
    let mut prefix = first.clone();
    for item in &items[1..] {
        let matched_bytes: usize = prefix.chars().zip(item.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
        prefix.truncate(matched_bytes);
        if prefix.is_empty() { break; }
    }
    prefix
}

fn complete_composer_input(buffer: &str, cursor: usize, expert_names: &[String]) -> CompletionResult {
    let safe_cursor = cursor.min(buffer.len());
    let before = &buffer[..safe_cursor];
    let token_start = before.rfind(char::is_whitespace)
        .map(|idx| idx + before[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let token = &before[token_start..];

    if let Some(prefix_name) = token.strip_prefix('@') {
        let lower = prefix_name.to_ascii_lowercase();
        let mut matches: Vec<String> = expert_names.iter()
            .filter(|name| name.to_ascii_lowercase().starts_with(&lower))
            .map(|name| format!("@{name}")).collect();
        matches.sort();
        matches.dedup();
        return build_completion(token_start, safe_cursor, token, matches);
    }

    if token_start == 0 && token.starts_with('/') {
        let lower = token.to_ascii_lowercase();
        let mut matches: Vec<String> = slash_commands(TERMINAL).filter(|c| c.name.starts_with(&lower)).map(|c| c.name.to_owned()).collect();
        if matches.is_empty() {
            matches = slash_commands(TERMINAL).filter(|c| c.starts_with(&lower)).map(|c| c.name.to_owned()).collect();
        }
        return build_completion(token_start, safe_cursor, token, matches);
    }

    let trimmed_before = before.trim_start();
    if trimmed_before.starts_with('/') {
        let cmd = trimmed_before.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let command = find_slash_command(&cmd, TERMINAL);
        let mut sub_options: Vec<String> = command.map_or_else(Vec::new, |c| c.choices(TERMINAL)).into_iter().map(str::to_owned).collect();
        if command.is_some_and(|c| c.name == "/experts") { sub_options.extend(expert_names.iter().cloned()); }
        if !sub_options.is_empty() {
            let lower = token.to_ascii_lowercase();
            let mut matches: Vec<String> = sub_options.into_iter()
                .filter(|opt| opt.to_ascii_lowercase().starts_with(&lower)).collect();
            matches.sort();
            matches.dedup();
            return build_completion(token_start, safe_cursor, token, matches);
        }
    }

    CompletionResult { replacement: None, candidates: Vec::new() }
}

/// The title of a goal and where it stands.
fn goal_line(goal: &ExtendedGoalRecord, locale: TuiLocale) -> String {
    let status = serde_json::to_value(&goal.status).unwrap_or_default();
    format!("{}: {}", goal.title, command_lists::status(status.as_str().unwrap_or_default(), locale as usize))
}

fn effort_levels() -> Vec<&'static str> {
    find_slash_command("/thinking", TERMINAL).map_or_else(Vec::new, |command| command.choices(TERMINAL))
}

fn build_completion(token_start: usize, cursor: usize, current_token: &str, matches: Vec<String>) -> CompletionResult {
    if matches.is_empty() {
        return CompletionResult { replacement: None, candidates: Vec::new() };
    }
    if matches.len() == 1 {
        return CompletionResult { replacement: Some((token_start, cursor, format!("{} ", matches[0]))), candidates: matches };
    }
    let lcp = longest_common_prefix(&matches);
    let replacement = (lcp.len() > current_token.len()).then_some((token_start, cursor, lcp));
    CompletionResult { replacement, candidates: matches }
}

// ============================================================================
// Composer State (cursor movement, UTF-8 editing, history, Tab completion)
// ============================================================================

#[derive(Debug, Default, Clone)]
struct ComposerState {
    buffer: String,
    cursor: usize,
    history: Vec<String>,
    history_idx: Option<usize>,
    draft: String,
}

impl ComposerState {
    fn insert_char(&mut self, c: char) {
        self.buffer.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.history_idx = None;
    }

    fn insert_str(&mut self, s: &str) {
        if s.is_empty() { return; }
        self.buffer.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.history_idx = None;
    }

    fn prev_grapheme_start(&self) -> Option<usize> {
        if self.cursor == 0 {
            return None;
        }
        let target = self.cursor.min(self.buffer.len());
        let mut off = 0usize;
        let mut prev = 0usize;
        while off < target {
            prev = off;
            let (clen, _) = next_grapheme_cluster_width(&self.buffer[off..]);
            if clen == 0 {
                break;
            }
            off = (off + clen).min(self.buffer.len());
        }
        Some(prev)
    }

    fn next_grapheme_end(&self) -> Option<usize> {
        let cur = self.cursor.min(self.buffer.len());
        if cur >= self.buffer.len() {
            return None;
        }
        let (clen, _) = next_grapheme_cluster_width(&self.buffer[cur..]);
        if clen == 0 {
            return None;
        }
        Some((cur + clen).min(self.buffer.len()))
    }

    fn move_left(&mut self) {
        if let Some(idx) = self.prev_grapheme_start() { self.cursor = idx; }
    }

    fn move_right(&mut self) {
        if let Some(idx) = self.next_grapheme_end() { self.cursor = idx; }
    }

    fn move_home(&mut self) { self.cursor = 0; }
    fn move_end(&mut self) { self.cursor = self.buffer.len(); }

    fn move_line_home(&mut self) {
        let line_start = self.buffer[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        self.cursor = if self.cursor == line_start { 0 } else { line_start };
    }

    fn move_line_end(&mut self) {
        let line_end = self.buffer[self.cursor..].find('\n').map_or(self.buffer.len(), |r| self.cursor + r);
        self.cursor = if self.cursor == line_end { self.buffer.len() } else { line_end };
    }

    fn line_byte_at_display_col(line: &str, target_col: usize) -> usize {
        let mut col = 0usize;
        let mut byte_off = 0usize;
        while byte_off < line.len() {
            let (cluster_len, cw) = next_grapheme_cluster_width(&line[byte_off..]);
            if cluster_len == 0 {
                break;
            }
            if col + cw > target_col {
                break;
            }
            col += cw;
            byte_off += cluster_len;
        }
        byte_off
    }

    fn prev_word_boundary(&self) -> usize {
        let before = &self.buffer[..self.cursor];
        let trimmed_end = before.trim_end_matches(char::is_whitespace).len();
        if trimmed_end == 0 { 0 } else {
            before[..trimmed_end].rfind(char::is_whitespace)
                .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8))
        }
    }

    fn visual_row_spans(&self, wrap_width: usize) -> (Vec<(usize, usize)>, usize, usize) {
        let width = wrap_width.max(8);
        let clamped_cursor = self.cursor.min(self.buffer.len());
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut cur_row = 0usize;
        let mut cur_col = 0usize;
        let mut placed = false;
        let mut logical_start = 0usize;

        for logical in self.buffer.split('\n') {
            let logical_end = logical_start + logical.len();
            let mut seg_start = logical_start;
            let mut seg_w = 0usize;
            let mut off = 0usize;
            while off < logical.len() {
                let abs_idx = logical_start + off;
                let (clen, cw) = next_grapheme_cluster_width(&logical[off..]);
                if clen == 0 {
                    break;
                }
                let cursor_in_cluster = abs_idx <= clamped_cursor && clamped_cursor < abs_idx + clen;
                if !placed && cursor_in_cluster {
                    cur_row = spans.len();
                    cur_col = seg_w;
                    placed = true;
                }
                if seg_w + cw > width && seg_w > 0 {
                    spans.push((seg_start, abs_idx));
                    seg_start = abs_idx;
                    seg_w = 0;
                    if placed && cur_row + 1 == spans.len() && cursor_in_cluster {
                        cur_row = spans.len();
                        cur_col = 0;
                    }
                }
                seg_w += cw;
                off += clen;
            }
            if !placed && clamped_cursor == logical_end {
                cur_row = spans.len();
                cur_col = seg_w.min(width);
                placed = true;
            }
            spans.push((seg_start, logical_end));
            logical_start = logical_end.saturating_add(1);
        }
        if spans.is_empty() {
            spans.push((0, 0));
        }
        if !placed {
            cur_row = spans.len() - 1;
            let (s, e) = spans[cur_row];
            cur_col = str_display_width(&self.buffer[s..e]).min(width);
        }
        (spans, cur_row, cur_col)
    }

    fn move_up_with_width(&mut self, wrap_width: usize) -> bool {
        let (spans, cur_row, cur_col) = self.visual_row_spans(wrap_width);
        if cur_row == 0 {
            return false;
        }
        let (prev_start, prev_end) = spans[cur_row - 1];
        self.cursor = prev_start + Self::line_byte_at_display_col(&self.buffer[prev_start..prev_end], cur_col);
        true
    }

    fn move_down_with_width(&mut self, wrap_width: usize) -> bool {
        let (spans, cur_row, cur_col) = self.visual_row_spans(wrap_width);
        if cur_row + 1 >= spans.len() {
            return false;
        }
        let (next_start, next_end) = spans[cur_row + 1];
        self.cursor = next_start + Self::line_byte_at_display_col(&self.buffer[next_start..next_end], cur_col);
        true
    }

    fn backspace(&mut self) {
        if let Some(idx) = self.prev_grapheme_start() {
            self.buffer.drain(idx..self.cursor);
            self.cursor = idx;
            self.history_idx = None;
        }
    }

    fn delete(&mut self) {
        if let Some(end) = self.next_grapheme_end() {
            self.buffer.drain(self.cursor..end);
            self.history_idx = None;
        }
    }

    fn clear(&mut self) {
        self.buffer.clear();
        self.cursor = 0;
        self.history_idx = None;
    }

    fn delete_word_backward(&mut self) {
        if self.cursor == 0 { return; }
        let new_cursor = self.prev_word_boundary();
        self.buffer.drain(new_cursor..self.cursor);
        self.cursor = new_cursor;
        self.history_idx = None;
    }

    fn move_word_left(&mut self) {
        if self.cursor > 0 { self.cursor = self.prev_word_boundary(); }
    }

    fn move_word_right(&mut self) {
        let rest = &self.buffer[self.cursor..];
        let mut iter = rest.char_indices().skip_while(|(_, ch)| ch.is_whitespace());
        self.cursor = iter.find(|(_, ch)| ch.is_whitespace()).map_or(self.buffer.len(), |(idx, _)| self.cursor + idx);
    }

    fn kill_to_line_start(&mut self) {
        let line_start = self.buffer[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        if line_start < self.cursor {
            self.buffer.drain(line_start..self.cursor);
            self.cursor = line_start;
            self.history_idx = None;
        }
    }

    fn kill_to_end(&mut self) {
        if self.cursor >= self.buffer.len() { return; }
        match self.buffer[self.cursor..].find('\n') {
            Some(0) => { self.buffer.drain(self.cursor..self.cursor + 1); }
            Some(rel_nl) => { self.buffer.drain(self.cursor..self.cursor + rel_nl); }
            None => self.buffer.truncate(self.cursor),
        }
        self.history_idx = None;
    }

    fn submit(&mut self) -> String {
        let text = std::mem::take(&mut self.buffer);
        let trimmed = text.trim();
        if !trimmed.is_empty() && self.history.last().map(String::as_str) != Some(trimmed) {
            self.history.push(trimmed.to_string());
            if self.history.len() > 200 { self.history.remove(0); }
        }
        self.cursor = 0;
        self.history_idx = None;
        self.draft.clear();
        text
    }

    /// Puts what the user wrote in earlier chats before the entries of this one.
    fn prepend_history(&mut self, newest_first: Vec<String>) {
        let mut seen: std::collections::HashSet<String> = self.history.iter().cloned().collect();
        let mut older: Vec<String> = newest_first.into_iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty() && seen.insert(t.clone())).collect();
        older.reverse();
        older.append(&mut self.history);
        self.history = older;
    }

    fn history_up(&mut self) {
        if self.history.is_empty() { return; }
        let next_idx = match self.history_idx {
            None => { self.draft = self.buffer.clone(); self.history.len() - 1 }
            Some(i) => i.saturating_sub(1),
        };
        self.history_idx = Some(next_idx);
        self.buffer = self.history[next_idx].clone();
        self.cursor = self.buffer.len();
    }

    fn history_down(&mut self) {
        let Some(idx) = self.history_idx else { return; };
        if idx + 1 >= self.history.len() {
            self.history_idx = None;
            self.buffer = self.draft.clone();
        } else {
            self.history_idx = Some(idx + 1);
            self.buffer = self.history[idx + 1].clone();
        }
        self.cursor = self.buffer.len();
    }

    fn apply_tab_completion(&mut self, expert_names: &[String]) -> Vec<String> {
        let res = complete_composer_input(&self.buffer, self.cursor, expert_names);
        if let Some((start, end, repl)) = res.replacement {
            self.buffer.replace_range(start..end, &repl);
            self.cursor = start + repl.len();
        }
        res.candidates
    }
}

// ============================================================================
// Multiline Composer Layout & Cursor Mapping
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct ComposerLayout {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScreenRows {
    header: usize,
    viewport: usize,
    overlay: usize,
    status: usize,
    attach: usize,
    composer: usize,
}

fn fit_screen_rows(
    rows: usize, composer_want: usize, overlay_want: usize, status_want: usize, attach_want: usize,
) -> ScreenRows {
    let mut left = rows.saturating_sub(3);
    let mut take = |want: usize| { let n = want.min(left); left -= n; n };
    let viewport_min = take(1);
    let header = take(2);
    let status = take(status_want);
    let overlay = take(overlay_want);
    let attach = take(attach_want);
    let composer = 1 + take(composer_want.saturating_sub(1));
    ScreenRows { header, viewport: viewport_min + left, overlay, status, attach, composer }
}

fn layout_multiline_composer(buffer: &str, cursor: usize, avail: usize, max_visible_rows: usize) -> ComposerLayout {
    let (width, max_rows, clamped_cursor) = (avail.max(4), max_visible_rows.max(1), cursor.min(buffer.len()));
    let (mut all_lines, mut abs_row, mut abs_col, mut placed, mut logical_start) = (Vec::new(), 0, 0, false, 0);

    for logical in buffer.split('\n') {
        let logical_end = logical_start + logical.len();
        let (mut cur_line, mut cur_w, mut rel_idx) = (String::new(), 0usize, 0usize);
        while rel_idx < logical.len() {
            let abs_idx = logical_start + rel_idx;
            let (clen, cw) = next_grapheme_cluster_width(&logical[rel_idx..]);
            if clen == 0 { break; }
            let cursor_in_cluster = abs_idx <= clamped_cursor && clamped_cursor < abs_idx + clen;
            if !placed && cursor_in_cluster {
                (abs_row, abs_col, placed) = (all_lines.len(), cur_w, true);
            }
            let cluster = &logical[rel_idx..rel_idx + clen];
            rel_idx += clen;
            if cluster == "\r" { continue; }
            if cur_w + cw > width && cur_w > 0 {
                all_lines.push(std::mem::take(&mut cur_line));
                cur_w = 0;
                if placed && abs_row + 1 == all_lines.len() && cursor_in_cluster {
                    (abs_row, abs_col) = (all_lines.len(), 0);
                }
            }
            if cluster == "\t" { cur_line.push_str("    "); } else { cur_line.push_str(cluster); }
            cur_w += cw;
        }
        if !placed && clamped_cursor == logical_end {
            (abs_row, abs_col, placed) = (all_lines.len(), cur_w.min(width), true);
        }
        all_lines.push(cur_line);
        logical_start = logical_end.saturating_add(1);
    }
    if all_lines.is_empty() { all_lines.push(String::new()); }
    if !placed {
        abs_row = all_lines.len() - 1;
        abs_col = str_display_width(all_lines.last().map_or("", String::as_str)).min(width);
    }
    let total = all_lines.len();
    let first_vis = if total <= max_rows { 0 } else { abs_row.saturating_sub(max_rows - 1).min(total - max_rows) };
    ComposerLayout {
        lines: all_lines[first_vis..(first_vis + max_rows).min(total)].to_vec(),
        cursor_row: abs_row.saturating_sub(first_vis),
        cursor_col: abs_col.min(width),
    }
}

// ============================================================================
// ANSI Markdown Renderer & Display-Width Wrapping
// ============================================================================

/// Strip untrusted ANSI escape sequences (CSI/OSC/DCS/2-byte ESC) and C0/C1 control chars
/// (preserving `\n` and `\t`) before Nola applies its own SGR styling.
pub(crate) fn strip_untrusted_terminal_escapes(s: &str) -> Cow<'_, str> {
    if !s.bytes().any(|b| b == 0x1b || (b < 0x20 && b != b'\n' && b != b'\t') || b == 0x7f) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    let _ = consume_csi(&mut chars);
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    chars.next();
                    // Consume OSC / DCS / SOS / PM / APC until BEL (\x07) or ST (\x1b\\)
                    while let Some(c) = chars.next() {
                        if c == '\x07' { break; }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => { chars.next(); }
                None => {}
            }
            continue;
        }
        if ch == '\r' || ch == '\x7f' || (ch < ' ' && ch != '\n' && ch != '\t') || ('\u{0080}'..='\u{009f}').contains(&ch) {
            continue;
        }
        out.push(ch);
    }
    Cow::Owned(out)
}

fn sanitize_display_text(s: &str) -> Cow<'_, str> {
    if !s.bytes().any(|b| b == b'\t' || b == b'\r' || (b < 0x20 && b != 0x1b && b != b'\n') || b == 0x7f) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' | '\x7f' => {}
            '\t' => out.push_str("    "),
            c if c < ' ' && c != '\x1b' && c != '\n' => {}
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}

fn char_display_width(c: char) -> usize {
    if c == '\t' { 4 } else { unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) }
}

fn is_emoji_modifier_or_variation(c: char) -> bool {
    matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
}

fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Returns `(byte_len, terminal_display_columns)` for the next grapheme cluster at the start of `s`,
/// coalescing ZWJ sequences (`👨‍👩‍👧‍👦`), skin-tone modifiers (`👍🏽`), variation selectors (`❤️`),
/// regional indicator flag pairs (`🇺🇸`), and zero-width combining marks so cursor columns and box
/// borders never drift on multi-codepoint emoji or accented text.
fn next_grapheme_cluster_width(s: &str) -> (usize, usize) {
    let mut iter = s.char_indices().peekable();
    let Some((_, first)) = iter.next() else { return (0, 0) };
    if first == '\r' {
        return (first.len_utf8(), 0);
    }
    if first == '\t' {
        return (first.len_utf8(), 4);
    }
    let mut end = first.len_utf8();
    let mut width = char_display_width(first);
    let mut upgraded_emoji = false;

    if is_regional_indicator(first) {
        if let Some(&(next_off, next_ch)) = iter.peek() {
            if is_regional_indicator(next_ch) {
                end = next_off + next_ch.len_utf8();
                return (end, 2);
            }
        }
    }

    while let Some(&(next_off, next_ch)) = iter.peek() {
        if next_ch == '\u{200D}' {
            iter.next();
            end = next_off + next_ch.len_utf8();
            upgraded_emoji = true;
            if let Some(&(after_off, after_ch)) = iter.peek() {
                if after_ch != '\x1b' && after_ch != '\n' && after_ch != '\r' {
                    iter.next();
                    end = after_off + after_ch.len_utf8();
                    width = width.max(char_display_width(after_ch)).max(2);
                }
            }
            continue;
        }
        if is_emoji_modifier_or_variation(next_ch) {
            iter.next();
            end = next_off + next_ch.len_utf8();
            if next_ch != '\u{FE0E}' {
                upgraded_emoji = true;
            }
            continue;
        }
        if next_ch != '\x1b' && next_ch != '\n' && next_ch != '\r' && next_ch != '\t'
            && unicode_width::UnicodeWidthChar::width(next_ch) == Some(0)
        {
            iter.next();
            end = next_off + next_ch.len_utf8();
            continue;
        }
        break;
    }
    if upgraded_emoji && width > 0 {
        width = width.max(2);
    }
    (end, width)
}

/// Consume an ANSI CSI escape sequence (`\x1b[...`) after `\x1b` has already been popped.
fn consume_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut seq = String::from("\x1b[");
    chars.next();
    for esc in chars.by_ref() {
        seq.push(esc);
        if ('@'..='~').contains(&esc) { break; }
    }
    seq
}

fn csi_byte_len_at(s: &str) -> Option<usize> {
    if !s.starts_with("\x1b[") {
        return None;
    }
    for (off, ch) in s[2..].char_indices() {
        if ('@'..='~').contains(&ch) {
            return Some(2 + off + ch.len_utf8());
        }
    }
    Some(s.len())
}

pub(crate) fn str_display_width(s: &str) -> usize {
    let mut w = 0usize;
    let mut idx = 0usize;
    while idx < s.len() {
        if let Some(csi_len) = csi_byte_len_at(&s[idx..]) {
            idx += csi_len;
            continue;
        }
        let (clen, cw) = next_grapheme_cluster_width(&s[idx..]);
        if clen == 0 { break; }
        w += cw;
        idx += clen;
    }
    w
}

/// ANSI-aware truncation to exact terminal display columns.
fn truncate_to_width(s: &str, max_width: usize) -> String {
    if max_width == 0 { return String::new(); }
    let clean = sanitize_display_text(s);
    let (mut out, mut w, mut has_sgr, mut idx) = (String::new(), 0usize, false, 0usize);
    while idx < clean.len() {
        if let Some(csi_len) = csi_byte_len_at(&clean[idx..]) {
            let seq = &clean[idx..idx + csi_len];
            if seq == "\x1b[0m" { has_sgr = false; } else if seq.ends_with('m') { has_sgr = true; }
            out.push_str(seq);
            idx += csi_len;
            continue;
        }
        let (clen, cw) = next_grapheme_cluster_width(&clean[idx..]);
        if clen == 0 || w + cw > max_width { break; }
        out.push_str(&clean[idx..idx + clen]);
        w += cw;
        idx += clen;
    }
    if has_sgr && !out.ends_with("\x1b[0m") { out.push_str("\x1b[0m"); }
    out
}

/// A menu or dialog above the prompt: a rule with the title, the rows, and the keys that work.
/// It has no sides, so text that is copied from it stays clean. `place` is where the list stands, such as 3/20.
fn render_sheet(rule_sgr: &str, title_sgr: &str, title: &str, place: &str, body: &[String], keys: &str, cols: usize) -> Vec<String> {
    let inner = sheet_width(cols);
    let place = if place.is_empty() { String::new() } else { format!(" \x1b[38;5;245m{place}\x1b[0m{rule_sgr} ─") };
    let title = truncate_with_ellipsis(title, cols.saturating_sub(5 + str_display_width(&place)));
    let line = "─".repeat(cols.saturating_sub(3 + str_display_width(&title) + str_display_width(&place)));
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(format!("{rule_sgr}─ {title_sgr}{title}\x1b[0m{rule_sgr} {line}{place}\x1b[0m"));
    out.extend(body.iter().map(|row| format!("  {}\x1b[0m", truncate_to_width(row, inner))));
    // A narrow window shows fewer keys, never half of one. The last one leads out, so it stays.
    let mut keys: Vec<&str> = keys.split(" · ").collect();
    while keys.len() > 1 && str_display_width(&keys.join(" · ")) > inner { keys.remove(keys.len().saturating_sub(2)); }
    out.push(format!("  \x1b[38;5;243m{}\x1b[0m", truncate_to_width(&keys.join(" · "), inner)));
    out
}

/// Text starts in the column of the prompt and ends as far from the right edge.
fn sheet_width(cols: usize) -> usize { cols.saturating_sub(4).max(8) }

/// Render a user prompt block with a subtle full-width background tint and left accent bar.
fn render_user_tinted_lines(body: &str, width: usize) -> Vec<String> {
    let (total_w, text_w) = (width.max(20), width.max(20).saturating_sub(4).max(12));
    let mut wrapped: Vec<String> = body.lines()
        .flat_map(|l| wrap(l, text_w))
        .collect();
    if wrapped.is_empty() { wrapped.push(String::new()); }
    wrapped.into_iter().map(|line| {
        let clipped = truncate_to_width(&line, text_w);
        let pad = total_w.saturating_sub(2 + str_display_width(&clipped));
        format!("\x1b[48;5;236m\x1b[38;5;75m▎ \x1b[38;5;255m{clipped}{}\x1b[0m", " ".repeat(pad))
    }).collect()
}

/// Wraps at the column. Code and paths keep every character.
fn wrap_ansi_hard(line: &str, max_width: usize) -> Vec<String> {
    let (width, clean) = (max_width.max(8), sanitize_display_text(line));
    if str_display_width(&clean) <= width { return vec![clean.into_owned()]; }
    let (mut result, mut current, mut cur_width, mut active_sgr, mut idx) =
        (Vec::new(), String::new(), 0usize, String::new(), 0usize);
    while idx < clean.len() {
        if let Some(csi_len) = csi_byte_len_at(&clean[idx..]) {
            let seq = &clean[idx..idx + csi_len];
            if seq == "\x1b[0m" { active_sgr.clear(); } else if seq.ends_with('m') { active_sgr.push_str(seq); }
            current.push_str(seq);
            idx += csi_len;
            continue;
        }
        let (clen, cw) = next_grapheme_cluster_width(&clean[idx..]);
        if clen == 0 { break; }
        if cur_width + cw > width && cur_width > 0 {
            if !active_sgr.is_empty() { current.push_str("\x1b[0m"); }
            result.push(std::mem::take(&mut current));
            if !active_sgr.is_empty() { current.push_str(&active_sgr); }
            cur_width = 0;
        }
        current.push_str(&clean[idx..idx + clen]);
        cur_width += cw;
        idx += clen;
    }
    if !current.is_empty() || result.is_empty() {
        if !active_sgr.is_empty() && !current.ends_with("\x1b[0m") { current.push_str("\x1b[0m"); }
        result.push(current);
    }
    result
}

/// Text beside a bar or an indent that every wrapped line repeats.
fn wrap_beside(bar: &str, style: &str, text: &str, width: usize) -> Vec<String> {
    let inner = width.saturating_sub(str_display_width(bar)).max(8);
    text.lines().flat_map(|line| wrap(&format!("{style}{line}\x1b[0m"), inner))
        .map(|line| format!("{bar}\x1b[0m{line}")).collect()
}

/// What a command says. In a list the names stand out, and a long row goes on beside its dot.
fn system_lines(text: &str, width: usize) -> Vec<String> {
    const BAR: &str = "\x1b[38;5;238m  │ \x1b[0m";
    let inner = width.saturating_sub(str_display_width(BAR)).max(8);
    let mut lines = text.lines().peekable();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let item = line.strip_prefix("• ");
        let (first, rest, styled) = match item {
            Some(item) => {
                let (name, about) = item.split_at(item.find("  (").or_else(|| item.find(" — ")).unwrap_or(item.len()));
                ("• ", "  ", format!("\x1b[38;5;252m{name}\x1b[38;5;245m{about}\x1b[0m"))
            }
            None if !line.is_empty() && lines.peek().is_some_and(|next| next.starts_with("• ")) => ("", "", format!("\x1b[1;38;5;250m{line}\x1b[0m")),
            None => ("", "", format!("\x1b[38;5;246m{line}\x1b[0m")),
        };
        for (at, row) in wrap(&styled, inner.saturating_sub(first.chars().count())).into_iter().enumerate() {
            out.push(format!("{BAR}\x1b[38;5;245m{}\x1b[0m{row}", if at == 0 { first } else { rest }));
        }
    }
    out
}

pub(crate) fn truncate_with_ellipsis(s: &str, max_width: usize) -> String {
    let clean = sanitize_display_text(s);
    if str_display_width(&clean) <= max_width { return clean.into_owned(); }
    if max_width <= 1 { return truncate_to_width(&clean, max_width); }
    format!("{}…", truncate_to_width(&clean, max_width - 1))
}

fn resolve_user_home_string() -> Option<String> {
    ["HOME", "USERPROFILE"].iter().find_map(|k| std::env::var(k).ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            let combined = format!("{}{}", std::env::var("HOMEDRIVE").ok()?, std::env::var("HOMEPATH").ok()?);
            (!combined.trim().is_empty()).then_some(combined)
        })
}

fn abbreviate_path_with_ellipsis(path: &Path, max_width: usize) -> String {
    let raw = path.display().to_string();
    let display = resolve_user_home_string()
        .and_then(|h| raw.strip_prefix(&h).filter(|r| r.is_empty() || r.starts_with('/') || r.starts_with('\\')).map(|r| format!("~{r}")))
        .unwrap_or(raw);
    if str_display_width(&display) <= max_width || max_width < 8 {
        return truncate_with_ellipsis(&display, max_width);
    }
    let keep_tail = (max_width / 2).max(4);
    let head = truncate_to_width(&display, max_width.saturating_sub(keep_tail + 1).max(3));
    let (mut tail_chars, mut tw) = (Vec::new(), 0usize);
    for ch in display.chars().rev() {
        let cw = char_display_width(ch);
        if tw + cw > keep_tail { break; }
        tail_chars.push(ch);
        tw += cw;
    }
    tail_chars.reverse();
    format!("{head}…{}", tail_chars.into_iter().collect::<String>())
}

// ============================================================================
// Base64, Image Sniffing, File Attachments & Clipboard Helpers
// ============================================================================

fn encode_base64(input: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(input)
}

fn sniff_image_mime(filename: &str, bytes: &[u8]) -> Option<&'static str> {
    if let Some(mime) = nola_types::media::image_mime(bytes) { return Some(mime); }
    match Path::new(filename).extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct PendingAttachment {
    display_name: String,
    file: Value,
}

impl PendingAttachment {
    fn from_image(filename: String, mime: &str, bytes: &[u8]) -> Self {
        Self {
            display_name: format!("{filename} ({mime}, {} KB)", bytes.len().div_ceil(1024)),
            file: json!({"name": filename, "mimeType": mime, "dataBase64": encode_base64(bytes)}),
        }
    }
}

fn resolve_attachment_path(workspace: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        if let Some(home) = resolve_user_home_string() { return PathBuf::from(home).join(rest); }
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() { p } else { workspace.join(p) }
}

fn load_file_attachment(workspace: &Path, raw_path: &str) -> Result<PendingAttachment, String> {
    let path = resolve_attachment_path(workspace, raw_path);
    if !path.is_file() { return Err(format!("file not found: {}", path.display())); }
    let meta = fs::metadata(&path).map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(format!("file '{}' exceeds 16 MiB attachment limit", path.display()));
    }
    let bytes = fs::read(&path).map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("attachment").to_string();
    if let Some(mime) = sniff_image_mime(&filename, &bytes) {
        return Ok(PendingAttachment::from_image(filename, mime, &bytes));
    }
    let parsed = binary_docs::parse_document(&filename, "", &bytes);
    let pdf = parsed.format == "pdf";
    if parsed.text.trim().is_empty() && !(pdf && !parsed.ocr_pages.is_empty()) {
        return Err(format!("unsupported binary file '{filename}' (supported: PNG/JPEG/GIF/WEBP images, UTF-8 text, PDF, DOCX, XLSX, PPTX)"));
    }
    let mut file = json!({"name": filename, "text": parsed.text});
    if pdf || binary_docs::supports_office_images(&filename, "") {
        file["mimeType"] = json!(binary_docs::attachment_mime(&filename, "", &bytes));
        file["dataBase64"] = Value::String(encode_base64(&bytes));
    }
    Ok(PendingAttachment {
        display_name: format!("{filename} ({} KB)", bytes.len().div_ceil(1024)),
        file,
    })
}

fn extract_inline_path_attachments(
    workspace: &Path, prompt: &str, expert_names: &[String],
) -> (Vec<PendingAttachment>, Vec<String>) {
    let (mut attachments, mut warnings, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
    for cleaned in prompt.split_whitespace().filter_map(|t| t.strip_prefix('@'))
        .map(|s| s.trim_end_matches([',', ';', ')', ']', '.'])).filter(|s| !s.is_empty())
    {
        if expert_names.iter().any(|name| name.eq_ignore_ascii_case(cleaned)) { continue; }
        let candidate = resolve_attachment_path(workspace, cleaned);
        if candidate.is_file() && seen.insert(candidate) {
            match load_file_attachment(workspace, cleaned) {
                Ok(att) => attachments.push(att),
                Err(e) => warnings.push(format!("@{cleaned}: {e}")),
            }
        }
    }
    (attachments, warnings)
}

enum ClipboardPayload {
    Image(PendingAttachment),
    Text(String),
}

fn read_clipboard_payload() -> Result<ClipboardPayload, String> {
    if cfg!(target_os = "macos") && find_binary_on_path("osascript").is_some() {
        const CLIPBOARD_PNG_SCRIPT: &str = "on run argv\ntry\nset theData to the clipboard as «class PNGf»\nset p to POSIX file (item 1 of argv)\nset outFile to open for access p with write permission\nwrite theData to outFile\nclose access outFile\nreturn \"ok\"\non error\ntry\nclose access outFile\nend try\nreturn \"none\"\nend try\nend run";
        let tmp_png = std::env::temp_dir().join(format!("nola-clip-{}.png", new_id()));
        let _cleanup = TempFileCleanupGuard(tmp_png.clone());
        if let Ok(out) = Command::new("osascript").args(["-e", CLIPBOARD_PNG_SCRIPT, "--"]).arg(&tmp_png).output() {
            if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok" && tmp_png.is_file() {
                if let Ok(bytes) = fs::read(&tmp_png) {
                    if !bytes.is_empty() && bytes.len() <= MAX_ATTACHMENT_BYTES {
                        return Ok(ClipboardPayload::Image(PendingAttachment::from_image("clipboard.png".into(), "image/png", &bytes)));
                    }
                }
            }
        }
    }
    let text_cmds: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbpaste", &[])]
    } else {
        &[("wl-paste", &["-n"]), ("xclip", &["-o", "-selection", "clipboard"])]
    };
    for (bin, args) in text_cmds {
        if find_binary_on_path(bin).is_none() { continue; }
        if let Ok(out) = Command::new(bin).args(*args).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).to_string();
                return if !text.trim().is_empty() { Ok(ClipboardPayload::Text(text)) } else { Err("clipboard is empty".into()) };
            }
        }
    }
    Err("no supported clipboard helper found (expected pbpaste/osascript or wl-paste/xclip)".into())
}

// ============================================================================
// Worker Messages, Modals & Transcript Entries
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApprovalChoice {
    AllowOnce,
    AllowForTargetInSession,
    AllowAlways,
    AllowAllInSession,
    ReturnToInput,
    Deny,
}

#[derive(Debug, Clone)]
struct PendingQuestionRecord {
    id: String,
    question: String,
    options: Vec<String>,
}

enum WorkerMsg {
    AgentEvent(AgentEvent),
    SideReply { ticket: String, result: Result<String, String> },
    ApprovalRequest {
        session_id: String, tool_name: String, target_key: String, summary: String, reason: String,
        reply: TerminalApproval,
    },
    ApprovalClosed(String),
    UserQuestion {
        session_id: String, id: String, question: String, options: Vec<String>,
        reply: mpsc::Sender<Option<String>>,
    },
    TurnFinished { result: Result<AgentRunResult, String>, tools: Vec<ToolCallRecord> },
    Notice { is_error: bool, text: String },
    /// What the message that starts now can use, for the lists of tools.
    ToolsReady(Arc<ToolRegistry>),
    ShellFinished { command: String, output: String, ok: bool },
    AssistantEntry { title: String, body: String },
    SubagentUpdate(SubagentTaskSnapshot),
    /// An action on dispatched work has ended.
    DispatchChanged { is_error: bool, text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerKind { Model, Thinking, Permission, Expert, Session, Language, Command, History, Task, TaskAction, TaskConfirm }

#[derive(Debug, Clone, PartialEq, Eq)]
struct PickerItem {
    value: String,
    label: String,
    detail: String,
    is_current: bool,
    preview_meta: String,
    preview_body: String,
}

impl PickerItem {
    fn new(value: impl Into<String>, label: impl Into<String>, detail: impl Into<String>, is_current: bool) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            detail: detail.into(),
            is_current,
            preview_meta: String::new(),
            preview_body: String::new(),
        }
    }

    fn with_preview(mut self, meta: impl Into<String>, body: impl Into<String>) -> Self {
        self.preview_meta = meta.into();
        self.preview_body = body.into();
        self
    }
}

fn cycle_index(cur: usize, len: usize, forward: bool) -> usize {
    if len == 0 { 0 } else if forward { (cur + 1) % len } else if cur == 0 { len - 1 } else { cur - 1 }
}

#[derive(Debug, Clone)]
struct PickerState {
    kind: PickerKind,
    title: String,
    items: Vec<PickerItem>,
    selected: usize,
    scroll: usize,
    filter: ComposerState,
    confirm_delete: Option<String>,
    status_banner: Option<String>,
}

impl PickerState {
    fn new(kind: PickerKind, title: String, items: Vec<PickerItem>) -> Self {
        // In a chat with a Bot, both the Bot and its model are current. The list opens at the model.
        let selected = items.iter().rposition(|it| it.is_current).unwrap_or(0);
        Self {
            kind,
            title,
            items,
            selected,
            scroll: 0,
            filter: ComposerState::default(),
            confirm_delete: None,
            status_banner: None,
        }
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.filter.buffer.trim().to_ascii_lowercase();
        if q.is_empty() { return (0..self.items.len()).collect(); }
        self.items.iter().enumerate()
            .filter(|(_, it)| {
                [&it.label, &it.value, &it.detail, &it.preview_meta, &it.preview_body]
                    .iter()
                    .any(|s| s.to_ascii_lowercase().contains(&q))
            })
            .map(|(idx, _)| idx).collect()
    }

    fn clamp_selection(&mut self, max_visible: usize) {
        let count = self.filtered_indices().len();
        if count == 0 { self.selected = 0; self.scroll = 0; return; }
        self.selected = self.selected.min(count - 1);
        let window = max_visible.max(1);
        if self.selected < self.scroll { self.scroll = self.selected; }
        else if self.selected >= self.scroll + window { self.scroll = self.selected + 1 - window; }
        self.scroll = self.scroll.min(count.saturating_sub(window));
    }

    fn move_by(&mut self, delta: isize) {
        let count = self.filtered_indices().len();
        if count == 0 { return; }
        self.confirm_delete = None;
        self.selected = match delta {
            -1 => cycle_index(self.selected, count, false),
            1 => cycle_index(self.selected, count, true),
            d if d < 0 => self.selected.saturating_sub(d.unsigned_abs()),
            d => (self.selected + d as usize).min(count - 1),
        };
        self.clamp_selection(10);
    }

    fn reset_filter_selection(&mut self) { self.confirm_delete = None; self.selected = 0; self.clamp_selection(10); }

    fn selected_item(&self) -> Option<&PickerItem> {
        let filtered = self.filtered_indices();
        self.items.get(*filtered.get(self.selected)?)
    }
}

#[derive(Debug, Clone)]
struct SideQuestionModal {
    ticket: Option<String>,
    question: String,
    answer: String,
    error: Option<String>,
    asking: bool,
    copied: bool,
    scroll: usize,
    input: ComposerState,
    cancel: Arc<AtomicBool>,
}

impl SideQuestionModal {
    fn empty() -> Self {
        Self {
            ticket: None,
            question: String::new(),
            answer: String::new(),
            error: None,
            asking: false,
            copied: false,
            scroll: 0,
            input: ComposerState::default(),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn asking(ticket: String, question: String, cancel: Arc<AtomicBool>) -> Self {
        Self {
            ticket: Some(ticket),
            question,
            answer: String::new(),
            error: None,
            asking: true,
            copied: false,
            scroll: 0,
            input: ComposerState::default(),
            cancel,
        }
    }

    fn abort_in_flight(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn can_promote(&self) -> bool {
        !self.asking && self.error.is_none() && !self.question.trim().is_empty() && !self.answer.trim().is_empty()
    }
}

enum ActiveModal {
    Approval {
        tool_name: String, target_key: String, summary: String, reason: String, selected: usize,
        /// First line of the command or change that is shown.
        scroll: usize,
        reply: TerminalApproval,
    },
    AskUser {
        id: String, question: String, options: Vec<String>, input: ComposerState,
        cursor_opt: usize,
        selected_opts: BTreeSet<usize>,
        scroll: usize,
        reply: mpsc::Sender<Option<String>>,
    },
    Picker(PickerState),
    SideQuestion(SideQuestionModal),
}

#[derive(Debug, Clone)]
enum TranscriptKind {
    User,
    Assistant,
    Reasoning,
    RunningTool { started: Instant },
    Tool { status: Option<ToolCallStatus>, cancelled: bool, arguments: Option<String> },
    System,
    Error,
}

struct ActiveToolCall {
    call_id: String,
    row: usize,
    arguments: String,
    diff_badge: Option<String>,
}

#[derive(Debug, Clone)]
struct TranscriptEntry {
    kind: TranscriptKind,
    title: String,
    body: String,
    attribution: Option<nola_types::ReplyAttribution>,
}

#[derive(Debug, Clone)]
struct ActiveExpert {
    /// The saved name, which mentions use.
    name: String,
    /// The name in the language of the reader.
    shown: String,
    role: String,
    id: String,
}

// ============================================================================
// Main TUI Application State
// ============================================================================

#[derive(Default)]
struct SessionDraft {
    attachments: Vec<PendingAttachment>,
    inbox: Arc<Mutex<Vec<String>>>,
}

struct TuiTurnSlot {
    permit: Option<crate::continuity::TurnPermit>,
    session_id: String,
    cancel: Arc<AtomicBool>,
}

impl Drop for TuiTurnSlot {
    fn drop(&mut self) {
        self.permit.take();
        crate::shared_conversation_runtime().release_turn_slot(&self.session_id, &self.cancel);
    }
}

/// Stays above the editor after a turn, so the conversation does not move when the turn ends.
struct TurnSummary { seconds: f32, tools: usize, outcome: &'static str }

/// The lines of a conversation. Entries that did not change share their lines between frames.
#[derive(Default)]
struct TranscriptView { parts: Vec<Lines>, total: usize, user_starts: Vec<usize>, result_start: Option<usize> }

impl TranscriptView {
    fn push(&mut self, lines: impl Into<Lines>) {
        let lines = lines.into();
        self.total += lines.len();
        self.parts.push(lines);
    }

    fn len(&self) -> usize { self.total }

    fn gap(&mut self) {
        if self.parts.iter().rev().find_map(|part| part.last()).is_some_and(|line| !line.is_empty()) { self.push(vec![String::new()]); }
    }

    fn get(&self, mut index: usize) -> &str {
        for part in &self.parts {
            if let Some(line) = part.get(index) { return line; }
            index -= part.len();
        }
        ""
    }

    /// Shows where the reply continues.
    fn mark_live(&mut self) {
        const CARET: &str = "\x1b[38;5;110m▍\x1b[0m";
        while self.parts.last().is_some_and(|part| part.is_empty()) { self.parts.pop(); }
        let Some(part) = self.parts.pop() else { return };
        let mut lines = part.to_vec();
        if let Some(last) = lines.last_mut().filter(|line| !line.contains('─')) {
            // Code fills its row. The caret belongs to the text, not to the edge.
            let fill = last.strip_suffix("\x1b[0m").map(|row| row.len() - row.trim_end_matches(' ').len()).unwrap_or(0);
            if fill > 0 {
                let at = last.len() - "\x1b[0m".len() - fill;
                last.replace_range(at..=at, "\x1b[38;5;110m▍");
            } else { last.push_str(CARET); }
        }
        self.parts.push(lines.into());
    }
}

struct TuiApp {
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace: PathBuf,
    /// Where the person worked before a Bot. A Bot has a folder of its own, and a new chat must not start there.
    before_bot: Option<PathBuf>,
    git_root: Option<PathBuf>,
    git_branch: Option<String>,
    db_path: PathBuf,
    cfg: AppliedConfig,
    fallback_routes: Arc<Mutex<Option<nola_engine::FallbackResolver>>>,
    live_route: Option<ModelRouteConfig>,
    /// The external agent that this chat works with.
    agent: Option<ChatAgent>,
    last_step_usage: Arc<Mutex<Option<TokenUsage>>>,
    caller: Arc<dyn ModelCaller>,
    planning: Arc<PlanningState>,
    default_permission: PermissionProfile,
    raw_caller: Arc<dyn ModelCaller>,
    llm_client: Option<LlmClient>,
    registry: Arc<ToolRegistry>,
    _mcp: Arc<nola_mcp::McpManager>,
    subagents: Arc<SubagentManager>,
    ctx: ToolContext,
    permission_profile: PermissionProfile,
    base_policy: EffectivePolicy,
    network_allowed: bool,
    workspace_trusted: bool,
    session_id: String,
    session_title: Option<String>,
    active_turn_session_id: Arc<Mutex<String>>,
    first_turn: bool,
    pin_new_model: bool,
    cancel: Arc<AtomicBool>,
    pending_questions: Arc<Mutex<Vec<PendingQuestionRecord>>>,
    session_inbox: Arc<Mutex<Vec<String>>>,
    active_expert: Option<ActiveExpert>,
    pending_attachments: Vec<PendingAttachment>,
    session_drafts: HashMap<String, SessionDraft>,
    verbose_tools: bool,
    locale: TuiLocale,
    running: bool,
    // Only permission for the next handoff. Content and order stay in Core.
    authorized_queue_head: Option<String>,
    turn_started_at: Option<Instant>,
    active_tools: Vec<ActiveToolCall>,
    spinner_idx: usize,
    transcript: Vec<TranscriptEntry>,
    entry_render_cache: Vec<Option<(usize, bool, Lines)>>,
    light_terminal: bool,
    live_markdown: LiveMarkdown,
    user_starts: Vec<usize>,
    last_turn: Option<TurnSummary>,
    exit_armed: Option<Instant>,
    /// Esc on an empty editor. A second one opens the last message to edit it.
    edit_armed: Option<Instant>,
    history_loaded: bool,
    /// Stops the command that the user started with `!`.
    user_shell: Option<Arc<AtomicBool>>,
    /// Whether the terminal window has the focus, if the terminal tells.
    focused: bool,
    stream_shown: usize,
    stream_carry: f64,
    stream_tick: Instant,
    stream_arrived: Instant,
    streaming_text: String,
    streaming_reasoning: String,
    scroll_offset: usize,
    auto_follow: bool,
    /// The first entry of a result that was not drawn yet.
    new_result: Option<usize>,
    last_max_scroll: usize,
    last_viewport_height: usize,
    cached_bg_jobs_count: usize,
    dispatched: dispatch::Dispatched,
    last_frame_rows: Vec<String>,
    last_frame_size: (usize, usize),
    last_cursor_pos: Option<(u16, u16)>,
    pending_subagent_wakeup: bool,
    composer: ComposerState,
    slash_menu_selected: usize,
    slash_menu_dismissed: bool,
    completion_hint: Option<String>,
    active_modal: Option<ActiveModal>,
    pending_modals: VecDeque<ActiveModal>,
    worker_tx: mpsc::Sender<WorkerMsg>,
    worker_rx: mpsc::Receiver<WorkerMsg>,
    last_usage: Option<TokenUsage>,
    last_reply_usage: Option<TokenUsage>,
    session_usage: TokenUsage,
    cached_plan_mode: bool,
    /// True while a background `/compact` worker is running.
    compacting: Arc<AtomicBool>,
    cached_subagents: Vec<SubagentTaskSnapshot>,
    cached_todos: Vec<TodoItem>,
    last_runtime_sync: Instant,
    sidebar_visible: bool,
    sidebar_user_dismissed: bool,
    focused_task_id: Option<String>,
    should_exit: bool,
    exit_error: Option<String>,
    last_ctrl_c_while_running: Option<Instant>,
    editing_turn: Option<(i64, i64, String)>,
    interactive: bool,
    mouse_capture_enabled: bool,
    pending_mouse_capture: Option<bool>,
    terminate_signal: Arc<AtomicBool>,
}

impl TuiApp {
    fn model_label(&self) -> &str {
        if let Some(agent) = &self.agent { return agent.model.as_deref().unwrap_or(&agent.id); }
        self.live_route.as_ref().map_or("—", |route| route.model.as_str())
    }

    fn current_reply_attribution(&self, model_override: Option<&str>) -> Option<nola_types::ReplyAttribution> {
        let model = model_override
            .filter(|s| !s.is_empty() && *s != "—")
            .or_else(|| {
                let lbl = self.model_label();
                (lbl != "—").then_some(lbl)
            });
        let attr = nola_types::ReplyAttribution::resolve(
            self.active_expert.as_ref().map(|e| e.id.as_str()),
            self.active_expert.as_ref().map(|e| e.name.as_str()),
            self.agent.as_ref().map(|agent| agent.id.as_str()),
            model,
        );
        (attr.kind != nola_types::ReplyAttributionKind::Nola).then_some(attr)
    }

    fn model_unavailable_notice(&self) -> &'static str {
        self.locale.model_error_or_onboarding(!self.cfg.llm.connections.is_empty())
    }

    fn refresh_route_config(&mut self) {
        let fresh = load_active_config(&self.store);
        // A connection can disappear while the terminal stays open. Don't re-resolve
        // a bare name on another account, or reject a manually typed unlisted model.
        if let Some(route) = &self.live_route {
            if let Some(old) = self.cfg.connection(&route.connection_id) {
                let listed = old.models.iter().any(|m| m.id == route.model);
                if fresh.connection(&route.connection_id).is_none_or(|conn| {
                    conn.endpoint != old.endpoint || (listed && !conn.models.iter().any(|m| m.id == route.model))
                }) || crate::config::check_model_binding(&self.store, &route.connection_id, &route.endpoint, &route.model).is_err() {
                    self.live_route = None;
                }
            }
        }
        if let Ok(mut routes) = self.fallback_routes.lock() { *routes = fallback_resolver(&fresh); }
        self.cfg = fresh;
    }

    fn route_for_send(&mut self) -> Option<ModelRouteConfig> {
        if self.live_route.is_some() { self.refresh_route_config(); }
        if self.live_route.is_none() { self.route_error(self.model_unavailable_notice()); }
        self.live_route.clone()
    }

    fn configure_parent(&self) {
        if let Some(route) = &self.live_route {
            self.subagents.configure_parent(route.clone(), self.base_policy.clone());
        }
    }

    fn update_route(&mut self, next: ModelRouteConfig) {
        self.live_route = Some(next);
        self.configure_parent();
    }

    fn build_approval_callback(&self) -> ApprovalCallback {
        terminal_approval_callback(
            self.store.clone(), self.session_id.clone(), self.workspace.clone(), Arc::clone(&self.cancel),
            self.interactive.then(|| self.worker_tx.clone()), self.locale,
        )
    }

    fn stop_current_turn(&mut self) {
        self.authorized_queue_head = None;
        self.cancel.store(true, Ordering::SeqCst);
        let rt = crate::shared_conversation_runtime();
        if let Some(run) = rt.active_run_id(&self.session_id) {
            rt.request_cancel_run(&self.session_id, &run);
        }
    }

    fn queue_items(&mut self) -> Option<Vec<nola_engine::runtime::QueuedMessageItem>> {
        match crate::runtime_state::queue::list(&self.store, &self.session_id) {
            Ok(items) => Some(items),
            Err(code) => {
                self.push_error(self.locale.continuity_error((code, code.to_owned())));
                None
            }
        }
    }

    fn drain_next_queued_turn(&mut self, completed: bool, cancelled: bool) {
        let authorized = self.authorized_queue_head.take();
        if !self.interactive || self.running || self.should_exit { return; }
        let Some(list) = self.queue_items() else { return };
        let Some(head) = list.first() else { return; };
        let explicit = head.mode == "steer";
        if authorized.as_ref() == Some(&head.id) && (completed || (explicit && cancelled)) {
            self.submit_turn_inner(head.content.clone(), None, true, Some(&head.id));
            if self.running {
                if !explicit {
                    self.authorized_queue_head = self.queue_items().and_then(|items| items.into_iter().next()).map(|next| next.id);
                }
                return;
            }
        }
        // The host sends what another client left to it.
        if head.host_send.is_some() { return; }
        self.push_system(self.locale.queue_hint(list.len(), true));
    }

    /// Keeps a message for the end of the current reply.
    fn queue_message(&mut self, text: &str) -> bool {
        let rt = crate::shared_conversation_runtime();
        match crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).enqueue(text, "queue", None, None) {
            Ok((item, list, _)) => {
                if !self.cancel.load(Ordering::Acquire) && list.first().is_some_and(|head| head.id == item.id) {
                    self.authorized_queue_head = Some(item.id);
                }
                self.push_system(self.locale.queue_hint(list.len(), self.authorized_queue_head.is_none()));
                true
            }
            Err(code) => { self.push_error(self.locale.queue_error(code)); false }
        }
    }

    fn send_queued_now(&mut self, text: &str) -> bool {
        let rt = crate::shared_conversation_runtime();
        if !self.running {
            if !text.is_empty() {
                self.start_turn(text.to_owned());
            } else {
                let Some(queue) = self.queue_items() else { return false };
                let Some(head) = queue.into_iter().next() else {
                    self.push_system(self.locale.queue_error("empty"));
                    return false;
                };
                self.submit_turn_inner(head.content, None, true, Some(&head.id));
            }
            return self.running;
        }
        let Some(run) = rt.active_run_id(&self.session_id).filter(|_| !self.cancel.load(Ordering::Acquire)) else {
            self.push_error(self.locale.queue_error("queued_message_stale"));
            return false;
        };
        let result = if text.is_empty() {
            let Some(queue) = self.queue_items() else { return false };
            let Some(head) = queue.first() else {
                self.push_system(self.locale.queue_error("empty"));
                return false;
            };
            crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).steer(&head.id, Some(&run), None)
        } else {
            crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).enqueue(text, "steer", Some(&run), None)
        };
        match result {
            Ok((item, _, _)) => {
                self.authorized_queue_head = Some(item.id);
                self.push_system(self.locale.interrupt_and_send());
                true
            }
            Err(code) => { self.push_error(self.locale.queue_error(code)); false }
        }
    }

    fn append_transcript_entry(&mut self, entry: TranscriptEntry, emit_line_mode: bool) {
        if !self.interactive && emit_line_mode {
            print_entry_line_mode(&entry, self.locale);
        }
        self.transcript.push(entry);
        self.entry_render_cache.push(None);
        if self.auto_follow {
            self.scroll_offset = 0;
        }
    }

    fn push_entry(&mut self, kind: TranscriptKind, title: impl Into<String>, body: impl Into<String>) {
        self.append_transcript_entry(
            TranscriptEntry { kind, title: title.into(), body: body.into(), attribution: None },
            true,
        );
    }

    fn push_attributed_entry(
        &mut self,
        kind: TranscriptKind,
        title: impl Into<String>,
        body: impl Into<String>,
        attribution: Option<nola_types::ReplyAttribution>,
        emit_line_mode: bool,
    ) {
        self.append_transcript_entry(
            TranscriptEntry { kind, title: title.into(), body: body.into(), attribution },
            emit_line_mode,
        );
    }

    fn clear_transcript(&mut self) {
        // Ctrl+L clears scrollback even during a turn. Keep the visible slots
        // for in-flight calls so late results cannot overwrite a new entry.
        self.transcript.retain(|entry| matches!(entry.kind, TranscriptKind::RunningTool { .. }));
        for (row, call) in self.active_tools.iter_mut().enumerate() { call.row = row; }
        self.entry_render_cache.clear();
        self.scroll_offset = 0;
        self.auto_follow = true;
        self.new_result = None;
        self.last_max_scroll = 0;
    }

    fn reconcile_scroll_anchor(&mut self, new_total_lines: usize, viewport_height: usize) {
        let max_scroll = new_total_lines.saturating_sub(viewport_height);
        if self.auto_follow {
            self.scroll_offset = 0;
        } else {
            // Keep the same top line when the tail grows or shrinks (for
            // example when two completed tools collapse into one summary).
            let top = self.last_max_scroll.saturating_sub(self.scroll_offset);
            self.scroll_offset = max_scroll.saturating_sub(top);
            if self.scroll_offset == 0 {
                self.auto_follow = true;
            }
        }
        self.last_max_scroll = max_scroll;
        self.last_viewport_height = viewport_height;
    }

    /// A result that is longer than the screen is read from its beginning.
    fn show_result_from(&mut self, start: Option<usize>) {
        if let Some(below) = start.filter(|_| self.auto_follow).and_then(|start| self.last_max_scroll.checked_sub(start)).filter(|below| *below > 0) {
            self.scroll_offset = below;
            self.auto_follow = false;
        }
        self.new_result = None;
    }

    fn push_system(&mut self, msg: impl Into<String>) {
        if !self.running { self.new_result.get_or_insert(self.transcript.len()); }
        self.push_entry(TranscriptKind::System, "", msg);
    }
    fn push_error(&mut self, msg: impl Into<String>) { self.push_entry(TranscriptKind::Error, "ERR", msg); }

    fn callable_experts(&self) -> Result<Vec<ExpertPeer>, String> {
        self.suite.list_records::<Value>("expert_peer").map_err(|e| e.to_string())?
            .into_iter().filter(nola_engine::subagents::is_callable_expert_record)
            .map(|v| serde_json::from_value(v).map_err(|e| e.to_string())).collect()
    }

    /// Id, name and purpose of the experts of the apps, then the roles that no expert stands for yet.
    fn listed_experts(&self) -> Vec<(String, String, String)> {
        let code = self.locale.code();
        let own = |record: &Value, field: &str| record["localized"][field][code].as_str().or_else(|| record[field].as_str()).unwrap_or_default().replace('\n', " ");
        let experts = crate::daemon::rooms::directory_records(&self.store, &self.suite, false).map(|(_, experts)| experts).unwrap_or_default();
        let experts: Vec<Value> = experts.into_iter().filter(nola_engine::subagents::is_callable_expert_record).collect();
        let roles = built_in_role_templates().into_iter().filter(|role| !experts.iter().any(|expert| {
            expert.pointer("/defaults/roleTemplateId") == Some(&role["template_id"]) || expert["id"].as_str().is_some_and(|id| id.strip_prefix("builtin-") == role["id"].as_str())
        })).collect::<Vec<_>>();
        experts.iter().chain(&roles).map(|record| (record.str_or(&["id"], "").to_owned(), own(record, "name"), own(record, "description"))).collect()
    }

    fn active_expert_of(&self, peer: ExpertPeer) -> ActiveExpert {
        let shown = self.listed_experts().into_iter().find(|(id, ..)| *id == peer.id).map_or_else(|| peer.name.clone(), |(_, name, _)| name);
        ActiveExpert { id: peer.id, name: peer.name, role: peer.role, shown }
    }

    fn resolve_expert(&self, target: &str) -> Result<Option<ExpertPeer>, String> {
        use nola_engine::subagents::find_callable_expert;
        if let Some((peer, _)) = find_callable_expert(&self.store, target)? { return Ok(Some(peer)); }
        if target.contains('_') {
            if let Some((peer, _)) = find_callable_expert(&self.store, &target.replace('_', " "))? { return Ok(Some(peer)); }
        }
        let Some(template) = built_in_role_templates().into_iter().find(|t| {
            ["id", "name"].iter().any(|k| t[*k].as_str().is_some_and(|v| v.eq_ignore_ascii_case(target)))
        }) else { return Ok(None); };
        let id = format!("builtin-{}", template["id"].as_str().unwrap_or_default());
        if self.store.get_module_record::<Value>("expert_peer", &id).map_err(|e| e.to_string())?.is_none() {
            let mut payload = template.clone();
            payload["allowed_tools"] = template["suggested_tools"].clone();
            payload["expected_agent_revision"] = json!(0);
            if let Err((code, error)) = self.suite.save_expert(&id, &payload, "specialist") {
                if code != "revision_conflict" { return Err(error); }
            }
        }
        Ok(find_callable_expert(&self.store, &id)?.map(|(peer, _)| peer))
    }

    fn selected_experts_for_turn(&self, prompt: &str) -> Result<BTreeSet<String>, String> {
        let mut selected = BTreeSet::new();
        for token in prompt.split_whitespace().filter_map(|t| t.strip_prefix('@')) {
            let target = token.trim_end_matches([',', ';', ')', ']', '.', '!', '?', ':', '，', '。', '！', '？', '、', '：']);
            if let Some(peer) = self.resolve_expert(target)? { selected.insert(peer.id); }
        }
        if let Some(active) = &self.active_expert {
            let peer = self.resolve_expert(&active.id)?.ok_or_else(|| format!("{}: {}", self.locale.pick([
                "Expert unavailable", "专家不可用", "專家無法使用", "専門家を利用できません", "전문가를 사용할 수 없습니다",
                "Experte nicht verfügbar", "Experto no disponible", "Expert indisponible", "Эксперт недоступен", "Especialista indisponível", "الخبير غير متاح", "Esperto non disponibile", "विशेषज्ञ अनुपलब्ध है", "Pakar tidak tersedia",
            ]), active.name))?;
            selected.insert(peer.id);
        }
        Ok(selected)
    }

    fn known_expert_names(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for tpl in built_in_role_templates() {
            if let Some(id) = tpl.str_any(&["id"]) { names.insert(id.to_string()); }
        }
        if let Ok(peers) = self.callable_experts() {
            for p in peers {
                if !p.name.trim().is_empty() { names.insert(p.id); names.insert(p.name.replace(' ', "_")); }
            }
        }
        names.into_iter().collect()
    }

    fn refresh_cached_runtime_state(&mut self) -> bool {
        let session_changed = self.sync_session_from_store();
        let next_plan = is_plan_mode(&self.store, &self.session_id);
        let next_subagents = self.subagents.list_for_parent(&self.session_id);
        let next_todos = nola_engine::planning::session_todo_items(&load_session_todos(&self.store, &self.session_id));
        let next_bg = self.ctx.shell.list_jobs().into_iter().filter(|j| j.bool_any(&["running"]).unwrap_or(false)).count();
        let changed = next_plan != self.cached_plan_mode
            || next_subagents.len() != self.cached_subagents.len()
            || next_subagents.iter().zip(self.cached_subagents.iter()).any(|(a, b)| {
                a.task_id != b.task_id || a.status != b.status || a.steps != b.steps
            })
            || next_todos.len() != self.cached_todos.len()
            || next_bg != self.cached_bg_jobs_count;
        self.cached_plan_mode = next_plan;
        self.cached_subagents = next_subagents;
        self.cached_todos = next_todos;
        self.cached_bg_jobs_count = next_bg;
        self.last_runtime_sync = Instant::now();
        self.refresh_dispatched() || changed || session_changed
    }

    fn upsert_subagent_snapshot(&mut self, snap: SubagentTaskSnapshot) {
        if snap.parent_session_id.as_deref() != Some(self.session_id.as_str()) { return; }
        let existing_pos = self.cached_subagents.iter().position(|s| s.task_id == snap.task_id);
        let was_running = existing_pos.is_some_and(|i| self.cached_subagents[i].status == TaskStatus::Running);
        if let Some(i) = existing_pos { self.cached_subagents[i] = snap.clone(); }
        else { self.cached_subagents.push(snap.clone()); }
        if existing_pos.is_none() && snap.status == TaskStatus::Running && !self.sidebar_user_dismissed {
            self.sidebar_visible = true;
        }
        if was_running && snap.status != TaskStatus::Running {
            if matches!(snap.status, TaskStatus::Completed | TaskStatus::Failed) { self.pending_subagent_wakeup = true; }
            if !self.running {
                let status_txt = self.locale.task_status_label(&snap.status);
                let elapsed = format_elapsed_ms(snap.started_at_ms, snap.ended_at_ms);
                let detail = snap.error.as_deref().filter(|s| !s.is_empty()).map(|e| format!(" — {e}"))
                    .or_else(|| {
                        let first = snap.output.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                        (!first.is_empty()).then(|| format!(" · {}", truncate_to_width(first, 64)))
                    }).unwrap_or_default();
                let step_unit = self.locale.t("steps", "步");
                self.push_system(format!("↳ @{} [{}] {} ({} {step_unit} · {}){detail}", snap.role, snap.task_id, status_txt, snap.steps, elapsed));
            }
        }
    }

    fn maybe_trigger_subagent_wakeup(&mut self) -> bool {
        if !self.interactive || !self.pending_subagent_wakeup || self.running || self.has_running_subagents() || self.active_modal.is_some() {
            return false;
        }
        self.pending_subagent_wakeup = false;
        let prompt = self.locale.pick([
            "All background subagents have completed. Summarize their findings and results concisely for the user.",
            "所有后台子任务均已完成。请综合各子任务的执行结果，简明清晰地向用户汇报结论。",
            "所有背景子任務均已完成。請綜合各子任務的執行結果，簡明清晰地向使用者回報結論。",
            "バックグラウンドのサブエージェントがすべて完了しました。結果を簡潔にまとめてユーザーに報告してください。",
            "모든 백그라운드 서브에이전트가 완료되었습니다. 결과를 간결하게 정리하여 사용자에게 보고해 주세요.",
            "Alle Hintergrund-Subagenten sind abgeschlossen. Fasse ihre Ergebnisse prägnant für den Benutzer zusammen.",
            "Todos los subagentes en segundo plano han finalizado. Resume sus resultados de forma concisa para el usuario.",
            "Tous les sous-agents en arrière-plan sont terminés. Résume leurs résultats de manière concise pour l'utilisateur.",
            "Все фоновые субагенты завершены. Кратко обобщи их результаты для пользователя.", "Todos os subagentes em segundo plano foram concluídos. Resuma suas descobertas e resultados de forma concisa para o usuário.", "اكتمل عمل جميع الوكلاء الفرعيين في الخلفية. لخّص نتائجهم وما توصّلوا إليه بإيجاز للمستخدم.", "Tutti i sotto-agenti in background hanno completato. Riassumi in modo conciso le loro scoperte e i risultati per l'utente.", "सभी बैकग्राउंड सब-एजेंट पूरे हो गए हैं। उपयोगकर्ता के लिए उनके निष्कर्षों और परिणामों का संक्षेप में सारांश दें।", "Semua subagen latar belakang telah selesai. Ringkas temuan dan hasilnya secara singkat untuk pengguna.",
        ]).to_string();
        self.submit_turn_inner(prompt, None, false, None);
        true
    }

    fn session_subagents(&self) -> Vec<&SubagentTaskSnapshot> {
        let items: Vec<&SubagentTaskSnapshot> = self.cached_subagents.iter().filter(|s| {
            s.status == TaskStatus::Running
                || s.parent_session_id.as_deref() == Some(self.session_id.as_str())
                || s.parent_task_id.as_deref().is_some_and(|pid| {
                    self.cached_subagents.iter().any(|p| p.task_id == pid && p.parent_session_id.as_deref() == Some(self.session_id.as_str()))
                })
        }).collect();
        if !items.is_empty() { items } else { self.cached_subagents[self.cached_subagents.len().saturating_sub(6)..].iter().collect() }
    }

    fn has_running_subagents(&self) -> bool { self.cached_subagents.iter().any(|s| s.status == TaskStatus::Running) }
    fn active_subagent_count(&self) -> usize { self.cached_subagents.iter().filter(|s| s.status == TaskStatus::Running).count() + self.dispatched.active_count() }

    fn active_background_count(&self) -> usize {
        self.active_subagent_count() + self.cached_bg_jobs_count
    }

    fn shutdown(&mut self) {
        if self.running {
            self.stop_current_turn();
        } else {
            self.cancel.store(true, Ordering::SeqCst);
        }
        if let Some(shell_cancel) = self.user_shell.take() {
            shell_cancel.store(true, Ordering::SeqCst);
        }
        self.clear_session_modals();
        self.ctx.pty.close_all();
        self.ctx.shell.close_for_conversation(&self.session_id);
        self.ctx.lsp.close_for_conversation(&self.session_id);
    }

    fn current_plan_mode(&self) -> bool { self.cached_plan_mode }

    fn cycle_focus_target(&mut self, forward: bool) {
        let ids: Vec<Option<String>> = std::iter::once(None)
            .chain(self.session_subagents().into_iter().map(|s| Some(s.task_id.clone()))).collect();
        if ids.len() <= 1 { self.focused_task_id = None; return; }
        let pos = ids.iter().position(|id| id == &self.focused_task_id).unwrap_or(0);
        self.focused_task_id = ids[cycle_index(pos, ids.len(), forward)].clone();
    }

    fn stop_focused_subagent(&mut self) {
        let target_id = self.focused_task_id.clone()
            .or_else(|| self.session_subagents().into_iter().find(|s| s.status == TaskStatus::Running).map(|s| s.task_id.clone()));
        if let Some(tid) = target_id { return self.cmd_stop(&tid); }
        if self.stop_dispatched() { return; }
        if self.running {
            self.stop_current_turn();
        } else {
            self.push_system(self.locale.t("No active subagent focused to stop.", "当前没有可停止的运行中子智能体。"));
        }
    }

    fn read_tail_events(&self, sid: &str, limit: usize) -> Result<Vec<nola_store::StoredEvent>, nola_store::StoreError> {
        let cap = limit.max(1);
        let (mut tail, mut next_seq) = (VecDeque::with_capacity(cap), 1i64);
        loop {
            let batch = self.store.read_event_range(sid, next_seq, 500)?;
            if batch.is_empty() { break; }
            let count = batch.len();
            let last_seq = batch.last().map_or(next_seq, |e| e.seq);
            for ev in batch {
                if tail.len() >= cap { tail.pop_front(); }
                tail.push_back(ev);
            }
            if count < 500 || last_seq < next_seq { break; }
            next_seq = last_seq.saturating_add(1);
        }
        Ok(tail.into_iter().collect())
    }

    fn load_session_preview(&mut self, sid: &str) {
        if let Err(error) = crate::continuity::authorize(&self.store, sid) {
            return self.push_error(self.locale.continuity_error(error));
        }
        let events = self.read_tail_events(sid, 400).unwrap_or_default();
        if let Some(u) = events.iter().rev().filter(|ev| ev.kind == "turn_completed")
            .find_map(|ev| serde_json::from_value::<TokenUsage>(ev.payload["usage"].clone()).ok())
            .filter(|u| u.input_tokens > 0 || u.cache_read_tokens > 0)
        {
            self.last_usage = Some(u.clone());
            self.last_reply_usage = Some(u);
        }
        let restored = reconstruct_session_transcript(&self.store, sid, self.model_label(), &events, self.locale);
        let shown = restored.len();
        for entry in restored { self.append_transcript_entry(entry, true); }
        if shown > 0 {
            self.push_system(format!("{} ({shown})", self.locale.t("Loaded recent messages", "已加载最近消息")));
        }
    }

    fn open_or_queue_modal(&mut self, modal: ActiveModal) {
        if self.active_modal.is_none() { self.active_modal = Some(modal); } else { self.pending_modals.push_back(modal); }
    }

    fn advance_modal_queue(&mut self) {
        if self.active_modal.is_none() { self.active_modal = self.pending_modals.pop_front(); }
    }

    fn clear_session_modals(&mut self) {
        for modal in self.active_modal.take().into_iter().chain(self.pending_modals.drain(..)) {
            match modal {
                ActiveModal::Approval { reply, .. } => { let _ = reply.send(ApprovalChoice::Deny); }
                ActiveModal::AskUser { reply, .. } => { let _ = reply.send(None); }
                ActiveModal::SideQuestion(m) => m.abort_in_flight(),
                ActiveModal::Picker(_) => {}
            }
        }
    }

    fn visible_transcript_groups(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut index = 0;
        std::iter::from_fn(move || {
            let entry = self.transcript.get(index)?;
            let start = index;
            index += 1;
            let can_group = |item: &TranscriptEntry| {
                matches!(item.kind, TranscriptKind::Tool { status: Some(ToolCallStatus::Completed), cancelled: false, .. })
                    && !(item.title == "computer" && item.body.contains('⚠'))
            };
            if !self.verbose_tools && can_group(entry) {
                while self.transcript.get(index).is_some_and(can_group) { index += 1; }
            }
            Some((start, index - start))
        })
    }

    fn jump_to_adjacent_turn(&mut self, older: bool) {
        if self.transcript.is_empty() { return; }
        if self.user_starts.is_empty() { return; }
        let max_scroll = self.last_max_scroll;
        let mut offsets: Vec<usize> = self.user_starts.iter().map(|s| max_scroll.saturating_sub(*s)).collect();
        offsets.sort_unstable();
        offsets.dedup();
        if older {
            if let Some(&next) = offsets.iter().find(|&&off| off > self.scroll_offset) {
                self.scroll_offset = next;
                self.auto_follow = false;
            }
        } else {
            self.scroll_offset = offsets.iter().rev().find(|&&off| off < self.scroll_offset).copied().unwrap_or(0);
            if self.scroll_offset == 0 { self.auto_follow = true; }
        }
    }

    fn handle_paste(&mut self, raw: &str) {
        const MAX_PASTE_BYTES: usize = 64 * 1024;
        let sanitize = |input: &str, single_line: bool| -> String {
            let (mut out, mut chars) = (String::with_capacity(input.len().min(MAX_PASTE_BYTES)), input.chars().peekable());
            while let Some(raw_ch) = chars.next() {
                let ch = if raw_ch == '\r' { if chars.peek() == Some(&'\n') { chars.next(); } '\n' } else { raw_ch };
                let piece: Option<&str> = if single_line {
                    None
                } else if ch == '\t' {
                    Some("    ")
                } else { None };
                if let Some(s) = piece {
                    if out.len() + s.len() > MAX_PASTE_BYTES { break; }
                    out.push_str(s);
                } else {
                    let mapped = if single_line && (ch == '\n' || ch == '\t') { ' ' } else { ch };
                    if (mapped == '\n' && !single_line) || !mapped.is_control() {
                        if out.len() + mapped.len_utf8() > MAX_PASTE_BYTES { break; }
                        out.push(mapped);
                    }
                }
            }
            out
        };
        match self.active_modal.as_mut() {
            Some(ActiveModal::Picker(picker)) => { picker.filter.insert_str(&sanitize(raw, true)); picker.reset_filter_selection(); }
            Some(ActiveModal::AskUser { input, .. }) => input.insert_str(&sanitize(raw, true)),
            Some(ActiveModal::SideQuestion(modal)) => modal.input.insert_str(&sanitize(raw, true)),
            Some(ActiveModal::Approval { .. }) => {}
            None => { self.composer.insert_str(&sanitize(raw, false)); self.reset_slash_menu(); }
        }
    }

    fn load_composer_draft(&mut self, id: &str) {
        let control = crate::runtime_state::load_conversation_control_state(&self.store, id);
        self.composer.clear();
        self.composer.insert_str(&control.draft_text);
        if let Some(ref eff) = control.reasoning_effort {
            if let Some(ref mut route) = self.live_route {
                route.reasoning_effort = Some(eff.clone());
            }
        }
        self.active_expert = control
            .draft_experts
            .first()
            .and_then(|v| v.str_non_empty(&["id", "agent_id", "name"]).or_else(|| v.as_str()))
            .and_then(|target| self.resolve_expert(target).ok().flatten())
            .map(|p| self.active_expert_of(p));
    }

    fn save_composer_draft(&mut self, id: &str, text: &str) {
        if let Err((_, error)) = crate::runtime_state::patch_control_ack(
            &self.store, &crate::shared_conversation_runtime(), id, &json!({"draft_text": text}),
        ) { self.push_error(error); }
    }

    fn persist_reasoning_effort_control(&mut self, effort: Option<&str>) {
        if self.first_turn && !self.running { return; }
        let _ = crate::runtime_state::patch_control_ack(
            &self.store,
            &crate::shared_conversation_runtime(),
            &self.session_id,
            &json!({"reasoning_effort": effort}),
        );
    }

    fn persist_draft_expert_control(&mut self) {
        if self.first_turn && !self.running { return; }
        let drafts = match &self.active_expert {
            Some(exp) => json!([{"id": exp.id, "name": exp.name, "role": exp.role}]),
            None => json!([]),
        };
        let _ = crate::runtime_state::patch_control_ack(
            &self.store,
            &crate::shared_conversation_runtime(),
            &self.session_id,
            &json!({"draft_experts": drafts}),
        );
    }

    fn load_chat_agent(&mut self) { self.agent = ChatAgent::of(&self.store, &self.session_id); }

    fn switch_session_draft(&mut self, next: &str) {
        if next == self.session_id { return; }
        self.authorized_queue_head = None;
        self.cancel_message_edit();
        let outgoing_text = if self.composer.buffer.starts_with('/') && !self.composer.buffer.starts_with("//") {
            ""
        } else {
            self.composer.buffer.as_str()
        };
        if !self.first_turn || self.running {
            let prev_id = self.session_id.clone();
            let saved = outgoing_text.to_owned();
            self.save_composer_draft(&prev_id, &saved);
        }
        let next_draft = self.session_drafts.remove(next).unwrap_or_default();
        let previous = SessionDraft {
            attachments: std::mem::replace(&mut self.pending_attachments, next_draft.attachments),
            inbox: std::mem::replace(&mut self.session_inbox, next_draft.inbox),
        };
        self.session_drafts.insert(self.session_id.clone(), previous);
        self.subagents.set_parent_inbox_for(next, self.session_inbox.clone());
        self.active_expert = None;
        self.pending_subagent_wakeup = false;
        self.last_frame_rows.clear();
        self.last_cursor_pos = None;
    }

    fn route_error(&mut self, message: impl Into<String>) {
        // Piped input may already contain the next prompt for the requested account.
        if self.interactive {
            self.push_error(message);
        } else {
            self.should_exit = true;
            self.exit_error = Some(message.into());
        }
    }

    fn resume_session(&mut self, sess: &Session) {
        if let Err(message) = self.restore_session(sess, false, false) {
            self.route_error(message);
        }
    }

    fn restore_session(&mut self, sess: &Session, keep_model: bool, keep_permission: bool) -> Result<(), String> {
        crate::continuity::authorize(&self.store, &sess.id).map_err(|e| self.locale.continuity_error(e))?;
        let target = session_workspace(sess, self.locale)?;
        // History remains readable without a route. Never carry over the previous account.
        if !keep_model { self.load_session_route(Some(sess)); }
        if crate::bot_conversation::conversation_bot_record(&self.store, &sess.id).is_none() { self.before_bot = None; }
        else if self.before_bot.is_none() { self.before_bot = Some(self.workspace.clone()); }
        self.enter_workspace(target);
        self.switch_session_draft(&sess.id);
        self.clear_session_modals();
        self.clear_transcript();
        self.session_id = sess.id.clone();
        self.load_chat_agent();
        self.load_composer_draft(&sess.id);
        self.configure_parent();
        self.session_title = Some(sess.title.clone()).filter(|t| !t.trim().is_empty());
        self.ctx.session_id = self.session_id.clone();
        self.first_turn = false;
        self.last_usage = None;
        self.last_reply_usage = None;
        self.session_usage = load_session_usage(&self.store, &self.session_id);
        self.focused_task_id = None;

        if !keep_permission {
            self.permission_profile = stored_permission_profile(&self.store, &sess.id)
                .unwrap_or(Some(PermissionProfile::Cautious))
                .unwrap_or_else(|| {
                    self.store.get_kv(&format!("session_state:{}", sess.id)).ok().flatten()
                        .and_then(|v| PermissionProfile::parse_strict(v.pointer("/policy/profile")?.as_str()?).ok())
                        .unwrap_or(self.default_permission)
                });
        }
        self.ctx.permission_profile = self.permission_profile;
        self.reload_base_policy(self.permission_profile, is_plan_mode(&self.store, &self.session_id));
        self.refresh_cached_runtime_state();
        let short_id: String = self.session_id.chars().take(8).collect();
        let fresh = self.store.latest_event_sequence(&sess.id).is_ok_and(|last| last == 0);
        self.push_system(match crate::bot_conversation::conversation_bot_record(&self.store, &sess.id).filter(|_| fresh) {
            Some(bot) => format!("Bot · {} · {}", bot.name, self.locale.choice_word("newChat")),
            None => format!("{} {} ({})", self.locale.t("Resumed session", "已恢复会话"), short_id, sess.title),
        });
        self.load_session_preview(&sess.id);
        if self.live_route.is_none() && self.agent.is_none() {
            self.push_system(format!("/model · {}", self.model_unavailable_notice()));
        }
        Ok(())
    }

    fn enter_workspace(&mut self, target: PathBuf) {
        if target == self.ctx.workspace_root { return; }
        self.ctx.pty.close_all();
        self.workspace = target.clone();
        self.suite = Arc::new(ModulesSuite::new(self.store.clone(), target.clone(), self.suite.user_home.clone()));
        self.registry = workspace_registry(&self.suite, &self.db_path, &self.subagents, &self.planning, &self.session_id, None);
        (self.git_root, self.git_branch) = (detect_git_root(&target), detect_git_branch(&target));
        let prev_interactive = self.ctx.interactive_user_input;
        self.ctx = ToolContext::new(target);
        self.ctx.interactive_user_input = prev_interactive;
        self.ctx.network_allowed = self.network_allowed;
        self.ctx.permission_profile = self.permission_profile;
        self.ctx.sandbox_mode = SandboxMode::from_env();
    }

    fn load_session_route(&mut self, session: Option<&Session>) {
        self.cfg = load_active_config(&self.store);
        self.live_route = crate::conversation_model::stored_route(&self.store, &self.cfg, session).ok();
        if let Some(route) = &mut self.live_route {
            crate::config::ensure_fresh_route_credentials(&self.store, route);
        }
    }

    fn reload_base_policy(&mut self, profile: PermissionProfile, plan_mode: bool) {
        self.base_policy = EffectivePolicy::load(
            &self.workspace, self.suite.user_home.as_deref(), self.workspace_trusted, Some(profile), self.network_allowed,
        );
        crate::web_api::apply_store_user_permission_rules(&self.store, &mut self.base_policy);
        self.base_policy.plan_mode = plan_mode;
        self.configure_parent();
        self.subagents.set_approval_callback(Some(self.build_approval_callback()));
    }

    /// The chats to choose from, without those in the archive.
    fn saved_sessions(&self, limit: usize) -> Result<Vec<Session>, nola_store::StoreError> {
        let mut list = self.store.list_root_sessions(200)?;
        list.retain(|s| s.id == self.session_id || !crate::web_api::session_is_archived(&self.store, s));
        list.truncate(limit);
        Ok(list)
    }

    fn cmd_resume(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() {
            match self.saved_sessions(50) {
                Ok(list) if !list.is_empty() => {
                    if self.interactive {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as i64);
                        let cur_ws_canon = fs::canonicalize(&self.workspace).unwrap_or_else(|_| self.workspace.clone());
                        let with_meta: Vec<(Session, usize, String)> = list.into_iter().map(|s| {
                            let (c, preview) = session_message_count_and_preview(&self.store, &s.id);
                            (s, c, preview)
                        }).collect();
                        let has_non_empty = with_meta.iter().any(|(_, c, _)| *c > 0);
                        let msgs_unit = self.locale.pick(["msgs", "条", "則", "件", "개", "Nachr.", "msjs", "msgs", "сообщ.", "msgs", "رسائل", "msg", "संदेश", "pesan"]);
                        let here_tag = self.locale.t("here", "本目录");
                        let empty_preview = self.locale.t("(no messages yet)", "（暂无消息）");
                        let live = crate::live_chats::list(&self.store, &crate::shared_conversation_runtime(), self.locale);
                        let mut items = vec![PickerItem::new(
                            "__new__",
                            self.locale.t("+ New Session", "+ 新建会话"),
                            self.locale.t("Start a fresh conversation", "开启一段全新对话"),
                            false,
                        ).with_preview(
                            format!("{} · {}", self.model_label(), self.workspace.display()),
                            self.locale.t("Start a new isolated conversation in the current workspace.", "在当前工作区开启一段全新的独立对话。"),
                        )];
                        items.extend(with_meta.into_iter()
                            .filter(|(s, c, _)| !has_non_empty || *c > 0 || s.id == self.session_id)
                            .map(|(s, count, preview)| {
                                let short_id: String = s.id.chars().take(8).collect();
                                let s_canon = fs::canonicalize(&s.workspace_root).unwrap_or_else(|_| PathBuf::from(&s.workspace_root));
                                let ws_tag = if s_canon == cur_ws_canon {
                                    here_tag.to_string()
                                } else {
                                    Path::new(&s.workspace_root).file_name().and_then(|n| n.to_str()).unwrap_or(&s.workspace_root).to_string()
                                };
                                let rel = format_relative_time(s.updated_at_ms, now_ms, self.locale);
                                let title = truncate_to_width(&s.title.replace('\n', " "), 40);
                                let model_str = s.model_id.as_deref().unwrap_or("-");
                                let preview_meta = format!("#{short_id} · {model_str} · {} · {rel}", s.workspace_root);
                                let preview_body = if preview.is_empty() {
                                    empty_preview.to_string()
                                } else {
                                    format!("“{preview}”")
                                };
                                PickerItem::new(
                                    s.id.clone(),
                                    format!("{short_id}  {title}"),
                                    live.get(&s.id).map_or_else(|| format!("{rel} · {count}{msgs_unit} · {ws_tag}"), |chat| format!("● {} · {ws_tag}", chat.text)),
                                    s.id == self.session_id,
                                ).with_preview(preview_meta, preview_body)
                            }));
                        let mut picker = PickerState::new(
                            PickerKind::Session,
                            self.locale.t("Sessions (Ctrl+O)", "会话列表 (Ctrl+O)").to_string(),
                            items,
                        );
                        if self.running {
                            picker.status_banner = Some(self.locale.t(
                                "Turn running: browse & copy IDs now; switch once finished.",
                                "当前任务运行中：可浏览与复制 ID，任务结束后可切换会话。",
                            ).to_string());
                        }
                        self.open_or_queue_modal(ActiveModal::Picker(picker));
                    } else {
                        let now_ms = now_ms();
                        let msgs_unit = self.locale.pick(["msgs", "条", "則", "件", "개", "Nachr.", "msjs", "msgs", "сообщ.", "msgs", "رسائل", "msg", "संदेश", "pesan"]);
                        let lines: Vec<String> = list.into_iter().take(15).map(|s| {
                        let mark = if s.id == self.session_id { "●" } else { " " };
                        let short_id: String = s.id.chars().take(8).collect();
                        let count = session_message_count(&self.store, &s.id);
                        let rel = format_relative_time(s.updated_at_ms, now_ms, self.locale);
                        let model = truncate_with_ellipsis(s.model_id.as_deref().unwrap_or("-"), 18);
                        let title = s.title.replace('\n', " ");
                        format!("{mark} {short_id}  {:<10} {:>5}  [{}]  {title}", rel, format!("{count}{msgs_unit}"), model)
                            }).collect();
                        self.push_system(lines.join("\n"));
                    }
                }
                Ok(_) => self.push_system(self.locale.t("No saved sessions to resume.", "暂无可恢复的历史会话。")),
                Err(e) => self.route_error(format!("resume error: {e}")),
            }
            return;
        }
        if arg.eq_ignore_ascii_case("latest") {
            match pick_best_resume_session(&self.store, &self.workspace, self.git_root.as_deref()) {
                Some(sess) => self.resume_session(&sess),
                None => self.route_error(self.locale.t("No saved sessions to resume.", "暂无可恢复的历史会话。")),
            }
            return;
        }
        match self.store.get_session(arg) {
            Ok(Some(sess)) => {
                if !self.store.is_user_conversation_session(&sess.id).unwrap_or(true) {
                    return self.route_error(self.locale.format_session_not_found(arg));
                }
                self.resume_session(&sess);
            }
            Ok(None) => match self.store.list_root_sessions(500) {
                Ok(list) => {
                    let matches: Vec<Session> = list.into_iter().filter(|s| s.id.starts_with(arg)).collect();
                    match matches.len() {
                        1 => self.resume_session(&matches[0]),
                        0 => self.route_error(self.locale.format_session_not_found(arg)),
                        n => self.route_error(self.locale.format_session_prefix_ambiguous(arg, n)),
                    }
                }
                Err(e) => self.route_error(format!("resume error: {e}")),
            },
            Err(e) => self.route_error(format!("resume error: {e}")),
        }
    }

    fn turn_blocker(&self) -> Option<&'static str> {
        if self.compacting.load(Ordering::SeqCst) {
            return Some(self.locale.t(
                "Context compaction is still running; wait for it to finish before sending.",
                "上下文压缩仍在进行，请等待完成后再发送。",
            ));
        }
        if self.running {
            return Some(self.locale.t(
                "A turn is already running. Use /guide <msg> to steer, /model or /thinking to switch live, or Esc/Ctrl+C to cancel.",
                "当前已有任务正在执行。可使用 /guide <消息> 实时引导、/model 或 /thinking 实时切换，或按 Esc/Ctrl+C 中断。",
            ));
        }
        None
    }

    fn sync_session_from_store(&mut self) -> bool {
        let Ok(Some(sess)) = self.store.get_session(&self.session_id) else { return false };
        let title = Some(sess.title).filter(|text| !text.trim().is_empty());
        let changed = title != self.session_title;
        self.session_title = title;
        let persisted = PathBuf::from(sess.workspace_root);
        if persisted == self.workspace || !persisted.is_dir() { return changed; }
        self.workspace = persisted.clone();
        self.ctx.workspace_root = persisted;
        self.reload_base_policy(self.permission_profile, self.cached_plan_mode);
        true
    }

    fn start_turn(&mut self, raw_prompt: String) { self.submit_turn(raw_prompt, None); }

    fn push_err_t(&mut self, en: &str, zh: &str, err: impl std::fmt::Display) {
        self.push_error(format!("{}: {err}", self.locale.t(en, zh)));
    }

    fn open_picker(&mut self, kind: PickerKind, title: impl Into<String>, items: Vec<PickerItem>) {
        let mut picker = PickerState::new(kind, title.into(), items);
        picker.clamp_selection(10);
        self.active_modal = Some(ActiveModal::Picker(picker));
    }

    fn open_command_picker(&mut self) {
        let items = slash_commands(TERMINAL).map(|command| PickerItem::new(
            command.name, crate::slash_commands::written(command, TERMINAL, self.locale), self.locale.pick(command.text), false,
        )).collect();
        self.open_picker(PickerKind::Command, self.locale.pick([
            "Commands", "命令", "命令", "コマンド", "명령어", "Befehle", "Comandos", "Commandes", "Команды", "Comandos", "الأوامر", "Comandi", "कमांड्स", "Perintah",
        ]), items);
    }

    /// Runs a command, or writes it into the editor when it needs arguments.
    fn choose_command(&mut self, name: &str) {
        let needs_arguments = find_slash_command(name, TERMINAL).is_some_and(|c| c.arguments(TERMINAL)[0].starts_with('<'));
        if needs_arguments {
            self.composer.buffer = format!("{name} ");
            self.composer.cursor = self.composer.buffer.len();
        } else { self.execute_slash_command(name, ""); }
    }

    fn flush_streaming_reasoning(&mut self) {
        if !self.streaming_reasoning.is_empty() {
            let body = std::mem::take(&mut self.streaming_reasoning);
            self.append_transcript_entry(
                TranscriptEntry { kind: TranscriptKind::Reasoning, title: "reasoning".into(), body, attribution: None },
                false,
            );
        }
    }

    fn submit_turn(&mut self, raw_prompt: String, edit: Option<(i64, i64)>) {
        self.submit_turn_inner(raw_prompt, edit, true, None);
    }

    fn submit_turn_inner(&mut self, raw_prompt: String, edit: Option<(i64, i64)>, show_user_bubble: bool, queued_id: Option<&str>) {
        if let Err(error) = crate::continuity::authorize(&self.store, &self.session_id) {
            return self.push_error(self.locale.continuity_error(error));
        }
        // Another client can have chosen another agent for this chat.
        self.load_chat_agent();
        let agent = self.agent.clone();
        let route = if let Some(agent) = &agent {
            let effort = self.live_route.as_ref().and_then(|r| r.reasoning_effort.clone());
            crate::turn_context::external_backend_route(agent.id.clone(), agent.model.clone().unwrap_or_default(), effort)
        } else {
            let Some(r) = self.route_for_send() else { return };
            r
        };
        self.sync_session_from_store();
        let turn_policy = match crate::turn_context::resolve_session_turn_policy(
            &self.store, &self.cfg, &self.session_id, None, Some(self.permission_profile), None,
        ) {
            Ok(policy) => policy,
            Err(error) => { self.push_error(error.to_string()); return; }
        };
        if agent.is_some() {
            if let Err(err) = crate::turn_context::ensure_external_agent_allowed(&turn_policy) {
                return self.push_error(err);
            }
        }
        if turn_policy.effective_permission_profile != self.permission_profile {
            self.sync_permission_profile(turn_policy.effective_permission_profile, false);
        }
        if self.network_allowed != turn_policy.network_allowed {
            self.network_allowed = turn_policy.network_allowed;
            self.ctx.network_allowed = turn_policy.network_allowed;
            self.base_policy.network_allowed = turn_policy.network_allowed;
        }
        if let Some(message) = self.turn_blocker() {
            self.push_error(message);
            return;
        }
        let selected = match self.selected_experts_for_turn(&raw_prompt) {
            Ok(selected) => selected,
            Err(error) => { self.push_error(error); return; }
        };
        let directory = match crate::turn_context::expert_blocks(&self.store, std::iter::empty(), "", true) {
            Ok(blocks) => blocks,
            Err(error) => { self.push_error(error); return; }
        };
        let rt = crate::shared_conversation_runtime();
        self.cancel.store(false, Ordering::SeqCst);
        if !rt.try_reserve_turn(&self.session_id, Arc::clone(&self.cancel)) {
            self.push_error(self.locale.queue_error("conversation_busy"));
            return;
        }
        let mut slot = TuiTurnSlot { session_id: self.session_id.clone(), cancel: Arc::clone(&self.cancel), permit: None };
        match crate::continuity::TurnPermit::reserve(&self.store, &self.session_id) {
            Ok(permit) => slot.permit = Some(permit),
            Err(error) => return self.push_error(self.locale.continuity_error(error)),
        }
        let queued = if let Some(id) = queued_id {
            if edit.is_some() { return self.push_error(self.locale.queue_error("queued_message_stale")); }
            match crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).reserve(id, &raw_prompt, &self.cancel) {
                Ok(reservation) => Some(reservation),
                Err(code) => return self.push_error(self.locale.queue_error(code)),
            }
        } else { None };
        if let Some((from, latest)) = edit {
            match crate::daemon::host_run::commit_question(&self.store, &self.session_id, Some((from, latest)), json!({"content": raw_prompt})) {
                Ok(true) => {
                    self.cancel_message_edit();
                    self.clear_transcript();
                    let mut history = self.read_tail_events(&self.session_id, 400).unwrap_or_default();
                    history.retain(|event| event.seq < from);
                    for entry in reconstruct_session_transcript(&self.store, &self.session_id, self.model_label(), &history, self.locale) {
                        self.append_transcript_entry(entry, true);
                    }
                }
                Ok(false) => {
                    self.cancel_message_edit();
                    self.push_error(self.locale.pick(["Conversation changed. Reopen the message.", "会话已更新，请重新打开要编辑的消息。", "對話已更新，請重新開啟訊息。", "会話が更新されました。メッセージを開き直してください。", "대화가 변경되었습니다. 메시지를 다시 여세요.", "Unterhaltung geändert. Nachricht erneut öffnen.", "La conversación cambió. Vuelve a abrir el mensaje.", "La conversation a changé. Rouvrez le message.", "Диалог изменился. Откройте сообщение снова.", "A conversa mudou. Reabra a mensagem.", "تغيّرت المحادثة. أعد فتح الرسالة.", "La conversazione è cambiata. Riapri il messaggio.", "बातचीत बदल गई है। संदेश फिर से खोलें।", "Percakapan berubah. Buka ulang pesan tersebut."]));
                    return;
                }
                Err(error) => { self.push_error(error.to_string()); return; }
            }
        } else if let Some(reservation) = queued {
            if let Err(code) = reservation.append(json!({"content": raw_prompt}), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE) {
                return self.push_error(self.locale.queue_error(code));
            }
        } else if let Err(err) = self.store.append_event(&self.session_id, "chat_user", json!({"content": raw_prompt}), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE) {
            self.push_error(err.to_string());
            return;
        }

        let expert_names = self.known_expert_names();
        let (inline_atts, warnings) = extract_inline_path_attachments(&self.workspace, &raw_prompt, &expert_names);
        for w in warnings { self.push_error(w); }

        let mut all_attachments = if queued_id.is_none() && show_user_bubble {
            std::mem::take(&mut self.pending_attachments)
        } else { Vec::new() };
        all_attachments.extend(inline_atts);

        let (attached_labels, mut files): (Vec<_>, Vec<_>) = all_attachments.into_iter()
            .map(|att| (att.display_name, att.file))
            .unzip();
        let input = if agent.is_some() {
            match crate::turn_attachments::TurnAttachments::in_workspace(&self.workspace, &mut files, None) {
                Ok(input) => input,
                Err(reason) => {
                    self.pending_attachments.extend(attached_labels.into_iter().zip(files)
                        .map(|(display_name, file)| PendingAttachment { display_name, file }));
                    return self.push_error(crate::reasons::explain(reason, self.locale));
                }
            }
        } else {
            crate::turn_attachments::TurnAttachments::prepare(Vec::new(), &files, Some(&route), true)
        };
        drop(files);

        let user_header = if attached_labels.is_empty() { "you".into() } else { format!("you [{}]", attached_labels.join(", ")) };
        self.pending_subagent_wakeup = false;
        if show_user_bubble {
            self.push_entry(TranscriptKind::User, user_header, raw_prompt.clone());
        }

        if let Ok(mut sid) = self.active_turn_session_id.lock() { *sid = self.session_id.clone(); }
        if let Ok(mut guard) = self.last_step_usage.lock() { *guard = None; }
        self.take_streaming_text();
        self.streaming_reasoning.clear();
        self.running = true;
        self.last_ctrl_c_while_running = None;
        self.turn_started_at = Some(Instant::now());
        self.active_tools.clear();

        let inbox = Arc::clone(&self.session_inbox);
        self.subagents.set_parent_inbox_for(&self.session_id, Arc::clone(&inbox));
        let hooks = crate::web_api::load_configured_hooks(&self.store, &self.workspace, self.suite.user_home.as_deref(), self.workspace_trusted);
        self.subagents.configure_runtime(hooks.clone(), Some(Arc::clone(&self.cancel)));

        let mut frozen_blocks = crate::config::frozen_system_blocks_with_options(&self.workspace, &self.cfg, true, false);
        frozen_blocks.extend(directory);
        if !selected.is_empty() {
            frozen_blocks.push(crate::turn_context::delegation_block(json!(selected)));
        }
        let approval_cb = self.ctx.interactive_user_input.then(|| self.build_approval_callback());
        self.subagents.set_approval_callback(approval_cb.clone());

        let mut effective_turn_policy = self.base_policy.clone();
        effective_turn_policy.network_allowed = turn_policy.network_allowed;
        effective_turn_policy.apply_saved_limits(&self.store);

        let run_cfg = AgentRunConfig {
            session_id: Some(self.session_id.clone()),
            resume: !self.first_turn,
            route,
            frozen_system_blocks: frozen_blocks,
            host_capabilities: HostCapabilities {
                interactive_user_input: self.ctx.interactive_user_input,
                network_allowed: turn_policy.network_allowed,
            },
            policy: effective_turn_policy,
            hooks,
            approval: approval_cb,
            max_steps: self.cfg.max_iterations.unwrap_or(0),
            force_tool_set: ForceToolSet::Auto,
            stream: true,
            json_schema: None,
            cancel: Arc::clone(&self.cancel),
            auto_recall_memory: turn_policy.auto_recall_memory,
            inbox: Some(inbox),
        };

        self.ctx.locale = self.locale.code();
        let mut ctx = self.ctx.clone();
        let (final_prompt, media_attachments) = input.finish(&raw_prompt, (agent.is_none() && self.registry.get("read_file").is_some()).then_some(&mut ctx));
        let rt_conv_id = self.session_id.clone();
        let run_id = nola_types::new_id();
        rt.begin_turn(&rt_conv_id, run_id.clone(), run_cfg.route.model.clone(), Arc::clone(&self.cancel));

        let expert = self.active_expert.as_ref().map(|e| (e.id.clone(), e.name.clone()));
        let questions = self.planning.user_input_callback_for_session(&rt_conv_id).filter(|_| self.ctx.interactive_user_input);

        // Every message gets the servers that are on now, also one that was added or signed in to meanwhile.
        let engine = {
            let (suite, db_path, subagents, planning) = (Arc::clone(&self.suite), self.db_path.clone(), Arc::clone(&self.subagents), Arc::clone(&self.planning));
            let (caller, cancel, session, tx) = (self.caller.clone(), Arc::clone(&self.cancel), self.session_id.clone(), self.worker_tx.clone());
            move || {
                let registry = workspace_registry(&suite, &db_path, &subagents, &planning, &session, Some(&cancel));
                let _ = tx.send(WorkerMsg::ToolsReady(Arc::clone(&registry)));
                crate::turn_context::conversation_engine(suite.store.clone(), registry, caller)
            }
        };
        if self.interactive {
            let (pin_new_model, locale) = (self.pin_new_model, self.locale);
            let tx = self.worker_tx.clone();
            let (store, workspace) = (self.store.clone(), self.workspace.clone());
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut writer = ReplyWriter::new(&store, &rt, &rt_conv_id, &run_id, &format!("{run_id}:assistant"), agent.is_none());
                    let on_event = |ev: AgentEvent| {
                        let _ = tx.send(WorkerMsg::AgentEvent(ev.clone()));
                        if let Some(ev) = writer.take(ev, &mut |_| {}) { rt.apply_event(&rt_conv_id, &ev); }
                    };
                    let res = if let Some(agent) = &agent {
                        let expert = expert.as_ref().map(|(id, name)| (id.as_str(), name.as_str()));
                        crate::turn_context::run_agent_turn_in_terminal(
                            &store, &rt_conv_id, agent, &final_prompt, &raw_prompt, &workspace, run_cfg, questions, expert, false, on_event,
                        )
                    } else {
                        engine().run_with_model_selection(&ctx, &final_prompt, media_attachments, run_cfg, None, pin_new_model, on_event)
                    };
                    finalize_runtime_turn(&store, &rt, &rt_conv_id, res, writer, locale)
                }));
                let (result, tools) = outcome.unwrap_or_else(|p| {
                    let msg = p
                        .downcast_ref::<&str>()
                        .map(|s| format!("Turn worker panicked: {s}"))
                        .or_else(|| p.downcast_ref::<String>().map(|s| format!("Turn worker panicked: {s}")))
                        .unwrap_or_else(|| "Turn worker panicked unexpectedly".into());
                    let artifact = rt.finish_turn_error(&rt_conv_id, msg.clone());
                    (Err(msg), artifact.map(|turn| turn.tool_calls).unwrap_or_default())
                });
                // The receiver can synchronously reserve the next turn.
                drop(slot);
                let _ = tx.send(WorkerMsg::TurnFinished { result, tools });
            });
        } else {
            let verbose = self.verbose_tools;
            let mut printer = reply_printer::ReplyPrinter::new();
            let shown_live = printer.shows_reply();
            let mut rows = (!verbose).then(|| reply_printer::ToolRows::new(self.locale, &self.workspace)).flatten();
            let mut writer = ReplyWriter::new(&self.store, &rt, &rt_conv_id, &run_id, &format!("{run_id}:assistant"), agent.is_none());
            let on_line_ev = |ev: AgentEvent| {
                if let Some(ev) = writer.take(ev.clone(), &mut |_| {}) { rt.apply_event(&rt_conv_id, &ev); }
                match ev {
                    AgentEvent::ReasoningDelta { delta } if verbose => {
                        let mut out = io::stdout().lock();
                        let _ = out.queue(SetAttribute(Attribute::Dim));
                        let _ = write!(out, "{delta}");
                        let _ = out.queue(SetAttribute(Attribute::NormalIntensity));
                        let _ = out.flush();
                    }
                    AgentEvent::TextDelta { delta } => {
                        if let Some(rows) = rows.as_mut() { rows.before_text(&delta); }
                        printer.push(&delta);
                    }
                    AgentEvent::ToolStarted { call_id, name, arguments, .. } if rows.is_some() => {
                        printer.finish();
                        if let Some(rows) = rows.as_mut() { rows.started(call_id, name, &arguments); }
                    }
                    AgentEvent::ToolFinished { call_id, name, is_error, summary, cancelled, .. } if rows.is_some() => {
                        printer.finish();
                        if let Some(rows) = rows.as_mut() { rows.finished(&call_id, &name, is_error, cancelled, &summary); }
                    }
                    AgentEvent::ModelRetry(notice) => eprintln!("[retry] {}", notice.display_message(self.locale.code())),
                    AgentEvent::StreamReset => { printer.reset(); eprintln!("\n{}", self.locale.t("[retrying response stream]", "[正在重试响应流]")); }
                    AgentEvent::ToolStarted { name, arguments, .. } if verbose => {
                        printer.finish();
                        let safe = PrivacyRedactor::redact_text(&serde_json::to_string(&arguments).unwrap_or_default());
                        eprintln!("\n[RUN {name}] {safe}");
                    }
                    AgentEvent::ToolFinished { name, is_error, summary, cancelled, .. } => {
                        printer.finish();
                        eprintln!("\n[{} {name}] {summary}", if cancelled { "◼" } else if is_error { "ERR" } else { "OK" });
                    }
                    _ => {}
                }
            };
            let res = if let Some(agent) = &agent {
                let expert = expert.as_ref().map(|(id, name)| (id.as_str(), name.as_str()));
                crate::turn_context::run_agent_turn_in_terminal(
                    &self.store, &rt_conv_id, agent, &final_prompt, &raw_prompt, &self.workspace, run_cfg, questions, expert, false, on_line_ev,
                )
            } else {
                engine().run_with_model_selection(&ctx, &final_prompt, media_attachments, run_cfg, None, self.pin_new_model, on_line_ev)
            };
            drop((printer, rows));
            let (result, tools) = finalize_runtime_turn(&self.store, &rt, &rt_conv_id, res, writer, self.locale);
            drop(slot);
            self.finish_turn_inner(result, tools, shown_live);
        }
    }

    fn finish_turn(&mut self, result: Result<AgentRunResult, String>, tools: Vec<ToolCallRecord>) {
        self.finish_turn_inner(result, tools, true);
    }

    fn finish_turn_inner(&mut self, result: Result<AgentRunResult, String>, tools: Vec<ToolCallRecord>, shown_live: bool) {
        self.running = false;
        let started = self.turn_started_at.take();
        // An interrupted worker may miss a finish event. Only Core can tell
        // whether a started call failed or was cancelled.
        while let Some(active) = self.active_tools.pop() {
            let record = tools.iter().find(|tool| tool.call_id == active.call_id);
            self.finish_tool(active, record.map(|tool| tool.status), record.is_some_and(|tool| tool.cancelled),
                record.map_or("", |tool| tool.summary.as_str()));
        }
        self.flush_streaming_reasoning();
        let streamed_text = self.take_streaming_text();
        let cancelled = result.as_ref().is_ok_and(|res| res.cancelled && res.stop_reason.is_none());
        let outcome = match &result {
            _ if self.cancel.load(Ordering::Acquire) => "cancelled",
            Err(_) => "failed",
            Ok(res) => {
                let visible = if streamed_text.trim().is_empty() { &res.final_text } else { &streamed_text };
                nola_engine::runtime::turn_completion_status(res.cancelled, res.stop_reason.as_deref(), visible, false)
            }
        };
        let completed = outcome == "completed";
        if let Some(started) = started {
            self.last_turn = Some(TurnSummary { seconds: started.elapsed().as_secs_f32(), tools: tools.len(), outcome });
        }

        match result {
            Ok(res) => {
                self.first_turn = false;
                // Streaming also emits a delta for non-streaming provider text.
                // ToolStarted already committed earlier segments to the transcript.
                // Replaying the aggregate on cancellation would print them twice.
                let final_body = if !streamed_text.is_empty() || (self.interactive && !tools.is_empty()) {
                    streamed_text
                } else {
                    res.final_text.clone()
                };
                if !final_body.is_empty() {
                    let model = self.model_label().to_owned();
                    let attr = self.current_reply_attribution(Some(&model));
                    self.push_attributed_entry(TranscriptKind::Assistant, model, final_body, attr, !shown_live);
                } else if res.final_text.is_empty() && !res.cancelled && res.stop_reason.is_none() {
                    self.push_system(self.locale.t(
                        "Turn ended without a final reply (a tool call was blocked or declined).",
                        "本轮未生成最终回复（工具调用被拦截或已取消）。",
                    ));
                }
                let step_usage = self.last_step_usage.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| res.usage.clone());
                let turn_usage = if res.usage.input_tokens > 0 || res.usage.cache_read_tokens > 0 { res.usage.clone() } else { step_usage.clone() };
                self.last_usage = Some(step_usage.clone());
                if turn_usage.input_tokens > 0 || turn_usage.cache_read_tokens > 0 {
                    self.last_reply_usage = Some(turn_usage.clone());
                    self.session_usage.accumulate(&turn_usage);
                }
                if res.cancelled {
                    self.push_system(self.locale.t("Turn cancelled.", "当前轮次已中断。"));
                }
                if let Some(reason) = res.stop_reason.as_deref().filter(|_| !res.cancelled) {
                    self.push_system(self.locale.reply_ending(reason));
                }
                if !self.interactive && shown_live {
                    println!();
                    if let Some(route) = &self.live_route { print_context_usage_footer(route, &step_usage, self.locale); }
                    println!();
                }
            }
            Err(e) => {
                if !streamed_text.trim().is_empty() {
                    let model = self.model_label().to_owned();
                    let attr = self.current_reply_attribution(Some(&model));
                    self.push_attributed_entry(TranscriptKind::Assistant, model, streamed_text, attr, !shown_live);
                }
                let _ = self.store.append_event(
                    &self.session_id,
                    "turn_failed",
                    json!({ "type": "turn_failed", "session_id": self.session_id, "error": e }),
                    nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
                );
                if self.store.get_session(&self.session_id).ok().flatten().is_some() {
                    self.first_turn = false;
                }
                self.push_error(e);
            }
        }
        if self.auto_follow { self.scroll_offset = 0; }
        self.sync_session_from_store();
        self.drain_next_queued_turn(completed, cancelled);
        if !self.running && !cancelled {
            self.notify_user(self.session_title.as_deref().unwrap_or(if completed { "✓" } else { "!" }));
        }
    }

    fn finish_tool(&mut self, active: ActiveToolCall, status: Option<ToolCallStatus>, cancelled: bool, summary: &str) {
        let entry = &mut self.transcript[active.row];
        let badge = active.diff_badge.as_deref().filter(|_| !cancelled);
        entry.body = finished_tool_body(self.locale, &self.workspace, &entry.title, &entry.body, summary, status, badge);
        entry.kind = TranscriptKind::Tool { status, cancelled, arguments: Some(active.arguments) };
        if let Some(cache) = self.entry_render_cache.get_mut(active.row) { *cache = None; }
    }

    fn drain_worker_messages(&mut self) -> bool {
        let mut dirty = false;
        // Tool and turn boundaries consume the complete buffer. The reveal
        // cursor only controls painting and must never hold up the worker queue.
        while let Ok(msg) = self.worker_rx.try_recv() {
            dirty = true;
            match msg {
                WorkerMsg::SideReply { ticket, result } => {
                    if let Some(ActiveModal::SideQuestion(modal)) = self.active_modal.as_mut() {
                        if modal.ticket.as_deref() == Some(ticket.as_str()) {
                            modal.asking = false;
                            modal.scroll = 0;
                            match result {
                                Ok(answer) => {
                                    modal.error = None;
                                    modal.answer = answer;
                                }
                                Err(err) if err == "cancelled" => {
                                    modal.error = None;
                                }
                                Err(err) => {
                                    modal.error = Some(err);
                                }
                            }
                        }
                    }
                }
                WorkerMsg::AgentEvent(ev) => match ev {
                    AgentEvent::ReasoningDelta { delta } => self.streaming_reasoning.push_str(&delta),
                    AgentEvent::TextDelta { delta } => {
                        if !self.streaming_reasoning.is_empty() { self.flush_streaming_reasoning(); }
                        if !self.stream_pending() { self.stream_tick = Instant::now(); }
                        self.streaming_text.push_str(&delta);
                        self.stream_arrived = Instant::now();
                    }
                    AgentEvent::ModelRetry(notice) => self.push_system(notice.display_message(self.locale.code())),
                    AgentEvent::StreamReset => {
                        self.take_streaming_text();
                        self.streaming_reasoning.clear();
                    }
                    AgentEvent::ToolStarted { call_id, name, arguments, .. } => {
                        if self.active_tools.iter().any(|active| active.call_id == call_id) { continue; }
                        self.flush_streaming_reasoning();
                        if !self.streaming_text.is_empty() {
                            let body = self.take_streaming_text();
                            let model = self.model_label().to_owned();
                            let attr = self.current_reply_attribution(Some(&model));
                            self.push_attributed_entry(TranscriptKind::Assistant, model, body, attr, false);
                        }
                        self.active_tools.push(ActiveToolCall {
                            call_id,
                            row: self.transcript.len(),
                            diff_badge: summarize_file_change_badge(&name, &arguments),
                            arguments: clip_restore_body(&PrivacyRedactor::redact_text(&arguments.to_string())),
                        });
                        // Parallel calls finish independently. Allocate in start
                        // order and update this exact row when the result arrives.
                        self.append_transcript_entry(
                            TranscriptEntry {
                                kind: TranscriptKind::RunningTool { started: Instant::now() },
                                body: summarize_tool_args(&name, &arguments),
                                title: name,
                                attribution: None,
                            },
                            false,
                        );
                    }
                    AgentEvent::ToolFinished { call_id, name, is_error, summary, cancelled, .. } => {
                        let status = Some(if is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed });
                        if let Some(i) = self.active_tools.iter().position(|c| c.call_id == call_id) {
                            let active = self.active_tools.remove(i);
                            self.finish_tool(active, status, cancelled, &summary);
                        } else {
                            let display = self.locale.tool_summary(&name, &summary);
                            self.push_entry(TranscriptKind::Tool { status, cancelled, arguments: None }, &name, display);
                        }
                        if matches!(name.as_str(), "todo_write" | "plan_write" | "plan_enter" | "plan_exit") {
                            self.cached_todos = nola_engine::planning::session_todo_items(&load_session_todos(&self.store, &self.session_id));
                            self.cached_plan_mode = is_plan_mode(&self.store, &self.session_id);
                        }
                        match name.as_str() {
                            "dispatch_external_work" | "send_external_followup" => { self.refresh_dispatched(); }
                            // The reply speaks about these results itself.
                            "await_external_work" | "merge_or_discard_work" => self.refresh_dispatched_quietly(),
                            _ => {}
                        }
                    }
                    AgentEvent::Compacted { tokens_before, tokens_after, .. } => {
                        self.push_system(self.locale.format_compacted_context(tokens_before, tokens_after));
                    }
                    _ => {}
                },
                WorkerMsg::ApprovalRequest { session_id, tool_name, target_key, summary, reason, reply } => {
                    if session_id != self.session_id { let _ = reply.send(ApprovalChoice::Deny); }
                    else { self.notify_user(&reason); self.open_or_queue_modal(ActiveModal::Approval { tool_name, target_key, summary, reason, selected: 0, scroll: 0, reply }); }
                }
                WorkerMsg::ApprovalClosed(id) => {
                    let retired = |modal: &ActiveModal| matches!(modal, ActiveModal::Approval { reply, .. } if reply.request_id == id);
                    self.pending_modals.retain(|modal| !retired(modal));
                    if self.active_modal.as_ref().is_some_and(retired) {
                        self.active_modal = None;
                        self.advance_modal_queue();
                    }
                }
                WorkerMsg::UserQuestion { session_id, id, question, options, reply } => {
                    if session_id != self.session_id { let _ = reply.send(None); }
                    else {
                        self.notify_user(&question);
                        self.open_or_queue_modal(ActiveModal::AskUser {
                            id, question, options, input: ComposerState::default(),
                            cursor_opt: 0, selected_opts: BTreeSet::new(), scroll: 0, reply,
                        });
                    }
                }
                WorkerMsg::TurnFinished { result, tools } => self.finish_turn(result, tools),
                WorkerMsg::ShellFinished { command, output, ok } => self.finish_user_shell(command, output, ok),
                WorkerMsg::ToolsReady(registry) => self.registry = registry,
                WorkerMsg::Notice { is_error, text } => if is_error { self.push_error(text) } else { self.push_system(text) },
                WorkerMsg::AssistantEntry { title, body } => self.push_entry(TranscriptKind::Assistant, title, body),
                WorkerMsg::SubagentUpdate(snap) => self.upsert_subagent_snapshot(snap),
                WorkerMsg::DispatchChanged { is_error, text } => {
                    if !text.is_empty() && !is_error { self.refresh_dispatched_quietly(); } else { self.refresh_dispatched(); }
                    if is_error { self.push_error(text); } else if !text.is_empty() { self.push_system(text); }
                }
            }
            if self.auto_follow { self.scroll_offset = 0; }
        }
        dirty
    }

    fn cancel_message_edit(&mut self) {
        if let Some((_, _, draft)) = self.editing_turn.take() {
            self.composer.buffer = draft;
            self.composer.cursor = self.composer.buffer.len();
            self.completion_hint = None;
        }
    }

    /// Runs what the user typed after `!`, with the rights of the user. The
    /// output goes along with the next message.
    fn run_user_shell(&mut self, command: String) {
        if self.user_shell.is_some() {
            return self.push_error(self.locale.pick([
                "Another command is still running. Press Esc to stop it.", "上一条命令还在运行，按 Esc 可停止。", "上一條命令還在執行，按 Esc 可停止。",
                "前のコマンドがまだ実行中です。Esc で停止できます。", "이전 명령이 아직 실행 중입니다. Esc로 중지하세요.",
                "Ein anderer Befehl läuft noch. Mit Esc stoppen.", "Otro comando sigue en ejecución. Pulsa Esc para detenerlo.",
                "Une autre commande est en cours. Échap pour l’arrêter.", "Другая команда ещё выполняется. Esc — остановить.", "Outro comando ainda está em execução. Pressione Esc para pará-lo.", "لا يزال هناك أمر آخر قيد التشغيل. اضغط Esc لإيقافه.", "Un altro comando è ancora in esecuzione. Premi Esc per interromperlo.", "एक अन्य कमांड अभी भी चल रहा है। इसे रोकने के लिए Esc दबाएँ।", "Perintah lain masih berjalan. Tekan Esc untuk menghentikannya.",
            ]));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.user_shell = Some(Arc::clone(&cancel));
        self.push_system(format!("$ {command}"));
        let mut ctx = self.ctx.clone();
        ctx.workspace_root.clone_from(&self.workspace);
        ctx.permission_profile = PermissionProfile::AllowAll;
        ctx.sandbox_mode = SandboxMode::Disabled;
        ctx.network_allowed = true;
        ctx.cancel = Some(cancel);
        let (registry, tx) = (Arc::clone(&self.registry), self.worker_tx.clone());
        thread::spawn(move || {
            let result = registry.execute("bash", &ctx, json!({"command": command, "timeout_secs": 1800}));
            let data = result.payload.to_model_value();
            let part = |key: &str| data[key].as_str().unwrap_or_default().trim_end();
            let mut output = [part("stdout"), part("stderr")].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
            if output.is_empty() && result.is_error { output = part("message").to_owned(); }
            let code = data["exit_code"].as_i64();
            if let Some(code) = code.filter(|code| *code != 0) { output = format!("{output}\n[exit {code}]").trim_start().to_owned(); }
            let _ = tx.send(WorkerMsg::ShellFinished { command, output, ok: !result.is_error && code.is_none_or(|code| code == 0) });
        });
    }

    fn finish_user_shell(&mut self, command: String, output: String, ok: bool) {
        let cancelled = self.user_shell.take().is_some_and(|flag| flag.load(Ordering::SeqCst));
        let shown = if output.is_empty() { self.locale.pick(["(no output)", "（无输出）", "（無輸出）", "（出力なし）", "(출력 없음)", "(keine Ausgabe)", "(sin salida)", "(aucune sortie)", "(нет вывода)", "(sem saída)", "(لا يوجد مخرجات)", "(nessun output)", "(कोई आउटपुट नहीं)", "(tidak ada output)"]).to_owned() } else { output.clone() };
        let (kind, title) = if ok { (TranscriptKind::System, "") } else { (TranscriptKind::Error, "!") };
        self.push_entry(kind, title, shown);
        if cancelled { return; }
        let name = format!("$ {}", truncate_with_ellipsis(command.lines().next().unwrap_or_default(), 40));
        self.pending_attachments.push(PendingAttachment {
            display_name: name,
            file: json!({"name": "command-output.txt", "text": format!("$ {command}\n{output}")}),
        });
    }

    fn load_prompt_history(&mut self) {
        if std::mem::replace(&mut self.history_loaded, true) { return; }
        if let Ok(texts) = self.store.recent_user_texts(300) { self.composer.prepend_history(texts); }
    }

    fn open_history_picker(&mut self) {
        self.load_prompt_history();
        let mut seen = std::collections::HashSet::new();
        let items: Vec<PickerItem> = self.composer.history.iter().rev().filter(|text| seen.insert(text.as_str()))
            .map(|text| PickerItem::new(text.clone(), text.replace('\n', " "), "", false)).collect();
        if items.is_empty() {
            return self.push_system(self.locale.pick([
                "No earlier messages.", "还没有历史消息。", "還沒有歷史訊息。", "過去のメッセージはありません。", "이전 메시지가 없습니다.",
                "Keine früheren Nachrichten.", "No hay mensajes anteriores.", "Aucun message précédent.", "Предыдущих сообщений нет.", "Não há mensagens anteriores.", "لا توجد رسائل سابقة.", "Nessun messaggio precedente.", "कोई पिछला संदेश नहीं है।", "Tidak ada pesan sebelumnya.",
            ]));
        }
        self.open_picker(PickerKind::History, self.locale.pick([
            "Earlier messages", "历史消息", "歷史訊息", "過去のメッセージ", "이전 메시지", "Frühere Nachrichten", "Mensajes anteriores", "Messages précédents", "Предыдущие сообщения", "Mensagens anteriores", "الرسائل السابقة", "Messaggi precedenti", "पिछले संदेश", "Pesan sebelumnya",
        ]), items);
    }

    /// Tells the terminal that Nola needs the user, when its window is in the
    /// background. `NOLA_NOTIFICATIONS=off` keeps it silent.
    fn notify_user(&self, text: &str) {
        if self.focused || !self.interactive || std::env::var("NOLA_NOTIFICATIONS").is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false")) { return; }
        let named = |key: &str, names: &[&str]| std::env::var(key).is_ok_and(|v| names.iter().any(|name| v.to_ascii_lowercase().contains(name)));
        // The other terminals would ignore the text, so they get the bell.
        let shows_text = named("TERM_PROGRAM", &["iterm", "wezterm", "ghostty", "warp"]) || named("TERM", &["kitty", "ghostty"]);
        let clean: String = strip_untrusted_terminal_escapes(text).chars().filter(|c| !c.is_control()).take(120).collect();
        let signal = if shows_text { format!("\x1b]9;Nola: {clean}\x07") } else { "\x07".to_owned() };
        let mut out = io::stdout();
        let _ = out.write_all(signal.as_bytes()).and_then(|()| out.flush());
    }

    fn execute_input(&mut self, raw: &str) {
        // What the person sends is shown, wherever they had scrolled to.
        (self.scroll_offset, self.auto_follow) = (0, true);
        match parse_user_input(raw) {
            ParsedInput::Empty => {}
            ParsedInput::LiteralPrompt(prompt) => self.start_turn(prompt),
            // A script that pipes lines into Nola means text.
            ParsedInput::Shell(_) if !self.interactive => self.start_turn(raw.trim().to_owned()),
            ParsedInput::Shell(command) => self.run_user_shell(command),
            ParsedInput::Slash { cmd, arg } => self.execute_slash_command(&cmd, &arg),
        }
    }

    /// The right way to write a command, for one that was typed wrongly.
    fn push_usage(&mut self, name: &str) {
        if let Some(command) = find_slash_command(name, TERMINAL) {
            self.push_error(crate::slash_commands::usage_text(command, TERMINAL, self.locale));
        }
    }

    fn execute_slash_command(&mut self, typed: &str, rest: &str) {
        let Some(command) = find_slash_command(typed, TERMINAL) else {
            return self.push_error(self.locale.format_unknown_slash(typed));
        };
        let cmd = command.name;
        // A piped command may arrive long after the prompt was printed.
        if !self.first_turn && !matches!(cmd, "/exit" | "/resume" | "/new") {
            if let Err(error) = crate::continuity::authorize(&self.store, &self.session_id) {
                return self.push_error(self.locale.continuity_error(error));
            }
        }
        if !command.takes_arguments(TERMINAL) && !rest.trim().is_empty() { return self.push_usage(cmd); }
        if self.running && !command.during_reply.covers(rest) {
            return self.push_error(crate::slash_commands::busy_text(self.locale));
        }
        match cmd {
            "/exit" => {
                self.stop_current_turn();
                self.clear_session_modals();
                self.should_exit = true;
            }
            "/help" if self.interactive => self.open_command_picker(),
            "/verbose" => {
                match rest.trim().to_ascii_lowercase().as_str() {
                    "" => self.verbose_tools = !self.verbose_tools,
                    "on" => self.verbose_tools = true,
                    "off" => self.verbose_tools = false,
                    _ => return self.push_usage(cmd),
                }
                let state = if self.verbose_tools { self.locale.t("expanded", "已展开") } else { self.locale.t("compact", "已折叠") };
                self.push_system(format!("{}: {state}", self.locale.t("Reasoning & tool detail display", "思考过程与工具详情显示")));
            }
            "/mouse" => self.cmd_mouse(rest),
            "/copy" => self.cmd_copy(),
            "/edit" => {
                if let Some(message) = self.turn_blocker() { return self.push_error(message); }
                let seq = if rest.is_empty() { None } else if let Ok(v) = rest.parse::<i64>() { Some(v) } else { return self.push_usage(cmd); };
                match self.store.user_turn_for_edit(&self.session_id, seq) {
                    Ok(Some((from, latest, text))) if self.interactive => {
                        let draft = std::mem::replace(&mut self.composer.buffer, text);
                        self.composer.cursor = self.composer.buffer.len();
                        self.editing_turn = Some((from, latest, draft));
                    }
                    Ok(Some((from, latest, text))) => match compose_prompt_in_editor(&text) {
                        Ok(Some(input)) => self.submit_turn(input, Some((from, latest))),
                        Ok(None) => {}
                        Err(error) => self.push_error(error),
                    },
                    Ok(None) => self.push_error(self.locale.pick(["No matching message.", "未找到对应消息。", "找不到對應訊息。", "該当するメッセージがありません。", "해당 메시지가 없습니다.", "Keine passende Nachricht.", "Mensaje no encontrado.", "Message introuvable.", "Сообщение не найдено.", "Nenhuma mensagem correspondente.", "لا توجد رسالة مطابقة.", "Nessun messaggio corrispondente.", "कोई मेल खाने वाला संदेश नहीं।", "Tidak ada pesan yang cocok."])),
                    Err(error) => self.push_error(error.to_string()),
                }
            }
            "/new" => {
                if let Some(folder) = self.before_bot.take() { self.enter_workspace(folder); }
                self.load_session_route(None);
                self.agent = None;
                self.pin_new_model = false;
                self.clear_session_modals();
                let next = new_id();
                self.switch_session_draft(&next);
                self.composer.clear();
                self.session_id = next;
                self.session_title = None;
                self.ctx.session_id = self.session_id.clone();
                self.first_turn = true;
                self.permission_profile = self.default_permission;
                self.ctx.permission_profile = self.default_permission;
                self.reload_base_policy(self.default_permission, false);
                self.last_usage = None;
                self.last_reply_usage = None;
                self.session_usage = TokenUsage::default();
                self.focused_task_id = None;
                self.clear_transcript();
                self.refresh_cached_runtime_state();
                self.push_system(format!("{} {}", self.locale.t("Started new session (cleared session grants):", "已开启新会话（已清空会话授权）："), self.session_id));
                if self.live_route.is_none() && self.agent.is_none() {
                    self.push_system(format!("/model · {}", self.model_unavailable_notice()));
                }
            }
            "/resume" => self.cmd_resume(rest),
            "/now" => { self.send_queued_now(rest.trim()); }
            "/compact" => self.cmd_compact(),
            "/model" => self.cmd_model(rest),
            "/thinking" => self.cmd_thinking(rest),
            "/lang" => self.cmd_lang(rest),
            "/permissions" => self.cmd_permissions(rest),
            "/plan" => self.cmd_plan(rest),
            "/undo" | "/redo" => {
                let is_undo = cmd == "/undo";
                let res = if is_undo { self.ctx.checkpoints.undo(&self.ctx) } else { self.ctx.checkpoints.redo(&self.ctx) };
                match res {
                    Ok((id, effects)) => {
                        let msgs = if is_undo {
                            ["Undo applied from {0} ({1} file change(s)).", "已从检查点 {0} 撤销（{1} 处文件变更）。",
                             "已從檢查點 {0} 復原（{1} 處檔案變更）。", "チェックポイント {0} から元に戻しました（{1} 件の変更）。",
                             "체크포인트 {0}에서 실행 취소됨 ({1}개 파일 변경).", "Änderungen von {0} rückgängig gemacht ({1} Dateiänderung(en)).",
                             "Deshecho desde {0} ({1} cambio(s) de archivo).", "Annulation appliquée depuis {0} ({1} modification(s)).",
                             "Отменено из {0} ({1} изм. файлов).", "Desfazer aplicado a partir de {0} ({1} alteração(ões) de arquivo).", "تم التراجع من {0} ({1} من تغييرات الملفات).", "Annullamento applicato da {0} ({1} modifica/he ai file).", "{0} से पूर्ववत लागू किया गया ({1} फ़ाइल परिवर्तन)।", "Urungkan diterapkan dari {0} ({1} perubahan file)."]
                        } else {
                            ["Redo applied from {0} ({1} file change(s)).", "已从检查点 {0} 重做（{1} 处文件变更）。",
                             "已從檢查點 {0} 重做（{1} 處檔案變更）。", "チェックポイント {0} からやり直しました（{1} 件の変更）。",
                             "체크포인트 {0}에서 다시 실행됨 ({1}개 파일 변경).", "Änderungen von {0} wiederhergestellt ({1} Dateiänderung(en)).",
                             "Rehecho desde {0} ({1} cambio(s) de archivo).", "Rétablissement appliqué depuis {0} ({1} modification(s)).",
                             "Повторено из {0} ({1} изм. файлов).", "Refazer aplicado de {0} ({1} alteração(ões) de arquivo).", "تم تطبيق الإعادة من {0} ({1} تغيير(ات) في الملفات).", "Ripetizione applicata da {0} ({1} modifica/he ai file).", "{0} से रीडू लागू किया गया ({1} फ़ाइल परिवर्तन).", "Redo diterapkan dari {0} ({1} perubahan file)."]
                        };
                        self.push_system(self.locale.fmt(msgs, &[("{0}", &id), ("{1}", &effects.len().to_string())]));
                    }
                    Err(e) => self.push_err_t(if is_undo { "undo error" } else { "redo error" }, if is_undo { "撤销失败" } else { "重做失败" }, e),
                }
            }
            "/worktree" => self.cmd_worktree(rest),
            "/tasks" => self.cmd_tasks(rest),
            "/sidebar" => self.cmd_sidebar(rest),
            "/focus" => self.cmd_focus(rest),
            "/delegate" => self.cmd_delegate(rest),
            "/experts" => self.cmd_experts(rest),
            "/stop" => self.cmd_stop(rest),
            "/goal" => self.cmd_goal(rest),
            "/sources" => self.cmd_sources(rest),
            "/mcp" => self.cmd_mcp(rest),
            "/skills" => self.cmd_skills(rest),
            "/guide" => self.cmd_guide(rest),
            "/questions" => self.cmd_questions(),
            "/btw" => self.cmd_side_question(rest),
            "/status" => self.cmd_status(),
            "/export" => self.cmd_export(rest),
            "/attach" => self.cmd_attach(rest),
            "/paste" => self.cmd_paste(),
            "/tools" => {
                let specs = self.registry.search_specs(rest);
                self.push_system(crate::slash_commands::list_style(TERMINAL, self.locale).tools(&specs));
            }
            "/rooms" => self.cmd_rooms(rest),
            _ => self.cmd_shared(cmd, rest),
        }
    }

    fn collect_model_picker_items(&mut self) -> Vec<PickerItem> {
        self.refresh_route_config();
        let (mut items, mut seen) = (self.bot_picker_items(), BTreeSet::new());
        let bots = items.len();
        let (chosen, chosen_model) = self.agent.as_ref().map(|agent| (agent.id.as_str(), agent.model.as_deref())).unzip();
        let chosen_model = chosen_model.flatten();
        let current = self.live_route.as_ref().filter(|_| chosen.is_none());
        for conn in &self.cfg.llm.connections {
            for m in &conn.models {
                if crate::model_catalog::only_makes_media(&m.id, &conn.model_capabilities(&m.id, Some(m), false)) { continue; }
                if seen.insert((conn.id.clone(), m.id.clone())) {
                    let name = self.cfg.connection_extras.get(&conn.id).and_then(|extras| extras.name.as_deref()).filter(|name| !name.trim().is_empty()).unwrap_or(&conn.id);
                    let detail = m.context_window.map_or_else(|| name.to_owned(), |ctx| format!("{name} · {}", nola_types::context_size(ctx)));
                    items.push(PickerItem::new(format!("{}:{}", conn.id, m.id), m.id.clone(), detail, current.is_some_and(|route| conn.id == route.connection_id && m.id == route.model)));
                }
            }
        }
        if let Some(route) = current {
            if !route.model.is_empty() && seen.insert((route.connection_id.clone(), route.model.clone())) {
                let value = if route.connection_id.is_empty() { route.model.clone() } else { format!("{}:{}", route.connection_id, route.model) };
                items.insert(bots, PickerItem::new(value, route.model.clone(), format!("{} · {}", route.connection_id, nola_types::context_size(route.context_window)), true));
            }
        }
        crate::execution_backends::hydrate_external_provider_env_policies(&self.store);
        let external = self.locale.pick([
            "external agent", "外部代理", "外部代理", "外部エージェント", "외부 에이전트", "externer Agent", "agente externo", "agent externe", "внешний агент", "agente externo", "وكيل خارجي", "agente esterno", "बाहरी एजेंट", "agen eksternal",
        ]);
        for backend in crate::execution_backends::inventory_with_usage(false, false) {
            let Some(bid) = backend.get("id").and_then(Value::as_str) else { continue };
            if bid == "nola" || backend.get("available").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            let display = backend.get("display_name").and_then(Value::as_str).unwrap_or(bid);
            let default_m = backend.get("default_model_id").and_then(Value::as_str).unwrap_or("");
            let models = backend.get("models").and_then(Value::as_array);
            let listed: Vec<&str> = models.into_iter().flatten().take(12)
                .filter_map(|m| m.get("id").and_then(Value::as_str).or_else(|| m.as_str()).filter(|id| !id.is_empty())).collect();
            // Without a default that we know, the agent can still decide for itself.
            if default_m.is_empty() {
                items.push(PickerItem::new(format!("ext:{bid}"), display.to_string(), external, chosen == Some(bid) && chosen_model.is_none()));
            }
            for id in listed {
                let current = chosen == Some(bid) && chosen_model.unwrap_or(default_m) == id;
                items.push(PickerItem::new(format!("ext:{bid}:{id}"), format!("{display} · {id}"), external, current));
            }
        }
        items
    }

    /// Bots stand before the models, as beside the message field of every other client.
    fn bot_picker_items(&self) -> Vec<PickerItem> {
        let current = (!self.first_turn).then(|| crate::bot_conversation::conversation_bot_record(&self.store, &self.session_id)).flatten();
        let listed = nola_modules::bots::try_list_bots_filtered(&self.store, false, None).unwrap_or_default();
        let new_chat = self.locale.choice_word("newChat");
        let mut items: Vec<PickerItem> = listed.into_iter().filter(BotRecord::in_composer).map(|bot| {
            let is_current = current.as_ref().is_some_and(|current| current.id == bot.id);
            let about = bot.description.replace('\n', " ");
            let detail = ["Bot", if is_current { "" } else { new_chat }, &truncate_to_width(about.trim(), 40)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
            PickerItem::new(format!("bot:{}", bot.id), bot.name, detail, is_current)
        }).collect();
        if current.is_some() { items.push(PickerItem::new("bot:", self.locale.choice_word("withoutBot"), new_chat, false)); }
        items
    }

    /// A Bot answers in a conversation of its own, and the unsent message goes along.
    fn choose_bot(&mut self, id: &str) {
        if self.running { return self.push_error(crate::slash_commands::busy_text(self.locale)); }
        if id.is_empty() { return self.execute_slash_command("/new", ""); }
        if !self.first_turn && crate::bot_conversation::conversation_bot_record(&self.store, &self.session_id).is_some_and(|bot| bot.id == id) { return; }
        let args = json!({"bot_id": id, "conversation_id": (!self.first_turn).then_some(&self.session_id)});
        let opened = crate::bot_conversation::choose(&self.store, &self.suite, &args)
            .and_then(|chat| self.store.get_session(chat.str_or(&["conversation_id"], "")).map_err(|e| ("storage_error", e.to_string())));
        let session = match opened {
            Ok(Some(session)) => session,
            Ok(None) => return self.route_error("conversation not found"),
            Err(error) => return self.route_error(self.locale.continuity_error(error)),
        };
        let draft = std::mem::take(&mut self.composer.buffer);
        self.composer.clear();
        self.resume_session(&session);
        if self.composer.buffer.is_empty() && !draft.starts_with('/') { self.composer.insert_str(&draft); }
    }

    fn choose_agent(&mut self, agent: Option<ChatAgent>) {
        ChatAgent::choose(&self.store, &self.session_id, agent.as_ref());
        self.agent = agent;
    }

    fn cmd_model(&mut self, arg: &str) {
        let trimmed_arg = arg.trim();
        if trimmed_arg.is_empty() {
            let items = self.collect_model_picker_items();
            if self.interactive && !items.is_empty() {
                self.open_picker(PickerKind::Model, self.locale.t("Select Model", "选择模型"), items);
                return;
            }
            let active_hdr = if let Some(agent) = &self.agent {
                self.locale.fmt([
                    "Active external agent: {0} ({1})", "当前外部代理：{0}（{1}）", "目前外部代理：{0}（{1}）", "現在の外部エージェント：{0}（{1}）", "현재 외부 에이전트: {0} ({1})",
                    "Aktiver externer Agent: {0} ({1})", "Agente externo activo: {0} ({1})", "Agent externe actif : {0} ({1})", "Текущий внешний агент: {0} ({1})", "Agente externo ativo: {0} ({1})", "الوكيل الخارجي النشط: {0} ({1})", "Agente esterno attivo: {0} ({1})", "सक्रिय बाहरी एजेंट: {0} ({1})", "Agen eksternal aktif: {0} ({1})",
                ], &[("{0}", crate::execution_backends::agent_name(&agent.id)), ("{1}", agent.model.as_deref().unwrap_or(self.locale.own_default()))])
            } else {
                self.live_route.as_ref().map_or_else(|| self.model_unavailable_notice().to_owned(), |route| format!(
                    "Active model: {}:{} ({}, ctx={}, thinking={})",
                    route.connection_id, route.model, route.protocol.as_str(),
                    nola_types::context_size(route.context_window), route.reasoning_effort.as_deref().unwrap_or("automatic")
                ))
            };
            let mut lines = vec![active_hdr];
            lines.extend(items.iter().map(|it| format!("  {} {}  ({})", if it.is_current { "*" } else { " " }, it.label, it.detail)));
            return self.push_system(lines.join("\n"));
        }

        let mut arg_parts = trimmed_arg.split_whitespace();
        let arg = arg_parts.next().unwrap_or(trimmed_arg);
        if let Some(bot) = arg.strip_prefix("bot:") { return self.choose_bot(bot); }
        if let Some(ext_spec) = arg.strip_prefix("ext:").or_else(|| {
            crate::execution_backends::is_external_backend(Some(arg)).then_some(arg)
        }) {
            let (raw_bid, ext_mid) = match ext_spec.split_once(':') {
                Some((b, m)) => (b.trim(), Some(m.trim()).filter(|s| !s.is_empty())),
                None => (ext_spec.trim(), None),
            };
            if !crate::execution_backends::is_external_backend(Some(raw_bid)) {
                return self.route_error(self.model_unavailable_notice());
            }
            let Some(bid) = nola_types::canonical_execution_backend_id(raw_bid).map(str::to_owned) else {
                return self.route_error(self.model_unavailable_notice());
            };
            crate::execution_backends::hydrate_external_provider_env_policies(&self.store);
            if crate::execution_backends::resolve_backend_binary(&bid).is_none() {
                let disp = nola_types::display_execution_backend_name(&bid);
                return self.route_error(self.locale.fmt([
                    "{0} is not installed on this computer, or Nola cannot find it.", "这台电脑没有安装 {0}，或者 Nola 找不到它。", "這台電腦沒有安裝 {0}，或者 Nola 找不到它。",
                    "{0} はこのコンピューターにインストールされていないか、Nola が見つけられません。", "이 컴퓨터에 {0}이(가) 설치되어 있지 않거나 Nola가 찾을 수 없습니다.",
                    "{0} ist auf diesem Computer nicht installiert, oder Nola findet es nicht.", "{0} no está instalado en este ordenador o Nola no lo encuentra.",
                    "{0} n'est pas installé sur cet ordinateur, ou Nola ne le trouve pas.", "{0} не установлен на этом компьютере, или Nola не может его найти.", "{0} não está instalado neste computador ou o Nola não consegue encontrá-lo.", "{0} غير مثبّت على هذا الكمبيوتر، أو يتعذر على Nola العثور عليه.", "{0} non è installato su questo computer oppure Nola non riesce a trovarlo.", "{0} इस कंप्यूटर पर इंस्टॉल नहीं है, या Nola इसे ढूंढ नहीं पा रहा है।", "{0} tidak terpasang di komputer ini, atau Nola tidak dapat menemukannya.",
                ], &[("{0}", &disp)]));
            }
            let chosen_m = ext_mid.map(ToString::to_string).or_else(|| crate::execution_backends::turn_model(&bid, None));
            self.choose_agent(Some(ChatAgent { id: bid.clone(), model: chosen_m.clone() }));
            let eff = arg_parts.next().and_then(crate::slash_commands::checked_effort).flatten()
                .or_else(|| self.live_route.as_ref().and_then(|r| r.reasoning_effort.clone()));
            if let Some(ref mut r) = self.live_route {
                r.reasoning_effort.clone_from(&eff);
            }
            self.persist_reasoning_effort_control(eff.as_deref());
            let disp = nola_types::display_execution_backend_name(&bid);
            let m_lbl = chosen_m.as_deref().unwrap_or(self.locale.own_default());
            return self.push_system(self.locale.format_switched_model(&disp, m_lbl, eff.as_deref(), self.running));
        }
        if arg.eq_ignore_ascii_case("stop") {
            match crate::model_control::local::stop_local_models_everywhere(&self.store, arg_parts.next()) {
                Ok(res) => {
                    let count = res.u64_any(&["stopped_count"]).unwrap_or(0);
                    if count == 0 {
                        self.push_system(self.locale.pick([
                            "No running local model process found.", "未发现正在运行的本地模型进程。", "未發現正在執行的本機模型進程。",
                            "実行中のローカルモデルプロセスは見つかりませんでした。", "실행 중인 로컬 모델 프로세스를 찾을 수 없습니다.",
                            "Kein laufender lokaler Modellprozess gefunden.", "No se encontró ningún proceso de modelo local en ejecución.",
                            "Aucun processus de modèle local en cours d'exécution.", "Запущенные процессы локальных моделей не найдены.", "Nenhum processo de modelo local em execução encontrado.", "لم يتم العثور على عملية نموذج محلي قيد التشغيل.", "Nessun processo di modello locale in esecuzione trovato.", "कोई चलता हुआ स्थानीय मॉडल प्रोसेस नहीं मिला।", "Tidak ditemukan proses model lokal yang sedang berjalan.",
                        ]));
                    } else {
                        let count_str = count.to_string();
                        self.push_system(self.locale.fmt([
                            "Stopped {0} local model process(es).", "已停止 {0} 个本地模型进程。", "已停止 {0} 個本機模型進程。",
                            "{0} 件のローカルモデルプロセスを停止しました。", "로컬 모델 프로세스 {0}개를 중지했습니다.", "{0} lokale(n) Modellprozess(e) gestoppt.",
                            "Se detuvieron {0} proceso(s) de modelo local.", "{0} processus de modèle local arrêté(s).", "Остановлено процессов локальных моделей: {0}.", "{0} processo(s) de modelo local interrompido(s).", "تم إيقاف {0} من عمليات النموذج المحلي.", "Arrestati {0} processi di modelli locali.", "{0} स्थानीय मॉडल प्रक्रिया(एँ) रोकी गईं।", "{0} proses model lokal dihentikan.",
                        ], &[("{0}", count_str.as_str())]));
                    }
                }
                Err(err) => self.push_error(err),
            }
            return;
        }
        let inline_effort = arg_parts.next().map(str::to_ascii_lowercase);
        self.refresh_route_config();
        let current = self.live_route.as_ref();
        let inherit = arg.eq_ignore_ascii_case("default") || arg.eq_ignore_ascii_case("clear");
        let selection = if inherit {
            None
        } else {
            // Repeating the active name must not select a different account with the same model.
            let source = current.filter(|r| r.model == arg).map(|r| r.connection_id.as_str());
            if source.is_some() {
                crate::model_control::routing::chat_route(&self.store, &self.cfg, source, Some(arg)).ok()
            } else {
                match crate::config::explicit_model(&self.store, &self.cfg, arg) {
                    Ok(Some((id, name))) => self.cfg.selected_route(Some(&id), Some(&name)).ok(),
                    Ok(None) => None,
                    Err(_) => return self.route_error(self.model_unavailable_notice()),
                }
            }
        };
        let matched = inherit || selection.is_some();
        let mut route = if matched {
            // The first turn seeds a new session. Existing rows, including Bot
            // overrides, must be edited through the shared configuration transaction.
            let new_session = self.first_turn && !self.running;
            let resolved = if new_session {
                selection.map_or_else(|| crate::conversation_model::stored_route(&self.store, &self.cfg, None), Ok)
            } else {
                let patch = match selection {
                    Some(selected) => json!({"selectedModelSource": selected.connection_id, "selectedModelId": selected.model}),
                    None => json!({"selectedModelSource": "", "selectedModelId": null}),
                };
                let (session, _) = match crate::runtime_state::configure_with_settings(
                    &self.store, &crate::shared_conversation_runtime(), &self.session_id, &patch, None,
                    Some(&mut crate::conversation_model::drop_name), None,
                ) {
                    Ok(saved) => saved,
                    Err(error) => return self.route_error(self.locale.continuity_error(error)),
                };
                crate::conversation_model::stored_route(&self.store, &self.cfg, Some(&session))
            };
            let Ok(mut next) = resolved else {
                // A committed reset can reveal an unavailable inherited Bot or default.
                self.live_route = None;
                return self.push_system(format!("/model · {}", self.model_unavailable_notice()));
            };
            if next.reasoning_effort.is_none() { next.reasoning_effort = current.and_then(|r| r.reasoning_effort.clone()); }
            next
        } else {
            // An uncatalogued name requires a valid, already selected connection.
            let Some(mut route) = current.filter(|r| !arg.contains(':') && arg != r.model).cloned() else {
                return self.route_error(self.model_unavailable_notice());
            };
            route.model = arg.to_owned();
            route
        };
        self.choose_agent(None);
        if let Some(ref eff) = inline_effort {
            if let Some(parsed_eff) = crate::slash_commands::checked_effort(eff) {
                route.reasoning_effort = parsed_eff;
            }
        }
        let eff_to_persist = route.reasoning_effort.clone();
        let msg = if matched {
            self.locale.format_switched_model(&route.connection_id, &route.model, route.reasoning_effort.as_deref(), self.running)
        } else {
            self.locale.fmt([
                "Temporarily switched session model to {0}:{1} (unrecognized model ID; default_model was not overwritten)",
                "已为当前会话临时切换模型为 {0}:{1}（未在已配置列表中，未写入默认配置）", "已為目前工作階段暫時切換模型為 {0}:{1}（未在已設定列表中，未寫入預設設定）",
                "現在のセッションのモデルを一時的に {0}:{1} に切り替えました（未登録のため既定設定は未変更）", "현재 세션 모델을 {0}:{1}(으)로 임시 전환했습니다 (미등록 모델 ID; 기본 설정 유지)",
                "Sitzungsmodell vorübergehend auf {0}:{1} umgestellt (unbekannte Modell-ID; Standard unverändert)", "Modelo de sesión cambiado temporalmente a {0}:{1} (ID no reconocido; no se sobrescribió el predeterminado)",
                "Modèle de session temporairement changé vers {0}:{1} (ID non reconnu ; modèle par défaut conservé)", "Модель сессии временно переключена на {0}:{1} (неизвестный ID; модель по умолчанию не изменена)", "Modelo da sessão alterado temporaneamente para {0}:{1} (ID de modelo não reconhecido; default_model não foi sobrescrito)", "تم تبديل نموذج الجلسة مؤقتًا إلى {0}:{1} (معرف نموذج غير معروف؛ لم تتم الكتابة فوق default_model)", "Modello di sessione cambiato temporaneamente in {0}:{1} (ID modello non riconosciuto; default_model non sovrascritto)", "सत्र मॉडल अस्थायी रूप से {0}:{1} पर बदला गया (अज्ञात मॉडल ID; default_model ओवरराइट नहीं किया गया)", "Model sesi dialihkan sementara ke {0}:{1} (ID model tidak dikenali; default_model tidak ditimpa)",
            ], &[("{0}", &route.connection_id), ("{1}", &route.model)])
        };
        crate::config::ensure_fresh_route_credentials(&self.store, &mut route);
        if self.first_turn { self.pin_new_model = !inherit; }
        self.update_route(route);
        if inline_effort.is_some() {
            self.persist_reasoning_effort_control(eff_to_persist.as_deref());
        }
        self.push_system(msg);
    }

    fn cmd_mouse(&mut self, rest: &str) {
        let next = match rest.trim().to_ascii_lowercase().as_str() {
            "" => !self.mouse_capture_enabled,
            "on" | "1" | "true" | "enable" | "enabled" => true,
            "off" | "0" | "false" | "disable" | "disabled" => false,
            _ => return self.push_error(self.locale.t("Usage: /mouse [on|off]", "用法：/mouse [on|off]")),
        };
        self.mouse_capture_enabled = next;
        self.pending_mouse_capture = Some(next);
        self.push_system(if next {
            self.locale.t("Mouse capture enabled (wheel scrolling active; run `/mouse off` for native terminal text selection).",
                "已开启鼠标捕获（支持滚轮滚动；需要终端原生选中复制时可执行 `/mouse off`）。")
        } else {
            self.locale.t("Mouse capture disabled — native terminal text selection & copy is now active. Run `/mouse on` to re-enable wheel scrolling.",
                "已关闭鼠标捕获 — 现在可直接使用终端原生拖拽选中并复制文本。执行 `/mouse on` 可恢复滚轮滚动。")
        });
    }

    fn cmd_copy(&mut self) {
        let Some(text) = self.transcript.iter().rev()
            .find(|e| matches!(e.kind, TranscriptKind::Assistant) && !e.body.trim().is_empty())
            .map(|e| e.body.clone())
            .or_else(|| (!self.streaming_text.trim().is_empty()).then(|| self.streaming_text.clone()))
        else {
            return self.push_system(self.locale.t("No assistant reply available to copy yet.", "当前暂无可复制的助手回复。"));
        };
        if self.interactive {
            let mut out = io::stdout();
            if let Err(e) = out.write_all(encode_osc52_clipboard(&text).as_bytes()).and_then(|_| out.flush()) {
                return self.push_err_t("clipboard copy failed", "复制到剪贴板失败", e);
            }
        }
        let chars = text.chars().count().to_string();
        self.push_system(self.locale.fmt([
            "Copied latest assistant reply to clipboard via OSC 52 ({0} chars).", "已通过 OSC 52 将最新助手回复复制到剪贴板（{0} 字符）。",
            "已透過 OSC 52 將最新助手回覆複製到剪貼簿（{0} 字元）。", "最新の回答を OSC 52 でクリップボードにコピーしました（{0} 文字）。",
            "OSC 52로 최신 어시스턴트 응답을 클립보드에 복사했습니다 ({0}자).", "Letzte Antwort per OSC 52 in die Zwischenablage kopiert ({0} Zeichen).",
            "Última respuesta copiada al portapapeles vía OSC 52 ({0} car.).", "Dernière réponse copiée dans le presse-papiers via OSC 52 ({0} car.).",
            "Последний ответ скопирован в буфер через OSC 52 ({0} симв.).", "Última resposta do assistente copiada para a área de transferência via OSC 52 ({0} caracteres).", "تم نسخ أحدث رد للمساعد إلى الحافظة عبر OSC 52 ({0} حرفاً).", "Ultima risposta dell'assistente copiata negli appunti tramite OSC 52 ({0} caratteri).", "OSC 52 के माध्यम से क्लिपबोर्ड पर नवीनतम सहायक उत्तर कॉपी किया गया ({0} वर्ण)।", "Balasan asisten terbaru disalin ke papan klip via OSC 52 ({0} karakter).",
        ], &[("{0}", &chars)]));
    }

    fn cycle_reasoning_effort(&mut self, forward: bool) {
        let Some(mut route) = self.live_route.clone() else { return self.push_error(self.model_unavailable_notice()); };
        let levels = effort_levels();
        let current = route.reasoning_effort.as_deref().unwrap_or("auto");
        let cur_idx = levels.iter().position(|level| *level == current).unwrap_or(0);
        let Some(next) = crate::slash_commands::checked_effort(levels[cycle_index(cur_idx, levels.len(), forward)]) else { return };
        route.reasoning_effort = next.clone();
        self.update_route(route);
        self.persist_reasoning_effort_control(next.as_deref());
    }

    fn open_thinking_picker(&mut self, for_model: Option<&str>) {
        let Some(route) = &self.live_route else { return };
        let cur = route.reasoning_effort.as_deref().unwrap_or("auto");
        let items = effort_levels().into_iter()
            .map(|level| PickerItem::new(level, self.locale.effort_label(Some(level)), level, cur.eq_ignore_ascii_case(level))).collect();
        let title = for_model.map_or_else(
            || self.locale.t("Select Reasoning Effort", "选择思考强度").to_string(),
            |m| format!("{} · {}", self.locale.t("Reasoning Effort", "选择思考强度"), truncate_with_ellipsis(m, 32)),
        );
        self.open_picker(PickerKind::Thinking, title, items);
    }

    /// A setting of this conversation and the values it can take.
    fn push_setting(&mut self, name: &str, value: &str) {
        if let Some(command) = find_slash_command(name, TERMINAL) {
            self.push_system(crate::slash_commands::setting_text(command, TERMINAL, self.locale, value));
        }
    }

    fn cmd_thinking(&mut self, arg: &str) {
        let Some(mut route) = self.live_route.clone() else { return self.push_error(self.model_unavailable_notice()); };
        if arg.is_empty() {
            if self.interactive { self.open_thinking_picker(None); return; }
            let current = self.locale.effort_label(route.reasoning_effort.as_deref());
            return self.push_setting("/thinking", current);
        }
        let Some(effort) = crate::slash_commands::checked_effort(arg.trim()) else { return self.push_usage("/thinking") };
        route.reasoning_effort = effort;
        let eff_opt = route.reasoning_effort.clone();
        self.update_route(route);
        self.persist_reasoning_effort_control(eff_opt.as_deref());
        self.push_system(self.locale.format_switched_thinking(eff_opt.as_deref(), self.running));
    }

    fn cmd_lang(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() {
            if self.interactive {
                let mut items = vec![PickerItem::new(
                    "system", self.locale.t("System Default", "跟随系统默认"),
                    self.locale.t("Follow system environment locale", "自动检测终端环境语言"), false,
                )];
                items.extend(TuiLocale::ALL.iter().map(|&loc| PickerItem::new(loc.code(), loc.native_name(), loc.code(), self.locale == loc)));
                self.open_picker(PickerKind::Language, self.locale.t("Select Language", "选择界面语言"), items);
                return;
            }
            let codes: Vec<&str> = TuiLocale::ALL.iter().map(|l| l.code()).collect();
            return self.push_system(format!("{} ({}) — {}", self.locale.native_name(), self.locale.code(), codes.join(" | ")));
        }
        let next = if arg.eq_ignore_ascii_case("system") || arg.eq_ignore_ascii_case("auto") {
            let _ = self.store.set_kv("tui_locale", &json!("system"));
            Some((TuiLocale::from_env(), true))
        } else {
            TuiLocale::parse_explicit(arg).map(|l| { let _ = self.store.set_kv("tui_locale", &json!(l.code())); (l, false) })
        };
        if let Some((loc, is_sys)) = next {
            self.locale = loc;
            self.entry_render_cache.clear();
            self.push_system(loc.format_switched_lang(loc, is_sys));
        } else {
            self.push_usage("/lang");
        }
    }

    fn scroll_transcript_up(&mut self, lines: usize) {
        if self.last_max_scroll == 0 {
            self.scroll_offset = 0;
            self.auto_follow = true;
            return;
        }
        self.auto_follow = false;
        self.scroll_offset = self.scroll_offset.saturating_add(lines).min(self.last_max_scroll);
    }

    fn scroll_transcript_down(&mut self, lines: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
        if self.scroll_offset == 0 { self.auto_follow = true; }
    }

    fn cmd_compact(&mut self) {
        let Some(route) = self.route_for_send() else { return };
        if self.compacting.swap(true, Ordering::SeqCst) {
            return self.push_system(self.locale.t("A compaction is already running in the background.", "已有压缩任务正在后台运行。"));
        }
        let (store, client, sid, locale) = (self.store.clone(), self.llm_client.clone(), self.session_id.clone(), self.locale);
        if !self.interactive {
            let (is_error, text) = compact_outcome_notice(compact_session_now(&store, client.as_ref(), Some(&route), &sid), locale);
            self.compacting.store(false, Ordering::SeqCst);
            if is_error { self.push_error(text); } else { self.push_system(text); }
            return;
        }
        self.push_system(self.locale.t(
            "⠋ Compacting context in the background… (you can keep working; the result will be reported here)",
            "⠋ 正在后台压缩上下文…（可继续操作，完成后会在此提示）",
        ));
        let (tx, flag) = (self.worker_tx.clone(), Arc::clone(&self.compacting));
        thread::spawn(move || {
            struct FlagReset(Arc<AtomicBool>);
            impl Drop for FlagReset {
                fn drop(&mut self) { self.0.store(false, Ordering::SeqCst); }
            }
            let _reset = FlagReset(flag);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                compact_outcome_notice(compact_session_now(&store, client.as_ref(), Some(&route), &sid), locale)
            }));
            let (is_error, text) = match outcome {
                Ok(pair) => pair,
                Err(_) => (true, locale.t("Context compaction panicked unexpectedly.", "上下文压缩意外中断。").to_string()),
            };
            let _ = tx.send(WorkerMsg::Notice { is_error, text });
        });
    }

    fn cmd_permissions(&mut self, rest: &str) {
        if rest.is_empty() {
            if self.interactive {
                let cur = self.permission_profile.as_canonical_str();
                let items = ["cautious", "workspace_auto", "allow_all"].into_iter().map(|mode| PickerItem::new(
                    mode, self.locale.permission_word(&format!("mode.{mode}")), "", cur == mode,
                ).with_preview("", self.locale.permission_word(&format!("modeDesc.{mode}")))).collect();
                self.open_picker(PickerKind::Permission, self.locale.permission_word("mode.label"), items);
                return;
            }
            return self.push_setting("/permissions", self.permission_profile.as_canonical_str());
        }
        match PermissionProfile::parse_strict(rest) {
            Ok(next) => self.apply_permission_profile(next, true),
            Err(_) => self.push_usage("/permissions"),
        }
    }

    fn apply_permission_profile(&mut self, next: PermissionProfile, announce: bool) {
        if let Err(error) = persist_session_profile(&self.store, &self.session_id, next) {
            self.push_error(error);
            return;
        }
        self.sync_permission_profile(next, announce);
    }

    fn sync_permission_profile(&mut self, next: PermissionProfile, announce: bool) {
        self.permission_profile = next;
        self.ctx.permission_profile = next;
        self.reload_base_policy(next, self.cached_plan_mode);
        if announce { self.push_system(self.locale.format_switched_permission(next)); }
    }

    fn cmd_plan(&mut self, rest: &str) {
        self.cmd_plan_inner(rest);
        self.configure_parent();
    }

    fn cmd_plan_inner(&mut self, rest: &str) {
        let sub = rest.trim().to_ascii_lowercase();
        match sub.as_str() {
            "" | "on" | "enable" | "off" | "disable" => {
                let next = match sub.as_str() { "" => !self.current_plan_mode(), "on" | "enable" => true, _ => false };
                match crate::runtime_state::change_plan(&self.store, &self.session_id, nola_engine::planning::PlanChange::Mode(next)).map_err(|(_, m)| m) {
                    Ok(_) => {
                        (self.base_policy.plan_mode, self.cached_plan_mode) = (next, next);
                        let msg = if sub.is_empty() {
                            format!("{}: {}", self.locale.t("Plan Mode", "计划模式"),
                                if next { self.locale.t("ON [PLAN]", "已开启 [计划]") } else { self.locale.t("OFF", "已关闭") })
                        } else if next {
                            self.locale.t("Plan Mode enabled [PLAN]. Mutating tools are gated until plan approval.", "计划模式已开启。写操作与变更工具将在计划获批前被拦截。").into()
                        } else {
                            self.locale.t("Plan Mode disabled.", "计划模式已关闭。").into()
                        };
                        self.push_system(msg);
                    }
                    Err(e) => self.push_err_t("plan error", "计划模式错误", e),
                }
            }
            "show" => {
                let mode = self.locale.pick(if self.current_plan_mode() { command_lists::ON } else { command_lists::OFF });
                let mut out = format!("{}: {mode}\n\n", self.locale.t("Plan Mode", "计划模式"));
                out.push_str(&crate::slash_commands::plan_text(&self.store, &self.session_id, self.locale));
                self.push_system(out);
            }
            "approve" => match crate::slash_commands::approve_plan(&self.store, &self.session_id, self.locale) {
                Ok(plan) => {
                    (self.base_policy.plan_mode, self.cached_plan_mode) = (false, false);
                    let (rev_s, title) = (plan["revision"].as_u64().unwrap_or(1).to_string(), plan["title"].as_str().unwrap_or("Plan"));
                    self.push_system(self.locale.fmt([
                        "Approved plan rev {0} ({1}) and exited Plan Mode.", "已批准计划 v{0}（{1}）并退出计划模式。", "已核准計畫 v{0}（{1}）並退出計畫模式。",
                        "計画 v{0}（{1}）を承認し、プランモードを終了しました。", "계획 v{0} ({1}) 승인됨 — 플랜 모드를 종료합니다.", "Plan v{0} ({1}) freigegeben und Planmodus beendet.",
                        "Plan v{0} ({1}) aprobado y Modo Plan cerrado.", "Plan v{0} ({1}) approuvé et Mode Plan quitté.", "План v{0} ({1}) утверждён, выход из режима плана.", "Plano rev {0} ({1}) aprovado e Modo de Plano encerrado.", "تمت الموافقة على مراجعة الخطة {0} ({1}) والخروج من وضع التخطيط.", "Approvata rev {0} del piano ({1}) e uscita dalla Modalità Piano.", "योजना rev {0} ({1}) स्वीकृत की गई और प्लान मोड से बाहर आ गए।", "Revisi rencana {0} ({1}) disetujui dan keluar dari Mode Rencana.",
                    ], &[("{0}", &rev_s), ("{1}", title)]));
                    if let Some(prompt) = crate::slash_commands::start_approved_plan(&self.store, &self.session_id, self.locale) {
                        if self.running { self.queue_message(prompt); } else { self.start_turn(prompt.to_owned()); }
                    }
                }
                Err(message) => self.push_error(message),
            },
            _ => {
                match crate::runtime_state::change_plan(&self.store, &self.session_id, nola_engine::planning::PlanChange::Mode(true)) {
                    Ok(_) => (self.base_policy.plan_mode, self.cached_plan_mode) = (true, true),
                    Err((_, message)) => return self.push_err_t("plan error", "计划模式错误", message),
                }
                if self.running { self.push_error(crate::slash_commands::busy_text(self.locale)) } else { self.start_turn(rest.trim().to_owned()) }
            }
        }
    }

    fn cmd_worktree(&mut self, rest: &str) {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        let sub = parts.first().copied().unwrap_or("list");
        let args = match sub {
            "list" => json!({"action": "worktree_list"}),
            "create" => {
                let Some(target) = parts.get(1) else { return self.push_usage("/worktree"); };
                match parts.get(2) {
                    Some(branch) => json!({"action": "worktree_create", "target": target, "branch": branch}),
                    None => json!({"action": "worktree_create", "target": target}),
                }
            }
            "remove" => {
                let Some(target) = parts.get(1) else { return self.push_usage("/worktree"); };
                json!({"action": "worktree_remove", "target": target})
            }
            "integrate" => {
                let Some(target) = parts.get(1) else { return self.push_usage("/worktree"); };
                json!({"action": "worktree_integrate", "target": target, "strategy": parts.get(2).copied().unwrap_or("merge")})
            }
            _ => return self.push_usage("/worktree"),
        };
        let res = self.registry.execute("git", &self.ctx, args);
        let body = extract_git_stdout(&res);
        if res.is_error { self.push_error(body); }
        else { self.push_system(if body.trim().is_empty() { res.payload.to_model_string() } else { body }); }
    }

    fn cmd_sidebar(&mut self, rest: &str) {
        self.sidebar_visible = match rest.trim().to_ascii_lowercase().as_str() {
            "on" | "show" | "open" => true,
            "off" | "hide" | "close" => false,
            _ => !self.sidebar_visible,
        };
        self.sidebar_user_dismissed = !self.sidebar_visible;
        self.refresh_cached_runtime_state();
        self.push_system(if self.sidebar_visible {
            self.locale.t("Mission Control sidebar opened (Ctrl+B to toggle, Ctrl+J/P to focus, Ctrl+X to stop).",
                "已展开右侧任务与委派边栏（Ctrl+B 开关 · Ctrl+J/P 切换焦点 · Ctrl+X 停止子任务）。")
        } else {
            self.locale.t("Mission Control sidebar hidden (Ctrl+B to reopen).", "已收起右侧任务与委派边栏（Ctrl+B 可随时重新打开）。")
        });
    }

    fn cmd_focus(&mut self, rest: &str) {
        let target = rest.trim();
        if target.is_empty() || target.eq_ignore_ascii_case("main") || target.eq_ignore_ascii_case("auto") {
            self.focused_task_id = None;
            return self.push_system(self.locale.t("Focus set to Main Session (auto-follows active subagents).", "焦点已切回主会话（自动跟随运行中的子智能体）。"));
        }
        self.refresh_cached_runtime_state();
        if let Some(found) = self.cached_subagents.iter()
            .find(|s| s.task_id == target || s.task_id.ends_with(target) || s.role.eq_ignore_ascii_case(target)).cloned()
        {
            self.focused_task_id = Some(found.task_id.clone());
            self.sidebar_visible = true;
            self.sidebar_user_dismissed = false;
            self.push_system(format!("{} @{} [{}]", self.locale.t("Focused subagent:", "已聚焦子智能体："), found.role, found.task_id));
        } else {
            self.push_error(self.locale.fmt([
                "Subagent '{0}' not found. Run `/tasks` to list tasks.", "未找到子智能体 '{0}'，输入 `/tasks` 查看当前列表。",
                "找不到子智慧體 '{0}'，輸入 `/tasks` 查看目前列表。", "サブエージェント '{0}' が見つかりません。`/tasks` で一覧を確認してください。",
                "서브에이전트 '{0}'을(를) 찾을 수 없습니다. `/tasks` 로 목록을 확인하세요.", "Subagent '{0}' nicht gefunden. `/tasks` zeigt aktive Aufgaben.",
                "Subagente '{0}' no encontrado. Usa `/tasks` para ver la lista.", "Sous-agent '{0}' introuvable. Utilisez `/tasks` pour la liste.",
                "Субагент '{0}' не найден. Введите `/tasks` для списка.", "Subagente '{0}' não encontrado. Execute `/tasks` para listar as tarefas.", "لم يتم العثور على الوكيل الفرعي '{0}'. شغّل `/tasks` لسرد المهام.", "Sottoagente '{0}' non trovato. Esegui `/tasks` per elencare le attività.", "सबएजेंट '{0}' नहीं मिला। कार्य सूची देखने के लिए `/tasks` चलाएँ।", "Subagen '{0}' tidak ditemukan. Jalankan `/tasks` untuk melihat daftar tugas.",
            ], &[("{0}", target)]));
        }
    }

    fn cmd_delegate(&mut self, rest: &str) {
        let (raw_role, prompt) = split_subcmd(rest);
        let raw_role = raw_role.trim_start_matches('@');
        if raw_role.is_empty() || prompt.is_empty() {
            return self.push_usage("/delegate");
        }
        if self.route_for_send().is_none() { return; }
        let mut args = json!({"prompt": prompt, "background": true});
        match self.resolve_expert(raw_role) {
            Ok(Some(peer)) => args["expert"] = json!(peer.id),
            Ok(None) => args["role"] = json!(raw_role),
            Err(error) => return self.push_error(error),
        }
        self.ctx.session_id = self.session_id.clone();
        self.subagents.set_approval_callback(Some(self.build_approval_callback()));
        let result = self.registry.execute("spawn_agent", &self.ctx, args);
        if result.is_error { return self.push_error(result.payload.ui_summary().to_owned()); }
        let ToolModelPayload::Structured { model_data, .. } = result.payload else { return };
        match serde_json::from_value::<SubagentTaskSnapshot>(model_data) {
            Ok(snap) => {
                self.focused_task_id = Some(snap.task_id.clone());
                self.sidebar_visible = true;
                self.sidebar_user_dismissed = false;
                self.upsert_subagent_snapshot(snap.clone());
                self.push_system(format!("↳ {} @{} [{}] · {}", self.locale.t("Delegated to", "已委派给"), snap.role, snap.task_id, truncate_to_width(prompt, 72)));
            }
            Err(e) => self.push_error(format!("delegate error: {e}")),
        }
    }

    fn open_expert_picker(&mut self) {
        let mut items = vec![PickerItem::new(
            "clear", self.locale.t("Default Assistant (Nola)", "默认主助手（Nola）"),
            self.locale.t("Clear active expert persona", "恢复默认主会话助手"), self.active_expert.is_none(),
        )];
        for (id, name, about) in self.listed_experts() {
            let chosen = self.active_expert.as_ref().is_some_and(|a| a.id == id || a.id == format!("builtin-{id}"));
            items.push(PickerItem::new(id, name, about, chosen));
        }
        self.open_picker(PickerKind::Expert, self.locale.t(
            "Select Expert Persona (/delegate <@name> <task> to spawn)",
            "选择专家角色（/delegate <@专家> <任务> 可直接委派）",
        ), items);
    }

    fn find_task_snapshot(&self, target: &str) -> Option<SubagentTaskSnapshot> {
        self.cached_subagents.iter().find(|s| s.task_id == target || s.task_id.ends_with(target)).cloned()
    }

    fn format_task_detail(&self, snap: &SubagentTaskSnapshot, full: bool) -> String {
        let step_unit = self.locale.t("steps", "步");
        let mut lines = vec![format!(
            "@{} [{}] · {} · {} {step_unit} · {}",
            snap.role, snap.task_id, self.locale.task_status_label(&snap.status),
            snap.steps, format_elapsed_ms(snap.started_at_ms, snap.ended_at_ms)
        )];
        for (en, zh, val) in [
            ("Model", "模型", snap.model.as_deref()),
            ("Worktree branch", "Worktree 分支", snap.branch.as_deref()),
            ("Prompt", "任务", snap.prompt_summary.as_deref()),
            ("Active tool", "当前工具", snap.active_tool.as_deref()),
            ("Error", "错误", snap.error.as_deref()),
        ] {
            if let Some(v) = val { lines.push(format!("  {}: {v}", self.locale.t(en, zh))); }
        }
        if !snap.output.trim().is_empty() {
            lines.push(format!("  {}:", self.locale.t("Output", "输出")));
            lines.extend(snap.output.lines().take(if full { usize::MAX } else { 24 }).map(|l| format!("    {l}")));
        }
        lines.join("\n")
    }

    fn cmd_tasks(&mut self, rest: &str) {
        self.refresh_cached_runtime_state();
        let (sub, arg) = split_subcmd(rest);
        let verb = sub.to_ascii_lowercase();
        if matches!(verb.as_str(), "read" | "wait" | "stop" | "merge" | "diff" | "continue" | "discard") && self.dispatched_command(&verb, arg, false) { return; }
        if !sub.is_empty() && arg.is_empty() && self.dispatched_command("read", sub, false) { return; }
        if sub.is_empty() && self.interactive && self.open_task_picker() { return; }
        match sub.to_ascii_lowercase().as_str() {
            "" | "list" => {}
            "merge" | "diff" | "continue" | "discard" => return self.push_usage("/tasks"),
            "read" | "wait" | "stop" if arg.is_empty() => return self.push_usage("/tasks"),
            "read" => return match self.find_task_snapshot(arg) {
                Some(snap) => self.push_system(self.format_task_detail(&snap, true)),
                None => self.push_error(self.locale.fmt([
                    "Task '{0}' not found. Run `/tasks` to list tasks.", "未找到任务 '{0}'，输入 `/tasks` 查看当前列表。",
                    "找不到任務 '{0}'，輸入 `/tasks` 查看目前列表。", "タスク '{0}' が見つかりません。`/tasks` で一覧を確認してください。",
                    "작업 '{0}'을(를) 찾을 수 없습니다. `/tasks` 로 목록을 확인하세요.", "Aufgabe '{0}' nicht gefunden. `/tasks` zeigt alle Aufgaben.",
                    "Tarea '{0}' no encontrada. Usa `/tasks` para ver la lista.", "Tâche '{0}' introuvable. Utilisez `/tasks` pour la liste.",
                    "Задача '{0}' не найдена. Введите `/tasks` для списка.", "Tarefa '{0}' não encontrada. Execute `/tasks` para listar as tarefas.", "لم يتم العثور على المهمة '{0}'. شغّل `/tasks` لسرد المهام.", "Attività '{0}' non trovata. Esegui `/tasks` per elencare le attività.", "कार्य '{0}' नहीं मिला। कार्य सूची देखने के लिए `/tasks` चलाएँ।", "Tugas '{0}' tidak ditemukan. Jalankan `/tasks` untuk melihat daftar tugas.",
                ], &[("{0}", arg)])),
            },
            "stop" => return self.cmd_stop(arg),
            "wait" => {
                let Some(snap) = self.find_task_snapshot(arg) else {
                    return self.push_error(format!("Task '{arg}' not found. Run `/tasks` to list tasks."));
                };
                if snap.status != TaskStatus::Running { return self.push_system(self.format_task_detail(&snap, true)); }
                self.push_system(format!("{} {} …", self.locale.t("Waiting for task", "正在等待任务"), snap.task_id));
                let (mgr, tx, id) = (Arc::clone(&self.subagents), self.worker_tx.clone(), snap.task_id);
                thread::spawn(move || {
                    let msg = match mgr.wait(&id, 600_000) {
                        Ok(done) => WorkerMsg::Notice { is_error: false, text: format!("Task {} finished: {:?} ({} steps)\n{}", done.task_id, done.status, done.steps, done.output) },
                        Err(e) => WorkerMsg::Notice { is_error: true, text: format!("wait error: {e}") },
                    };
                    let _ = tx.send(msg);
                });
                return;
            }
            _ => if let Some(snap) = self.find_task_snapshot(rest.trim()) { return self.push_system(self.format_task_detail(&snap, true)); },
        }

        let subs = self.cached_subagents.clone();
        let active_n = subs.iter().filter(|s| s.status == TaskStatus::Running).count();
        let mut lines = vec![self.locale.format_main_session_tasks_header(&truncate_to_width(&self.session_id, 16), active_n, subs.len())];
        if subs.is_empty() {
            lines.push(self.locale.t("  └─ (no delegated subagents yet — try /delegate @architect <task>)", "  └─（暂无委派子智能体，可尝试 /delegate @architect <任务>）").to_string());
        } else {
            let step_unit = self.locale.t("steps", "步");
            for (idx, s) in subs.iter().enumerate() {
                let branch = if idx + 1 == subs.len() { "└─" } else { "├─" };
                let icon = match s.status { TaskStatus::Running => "●", TaskStatus::Completed => "✓", TaskStatus::Failed => "✗", TaskStatus::Stopped | TaskStatus::Interrupted => "■" };
                let wt = s.branch.as_deref().map(|b| format!(" [⎇ {b}]")).unwrap_or_default();
                let step_info = s.active_tool.as_deref().map(|t| format!(" · ⚙ {t}"))
                    .or_else(|| s.last_event_summary.as_deref().map(|e| format!(" · {e}"))).unwrap_or_default();
                lines.push(format!(
                    "  {branch} {icon} @{} [{}]  {} · {} {step_unit} · {}{wt}{step_info}",
                    s.role, s.task_id, self.locale.task_status_label(&s.status), s.steps, format_elapsed_ms(s.started_at_ms, s.ended_at_ms)
                ));
            }
        }
        lines.extend(self.dispatched_list());
        let jobs = self.ctx.shell.list_jobs();
        if !jobs.is_empty() {
            lines.push(format!("{} ({}):", self.locale.t("Background shell jobs", "后台终端任务"), jobs.len()));
            for j in jobs {
                let state = if j["running"].as_bool().unwrap_or(false) { self.locale.t("running", "运行中") } else { self.locale.t("exited", "已结束") };
                lines.push(format!("  {}  [{state}]  {}", j["job_id"].as_str().unwrap_or(""), j["command"].as_str().unwrap_or("")));
            }
        }
        self.push_system(lines.join("\n"));
    }

    fn cmd_stop(&mut self, rest: &str) {
        let target = rest.trim();
        if target.is_empty() {
            if self.running {
                self.stop_current_turn();
            } else {
                self.push_system(self.locale.t(
                    "No active turn running. Usage: /stop <task_id|job_id>",
                    "当前无运行中任务。用法：/stop <task_id|job_id>",
                ));
            }
            return;
        }
        if self.dispatched_command("stop", target, false) { return; }
        if target.starts_with("job_") {
            let res = self.registry.execute("bash_control", &self.ctx, json!({"action": "stop", "job_id": target}));
            if res.is_error {
                self.push_error(res.payload.to_model_string());
            } else {
                self.push_system(self.locale.fmt(
                    [
                        "Stopped shell job {0}.", "已停止后台终端任务 {0}。", "已停止背景終端任務 {0}。",
                        "バックグラウンドジョブ {0} を停止しました。", "백그라운드 셸 작업 {0}을(를) 중지했습니다.",
                        "Shell-Job {0} gestoppt.", "Trabajo shell {0} detenido.",
                        "Tâche shell {0} arrêtée.", "Фоновая задача {0} остановлена.", "Tarefa shell {0} interrompida.", "تم إيقاف مهمة shell {0}.", "Processo shell {0} arrestato.", "शेल कार्य {0} रोका गया।", "Tugas shell {0} dihentikan.",
                    ],
                    &[("{0}", target)],
                ));
            }
            return;
        }
        match self.subagents.stop(target) {
            Ok(snap) => {
                let st = self.locale.task_status_label(&snap.status);
                let steps_s = snap.steps.to_string();
                self.push_system(self.locale.fmt(
                    [
                        "Stopped subagent {0} (status={1}, steps={2})", "已停止子智能体 {0}（状态={1}，{2} 步）",
                        "已停止子智慧體 {0}（狀態={1}，{2} 步）", "サブエージェント {0} を停止しました（状態={1}、{2} ステップ）",
                        "서브에이전트 {0} 중지됨 (상태={1}, {2}단계)", "Subagent {0} gestoppt (Status={1}, Schritte={2})",
                        "Subagente {0} detenido (estado={1}, pasos={2})", "Sous-agent {0} arrêté (état={1}, étapes={2})",
                        "Субагент {0} остановлен (статус={1}, шагов={2})", "Subagente {0} interrompido (status={1}, etapas={2})", "تم إيقاف الوكيل الفرعي {0} (الحالة={1}، الخطوات={2})", "Sottoagente {0} arrestato (stato={1}, passaggi={2})", "सबएजेंट {0} रोका गया (स्थिति={1}, चरण={2})", "Subagen {0} dihentikan (status={1}, langkah={2})",
                    ],
                    &[("{0}", &snap.task_id), ("{1}", st), ("{2}", &steps_s)],
                ));
            }
            Err(e) => self.push_err_t("stop error", "停止任务失败", e),
        }
    }

    /// `/goal <objective>` sets a goal and works on it. `run`, `pause`, `cancel`
    /// and `status` need a goal, so "run the tests and fix them" is an objective.
    fn cmd_goal(&mut self, rest: &str) {
        let rest = rest.trim();
        let (sub, body) = split_subcmd(rest);
        if rest.is_empty() || rest == "list" { return self.cmd_shared("/goal", ""); }
        if sub == "create" {
            if let Some((title, objective)) = body.split_once('|').map(|(t, o)| (t.trim(), o.trim())) {
                if title.is_empty() || objective.is_empty() { return self.push_usage("/goal"); }
                self.create_goal(title, objective);
                return;
            }
        }
        if matches!(sub, "run" | "pause" | "cancel" | "status") && !body.contains(char::is_whitespace) {
            if body.is_empty() { return self.push_usage("/goal"); }
            let goals = match self.suite.list_records::<ExtendedGoalRecord>("goal") {
                Ok(goals) => goals,
                Err(e) => return self.push_err_t("goal list error", "获取目标列表失败", e),
            };
            let mut named = goals.iter().filter(|g| g.id == body).chain(goals.iter().filter(|g| g.id != body && g.id.starts_with(body)));
            match (named.next(), named.next()) {
                (Some(goal), next) if next.is_none() || goal.id == body => return self.change_goal(sub, goal.clone()),
                (None, _) if !body.contains(|c: char| c.is_ascii_digit()) => {}
                _ => return self.push_error(self.locale.fmt(
                    ["Goal '{0}' not found.", "未找到目标 '{0}'。", "找不到目標 '{0}'。", "目標 '{0}' が見つかりません。",
                     "목표 '{0}'을(를) 찾을 수 없습니다.", "Ziel '{0}' nicht gefunden.", "Objetivo '{0}' no encontrado.",
                     "Objectif '{0}' introuvable.", "Цель '{0}' не найдена.", "Meta '{0}' não encontrada.", "لم يتم العثور على الهدف '{0}'.", "Obiettivo '{0}' non trovato.", "लक्ष्य '{0}' नहीं मिला।", "Tujuan '{0}' tidak ditemukan."], &[("{0}", body)],
                )),
            }
        }
        let title: String = rest.lines().next().unwrap_or(rest).chars().take(80).collect();
        if let Some(goal) = self.create_goal(&title, rest) { self.run_goal(goal); }
    }

    fn change_goal(&mut self, action: &str, mut goal: ExtendedGoalRecord) {
        match action {
            "run" => self.run_goal(goal),
            "status" => {
                let mut text = goal_line(&goal, self.locale);
                if goal.objective.trim() != goal.title.trim() { text.push_str(&format!("\n\n{}", goal.objective.trim())); }
                if let Some(question) = goal.needs_user_question.as_deref().filter(|q| !q.trim().is_empty()) { text.push_str(&format!("\n\n{question}")); }
                if !goal.progress_notes.is_empty() { text.push_str(&format!("\n\n• {}", goal.progress_notes.join("\n• "))); }
                self.push_system(text);
            }
            _ => {
                goal.status = if action == "pause" { GoalStatus::Paused } else { GoalStatus::Failed };
                goal.lease_until_ms = None;
                if action == "cancel" { goal.progress_notes.push("[cancelled by user in TUI]".into()); }
                goal.updated_at_ms = now_ms();
                match self.suite.upsert_record("goal", &goal.id, &goal) {
                    Ok(()) => {
                        let status = self.locale.pick(if action == "pause" { command_lists::PAUSED } else { command_lists::STOPPED });
                        self.push_system(format!("{}: {status}", goal.title));
                    }
                    Err(e) => self.push_err_t("goal status error", "更新目标失败", e),
                }
            }
        }
    }

    fn create_goal(&mut self, title: &str, objective: &str) -> Option<ExtendedGoalRecord> {
        let ts = now_ms();
        let goal = ExtendedGoalRecord {
            id: new_id(), title: title.into(), objective: objective.into(), workspace_root: self.workspace.display().to_string(),
            status: GoalStatus::Pending, progress_notes: Vec::new(), created_at_ms: ts, updated_at_ms: ts,
            lease_until_ms: None, retry_count: 0, next_retry_at_ms: None, needs_user_question: None,
            acceptance_criteria: Vec::new(), accepted: false,
        };
        if let Err(e) = self.suite.upsert_record("goal", &goal.id, &goal) {
            self.push_err_t("goal create error", "创建目标失败", e);
            return None;
        }
        let short: String = goal.id.chars().take(8).collect();
        self.push_system(self.locale.fmt(
            ["Goal set: {0} ({1})", "已设定目标：{0}（{1}）", "已設定目標：{0}（{1}）", "目標を設定しました：{0}（{1}）", "목표 설정됨: {0} ({1})",
             "Ziel gesetzt: {0} ({1})", "Objetivo fijado: {0} ({1})", "Objectif défini : {0} ({1})", "Цель поставлена: {0} ({1})", "Meta definida: {0} ({1})", "تم تعيين الهدف: {0} ({1})", "Obiettivo impostato: {0} ({1})", "लक्ष्य सेट किया गया: {0} ({1})", "Tujuan ditetapkan: {0} ({1})"],
            &[("{0}", title), ("{1}", &short)],
        ));
        Some(goal)
    }

    fn run_goal(&mut self, goal: ExtendedGoalRecord) {
        let Some(route) = self.route_for_send() else { return };
        let (suite, caller, policy) = (Arc::clone(&self.suite), Arc::clone(&self.raw_caller), self.base_policy.clone());
        let (max_steps, cancel, locale) = (self.cfg.max_iterations.unwrap_or(24), Arc::new(AtomicBool::new(false)), self.locale);
        let work = move || match GoalWorker::execute_goal_ext(&suite, caller, route, policy, &goal.id, max_steps, cancel) {
            Ok(done) => (false, goal_line(&done, locale)),
            Err(error) => (true, format!("{}: {error}", goal.title)),
        };
        self.tell_when_done(work);
    }

    fn tell(&mut self, (is_error, text): (bool, String)) {
        if is_error { self.push_error(text); } else { self.push_system(text); }
    }

    /// Work that takes a while does not hold up the terminal.
    fn tell_when_done(&mut self, work: impl FnOnce() -> (bool, String) + Send + 'static) {
        if !self.interactive { return self.tell(work()); }
        self.push_system(self.locale.pick([
            "Working on it in the background. The result will appear here.", "正在后台处理，完成后会在这里告诉你。", "正在背景處理，完成後會在這裡告訴你。",
            "バックグラウンドで作業中です。結果はここに表示されます。", "백그라운드에서 작업 중입니다. 결과는 여기에 표시됩니다.",
            "Läuft im Hintergrund. Das Ergebnis erscheint hier.", "Trabajando en segundo plano. El resultado aparecerá aquí.",
            "Travail en arrière-plan. Le résultat s'affichera ici.", "Выполняется в фоне. Результат появится здесь.", "Trabalhando nisso em segundo plano. O resultado aparecerá aqui.", "جارٍ العمل عليه في الخلفية. ستظهر النتيجة هنا.", "Elaborazione in background in corso. Il risultato apparirà qui.", "बैकग्राउंड में इस पर काम चल रहा है। परिणाम यहाँ दिखाई देगा।", "Sedang dikerjakan di latar belakang. Hasilnya akan muncul di sini.",
        ]));
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let (is_error, text) = work();
            let _ = tx.send(WorkerMsg::Notice { is_error, text });
        });
    }

    fn cmd_sources(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        match sub {
            "" | "list" => self.cmd_shared("/sources", ""),
            "enable" | "disable" => {
                if body.is_empty() { return self.push_usage("/sources"); }
                match crate::set_conversation_source(&self.store, &self.suite, &self.session_id, body, sub == "enable", self.locale) {
                    Ok(()) => self.push_system(format!("✓ {sub} {body}")),
                    Err((_, message)) => self.push_error(message),
                }
            }
            "add" => {
                let (name, rest) = split_subcmd(body);
                let (kind, location) = split_subcmd(rest);
                if location.is_empty() { return self.push_usage("/sources"); }
                let input = json!({
                    "name": name, "kind": kind, "location": location,
                    "accessPolicy": "conversationOptIn",
                });
                let (source, probe) = match crate::source_write::save_data_source(
                    &self.suite, &input, crate::source_write::SourceWrite::Create, self.locale,
                ) {
                    Ok(result) => result,
                    Err(("invalid_argument", _)) => return self.push_usage("/sources"),
                    Err((_, message)) => return self.push_error(crate::reasons::explain(&message, self.locale)),
                };
                let id = source["id"].as_str().unwrap_or_default();
                if probe["ok"] != true {
                    let detail = probe["error"].as_str().unwrap_or_default();
                    return self.push_error(format!("{name} ({id}) · {detail}"));
                }
                if let Err((_, message)) = crate::set_conversation_source(
                    &self.store, &self.suite, &self.session_id, id, true, self.locale,
                ) {
                    return self.push_error(format!("{name} ({id}) · {message}"));
                }
                self.push_system(self.locale.fmt(
                    ["Added data source {0} ({1} -> {2}). Run `/sources index {0}` to index.", "已添加数据源 {0}（{1} -> {2}）。运行 `/sources index {0}` 建立索引。",
                     "已新增資料來源 {0}（{1} -> {2}）。執行 `/sources index {0}` 建立索引。", "データソース {0} を追加しました（{1} -> {2}）。`/sources index {0}` でインデックス化できます。",
                     "데이터 소스 {0} 추가됨 ({1} -> {2}). `/sources index {0}` 로 인덱싱하세요.", "Datenquelle {0} hinzugefügt ({1} -> {2}). `/sources index {0}` zum Indexieren.",
                     "Fuente de datos {0} añadida ({1} -> {2}). Usa `/sources index {0}` para indexar.", "Source de données {0} ajoutée ({1} -> {2}). Lancez `/sources index {0}`.",
                     "Добавлен источник данных {0} ({1} -> {2}). Запустите `/sources index {0}`.", "Fonte de dados {0} ({1} -> {2}) adicionada. Execute `/sources index {0}` para indexar.", "تمت إضافة مصدر البيانات {0} ({1} -> {2}). شغّل `/sources index {0}` للفهرسة.", "Origine dati {0} ({1} -> {2}) aggiunta. Esegui `/sources index {0}` per indicizzare.", "डेटा स्रोत {0} ({1} -> {2}) जोड़ा गया। इंडेक्स करने के लिए `/sources index {0}` चलाएँ।", "Sumber data {0} ({1} -> {2}) ditambahkan. Jalankan `/sources index {0}` untuk mengindeks."],
                    &[("{0}", id), ("{1}", name), ("{2}", location)],
                ));
            }
            "index" => {
                if body.is_empty() { return self.push_usage("/sources"); }
                match index_data_source(&self.store, body) {
                    Ok(_) => {
                        let record = self.store.get_module_record::<Value>("data_source", body).ok().flatten().unwrap_or_default();
                        self.push_system(format!("{body}: {}", crate::reasons::index_report(&record["metadata"], self.locale).unwrap_or_default()));
                    }
                    Err(e) => self.push_err_t("sources index error", "索引数据源失败", e),
                }
            }
            "search" => {
                if body.is_empty() { return self.push_usage("/sources"); }
                use nola_modules::data_sources::{search_sources, searchable_sources};
                match searchable_sources(&self.store).and_then(|sources| Ok(search_sources(&self.store, &sources, body, 8, true, None)?.hits)) {
                    Ok(hits) if !hits.is_empty() => self.push_system(hits.into_iter().map(|h| {
                        format!("  [{}#{}] {}: {}", h.source_id, h.chunk_index, h.path, h.content.replace('\n', " ").chars().take(160).collect::<String>())
                    }).collect::<Vec<_>>().join("\n")),
                    Ok(_) => self.push_system(self.locale.fmt(
                        ["No document chunks matched '{0}'.", "未找到匹配 '{0}' 的文档片段。", "找不到符合 '{0}' 的文件片段。", "'{0}' に一致するドキュメントが見つかりません。",
                         "'{0}'와(과) 일치하는 문서 청크가 없습니다.", "Keine Dokumentabschnitte für '{0}' gefunden.", "No se encontraron fragmentos para '{0}'.",
                         "Aucun fragment de document ne correspond à '{0}'.", "Фрагменты документов по запросу '{0}' не найдены.", "Nenhum trecho de documento correspondeu a '{0}'.", "لم تتطابق أي مقاطع مستندات مع '{0}'.", "Nessun frammento di documento corrisponde a '{0}'.", "कोई दस्तावेज़ खंड '{0}' से मेल नहीं खाया।", "Tidak ada potongan dokumen yang cocok dengan '{0}'."],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_err_t("sources search error", "检索数据源失败", e),
                }
            }
            _ => self.push_usage("/sources"),
        }
    }

    fn cmd_mcp(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        match sub {
            "" | "list" => self.cmd_shared("/mcp", ""),
            "tools" => {
                match crate::slash_commands::list_style(TERMINAL, self.locale).mcp_tools(&self.store, &self.workspace, body) {
                    Ok(list) => self.push_system(list),
                    Err(e) => self.push_error(e.to_string()),
                }
            }
            "auth" => {
                if body.is_empty() { return self.push_usage("/mcp"); }
                let locale = self.locale;
                let fmt_auth_url = move |sid: &str, auth_url: &str| locale.fmt(
                    ["Open this URL to authorize MCP '{0}':\n{1}", "请打开以下链接以授权 MCP '{0}'：\n{1}", "請開啟以下連結以授權 MCP '{0}'：\n{1}",
                     "MCP '{0}' を認可するため次の URL を開いてください：\n{1}", "MCP '{0}' 인증을 위해 다음 URL을 여세요:\n{1}",
                     "Öffne diese URL zur Autorisierung von MCP '{0}':\n{1}", "Abre esta URL para autorizar MCP '{0}':\n{1}",
                     "Ouvrez cette URL pour autoriser MCP '{0}' :\n{1}", "Откройте эту ссылку для авторизации MCP '{0}':\n{1}", "Abra esta URL para autorizar o MCP '{0}':\n{1}", "افتح عنوان URL هذا لتخويل MCP '{0}':\n{1}", "Apri questo URL per autorizzare MCP '{0}':\n{1}", "MCP '{0}' को अधिकृत करने के लिए यह URL खोलें:\n{1}", "Buka URL ini untuk mengotorisasi MCP '{0}':\n{1}"],
                    &[("{0}", sid), ("{1}", auth_url)],
                );
                let fmt_ok = move |sid: &str| locale.fmt(
                    ["MCP OAuth succeeded for '{0}' and saved tokens to Vault.", "MCP '{0}' OAuth 授权成功，令牌已保存至凭据库。",
                     "MCP '{0}' OAuth 授權成功，權杖已儲存至金庫。", "MCP '{0}' の OAuth 認証に成功し、トークンを保存しました。",
                     "MCP '{0}' OAuth 인증 성공, 토큰이 저장되었습니다.", "MCP-OAuth für '{0}' erfolgreich; Token im Vault gespeichert.",
                     "MCP OAuth completado para '{0}'; tokens guardados.", "OAuth MCP réussi pour '{0}' ; jetons enregistrés.",
                     "MCP OAuth для '{0}' выполнен; токены сохранены.", "MCP OAuth concluído para '{0}' e tokens salvos no Vault.", "نجح MCP OAuth لـ '{0}' وتم حفظ الرموز في Vault.", "MCP OAuth riuscito per '{0}' e token salvati in Vault.", "'{0}' के लिए MCP OAuth सफल रहा और टोकन Vault में सहेजे गए।", "MCP OAuth berhasil untuk '{0}' dan token disimpan ke Vault."], &[("{0}", sid)],
                );
                let fmt_failed = move |sid: &str, why: &str| locale.fmt(
                    ["MCP OAuth failed for '{0}': {1}", "MCP '{0}' OAuth 授权失败：{1}", "MCP '{0}' OAuth 授權失敗：{1}",
                     "MCP '{0}' の OAuth 認証に失敗：{1}", "MCP '{0}' OAuth 인증 실패: {1}", "MCP-OAuth für '{0}' fehlgeschlagen: {1}",
                     "Error de MCP OAuth para '{0}': {1}", "Échec OAuth MCP pour '{0}' : {1}", "Ошибка MCP OAuth для '{0}': {1}", "Falha no MCP OAuth para '{0}': {1}", "فشل MCP OAuth لـ '{0}': {1}", "MCP OAuth non riuscito per '{0}': {1}", "'{0}' के लिए MCP OAuth विफल रहा: {1}", "MCP OAuth gagal untuk '{0}': {1}"],
                    &[("{0}", sid), ("{1}", why)],
                );
                let (store, suite, sid) = (self.store.clone(), Arc::clone(&self.suite), body.to_owned());
                let sign_in = move |show: &dyn Fn(String)| {
                    let stop = AtomicBool::new(false);
                    crate::mcp_control::sign_in(&store, &suite, &sid, &stop, |address| show(fmt_auth_url(&sid, address)))
                        .map(|()| fmt_ok(&sid)).map_err(|(_, why)| fmt_failed(&sid, &crate::reasons::explain(&why, locale)))
                };
                if self.interactive {
                    let tx = self.worker_tx.clone();
                    self.push_system(locale.fmt(
                        ["Starting MCP OAuth 2.1 flow for '{0}'...", "正在为 '{0}' 启动 MCP OAuth 2.1 授权流程...", "正在為 '{0}' 啟動 MCP OAuth 2.1 授權流程...",
                         "'{0}' の MCP OAuth 2.1 フローを開始しています...", "'{0}'의 MCP OAuth 2.1 흐름을 시작하는 중...",
                         "Starte MCP-OAuth-2.1-Flow für '{0}'...", "Iniciando flujo MCP OAuth 2.1 para '{0}'...",
                         "Démarrage du flux MCP OAuth 2.1 pour '{0}'...", "Запуск потока MCP OAuth 2.1 для '{0}'...", "Iniciando fluxo MCP OAuth 2.1 para '{0}'...", "جارٍ بدء مسار MCP OAuth 2.1 لـ '{0}'...", "Avvio del flusso MCP OAuth 2.1 per '{0}'...", "'{0}' के लिए MCP OAuth 2.1 फ़्लो शुरू किया जा रहा है...", "Memulai alur MCP OAuth 2.1 untuk '{0}'..."], &[("{0}", body)],
                    ));
                    thread::spawn(move || {
                        let result = sign_in(&|text| { let _ = tx.send(WorkerMsg::Notice { is_error: false, text }); });
                        let _ = tx.send(WorkerMsg::Notice { is_error: result.is_err(), text: result.unwrap_or_else(|why| why) });
                    });
                } else {
                    match sign_in(&|text| println!("{text}")) {
                        Ok(text) => self.push_system(text),
                        Err(text) => self.push_error(text),
                    }
                }
            }
            _ => self.push_usage("/mcp"),
        }
    }

    fn cmd_experts(&mut self, rest: &str) {
        let arg = rest.trim().trim_start_matches('@');
        if arg.is_empty() {
            if self.interactive { return self.open_expert_picker(); }
            let mut lines = vec![match &self.active_expert {
                Some(active) => format!("{}: {}", self.locale.t("Active expert", "当前专家"), active.shown),
                None => self.locale.t("Active expert: (default assistant)", "当前专家：（默认主助手）").to_string(),
            }];
            lines.extend(self.listed_experts().into_iter().map(|(id, name, about)| format!("  {name}{} — {about}", if name.contains(&id) || id.len() == 36 { String::new() } else { format!(" (@{id})") })));
            return self.push_system(lines.join("\n"));
        }
        if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
            self.active_expert = None;
            self.persist_draft_expert_control();
            return self.push_system(self.locale.t("Cleared active expert role (back to default assistant).", "已清除专家角色，恢复默认主助手。"));
        }
        match self.resolve_expert(arg) {
            Ok(Some(p)) => {
                let chosen = self.active_expert_of(p);
                self.push_system(format!("{}{}", self.locale.pick(["Expert: ", "专家：", "專家：", "エキスパート：", "전문가: ", "Experte: ", "Experto: ", "Expert : ", "Эксперт: ", "Especialista: ", "الخبير: ", "Esperto: ", "विशेषज्ञ: ", "Pakar: "]), chosen.shown));
                self.active_expert = Some(chosen);
                self.persist_draft_expert_control();
            }
            Err(error) => self.push_error(error),
            Ok(None) => self.push_error(self.locale.fmt(
                ["Expert '{0}' not found. Run `/experts` to list available experts.", "未找到专家 '{0}'，输入 `/experts` 查看可用列表。",
                 "找不到專家 '{0}'，輸入 `/experts` 查看可用列表。", "エキスパート '{0}' が見つかりません。`/experts` で一覧を確認してください。",
                 "전문가 '{0}'을(를) 찾을 수 없습니다. `/experts` 로 목록을 확인하세요.", "Experte '{0}' nicht gefunden. `/experts` listet verfügbare Experten.",
                 "Experto '{0}' no encontrado. Usa `/experts` para ver los disponibles.", "Expert '{0}' introuvable. Utilisez `/experts` pour la liste.",
                 "Эксперт '{0}' не найден. Введите `/experts` для списка.", "Especialista '{0}' não encontrado. Execute `/experts` para listar os especialistas disponíveis.", "لم يتم العثور على الخبير '{0}'. شغّل `/experts` لعرض الخبراء المتاحين.", "Esperto '{0}' non trovato. Esegui `/experts` per elencare gli esperti disponibili.", "विशेषज्ञ '{0}' नहीं मिला। उपलब्ध विशेषज्ञ देखने के लिए `/experts` चलाएं।", "Pakar '{0}' tidak ditemukan. Jalankan `/experts` untuk melihat daftar pakar yang tersedia."], &[("{0}", arg)],
            )),
        }
    }

    fn cmd_guide(&mut self, rest: &str) {
        if rest.is_empty() {
            return self.push_usage("/guide");
        }
        if self.running {
            let id = crate::shared_conversation_runtime().active_run_id(&self.session_id).unwrap_or_default();
            let receipt = crate::slash_commands::guide_run(&self.store, &self.session_id, &id, rest, self.locale);
            let output = receipt["output"].as_str().unwrap_or_default().to_string();
            if receipt["ok"] == true { self.push_system(output); } else { self.push_error(output); }
            return;
        }
        self.push_system(self.locale.t("No turn currently running — starting turn with your guidance.", "当前无运行中轮次，将直接发送该引导消息。"));
        self.start_turn(rest.to_string());
    }

    fn cmd_questions(&mut self) {
        let mut lines = Vec::new();
        let pending = self.pending_questions.lock().unwrap().clone();
        if !pending.is_empty() {
            lines.push(self.locale.pick(["Questions for you:", "待回答的提问：", "待回答的提問：", "回答待ちの質問：", "답변 대기 중인 질문:", "Offene Fragen:", "Preguntas pendientes:", "Questions en attente :", "Вопросы к вам:", "Perguntas para você:", "أسئلة لك:", "Domande per te:", "आपके लिए प्रश्न:", "Pertanyaan untuk Anda:"]).to_string());
            for q in pending {
                lines.push(format!("  [{}] {}", q.id, q.question));
                lines.extend(q.options.iter().enumerate().map(|(i, opt)| format!("    {}. {opt}", i + 1)));
            }
        }
        if let Ok(goals) = self.suite.list_records::<ExtendedGoalRecord>("goal") {
            let goal_qs: Vec<_> = goals.into_iter().filter(|g| g.is_needs_user()).collect();
            if !goal_qs.is_empty() {
                lines.push(self.locale.pick(["Goals waiting for you:", "等待你处理的目标：", "等待你處理的目標：", "対応待ちの目標：", "응답을 기다리는 목표:", "Ziele, die auf dich warten:", "Objetivos que te esperan:", "Objectifs en attente de votre réponse :", "Цели, ожидающие вас:", "Metas aguardando você:", "أهداف بانتظارك:", "Obiettivi in attesa:", "आपकी प्रतीक्षा कर रहे लक्ष्य:", "Tujuan yang menunggu Anda:"]).to_string());
                lines.extend(goal_qs.into_iter().map(|g| format!("  [goal:{}] {}: {}", g.id, g.title, g.needs_user_question.as_deref().unwrap_or(""))));
            }
        }
        if lines.is_empty() {
            self.push_system(self.locale.t("No pending user questions.", "暂无待回答的提问。"));
        } else {
            self.push_system(lines.join("\n"));
        }
    }

    /// Runs a command that Core defines for every client.
    fn cmd_shared(&mut self, cmd: &str, rest: &str) {
        let stored = matches!(self.store.get_session(&self.session_id), Ok(Some(_)));
        let result = crate::slash_commands::execute_in(
            TERMINAL, &self.store, &self.suite, stored.then_some(self.session_id.as_str()), &format!("{cmd} {rest}"), Some(self.locale.code()),
        );
        let result = match result {
            Ok(value) => value,
            Err((_, detail)) => return self.push_error(detail),
        };
        let text = |key: &str| result[key].as_str().unwrap_or_default().to_owned();
        match result["kind"].as_str() {
            Some("prompt") => self.start_turn(text("prompt")),
            Some("error") => self.push_error(text("output")),
            Some("action") if result["action"] == "open_conversation" => match self.store.get_session(&text("argument")) {
                Ok(Some(copy)) => match self.restore_session(&copy, true, true) {
                    Ok(()) => self.push_system(text("output")),
                    Err(message) => self.push_error(message),
                },
                Ok(None) => self.push_error(self.locale.format_session_not_found(&text("argument"))),
                Err(error) => self.push_error(error.to_string()),
            },
            _ => {
                if let Ok(Some(saved)) = self.store.get_session(&self.session_id) {
                    self.session_title = Some(saved.title).filter(|title| !title.trim().is_empty());
                }
                self.push_system(text("output"));
            }
        }
    }

    fn cmd_status(&mut self) {
        let (locale, route) = (self.locale, self.live_route.as_ref());
        let mut rows: Vec<(&str, String)> = vec![
            (locale.pick(["Session", "会话", "工作階段", "セッション", "세션", "Sitzung", "Sesión", "Session", "Сессия", "Sessão", "الجلسة", "Sessione", "सत्र", "Sesi"]), self.session_id.clone()),
            (locale.pick(["Model", "模型", "模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель", "Modelo", "النموذج", "Modello", "मॉडल", "Model"]),
                route.map_or_else(|| locale.unavailable_model().to_owned(), |r| format!("{} · {}", r.model, r.connection_id))),
            (locale.pick(["Thinking", "思考强度", "思考強度", "思考強度", "사고 강도", "Denktiefe", "Razonamiento", "Réflexion", "Мышление", "Raciocínio", "التفكير", "Ragionamento", "सोच", "Berpikir"]),
                route.map_or("—", |r| locale.effort_label(r.reasoning_effort.as_deref())).to_owned()),
            (locale.permission_word("mode.label"), locale.permission_label(self.permission_profile).to_owned()),
        ];
        // What is at rest is not worth a line.
        if self.current_plan_mode() {
            rows.push((locale.pick(["Plan Mode", "计划模式", "計畫模式", "プランモード", "플랜 모드", "Planmodus", "Modo Plan", "Mode Plan", "Режим плана", "Modo Plano", "وضع التخطيط", "Modalità Piano", "प्लान मोड", "Mode Rencana"]), locale.t("ON [PLAN]", "已开启 [计划]").to_owned()));
        }
        if let Some(expert) = &self.active_expert {
            rows.push((locale.pick(["Expert", "当前专家", "目前專家", "エキスパート", "전문가", "Experte", "Experto", "Expert", "Эксперт", "Especialista", "خبير", "Esperto", "विशेषज्ञ", "Pakar"]), expert.shown.clone()));
        }
        if self.active_background_count() > 0 {
            rows.push((locale.pick(["Tasks", "后台任务", "背景任務", "バックグラウンド", "백그라운드", "Aufgaben", "Tareas", "Tâches", "Задачи", "Tarefas", "المهام", "Attività", "कार्य", "Tugas"]), format!("{} · /tasks", self.active_background_count())));
        }
        let (undo, redo) = self.ctx.checkpoints.stack_depths(&self.workspace);
        if undo + redo > 0 {
            rows.push((locale.pick(["Checkpoints", "检查点", "檢查點", "チェックポイント", "체크포인트", "Prüfpunkte", "Puntos de control", "Points de contrôle", "Точки восст.", "Pontos de verificação", "نقاط التحقق", "Checkpoint", "चेकपॉइंट्स", "Titik pemeriksaan"]), format!("/undo {undo} · /redo {redo}")));
        }
        if !self.pending_attachments.is_empty() {
            rows.push((locale.pick(["Attachments", "待发送附件", "待傳送附件", "添付ファイル", "첨부파일", "Anhänge", "Adjuntos", "Pièces jointes", "Вложения", "Anexos", "المرفقات", "Allegati", "अनुलग्नक", "Lampiran"]), self.pending_attachments.len().to_string()));
        }
        if let Some((usage, route)) = self.last_usage.as_ref().zip(route) {
            let line = locale.format_context_usage_line(route, usage);
            rows.push((locale.context_word(), line.strip_prefix(locale.context_word()).unwrap_or(&line).trim().to_owned()));
        }
        rows.push((locale.pick(["Folder", "目录", "目錄", "フォルダー", "폴더", "Ordner", "Carpeta", "Dossier", "Папка", "Pasta", "مجلد", "Cartella", "फ़ोल्डर", "Folder"]), abbreviate_path_with_ellipsis(&self.workspace, usize::MAX)));
        if let Some(route) = route {
            rows.push((locale.pick(["Endpoint", "接口地址", "介面位址", "エンドポイント", "엔드포인트", "Endpunkt", "Punto de acceso", "Point d'accès", "Адрес API", "Endpoint", "نقطة النهاية", "Endpoint", "एंडपॉइंट", "Endpoint"]), route.endpoint.clone()));
        }
        rows.push((locale.pick(["Database", "数据库", "資料庫", "データベース", "데이터베이스", "Datenbank", "Base de datos", "Base de données", "База данных", "Banco de dados", "قاعدة البيانات", "Database", "डेटाबेस", "Basis data"]), abbreviate_path_with_ellipsis(&self.db_path, usize::MAX)));
        rows.push((locale.pick(["Language", "界面语言", "介面語言", "言語", "언어", "Sprache", "Idioma", "Langue", "Язык", "Idioma", "اللغة", "Lingua", "भाषा", "Bahasa"]), format!("{} ({})", locale.native_name(), locale.code())));
        let column = rows.iter().map(|(label, _)| str_display_width(label)).max().unwrap_or(0) + 2;
        let mut overview = rows.iter().map(|(label, value)| format!("{label}{}{value}", " ".repeat(column - str_display_width(label)))).collect::<Vec<_>>().join("\n");
        if let Some(rules) = crate::slash_commands::project_instruction_line(self.locale, &self.workspace, ": ") {
            overview.push('\n');
            overview.push_str(&rules);
        }
        self.push_system(overview);
    }

    fn spawn_side_question_request(&self, ticket: String, question: String, cancel: Arc<AtomicBool>) {
        let (store, session, lang, fallback_route) = (
            self.store.clone(),
            self.session_id.clone(),
            self.locale,
            self.live_route.clone(),
        );
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let result = crate::continuity::side_question_with_cancel(
                &store,
                &session,
                &question,
                Some(lang.code()),
                Some(cancel),
                fallback_route.as_ref(),
            )
            .map_err(|error| {
                if error.0 == "cancelled" {
                    "cancelled".to_string()
                } else {
                    lang.continuity_error(error)
                }
            });
            let _ = tx.send(WorkerMsg::SideReply { ticket, result });
        });
    }

    fn cmd_side_question(&mut self, rest: &str) {
        let Some(fallback_route) = self.route_for_send() else { return; };
        let trimmed = rest.trim();
        if !self.interactive {
            if trimmed.is_empty() {
                self.push_usage("/btw");
                return;
            }
            let out = crate::continuity::side_question_with_cancel(
                &self.store,
                &self.session_id,
                trimmed,
                Some(self.locale.code()),
                None,
                Some(&fallback_route),
            )
            .unwrap_or_else(|error| self.locale.continuity_error(error));
            println!("{}", sanitize_display_text(&out));
            return;
        }
        if trimmed.is_empty() {
            self.active_modal = Some(ActiveModal::SideQuestion(SideQuestionModal::empty()));
            return;
        }
        let ticket = nola_types::new_id();
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_modal = Some(ActiveModal::SideQuestion(SideQuestionModal::asking(
            ticket.clone(),
            trimmed.to_owned(),
            Arc::clone(&cancel),
        )));
        self.spawn_side_question_request(ticket, trimmed.to_owned(), cancel);
    }

    fn cmd_export(&mut self, rest: &str) {
        if rest.is_empty() {
            return self.push_error(self.locale.t("Usage: /export <output-path.txt|.md>", "用法：/export <导出路径.txt|.md>"));
        }
        let target = resolve_attachment_path(&self.workspace, rest);
        if let Err(error) = crate::continuity::authorize(&self.store, &self.session_id) {
            return self.push_error(self.locale.continuity_error(error));
        }
        if target.extension().is_some_and(|v| v.eq_ignore_ascii_case("txt")) {
            let save = || -> std::io::Result<()> {
                let dir = target.parent().unwrap_or(&self.workspace).canonicalize()?;
                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                crate::continuity::export_text(&self.store, &self.session_id, self.locale, &mut tmp)
                    .map_err(|error| std::io::Error::other(self.locale.continuity_error(error)))?;
                tmp.as_file().sync_all()?;
                tmp.persist_noclobber(&target).map_err(|e| e.error)?;
                Ok(())
            };
            return match save() {
                Ok(()) => self.push_system(format!("{} {}", self.locale.t("Exported transcript to", "已导出对话记录至"), target.display())),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.push_error(self.locale.pick([
                    "This file already exists. Choose another name.",
                    "文件已存在，请换个文件名。",
                    "檔案已存在，請換個檔名。",
                    "ファイルが既にあります。別の名前を指定してください。",
                    "파일이 이미 있습니다. 다른 이름을 지정하세요.",
                    "Diese Datei existiert bereits. Wähle einen anderen Namen.",
                    "El archivo ya existe. Elige otro nombre.",
                    "Ce fichier existe déjà. Choisissez un autre nom.",
                    "Файл уже существует. Выберите другое имя.", "Este arquivo já existe. Escolha outro nome.", "هذا الملف موجود بالفعل. اختر اسمًا آخر.", "Questo file esiste già. Scegli un altro nome.", "यह फ़ाइल पहले से मौजूद है। कोई दूसरा नाम चुनें।", "File ini sudah ada. Pilih nama lain.",
                ])),
                Err(e) => self.push_err_t("export error", "导出失败", e),
            };
        }
        let mut md = format!("# Nola Session Export ({})\n\n- Workspace: `{}`\n- Model: `{}`\n\n---\n\n",
            self.session_id, self.workspace.display(), self.model_label());
        for entry in &self.transcript {
            let role = match entry.kind {
                TranscriptKind::User => "## User",
                TranscriptKind::Assistant => "## Assistant",
                TranscriptKind::Reasoning => "### Reasoning",
                TranscriptKind::Tool { .. } | TranscriptKind::RunningTool { .. } => "### Tool",
                TranscriptKind::System => "> System",
                TranscriptKind::Error => "> Error",
            };
            if entry.title.is_empty() {
                md.push_str(&format!("{role}\n\n{}\n\n", entry.body));
            } else {
                md.push_str(&format!("{role} ({})\n\n{}\n\n", entry.title, entry.body));
            }
        }
        if let Some(parent) = target.parent() { let _ = fs::create_dir_all(parent); }
        match fs::write(&target, md) {
            Ok(()) => self.push_system(format!("{} {}", self.locale.t("Exported transcript to", "已导出对话记录至"), target.display())),
            Err(e) => self.push_err_t("export error", "导出失败", e),
        }
    }

    fn cmd_attach(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() || arg == "list" {
            if self.pending_attachments.is_empty() {
                self.push_system(self.locale.t("No pending attachments. Use `/attach <path>` or `@<path>` in a prompt.", "暂无待发送附件。可用 `/attach <路径>` 或在消息中输入 `@<路径>` 附加文件。"));
            } else {
                let lines: Vec<String> = self.pending_attachments.iter().enumerate().map(|(i, a)| format!("  {}. {}", i + 1, a.display_name)).collect();
                self.push_system(format!("{}\n{}", self.locale.t("Pending attachments:", "待发送附件："), lines.join("\n")));
            }
            return;
        }
        if arg == "clear" {
            let n = self.pending_attachments.len().to_string();
            self.pending_attachments.clear();
            return self.push_system(self.locale.fmt([
                "Cleared {0} pending attachment(s).", "已清空 {0} 个待发送附件。", "已清空 {0} 個待傳送附件。",
                "{0} 件の添付ファイルをクリアしました。", "대기 중인 첨부파일 {0}개를 비웠습니다.", "{0} ausstehende Anhänge entfernt.",
                "Se eliminaron {0} adjunto(s) pendiente(s).", "{0} pièce(s) jointe(s) effacée(s).", "Очищено вложений: {0}.", "{0} anexo(s) pendente(s) removido(s).", "تم مسح {0} مرفق(ات) معلّق(ة).", "Rimossi {0} allegati in sospeso.", "{0} लंबित अटैचमेंट हटाए गए।", "Menghapus {0} lampiran tertunda.",
            ], &[("{0}", &n)]));
        }
        match load_file_attachment(&self.workspace, arg) {
            Ok(att) => {
                let label = att.display_name.clone();
                self.pending_attachments.push(att);
                self.push_system(format!("{}: {label}", self.locale.t("Attached", "已附加")));
            }
            Err(e) => self.push_err_t("attach error", "附加文件失败", e),
        }
    }

    fn cmd_paste(&mut self) {
        match read_clipboard_payload() {
            Ok(ClipboardPayload::Image(att)) => {
                let label = att.display_name.clone();
                self.pending_attachments.push(att);
                self.push_system(format!("{}: {label}", self.locale.t("Pasted clipboard image", "已粘贴剪贴板图片")));
            }
            Ok(ClipboardPayload::Text(text)) => {
                let preview_len = text.chars().count();
                let preview_s = preview_len.to_string();
                if self.interactive && !text.contains('\n') && preview_len <= 400 {
                    self.composer.insert_str(&text);
                    self.push_system(self.locale.fmt([
                        "Pasted {0} chars into composer.", "已向输入框粘贴 {0} 字。", "已向輸入框貼上 {0} 字。",
                        "入力欄に {0} 文字を貼り付けました。", "입력창에 {0}자를 붙여넣었습니다.", "{0} Zeichen in die Eingabe eingefügt.",
                        "Se pegaron {0} caracteres en el editor.", "{0} caractères collés dans la saisie.", "Вставлено {0} симв. в поле ввода.", "{0} caracteres colados no editor.", "تم لصق {0} حرف في المحرر.", "Incollati {0} caratteri nel compositore.", "कंपोज़र में {0} वर्ण पेस्ट किए गए।", "Menempel {0} karakter ke komposer.",
                    ], &[("{0}", &preview_s)]));
                } else {
                    self.pending_attachments.push(PendingAttachment {
                        display_name: format!("clipboard.txt ({preview_len} chars)"),
                        file: json!({
                            "name": "clipboard.txt",
                            "text": text.chars().take(binary_docs::MAX_DOCUMENT_CHARS).collect::<String>(),
                        }),
                    });
                    self.push_system(self.locale.fmt([
                        "Attached pasted clipboard text ({0} chars) to next prompt.", "已将剪贴板文本（{0} 字）作为下条消息附件。", "已將剪貼簿文字（{0} 字）作為下則訊息附件。",
                        "クリップボードのテキスト（{0} 文字）を次の送信に添付しました。", "클립보드 텍스트({0}자)를 다음 메시지에 첨부했습니다.", "Zwischenablage-Text ({0} Zeichen) an nächste Nachricht angehängt.",
                        "Texto del portapapeles ({0} car.) adjuntado al próximo mensaje.", "Texte du presse-papiers ({0} car.) joint au prochain message.", "Текст из буфера ({0} симв.) прикреплён к следующему сообщению.", "Texto colado da área de transferência ({0} caracteres) anexado ao próximo prompt.", "تم إرفاق النص الملصق من الحافظة ({0} حرفًا) بالمطالبة التالية.", "Testo incollato dagli appunti ({0} caratteri) allegato al prossimo prompt.", "क्लिपबोर्ड से चिपकाया गया टेक्स्ट ({0} अक्षर) अगले प्रॉम्प्ट में संलग्न किया गया।", "Teks papan klip yang ditempel ({0} karakter) dilampirkan ke prompt berikutnya.",
                    ], &[("{0}", &preview_s)]));
                }
            }
            Err(e) => self.push_err_t("paste error", "粘贴失败", e),
        }
    }

    fn cmd_rooms(&mut self, rest: &str) {
        if rest.is_empty() || rest == "list" { return self.cmd_shared("/rooms", ""); }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let (room_id, tail) = (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("").trim());
        if room_id.is_empty() || tail.is_empty() { return self.push_usage("/rooms"); }
        let (recipient, message) = if let Some(after_at) = tail.strip_prefix('@') {
            let mut rparts = after_at.splitn(2, char::is_whitespace);
            let (rec, msg) = (rparts.next().unwrap_or("").trim(), rparts.next().unwrap_or("").trim());
            if rec.is_empty() || msg.is_empty() { return self.push_usage("/rooms"); }
            (Some(rec), msg)
        } else {
            (None, tail)
        };
        let Some(route) = self.route_for_send() else { return };
        if self.interactive {
            let (suite, caller, policy, tx) = (Arc::clone(&self.suite), Arc::clone(&self.raw_caller), self.base_policy.clone(), self.worker_tx.clone());
            let (rid, msg, rec) = (room_id.to_string(), message.to_string(), recipient.map(ToString::to_string));
            self.push_system(self.locale.fmt([
                "Message sent to room {0}. The replies will appear here.", "已发送到房间 {0}，回复会显示在这里。", "已傳送到房間 {0}，回覆會顯示在這裡。",
                "ルーム {0} に送信しました。返信はここに表示されます。", "방 {0}에 보냈습니다. 답변은 여기에 표시됩니다.", "An Raum {0} gesendet. Die Antworten erscheinen hier.",
                "Mensaje enviado a la sala {0}. Las respuestas aparecerán aquí.", "Message envoyé au salon {0}. Les réponses s'afficheront ici.", "Сообщение отправлено в комнату {0}. Ответы появятся здесь.", "Mensagem enviada para a sala {0}. As respostas aparecerão aqui.", "تم إرسال الرسالة إلى الغرفة {0}. ستظهر الردود هنا.", "Messaggio inviato alla stanza {0}. Le risposte appariranno qui.", "संदेश रूम {0} में भेजा गया। उत्तर यहाँ दिखाई देंगे।", "Pesan dikirim ke ruang {0}. Balasan akan muncul di sini.",
            ], &[("{0}", room_id)]));
            thread::spawn(move || match RoomRuntime::send_message_to(&suite, caller, route, policy, &rid, &msg, rec.as_deref()) {
                Ok(replies) => for r in replies {
                    let _ = tx.send(WorkerMsg::AssistantEntry {
                        title: format!("room:{}", r["expert_name"].as_str().unwrap_or("Expert")),
                        body: r["content"].as_str().unwrap_or("").to_string(),
                    });
                },
                Err(e) => { let _ = tx.send(WorkerMsg::Notice { is_error: true, text: format!("room error: {e}") }); }
            });
        } else {
            match RoomRuntime::send_message_to(&self.suite, Arc::clone(&self.raw_caller), route, self.base_policy.clone(), room_id, message, recipient) {
                Ok(replies) => for r in replies {
                    self.push_entry(TranscriptKind::Assistant, format!("room:{}", r["expert_name"].as_str().unwrap_or("Expert")), r["content"].as_str().unwrap_or(""));
                },
                Err(e) => self.push_error(format!("room error: {e}")),
            }
        }
    }

    // ========================================================================
    // Fullscreen Viewport Rendering & Input Handling
    // ========================================================================

    fn slash_menu_candidates(&self) -> Vec<&'static SlashCommand> {
        if self.active_modal.is_some() || self.slash_menu_dismissed { return Vec::new(); }
        let buf = self.composer.buffer.as_str();
        if !buf.starts_with('/') || buf.starts_with("//") || buf.contains(char::is_whitespace) { return Vec::new(); }
        let lower = buf.to_ascii_lowercase();
        // A command that another name opens comes after those that match by name.
        let (mut named, renamed): (Vec<_>, Vec<_>) = slash_commands(TERMINAL).filter(|c| c.starts_with(&lower)).partition(|c| c.name.starts_with(&lower));
        named.extend(renamed);
        named
    }

    fn build_slash_menu_lines(&self, cols: usize, max_rows: usize) -> Vec<String> {
        let candidates = self.slash_menu_candidates();
        if candidates.is_empty() { return Vec::new(); }
        let (max_visible, total) = (max_rows.saturating_sub(2).clamp(1, 7), candidates.len());
        let selected = self.slash_menu_selected.min(total - 1);
        let scroll = selected.saturating_sub(max_visible.saturating_sub(1));
        let end = (scroll + max_visible).min(total);
        let inner_w = sheet_width(cols);
        let cmd_col_w = if inner_w < 54 { 14usize } else { 18usize };
        let typed_lower = self.composer.buffer.to_ascii_lowercase();
        let rows: Vec<String> = candidates[scroll..end].iter().enumerate().map(|(offset, cmd)| {
            let alias_tag = (!cmd.name.starts_with(&typed_lower))
                .then(|| cmd.aliases.iter().find(|a| a.starts_with(&typed_lower)).copied())
                .flatten();
            let raw_name = match alias_tag {
                Some(alias) => format!("{} ({alias})", cmd.name),
                None => cmd.name.to_string(),
            };
            let name_w = str_display_width(&raw_name);
            let pad = cmd_col_w.saturating_sub(name_w).max(1);
            let clipped = truncate_with_ellipsis(self.locale.pick(cmd.text), inner_w.saturating_sub(2 + name_w + pad));
            let label = format!("{raw_name}{}", " ".repeat(pad));
            render_selectable_row(scroll + offset == selected, "\x1b[48;5;237m", "\x1b[38;5;110m› ", "  ", &label, &clipped, "\x1b[38;5;250m", "\x1b[38;5;245m", inner_w)
        }).collect();
        let hint = self.locale.t("↑↓ Select · Tab Complete · Enter Run · Esc Dismiss", "↑↓ 选择 · Tab 补全 · Enter 执行 · Esc 收起");
        render_sheet("\x1b[38;5;238m", "\x1b[1;38;5;110m", &self.composer.buffer, &format!("{}/{total}", selected + 1), &rows, hint, cols)
    }

    fn render_welcome_lines(&self, width: usize) -> Vec<String> {
        let content_w = width.saturating_sub(6).max(24);
        let branch_txt = self.git_branch.as_deref().map(|b| format!(" · {b}")).unwrap_or_default();
        let mut lines = vec![String::new(), format!("\x1b[38;5;250m{}\x1b[38;5;245m{branch_txt}\x1b[0m", abbreviate_path_with_ellipsis(&self.workspace, content_w.saturating_sub(14).max(16)))];
        if let Some(root) = self.git_root.as_ref().filter(|r| *r != &self.workspace) {
            lines.push(format!("\x1b[38;5;215m{}\x1b[0m \x1b[38;5;245m{}\x1b[0m",
                self.locale.t("git root", "仓库根"), abbreviate_path_with_ellipsis(root, content_w.saturating_sub(20).max(16))));
        }
        if self.live_route.is_none() && self.agent.is_none() && self.cfg.llm.connections.is_empty() {
            lines.push(String::new());
            for guide_line in self.locale.first_run_model_setup_guide().lines() {
                lines.push(format!("\x1b[38;5;215m│\x1b[0m \x1b[38;5;252m{}\x1b[0m", truncate_with_ellipsis(guide_line, content_w.saturating_sub(4))));
            }
        }
        lines.push(String::new());
        lines.extend(self.locale.format_welcome_shortcuts(content_w >= 54));
        lines
    }

    fn render_single_entry(entry: &TranscriptEntry, width: usize, verbose_tools: bool, locale: TuiLocale, spinner: &str) -> Vec<String> {
        let mut out = Vec::new();
        let safe_title = strip_untrusted_terminal_escapes(&entry.title);
        let safe_body = strip_untrusted_terminal_escapes(&entry.body);
        match entry.kind {
            TranscriptKind::User => { out.extend(render_user_tinted_lines(&safe_body, width)); out.push(String::new()); }
            TranscriptKind::Assistant => {
                let uses_expert_bar = entry.attribution.as_ref().is_some_and(|attr| matches!(
                    attr.kind,
                    nola_types::ReplyAttributionKind::Expert | nola_types::ReplyAttributionKind::ExpertViaExternal
                ));
                if uses_expert_bar {
                    let inner_w = width.saturating_sub(3).max(12);
                    for md_line in render_markdown(&safe_body, inner_w) {
                        out.push(format!("\x1b[38;5;141m▎ \x1b[0m{md_line}"));
                    }
                } else {
                    out.extend(render_markdown(&safe_body, width));
                }
                out.push(String::new());
            }
            TranscriptKind::Reasoning if verbose_tools => {
                out.push(format!("\x1b[38;5;245m  {}\x1b[0m", locale.t("Reasoning", "思考过程")));
                out.extend(wrap_beside("\x1b[38;5;240m  │ ", "\x1b[38;5;246m", &safe_body, width));
            }
            // The line with the name of the author says that the model thought.
            TranscriptKind::Reasoning => {}
            TranscriptKind::RunningTool { started } => {
                let secs = started.elapsed().as_secs_f32();
                let detail = if safe_body.is_empty() { format!("{secs:.1}s") } else { format!("{safe_body} · {secs:.1}s") };
                let name = locale.tool_label(&safe_title);
                let live = if is_subagent_tool(&safe_title) {
                    format!("  \x1b[38;5;110m{spinner} ↳ {name}\x1b[0m  \x1b[38;5;246m{detail}\x1b[0m")
                } else {
                    format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;252m{name}\x1b[0m  \x1b[38;5;245m{detail}\x1b[0m")
                };
                out.extend(wrap_tool_row(&live, width));
            }
            TranscriptKind::Tool { status, cancelled, ref arguments } => {
                out.extend(wrap_tool_row(&finished_tool_row(locale, &safe_title, &safe_body, status, cancelled), width));
                if let Some(args) = arguments.as_ref().filter(|_| verbose_tools) {
                    let safe_args = strip_untrusted_terminal_escapes(args);
                    out.extend(wrap_beside("    ", "\x1b[38;5;245m", &format!("{safe_title} {safe_args}"), width));
                }
            }
            TranscriptKind::System => {
                out.extend(system_lines(&safe_body, width));
                out.push(String::new());
            }
            TranscriptKind::Error => {
                let lines = wrap_beside("", "\x1b[38;5;203m", &safe_body, width.saturating_sub(6));
                out.extend(lines.into_iter().enumerate().map(|(idx, line)| format!("\x1b[38;5;203m  │ {} {line}", if idx == 0 { "✗" } else { " " })));
                out.push(String::new());
            }
        }
        out
    }

    /// Text that arrived but is not on screen yet. It appears at an even pace.
    fn stream_pending(&self) -> bool { self.stream_shown < self.streaming_text.len() }

    fn advance_stream(&mut self) {
        let elapsed = self.stream_tick.elapsed().as_secs_f64();
        self.stream_tick = Instant::now();
        let waiting = &self.streaming_text[self.stream_shown..];
        let quiet = self.stream_arrived.elapsed().as_secs_f64();
        self.stream_shown += reveal_step(waiting, elapsed, quiet, &mut self.stream_carry);
    }

    fn take_streaming_text(&mut self) -> String {
        self.stream_shown = 0;
        self.stream_carry = 0.0;
        self.live_markdown = LiveMarkdown::default();
        std::mem::take(&mut self.streaming_text)
    }

    fn render_transcript(&mut self, width: usize, has_header: bool) -> TranscriptView {
        if self.transcript.is_empty() && !self.running && self.streaming_reasoning.is_empty()
            && self.streaming_text.is_empty() && self.active_tools.is_empty()
        {
            let mut view = TranscriptView::default();
            view.push(self.render_welcome_lines(width));
            return view;
        }
        if self.entry_render_cache.len() != self.transcript.len() { self.entry_render_cache.resize(self.transcript.len(), None); }

        let (mut view, verbose, locale) = (TranscriptView::default(), self.verbose_tools, self.locale);
        view.push(vec![String::new()]);
        let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
        let groups: Vec<_> = self.visible_transcript_groups().collect();
        // A turn names its author once, in front of the first thing it shows.
        let thought = locale.pick(["Thought", "已思考", "已思考", "思考済み", "생각 완료", "Gedacht", "Pensó", "Réfléchi", "Обдумано", "Pensamento", "التفكير", "Pensiero", "विचार", "Pemikiran"]);
        let author = |model: &str, attr: Option<&nola_types::ReplyAttribution>, thinking: usize| -> Vec<String> {
            let safe_m = strip_untrusted_terminal_escapes(model);
            let line = match attr.map(|a| (a.kind, a)) {
                Some((nola_types::ReplyAttributionKind::ExternalAgent, a)) => {
                    let bname = a.backend_name.as_deref().or(a.backend_id.as_deref()).unwrap_or("External Agent");
                    let safe_b = strip_untrusted_terminal_escapes(bname);
                    if safe_m.is_empty() || safe_m.eq_ignore_ascii_case(&safe_b) {
                        format!("\x1b[1mNola\x1b[0m \x1b[38;5;78m● {safe_b}\x1b[0m")
                    } else {
                        format!("\x1b[1mNola\x1b[0m \x1b[38;5;78m● {safe_b}\x1b[0m  \x1b[38;5;245m{safe_m}\x1b[0m")
                    }
                }
                Some((nola_types::ReplyAttributionKind::Expert, a)) => {
                    let ename = a.expert_name.as_deref().or(a.expert_id.as_deref()).unwrap_or("expert");
                    let safe_e = strip_untrusted_terminal_escapes(ename.trim_start_matches('@'));
                    format!("\x1b[1mNola\x1b[0m \x1b[38;5;141m● @{safe_e}\x1b[0m  \x1b[38;5;245m{safe_m}\x1b[0m")
                }
                Some((nola_types::ReplyAttributionKind::ExpertViaExternal, a)) => {
                    let ename = a.expert_name.as_deref().or(a.expert_id.as_deref()).unwrap_or("expert");
                    let bname = a.backend_name.as_deref().or(a.backend_id.as_deref()).unwrap_or("External Agent");
                    let safe_e = strip_untrusted_terminal_escapes(ename.trim_start_matches('@'));
                    let safe_b = strip_untrusted_terminal_escapes(bname);
                    format!("\x1b[1mNola\x1b[0m \x1b[38;5;141m● @{safe_e}\x1b[0m \x1b[38;5;78m· {safe_b}\x1b[0m  \x1b[38;5;245m{safe_m}\x1b[0m")
                }
                _ => format!("\x1b[1mnola\x1b[0m  \x1b[38;5;245m{safe_m}\x1b[0m"),
            };
            let note = if thinking == 0 || verbose { String::new() } else { format!(" \x1b[38;5;245m· {thought} {thinking} {} (^T)\x1b[0m", chars_unit(locale)) };
            vec![truncate_to_width(&(line + &note), width)]
        };
        let route_model = self.model_label().to_owned();
        let live_attr = self.current_reply_attribution(Some(&route_model));
        // The first thing that a turn shows stands right below the name.
        let (mut named, mut shown) = (false, false);
        for (idx, count) in groups {
            let entry = &self.transcript[idx];
            if self.new_result == Some(idx) && self.transcript[idx..].iter().all(|entry| matches!(entry.kind, TranscriptKind::System)) {
                view.result_start = Some(view.len());
            }
            match entry.kind {
                TranscriptKind::User => { (named, shown) = (false, false); view.gap(); view.user_starts.push(view.len()); }
                TranscriptKind::System | TranscriptKind::Error => {}
                _ => {
                    if !named {
                        let asst = self.transcript[idx..].iter().take_while(|e| !matches!(e.kind, TranscriptKind::User))
                            .find(|e| matches!(e.kind, TranscriptKind::Assistant));
                        let model = asst.map_or(route_model.as_str(), |e| e.title.as_str());
                        let attr = asst.and_then(|e| e.attribution.as_ref()).or(live_attr.as_ref());
                        let thinking = self.transcript[idx..].iter().take_while(|e| !matches!(e.kind, TranscriptKind::User))
                            .filter(|e| matches!(e.kind, TranscriptKind::Reasoning)).map(|e| e.body.chars().count()).sum();
                        view.push(author(model, attr, thinking));
                        named = true;
                    } else if shown && matches!(entry.kind, TranscriptKind::Assistant) { view.gap(); }
                    shown |= verbose || !matches!(entry.kind, TranscriptKind::Reasoning);
                }
            }
            if count > 1 {
                view.push(vec![format!("  \x1b[38;5;78m✓\x1b[0m \x1b[38;5;246m{}\x1b[0m", locale.completed_tool_calls(count))]);
                continue;
            }
            if matches!(self.transcript[idx].kind, TranscriptKind::RunningTool { .. }) {
                view.push(Self::render_single_entry(&self.transcript[idx], width, verbose, locale, spinner));
                continue;
            }
            if self.entry_render_cache[idx].as_ref().is_none_or(|(cw, cv, _)| *cw != width || *cv != verbose) {
                let rendered = Self::render_single_entry(&self.transcript[idx], width, verbose, locale, spinner);
                self.entry_render_cache[idx] = Some((width, verbose, Lines::from(rendered)));
            }
            if let Some((_, _, ref cached)) = self.entry_render_cache[idx] { view.push(cached.clone()); }
        }

        if !has_header && self.running && self.active_tools.is_empty() && self.streaming_text.is_empty() {
            let elapsed = self.turn_started_at.map(|t| format!(" · {:.1}s", t.elapsed().as_secs_f32())).unwrap_or_default();
            view.push(vec![format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;248m{}{elapsed}\x1b[0m",
                locale.pick(["Thinking...", "思考中...", "思考中...", "思考中...", "생각 중...", "Denkt nach...", "Pensando...", "Réflexion...", "Думает...", "Pensando...", "جارٍ التفكير...", "Sto pensando...", "सोच रहा हूँ...", "Sedang berpikir..."]))]);
        }
        if !self.streaming_reasoning.is_empty() {
            if !named { view.push(author(&route_model, live_attr.as_ref(), 0)); named = true; }
            shown |= verbose;
            let safe_r = strip_untrusted_terminal_escapes(&self.streaming_reasoning);
            if verbose {
                view.push(wrap_beside("\x1b[38;5;240m  │ ", "\x1b[38;5;246m", &safe_r, width));
            } else {
                view.push(vec![truncate_with_ellipsis(&format!("\x1b[38;5;245m  ◦ {}\x1b[0m", latest_thought(&safe_r)), width)]);
            }
        }
        if self.stream_shown > 0 {
            if !named { view.push(author(&route_model, live_attr.as_ref(), 0)); } else if shown { view.gap(); }
            let shown = strip_untrusted_terminal_escapes(&self.streaming_text[..self.stream_shown]);
            let uses_expert_bar = live_attr.as_ref().is_some_and(|attr| matches!(
                attr.kind,
                nola_types::ReplyAttributionKind::Expert | nola_types::ReplyAttributionKind::ExpertViaExternal
            ));
            let md_width = if uses_expert_bar { width.saturating_sub(3).max(12) } else { width };
            for lines in self.live_markdown.update(&shown, md_width, true) {
                if uses_expert_bar {
                    let barred: Vec<String> = lines.iter().map(|l| format!("\x1b[38;5;141m▎ \x1b[0m{l}")).collect();
                    view.push(barred);
                } else {
                    view.push(lines);
                }
            }
            view.mark_live();
            // Match `TranscriptKind::Assistant`'s trailing spacer so settling stream -> transcript causes 0 vertical jump.
            view.push(vec![String::new()]);
        }
        view
    }

    fn build_sidebar_lines(&self, width: usize, height: usize) -> Vec<String> {
        let active_tool_label = match self.active_tools.as_slice() {
            [] => None,
            [call] => {
                let entry = &self.transcript[call.row];
                let label = self.locale.tool_label(&entry.title);
                Some(if entry.body.is_empty() { label.into() } else { format!("{label}: {}", entry.body) })
            }
            calls => Some(self.locale.format_tools_count(calls.len())),
        };
        let ctx = MissionControlContext {
            locale: self.locale, main_model: self.model_label().to_owned(), main_running: self.running,
            main_elapsed_secs: self.turn_started_at.map(|t| t.elapsed().as_secs_f32()),
            main_active_tool: active_tool_label, active_expert: self.active_expert.as_ref().map(|e| e.shown.clone()),
            focused_task_id: self.focused_task_id.clone(), spinner: SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()],
            tasks: self.session_subagents().into_iter().cloned().collect(), todos: self.cached_todos.clone(),
        };
        render_mission_control_sidebar(&ctx, &self.dispatched, width, height)
    }

    fn reset_slash_menu(&mut self) { self.slash_menu_dismissed = false; self.slash_menu_selected = 0; }

    fn ensure_sidebar_open(&mut self) {
        if !self.sidebar_visible { self.sidebar_visible = true; self.sidebar_user_dismissed = false; self.refresh_cached_runtime_state(); }
    }

    fn handle_modal_scroll(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Char('u' | 'U') => { self.scroll_transcript_up(10); return true; }
                KeyCode::Char('d' | 'D') => { self.scroll_transcript_down(10); return true; }
                _ => {}
            }
        } else if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
            match key.code {
                KeyCode::PageUp => { self.scroll_transcript_up(12); return true; }
                KeyCode::PageDown => { self.scroll_transcript_down(12); return true; }
                _ => {}
            }
        }
        false
    }

    fn draw_screen(&mut self) -> io::Result<()> {
        let (cols_u16, rows_u16) = terminal::size().unwrap_or((100, 30));
        let (cols, rows) = ((cols_u16 as usize).max(1), (rows_u16 as usize).max(1));
        let ws_name = self.workspace.file_name().and_then(|s| s.to_str()).unwrap_or("workspace").to_string();
        let branch_badge = self.git_branch.as_deref().map(|b| format!(" · {b}")).unwrap_or_default();
        let plan_badge = if self.current_plan_mode() { " [PLAN]" } else { "" };
        let expert_badge = self.active_expert.as_ref().map(|e| format!(" · {}", e.shown)).unwrap_or_default();
        let (active_subagents, tasks_count) = (self.active_subagent_count(), self.active_background_count());
        let is_compacting = self.compacting.load(Ordering::Relaxed);

        let show_sidebar = self.sidebar_visible && cols >= 80;
        let sidebar_width = if show_sidebar { ((cols * 32) / 100).clamp(28, 42) } else { 0 };
        let main_pane_cols = if show_sidebar { cols.saturating_sub(sidebar_width + 1).max(36) } else { cols };

        let prompt_prefix = match self.active_modal.as_ref() {
            Some(ActiveModal::AskUser { .. }) => self.locale.t("  answer› ", "  回答› "),
            Some(ActiveModal::Picker(_)) => self.locale.t("  filter› ", "  筛选› "),
            Some(ActiveModal::SideQuestion(_)) => "  /btw› ",
            _ => "  › ",
        };
        let prompt_w = str_display_width(prompt_prefix);
        let avail = cols.saturating_sub(prompt_w + 2).max(4);
        let mut multiline_layout = (self.active_modal.is_none() && !self.composer.buffer.is_empty())
            .then(|| layout_multiline_composer(&self.composer.buffer, self.composer.cursor, avail, 6));
        let composer_want = multiline_layout.as_ref().map_or(1, |l| l.lines.len().clamp(1, 6));
        // How the last turn ended can wait while a menu is open.
        let menu = self.active_modal.is_some() || !self.slash_menu_candidates().is_empty();
        // A question that waits for an answer says so itself.
        let asked = matches!(self.active_modal, Some(ActiveModal::Approval { .. } | ActiveModal::AskUser { .. }));
        let status_want = usize::from((self.running && !asked) || active_subagents > 0 || is_compacting || (self.last_turn.is_some() && !menu));
        let attach_want = usize::from(!self.pending_attachments.is_empty() && self.active_modal.is_none());

        let overlay_budget = fit_screen_rows(rows, composer_want, usize::MAX / 4, status_want, attach_want).overlay;
        let mut overlay_lines = if self.active_modal.is_some() { self.build_modal_lines(cols, overlay_budget) } else { self.build_slash_menu_lines(cols, overlay_budget) };
        let fit = fit_screen_rows(rows, composer_want, overlay_lines.len(), status_want, attach_want);
        overlay_lines.truncate(fit.overlay);
        if fit.composer < composer_want {
            multiline_layout = Some(layout_multiline_composer(&self.composer.buffer, self.composer.cursor, avail, fit.composer));
        }

        self.advance_stream();
        let all_lines = self.render_transcript(main_pane_cols.saturating_sub(4), fit.status > 0);
        self.user_starts.clone_from(&all_lines.user_starts);
        let max_scroll = all_lines.len().saturating_sub(fit.viewport);
        self.reconcile_scroll_anchor(all_lines.len(), fit.viewport);
        self.show_result_from(all_lines.result_start);
        let end_idx = all_lines.len().saturating_sub(self.scroll_offset);
        let start_idx = end_idx.saturating_sub(fit.viewport);
        let sidebar_lines = if show_sidebar { self.build_sidebar_lines(sidebar_width, fit.viewport) } else { Vec::new() };

        let mut frame_rows: Vec<String> = Vec::with_capacity(rows);
        if fit.header >= 1 {
            let place = format!("\x1b[38;5;245m{}\x1b[0m  ", truncate_with_ellipsis(&format!("{ws_name}{branch_badge}"), (cols / 2).max(8)));
            let right_h = if cols >= 40 { place } else { String::new() };
            let title = self.session_title.as_deref().map_or_else(|| self.locale.choice_word("newChat").to_owned(), |title| title.replace('\n', " "));
            let left_h = format!("  \x1b[1mnola\x1b[0m  \x1b[38;5;250m{}\x1b[38;5;245m{plan_badge}{expert_badge}\x1b[0m",
                truncate_with_ellipsis(&title, cols.saturating_sub(str_display_width(&right_h) + str_display_width(plan_badge) + str_display_width(&expert_badge) + 10)));
            let rw = str_display_width(&right_h);
            let cl = truncate_to_width(&left_h, cols.saturating_sub(rw + 1));
            frame_rows.push(format!("{cl}{}{right_h}", " ".repeat(cols.saturating_sub(str_display_width(&cl) + rw))));
        }
        if fit.header >= 2 {
            frame_rows.push(if show_sidebar {
                format!("\x1b[38;5;238m{}┬{}\x1b[0m", "─".repeat(main_pane_cols), "─".repeat(sidebar_width))
            } else { format!("\x1b[38;5;238m{}\x1b[0m", "─".repeat(cols)) });
        }

        let needs_sb = all_lines.len() > fit.viewport && fit.viewport >= 3;
        let thumb_len = if needs_sb { ((fit.viewport * fit.viewport) / all_lines.len().max(1)).clamp(1, fit.viewport) } else { 0 };
        let thumb_top = if needs_sb && max_scroll > 0 { (max_scroll.saturating_sub(self.scroll_offset) * fit.viewport.saturating_sub(thumb_len)) / max_scroll } else { 0 };
        let left_budget = main_pane_cols.saturating_sub(if needs_sb { 3 } else { 2 });
        for row_idx in 0..fit.viewport {
            let raw_left = all_lines.get(start_idx + row_idx);
            let sb_glyph = if row_idx >= thumb_top && row_idx < thumb_top + thumb_len { "\x1b[38;5;246m┃\x1b[0m" } else { "\x1b[38;5;236m│\x1b[0m" };
            if show_sidebar {
                // The line between both sides is also the scroll bar.
                let pl = pad_ansi_to_width(raw_left, main_pane_cols.saturating_sub(3));
                let pr = pad_ansi_to_width(sidebar_lines.get(row_idx).map_or("", String::as_str), sidebar_width);
                frame_rows.push(format!("  {pl} {}{pr}\x1b[0m", if needs_sb { sb_glyph } else { "\x1b[38;5;238m│\x1b[0m" }));
            } else if needs_sb {
                frame_rows.push(format!("  {}{sb_glyph}", pad_ansi_to_width(raw_left, left_budget)));
            } else if !raw_left.is_empty() {
                frame_rows.push(format!("  {}\x1b[0m", truncate_to_width(raw_left, left_budget)));
            } else {
                frame_rows.push(String::new());
            }
        }
        frame_rows.extend(overlay_lines.iter().map(|l| format!("{l}\x1b[0m")));

        if fit.status > 0 {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let phase = if self.running && self.cancel.load(Ordering::Acquire) {
                self.locale.pick(["Stopping", "正在停止", "正在停止", "停止中", "중지하는 중", "Wird gestoppt", "Deteniendo", "Arrêt en cours", "Остановка", "Interrompendo", "جارٍ الإيقاف", "Arresto in corso", "रोका जा रहा है", "Menghentikan"])
            } else if asked {
                self.locale.pick(["Waiting for you", "等待你的确认", "等待你的確認", "確認待ち", "확인 대기 중", "Wartet auf dich", "Esperando tu respuesta", "En attente de votre réponse", "Ждёт вашего ответа", "Aguardando você", "في انتظارك", "In attesa di te", "आपकी प्रतीक्षा है", "Menunggu Anda"])
            } else if is_compacting {
                self.locale.pick(["Compacting context", "正在压缩上下文", "正在壓縮上下文", "コンテキスト圧縮中", "컨텍스트 압축 중", "Kontext wird komprimiert", "Compactando contexto", "Compression du contexte", "Сжатие контекста", "Compactando contexto", "جارٍ ضغط السياق", "Compattazione del contesto in corso", "संदर्भ संकुचित हो रहा है", "Memadatkan konteks"])
            } else if !self.active_tools.is_empty() {
                self.locale.pick(["Running tools", "工具执行中", "工具執行中", "ツール実行中", "도구 실행 중", "Tools laufen", "Ejecutando", "Outils actifs", "Инструменты", "Executando ferramentas", "تشغيل الأدوات", "Strumenti in esecuzione", "टूल चल रहे हैं", "Alat yang berjalan"])
            } else if !self.streaming_text.is_empty() {
                self.locale.pick(["Responding", "输出中", "輸出中", "応答中", "응답 중", "Antwortet", "Respondiendo", "Réponse", "Отвечает", "Respondendo", "جارٍ الرد", "In risposta", "जवाब दे रहा है", "Menanggapi"])
            } else {
                self.locale.pick(["Thinking", "思考中", "思考中", "思考中", "생각 중", "Denkt nach", "Pensando", "Réflexion", "Думает", "Raciocínio", "التفكير", "Ragionamento", "सोच रहा है", "Berpikir"])
            };
            let elapsed = self.turn_started_at.map(|t| format!(" · {:.1}s", t.elapsed().as_secs_f32())).unwrap_or_default();
            // The rows above say what runs, unless they are scrolled away.
            let tool_suffix = self.active_tools.last().filter(|_| self.scroll_offset > 0).map(|c| {
                let entry = &self.transcript[c.row];
                let lbl = self.locale.tool_label(&entry.title);
                if entry.body.is_empty() { format!(" · {lbl}") } else { format!(" · {lbl}: {}", truncate_with_ellipsis(&entry.body, 28)) }
            }).unwrap_or_default();
            let sub_suffix = if active_subagents > 0 { format!(" · {active_subagents} {}", self.locale.t("agents", "子任务")) } else { String::new() };
            let status_left = if let Some(turn) = self.last_turn.as_ref().filter(|_| !self.running && !is_compacting && active_subagents == 0) {
                let (mark, label) = match turn.outcome {
                    "cancelled" => ("\x1b[38;5;246m◼", ["Stopped", "已停止", "已停止", "停止しました", "중지됨", "Gestoppt", "Detenido", "Arrêté", "Остановлено", "Parado", "متوقف", "Interrotto", "रुका हुआ", "Dihentikan"]),
                    "failed" => ("\x1b[38;5;203m✗", ["Failed", "失败", "失敗", "失敗しました", "실패", "Fehlgeschlagen", "Error", "Échec", "Ошибка", "Falhou", "فشل", "Non riuscito", "विफल", "Gagal"]),
                    "completed" => ("\x1b[38;5;78m✓", ["Done", "已完成", "已完成", "完了", "완료", "Fertig", "Listo", "Terminé", "Готово", "Concluído", "تم", "Fine", "पूर्ण", "Selesai"]),
                    _ => ("\x1b[38;5;179m◼", ["Not finished", "未完成", "未完成", "未完了", "미완료", "Nicht fertig", "Sin terminar", "Inachevé", "Не завершено", "Não concluído", "غير مكتمل", "Non terminato", "अधूरा", "Belum selesai"]),
                };
                let label = self.locale.pick(label);
                let tools = if turn.tools > 0 { format!(" · {}", self.locale.format_tools_count(turn.tools)) } else { String::new() };
                format!("  {mark}\x1b[0m \x1b[38;5;246m{label} · {:.1}s{tools}\x1b[0m", turn.seconds)
            } else if self.running || is_compacting {
                format!("  \x1b[38;5;110m{spinner}\x1b[0m {}\x1b[38;5;246m{elapsed}{tool_suffix}{sub_suffix}\x1b[0m", shimmer(phase, self.spinner_idx, self.locale))
            } else {
                format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;246m{active_subagents} {} · ^B\x1b[0m", self.locale.pick([
                    "agents running", "个后台子任务运行中", "個背景子任務執行中", "件のバックグラウンドタスク実行中",
                    "개 백그라운드 작업 실행 중", "Hintergrund-Agenten aktiv", "agentes en segundo plano",
                    "agents en arrière-plan", "фоновых агентов активно", "agentes em execução", "وكلاء قيد التشغيل", "agenti in esecuzione", "एजेंट चल रहे हैं", "agen berjalan",
                ]))
            };
            let hint_right = if self.running {
                format!("\x1b[38;5;240m{}\x1b[0m  ", self.locale.pick(["Esc stop", "Esc 停止", "Esc 停止", "Esc 停止", "Esc 중지", "Esc Stopp", "Esc detener", "Esc arrêter", "Esc стоп", "Esc parar", "Esc إيقاف", "Esc interrompi", "Esc रोकें", "Esc berhenti"]))
            } else { String::new() };
            let hrw = str_display_width(&hint_right);
            let cl = truncate_with_ellipsis(&status_left, cols.saturating_sub(hrw + 1));
            frame_rows.push(format!("{cl}{}{hint_right}", " ".repeat(cols.saturating_sub(str_display_width(&cl) + hrw))));
        }

        if fit.attach > 0 {
            let names: Vec<&str> = self.pending_attachments.iter().map(|a| a.display_name.as_str()).collect();
            let bar = format!("  \x1b[38;5;110m+\x1b[0m \x1b[2m{}\x1b[0m {}  \x1b[2m(/attach clear)\x1b[0m", self.locale.t("Attached:", "已附加:"), names.join(" · "));
            frame_rows.push(format!("{}\x1b[0m", truncate_with_ellipsis(&bar, cols.saturating_sub(1))));
        }

        frame_rows.push(if self.scroll_offset > 0 {
            let pill = truncate_to_width(&self.locale.format_scrollback_pill(self.scroll_offset), cols.saturating_sub(6));
            let pw = str_display_width(&pill);
            let left_d = cols.saturating_sub(pw) / 2;
            format!("\x1b[38;5;238m{}\x1b[38;5;110m{pill}\x1b[38;5;238m{}\x1b[0m", "─".repeat(left_d), "─".repeat(cols.saturating_sub(pw + left_d)))
        } else if show_sidebar && overlay_lines.is_empty() && fit.status == 0 && fit.attach == 0 {
            format!("\x1b[38;5;238m{}┴{}\x1b[0m", "─".repeat(main_pane_cols), "─".repeat(sidebar_width))
        } else {
            format!("\x1b[38;5;238m{}\x1b[0m", "─".repeat(cols))
        });

        let composer_y = frame_rows.len() as u16;
        let mut cursor_pos_xy: Option<(u16, u16)> = None;
        if let Some(ref ml) = multiline_layout {
            for (idx, line) in ml.lines.iter().enumerate() {
                frame_rows.push(if idx == 0 { format!("\x1b[1;38;5;110m{prompt_prefix}\x1b[0m{line}") } else { format!("\x1b[38;5;240m  · \x1b[0m{line}") });
            }
            cursor_pos_xy = Some(((prompt_w + ml.cursor_col.min(avail)) as u16, composer_y + ml.cursor_row as u16));
        } else {
            let active_comp = match self.active_modal.as_ref() {
                Some(ActiveModal::AskUser { input, .. }) => input,
                Some(ActiveModal::Picker(picker)) => &picker.filter,
                Some(ActiveModal::SideQuestion(modal)) => &modal.input,
                _ => &self.composer,
            };
            let (mut row, mut slice_start) = (format!("\x1b[1;38;5;110m{prompt_prefix}\x1b[0m"), 0usize);
            if active_comp.buffer.is_empty() {
                let (sgr, ph) = match self.active_modal.as_ref() {
                    None if self.running => ("\x1b[38;5;245m", self.locale.pick([
                        "Enter queues a message · /guide steers this turn", "回车加入队列 · /guide 引导本轮", "按 Enter 加入佇列 · /guide 引導本輪",
                        "Enter でキューに追加 · /guide で指示", "Enter로 대기열에 추가 · /guide로 안내", "Enter reiht ein · /guide steuert diese Runde",
                        "Enter pone en cola · /guide guía este turno", "Entrée met en file · /guide oriente ce tour", "Enter — в очередь · /guide — направить", "Enter coloca uma mensagem na fila · /guide direciona este turno", "Enter يضع الرسالة في قائمة الانتظار · /guide يوجّه هذا الدور", "Enter mette in coda un messaggio · /guide guida questo turno", "Enter संदेश कतार में जोड़ता है · /guide इस टर्न को निर्देशित करता है", "Enter mengantrekan pesan · /guide mengarahkan giliran ini",
                    ])),
                    None => ("\x1b[38;5;245m", self.locale.t("Ask anything…", "输入消息…")),
                    Some(ActiveModal::Picker(_)) => ("\x1b[2m", self.locale.t("Type to filter…", "输入关键字过滤…")),
                    Some(ActiveModal::AskUser { .. }) => ("\x1b[2m", self.locale.t("Type option number or answer...", "输入选项编号或回答...")),
                    Some(ActiveModal::SideQuestion(m)) if m.can_promote() => (
                        "\x1b[2m",
                        self.locale.t("Ask another side question, or press Ctrl+P to promote…", "输入新问题继续临时提问，或按 Ctrl+P 提升为正式会话…"),
                    ),
                    Some(ActiveModal::SideQuestion(_)) => (
                        "\x1b[2m",
                        self.locale.t("Type a side question and press Enter…", "输入临时问题，按 Enter 提问…"),
                    ),
                    Some(ActiveModal::Approval { .. }) => ("", ""),
                };
                row.push_str(&format!("{sgr}{}\x1b[0m", truncate_to_width(ph, avail)));
            } else if str_display_width(&active_comp.buffer) <= avail {
                row.push_str(&sanitize_display_text(&active_comp.buffer));
            } else {
                let inner_avail = avail.saturating_sub(2).max(1).min(avail);
                while slice_start < active_comp.cursor && str_display_width(&active_comp.buffer[slice_start..active_comp.cursor]) > inner_avail.saturating_sub(1) {
                    let Some(ch) = active_comp.buffer[slice_start..].chars().next() else { break };
                    slice_start += ch.len_utf8();
                }
                let sliced = truncate_to_width(&active_comp.buffer[slice_start..], inner_avail);
                let lmark = if slice_start > 0 { "\x1b[2m‹\x1b[0m" } else { "" };
                let rmark = if str_display_width(&active_comp.buffer[slice_start..]) > str_display_width(&sliced) { "\x1b[2m›\x1b[0m" } else { "" };
                row.push_str(&format!("{lmark}{sliced}{rmark}"));
            }
            frame_rows.push(row);
            if !matches!(self.active_modal, Some(ActiveModal::Approval { .. })) {
                let col_in_view = usize::from(slice_start > 0) + str_display_width(&active_comp.buffer[slice_start..active_comp.cursor]);
                cursor_pos_xy = Some(((prompt_w + col_in_view.min(avail)) as u16, composer_y));
            }
        }

        if let Some(route) = &self.live_route {
            let mut left_parts = vec![
                route.model.clone(), self.locale.permission_label(self.permission_profile).to_string(),
                format!("{}:{}", self.locale.t("think", "思考"), self.locale.effort_label(route.reasoning_effort.as_deref())),
            ];
            if tasks_count > 0 { left_parts.push(format!("{}:{tasks_count}", self.locale.t("agents", "子代理"))); }
            if !self.pending_attachments.is_empty() { left_parts.push(format!("{}:{}", self.locale.t("files", "附件"), self.pending_attachments.len())); }
            let left_status = if self.editing_turn.is_some() {
                format!("  {}", self.locale.pick(["Enter to resend · Esc to cancel", "回车重发 · Esc 取消", "按 Enter 重送 · Esc 取消", "Enter で再送 · Esc で取消", "Enter 재전송 · Esc 취소", "Enter zum Senden · Esc zum Abbrechen", "Enter para reenviar · Esc para cancelar", "Entrée pour renvoyer · Échap pour annuler", "Enter — отправить · Esc — отменить", "Enter para reenviar · Esc para cancelar", "Enter لإعادة الإرسال · Esc للإلغاء", "Enter per inviare di nuovo · Esc per annullare", "दोबारा भेजने के लिए Enter · रद्द करने के लिए Esc", "Enter untuk mengirim ulang · Esc untuk membatalkan"]))
            } else if let Some(ref hint) = self.completion_hint { format!("  {hint}") } else { format!("  {}", left_parts.join(" · ")) };
            let (ctx_pct, ctx_has_tokens) = self.last_usage.as_ref().map(|u| {
                let excl = route.protocol == ModelProtocol::AnthropicMessages || u.cache_read_tokens > u.input_tokens;
                let used = if excl { u.input_tokens.saturating_add(u.cache_read_tokens).saturating_add(u.cache_write_tokens) } else { u.input_tokens };
                (((used as f64 / route.context_window.max(1) as f64) * 100.0).min(100.0), used > 0)
            }).unwrap_or((0.0, false));
            let ctx_sgr = if ctx_pct >= 85.0 { "\x1b[38;5;203m" } else if ctx_pct >= 65.0 { "\x1b[38;5;215m" } else { "\x1b[38;5;245m" };
            // Without a reply there is no rate to report.
            let (cache_plain, cache_styled) = self.last_reply_usage.as_ref()
                .map(|usage| format_footer_cache_rate(Some(usage), &self.session_usage, route.protocol, self.locale))
                .map(|(plain, styled)| (format!("{plain} · "), format!("{styled}\x1b[38;5;240m · \x1b[0m"))).unwrap_or_default();
            let ctx_plain = format!("{} {}  ", if ctx_has_tokens && ctx_pct < 1.0 { "<1%".into() } else { format!("{ctx_pct:.0}%") }, self.locale.t("ctx", "上下文"));
            let right_plain = format!("{cache_plain}{ctx_plain}");
            let rsw = str_display_width(&right_plain);
            frame_rows.push(if rsw >= cols {
                format!("\x1b[38;5;245m{}\x1b[0m", truncate_with_ellipsis(&right_plain, cols))
            } else {
                let cl = truncate_with_ellipsis(&left_status, cols.saturating_sub(rsw + 1));
                format!("\x1b[38;5;245m{cl}\x1b[0m{}{cache_styled}{ctx_sgr}{ctx_plain}\x1b[0m", " ".repeat(cols.saturating_sub(str_display_width(&cl) + rsw)))
            });
        } else if let Some(agent) = &self.agent {
            let disp = nola_types::display_execution_backend_name(&agent.id);
            let m_lbl = agent.model.as_deref().unwrap_or(self.locale.own_default());
            let line = format!("  {disp} · {m_lbl} · {}", self.locale.permission_label(self.permission_profile));
            frame_rows.push(format!("\x1b[38;5;245m{}\x1b[0m", truncate_with_ellipsis(&line, cols)));
        } else {
            let notice_first = self.model_unavailable_notice().lines().next().unwrap_or("");
            frame_rows.push(truncate_with_ellipsis(&format!("  /model · {notice_first}"), cols));
        }

        // Clamp every row to terminal column width so narrow panes/modals never wrap and desync row diffing.
        for row in &mut frame_rows {
            if str_display_width(row) > cols {
                *row = truncate_to_width(row, cols);
            }
        }
        if let Some((cx, cy)) = cursor_pos_xy.as_mut() {
            *cx = (*cx).min(cols.saturating_sub(1) as u16);
            *cy = (*cy).min(rows.saturating_sub(1) as u16);
        }
        frame_rows.resize(rows, String::new());
        let size_changed = self.last_frame_size != (cols, rows);
        let cursor_changed = self.last_cursor_pos != cursor_pos_xy;
        let has_row_changes = size_changed || self.last_frame_rows != frame_rows;
        if !has_row_changes && !cursor_changed { return Ok(()); }

        let light = self.light_terminal;
        let mut buf: Vec<u8> = Vec::with_capacity(16 * 1024);
        let _ = buf.write_all(b"\x1b[?2026h");
        if has_row_changes || cursor_pos_xy.is_none() { buf.queue(Hide)?; }
        if size_changed && !self.last_frame_rows.is_empty() {
            buf.queue(Clear(ClearType::All))?;
        }
        if has_row_changes {
            for (y, line) in frame_rows.iter().enumerate() {
                if !size_changed && self.last_frame_rows.get(y).map(String::as_str) == Some(line.as_str()) { continue; }
                buf.queue(MoveTo(0, y as u16))?;
                if !line.is_empty() { write!(buf, "{}\x1b[0m", if light { theme::for_light_background(line) } else { line.as_str().into() })?; }
                buf.queue(Clear(ClearType::UntilNewLine))?;
            }
        }
        if let Some((cx, cy)) = cursor_pos_xy {
            buf.queue(MoveTo(cx, cy))?;
            if has_row_changes || self.last_cursor_pos.is_none() { buf.queue(Show)?; }
        }
        let _ = buf.write_all(b"\x1b[?2026l");
        let mut out = io::stdout().lock();
        out.write_all(&buf)?;
        out.flush()?;
        (self.last_frame_rows, self.last_frame_size, self.last_cursor_pos) = (frame_rows, (cols, rows), cursor_pos_xy);
        Ok(())
    }

    fn build_modal_lines(&self, cols: usize, max_rows: usize) -> Vec<String> {
        let Some(modal) = self.active_modal.as_ref() else { return Vec::new(); };
        let inner_w = sheet_width(cols);
        match modal {
            ActiveModal::Approval { tool_name, target_key, summary, reason, selected, scroll, reply } => {
                let title = crate::approval_words::heading(self.locale.tool_label(tool_name), self.locale);
                let place = if self.pending_modals.is_empty() { String::new() } else { format!("1/{}", self.pending_modals.len() + 1) };
                let prompt = self.locale.t("↑↓ Select · Enter Confirm · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 选择 · Enter 确认 · 快捷键 1/y 2/a 3/r/Esc 4/n 5/s");
                let prompt = if reply.can_grant { prompt.to_owned() } else { prompt.replace(" 2/a", "") };
                let mut body = Vec::new();
                if !matches!(tool_name.as_str(), "bash" | "pty_exec") && target_key != tool_name {
                    body.extend(wrap_modal_labeled_field(self.locale.t("Target", "目标"), target_key, inner_w, 3, false));
                }
                let reason_lines = crate::approval_words::explanation(reason, self.locale)
                    .map(|text| wrap_modal_labeled_field(self.locale.t("Reason", "原因"), &text, inner_w, 3, false)).unwrap_or_default();
                // Nothing that is being approved may be cut off without saying so.
                // Nothing stands for itself in the first and last line of a patch.
                let review: Vec<String> = summary.lines().filter(|line| tool_name != "apply_patch" || !matches!(line.trim(), "*** Begin Patch" | "*** End Patch")).flat_map(|line| {
                    let patch = tool_name == "apply_patch";
                    let style = if patch && (line.starts_with("*** ") || line.starts_with("@@")) { "\x1b[38;5;245m" }
                        else if line.starts_with(if patch { "+" } else { "+ " }) { "\x1b[38;5;114m" }
                        else if line.starts_with(if patch { "-" } else { "- " }) { "\x1b[38;5;203m" } else { "\x1b[38;5;255m" };
                    let line = if patch { line.strip_prefix("*** ").unwrap_or(line) } else { line };
                    wrap_ansi_hard(&format!("{style}{line}\x1b[0m"), inner_w.saturating_sub(2))
                }).collect();
                let room = max_rows.saturating_sub(body.len() + reason_lines.len() + 9).clamp(1, 14);
                let start = (*scroll).min(review.len().saturating_sub(room));
                let end = (start + room).min(review.len());
                if !review.is_empty() && !body.is_empty() { body.push(String::new()); }
                body.extend(review[start..end].iter().map(|line| format!("  {line}")));
                if review.len() > room {
                    body.push(format!("  \x1b[38;5;215m{}–{end} / {} · PgUp/PgDn\x1b[0m", start + 1, review.len()));
                }
                if !review.is_empty() && !reason_lines.is_empty() { body.push(String::new()); }
                body.extend(reason_lines);
                body.push(String::new());
                let options = [
                    ("1", "Allow once", "允许一次", "Run this tool call once", "仅放行本次工具调用"),
                    ("2", "Allow in session", "本会话始终允许", "Grant for this target in session", "本会话对该目标自动放行"),
                    ("3", "Pause & return", "暂停并返回输入", "Cancel turn and return to prompt", "暂停当前轮次回到输入框"),
                    ("4", "Deny", "拒绝", "Reject this tool call", "拒绝本次工具执行"),
                    ("5", "Allow all in session", "本会话全部允许", "Do not ask again in this conversation", "这个会话不再询问"),
                ];
                let sel_idx = *selected;
                for (idx, (num, l_en, l_zh, d_en, d_zh)) in options.iter().filter(|row| reply.can_grant || row.0 != "2").enumerate() {
                    let row_text = format!("{num}. {}", self.locale.t(l_en, l_zh));
                    let detail_budget = inner_w.saturating_sub(6 + str_display_width(&row_text));
                    let detail = if detail_budget >= 8 { format!("  {}", truncate_with_ellipsis(self.locale.t(d_en, d_zh), detail_budget.saturating_sub(2))) } else { String::new() };
                    body.push(render_selectable_row(idx == sel_idx, "\x1b[48;5;238m", "\x1b[1;38;5;110m› ", "  ", &row_text, &detail, "\x1b[38;5;248m", "\x1b[38;5;245m", inner_w));
                }
                render_sheet("\x1b[38;5;215m", "\x1b[1;38;5;215m", &title, &place, &body, &prompt, cols)
            }
            ActiveModal::AskUser { question, options, cursor_opt, selected_opts, scroll, .. } => {
                let q_lines = wrap_modal_paragraph(question, inner_w, 64);
                let mut all_lines = q_lines;
                if !options.is_empty() {
                    all_lines.push(String::new());
                }
                for (i, opt) in options.iter().enumerate() {
                    let is_cur = i == *cursor_opt;
                    let check = if selected_opts.is_empty() {
                        String::new()
                    } else if selected_opts.contains(&i) {
                        "[✓] ".to_string()
                    } else {
                        "[ ] ".to_string()
                    };
                    let lead = if is_cur { "› " } else { "  " };
                    let prefix = format!("\x1b[1;38;5;110m{lead}{check}{}.\x1b[22;38;5;252m ", i + 1);
                    let pw = str_display_width(&prefix);
                    for (li, l) in wrap_modal_paragraph(opt, inner_w.saturating_sub(pw).max(10), 4).into_iter().enumerate() {
                        let line_txt = if li == 0 { format!("{prefix}{l}") } else { format!("{}{l}", " ".repeat(pw)) };
                        if is_cur {
                            let pad = inner_w.saturating_sub(str_display_width(&line_txt));
                            all_lines.push(format!("\x1b[48;5;238m{line_txt}{}\x1b[0m", " ".repeat(pad)));
                        } else {
                            all_lines.push(line_txt);
                        }
                    }
                }
                let room = max_rows.saturating_sub(4).clamp(3, 16);
                let start = (*scroll).min(all_lines.len().saturating_sub(room));
                let end = (start + room).min(all_lines.len());
                let mut body = all_lines[start..end].to_vec();
                if all_lines.len() > room {
                    body.push(format!("  \x1b[38;5;215m{}–{end} / {} · PgUp/PgDn\x1b[0m", start + 1, all_lines.len()));
                }
                let hint = self.locale.t(
                    "Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel",
                    "输入选项编号或内容（↑↓/空格多选） · Enter 提交 · PgUp/PgDn 滚动 · Esc 取消",
                );
                render_sheet("\x1b[38;5;238m", "\x1b[1;38;5;110m", self.locale.t("Agent Question", "助手提问"), "", &body, hint, cols)
            }
            ActiveModal::Picker(picker) => self.draw_list_picker_modal(picker, cols, max_rows),
            ActiveModal::SideQuestion(modal) => self.draw_side_question_modal(modal, cols, max_rows),
        }
    }

    fn draw_side_question_modal(&self, modal: &SideQuestionModal, cols: usize, max_rows: usize) -> Vec<String> {
        let inner_w = sheet_width(cols);
        let base_title = self.locale.t("/btw · Side Question · Not saved to chat", "/btw · 临时提问 · 不写入当前会话");
        let title = if modal.copied {
            format!("{base_title}  \x1b[38;5;78m✓ {}\x1b[0m", self.locale.t("Copied", "已复制"))
        } else {
            base_title.to_string()
        };
        let mut body: Vec<String> = Vec::new();
        if !modal.question.trim().is_empty() {
            let q_prefix = self.locale.t("Q: ", "问：");
            let q_line = format!("\x1b[1;38;5;255m{q_prefix}\x1b[0m{}", truncate_with_ellipsis(&sanitize_display_text(&modal.question), inner_w.saturating_sub(str_display_width(q_prefix) + 3)));
            body.extend([q_line, String::new()]);
        }

        let answer_budget = max_rows.saturating_sub(body.len() + 3).clamp(3, 14);
        if modal.asking {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            body.push(format!("\x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;248m{}\x1b[0m", self.locale.t("Answering with current conversation context…", "正在结合当前会话作答…")));
        } else if let Some(ref err) = modal.error {
            body.extend(wrap_modal_paragraph(err, inner_w, 4).into_iter().map(|line| format!("\x1b[38;5;203m{line}\x1b[0m")));
        } else if !modal.answer.trim().is_empty() {
            let safe_answer = strip_untrusted_terminal_escapes(&modal.answer);
            let rendered = render_markdown(&safe_answer, inner_w.max(16));
            let total = rendered.len();
            let scroll = modal.scroll.min(total.saturating_sub(answer_budget.min(total)));
            let end = (scroll + answer_budget).min(total);
            body.extend(rendered[scroll..end].iter().cloned());
            if total > answer_budget {
                body.push(format!("\x1b[38;5;243m{}–{end} / {total}\x1b[0m", scroll + 1));
            }
        } else {
            let guide = self.locale.t(
                "Ask about this chat without interrupting the task or polluting history. After Nola answers, press Ctrl+P to promote into a formal conversation.",
                "可结合当前会话随时提问，不打断主任务、也不写入会话历史。回答完成后按 Ctrl+P 可一键提升为正式会话。",
            );
            body.extend(wrap_modal_paragraph(guide, inner_w, 4).into_iter().map(|line| format!("\x1b[38;5;246m{line}\x1b[0m")));
        }

        let hint = if modal.asking {
            self.locale.t("Answering (main chat unaffected) · Esc Cancel", "正在作答（不影响主会话） · Esc 取消并关闭")
        } else if modal.can_promote() {
            self.locale.t(
                "Enter Ask another · Ctrl+P Promote to chat · Ctrl+Y Copy · PgUp/PgDn Scroll · Esc Close",
                "Enter 再问一句 · Ctrl+P 提升到正式会话 · Ctrl+Y 复制 · PgUp/PgDn 滚动 · Esc 关闭",
            )
        } else if modal.error.is_some() {
            self.locale.t("Enter Retry · Esc Close", "Enter 重试 · Esc 关闭")
        } else {
            self.locale.t("Enter Ask · Esc Close", "输入问题后按 Enter 提问 · Esc 关闭")
        };
        render_sheet("\x1b[38;5;238m", "\x1b[1;38;5;110m", &title, "", &body, hint, cols)
    }

    fn draw_list_picker_modal(&self, picker: &PickerState, cols: usize, max_rows: usize) -> Vec<String> {
        let inner_w = sheet_width(cols);
        let filtered = picker.filtered_indices();
        let show_session_preview = picker.kind == PickerKind::Session && max_rows >= 8;
        // A choice that needs a sentence shows it below the list, always in the same height.
        let explained = |item: &PickerItem| wrap_modal_paragraph(&item.preview_body, inner_w.saturating_sub(4), 4);
        let explain_rows = if picker.kind == PickerKind::Permission && max_rows >= 10 {
            picker.items.iter().map(|item| explained(item).len()).max().unwrap_or(0)
        } else { 0 };
        let preview_reserve = if show_session_preview { 3 } else if explain_rows > 0 { explain_rows + 1 } else { 0 };
        let (total, max_visible) = (filtered.len(), max_rows.saturating_sub(3 + preview_reserve).clamp(1, (max_rows / 2).clamp(10, 20)));
        let mut scroll = picker.scroll.min(total.saturating_sub(max_visible.min(total)));
        if total > 0 {
            let sel = picker.selected.min(total - 1);
            if sel < scroll { scroll = sel; } else if sel >= scroll + max_visible { scroll = sel + 1 - max_visible; }
        }
        let end = (scroll + max_visible).min(total);
        let count_badge = if total == 0 { format!("0/{}", picker.items.len()) } else { format!("{}/{total}", picker.selected.min(total - 1) + 1) };
        let title = if picker.kind == PickerKind::Model {
            format!("{} · {}: {}", picker.title, self.locale.t("think", "思考强度"), self.locale.effort_label(self.live_route.as_ref().and_then(|r| r.reasoning_effort.as_deref())))
        } else { picker.title.clone() };
        // The details start in one column. A long name moves only its own row.
        let column = filtered.iter().map(|&i| str_display_width(&picker.items[i].label)).max().unwrap_or(0).min(inner_w * 2 / 5);
        // Room for the dot of the current choice, in lists that have one.
        let marked = picker.items.iter().any(|item| item.is_current);
        let mut body = Vec::new();
        if total == 0 {
            body.push(format!("  \x1b[2m{}\x1b[0m", self.locale.t("No matching items", "没有匹配项")));
        } else {
            for (pos, &item_idx) in filtered[scroll..end].iter().enumerate() {
                let item = &picker.items[item_idx];
                let mut label = truncate_with_ellipsis(&item.label, inner_w.saturating_sub(6));
                label.push_str(&" ".repeat(column.saturating_sub(str_display_width(&label))));
                let detail_budget = inner_w.saturating_sub(6 + str_display_width(&label));
                let detail = if !item.detail.is_empty() && detail_budget >= 6 {
                    format!("  {}", truncate_with_ellipsis(&item.detail, detail_budget.saturating_sub(2)))
                } else { String::new() };
                let (sel_prefix, norm_prefix) = match (item.is_current, marked) {
                    (true, _) => ("\x1b[38;5;110m› \x1b[38;5;78m● ", "  \x1b[38;5;78m●\x1b[0m "),
                    (false, true) => ("\x1b[38;5;110m›   ", "    "),
                    (false, false) => ("\x1b[38;5;110m› ", "  "),
                };
                body.push(render_selectable_row(scroll + pos == picker.selected, "\x1b[48;5;238m", sel_prefix, norm_prefix, &label, &detail, "\x1b[38;5;250m", "\x1b[38;5;245m", inner_w));
            }
        }
        if show_session_preview {
            body.push(format!("  \x1b[38;5;238m{}\x1b[0m", "─".repeat(inner_w.saturating_sub(4).max(8))));
            if let Some(ref confirm_id) = picker.confirm_delete {
                let short_id: String = confirm_id.chars().take(8).collect();
                let warn = self.locale.t(
                    "Confirm delete session? Press Ctrl+D again to permanently delete, or any other key to cancel.",
                    "确认删除该会话？再按一次 Ctrl+D 永久删除，按其他键取消。",
                );
                body.push(format!("  \x1b[1;38;5;203m⚠ #{short_id}  {}\x1b[0m", truncate_with_ellipsis(warn, inner_w.saturating_sub(16))));
            } else if let Some(ref banner) = picker.status_banner {
                body.push(format!("  \x1b[38;5;110m{}\x1b[0m", truncate_with_ellipsis(banner, inner_w.saturating_sub(4))));
            } else if let Some(sel) = picker.selected_item() {
                if !sel.preview_meta.is_empty() {
                    body.push(format!("  \x1b[2m{}\x1b[0m", truncate_with_ellipsis(&sel.preview_meta, inner_w.saturating_sub(4))));
                }
                if !sel.preview_body.is_empty() {
                    body.push(format!("  \x1b[38;5;252m{}\x1b[0m", truncate_with_ellipsis(&sel.preview_body, inner_w.saturating_sub(4))));
                }
            }
        }
        if explain_rows > 0 {
            body.push(format!("  \x1b[38;5;238m{}\x1b[0m", "─".repeat(inner_w.saturating_sub(4).max(8))));
            let lines = picker.selected_item().map(explained).unwrap_or_default();
            body.extend((0..explain_rows).map(|row| format!("  \x1b[38;5;252m{}\x1b[0m", lines.get(row).map_or("", String::as_str))));
        }
        let hint = if picker.kind == PickerKind::Model {
            self.locale.t("↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel", "↑↓ 选择模型 · ←→ 切换思考强度 · 输入过滤 · Enter 下一步 · Esc 取消")
        } else if picker.kind == PickerKind::Session {
            if self.running {
                self.locale.t("↑↓ Browse · Type to filter · Ctrl+Y Copy ID · Esc Close", "↑↓ 浏览 · 输入过滤 · Ctrl+Y 复制 ID · Esc 关闭（任务结束后可切换）")
            } else {
                self.locale.t("↑↓ Select · Type to filter · Enter Switch · Ctrl+Y Copy ID · Ctrl+D Delete · Esc Cancel", "↑↓ 选择 · 输入过滤 · Enter 切换 · Ctrl+Y 复制 ID · Ctrl+D 删除 · Esc 取消")
            }
        } else if matches!(picker.kind, PickerKind::Command | PickerKind::Task | PickerKind::TaskAction | PickerKind::TaskConfirm) {
            self.locale.t("↑↓ Select · Type to filter · Enter Run · Esc Close", "↑↓ 选择 · 输入过滤 · Enter 执行 · Esc 关闭")
        } else {
            self.locale.t("↑↓ Select · Type to filter · Enter Confirm · Esc Cancel", "↑↓ 选择 · 输入关键字过滤 · Enter 确认切换 · Esc 取消")
        };
        render_sheet("\x1b[38;5;238m", "\x1b[1;38;5;110m", &title, &count_badge, &body, hint, cols)
    }

    fn handle_side_question_key(&mut self, mut modal: SideQuestionModal, key: KeyEvent) {
        if is_cancel_key(key) {
            modal.abort_in_flight();
            self.advance_modal_queue();
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('p' | 'P') if modal.can_promote() => {
                    match crate::continuity::promote_side_question(
                        &self.store,
                        &self.session_id,
                        &modal.question,
                        &modal.answer,
                        &self.workspace,
                        Some(self.locale.code()),
                    ) {
                        Ok(val) => {
                            let new_id = val["conversation_id"].as_str().unwrap_or_default().to_string();
                            let short_id: String = new_id.chars().take(8).collect();
                            self.advance_modal_queue();
                            if !self.running {
                                if let Ok(Some(sess)) = self.store.get_session(&new_id) {
                                    self.resume_session(&sess);
                                }
                                self.push_system(format!(
                                    "{} #{short_id}",
                                    self.locale.t("Promoted /btw side question to formal conversation", "已将临时提问提升为正式会话")
                                ));
                            } else {
                                self.push_system(format!(
                                    "{} #{short_id} {}",
                                    self.locale.t("Created formal conversation", "已创建正式会话"),
                                    self.locale.t("(current turn is still running; press Ctrl+O once finished)", "（当前任务仍在运行，完成后可按 Ctrl+O 切换）")
                                ));
                            }
                            return;
                        }
                        Err(err) => {
                            modal.error = Some(self.locale.continuity_error(err));
                        }
                    }
                    self.active_modal = Some(ActiveModal::SideQuestion(modal));
                    return;
                }
                KeyCode::Char('y' | 'Y') if !modal.answer.trim().is_empty() => {
                    if self.interactive {
                        let mut out = io::stdout();
                        if out.write_all(encode_osc52_clipboard(&modal.answer).as_bytes()).and_then(|_| out.flush()).is_ok() {
                            modal.copied = true;
                        }
                    }
                    self.active_modal = Some(ActiveModal::SideQuestion(modal));
                    return;
                }
                KeyCode::Char('u' | 'U') => modal.input.clear(),
                KeyCode::Char('a' | 'A') => modal.input.move_home(),
                KeyCode::Char('e' | 'E') => modal.input.move_end(),
                KeyCode::Char('w' | 'W') => modal.input.delete_word_backward(),
                _ => {}
            }
            self.active_modal = Some(ActiveModal::SideQuestion(modal));
            return;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Char('u' | 'U') => { modal.scroll = modal.scroll.saturating_sub(6); }
                KeyCode::Char('d' | 'D') => { modal.scroll = modal.scroll.saturating_add(6); }
                _ => {}
            }
            self.active_modal = Some(ActiveModal::SideQuestion(modal));
            return;
        }
        match key.code {
            KeyCode::Enter => {
                if !modal.asking {
                    let typed = modal.input.buffer.trim().to_string();
                    let next_q = if !typed.is_empty() {
                        modal.input.clear();
                        Some(typed)
                    } else if modal.error.is_some() && !modal.question.trim().is_empty() {
                        Some(modal.question.clone())
                    } else {
                        None
                    };
                    if let Some(q) = next_q {
                        modal.abort_in_flight();
                        let ticket = nola_types::new_id();
                        let cancel = Arc::new(AtomicBool::new(false));
                        modal.ticket = Some(ticket.clone());
                        modal.question = q.clone();
                        modal.answer.clear();
                        modal.error = None;
                        modal.asking = true;
                        modal.copied = false;
                        modal.scroll = 0;
                        modal.cancel = Arc::clone(&cancel);
                        self.spawn_side_question_request(ticket, q, cancel);
                    }
                }
            }
            KeyCode::PageUp => { modal.scroll = modal.scroll.saturating_sub(8); }
            KeyCode::PageDown => { modal.scroll = modal.scroll.saturating_add(8); }
            KeyCode::Up if modal.input.buffer.is_empty() => { modal.scroll = modal.scroll.saturating_sub(2); }
            KeyCode::Down if modal.input.buffer.is_empty() => { modal.scroll = modal.scroll.saturating_add(2); }
            KeyCode::Left => modal.input.move_left(),
            KeyCode::Right => modal.input.move_right(),
            KeyCode::Home => modal.input.move_home(),
            KeyCode::End => modal.input.move_end(),
            KeyCode::Backspace => modal.input.backspace(),
            KeyCode::Delete => modal.input.delete(),
            KeyCode::Char(c) if is_plain_char(key) => { modal.copied = false; modal.input.insert_char(c); }
            _ => {}
        }
        self.active_modal = Some(ActiveModal::SideQuestion(modal));
    }

    fn handle_list_picker_key(&mut self, mut picker: PickerState, key: KeyEvent) {
        if is_cancel_key(key) { self.advance_modal_queue(); return; }
        // Fast typing or PTY/SSH packet coalescing after `Esc` (e.g. `Esc` then `/status`)
        // arrives from crossterm as `Alt+<char>`. Since list pickers have no `Alt+<char>`
        // shortcuts, treat it as `Esc` closing the picker followed by typing `<char>`.
        if key.modifiers == KeyModifiers::ALT {
            if let KeyCode::Char(c) = key.code {
                self.advance_modal_queue();
                self.handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                return;
            }
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if picker.kind == PickerKind::Session && ctrl {
            match key.code {
                KeyCode::Char('y' | 'Y') => {
                    if let Some(chosen) = picker.selected_item().cloned().filter(|it| it.value != "__new__") {
                        picker.confirm_delete = None;
                        let short_id: String = chosen.value.chars().take(8).collect();
                        if self.interactive {
                            let mut out = io::stdout();
                            let _ = out.write_all(encode_osc52_clipboard(&chosen.value).as_bytes()).and_then(|_| out.flush());
                        }
                        picker.status_banner = Some(format!(
                            "✓ {} #{short_id}",
                            self.locale.t("Copied session ID", "已复制会话 ID")
                        ));
                    }
                    self.active_modal = Some(ActiveModal::Picker(picker));
                    return;
                }
                KeyCode::Char('d' | 'D') => {
                    if let Some(chosen) = picker.selected_item().cloned().filter(|it| it.value != "__new__") {
                        if self.running {
                            picker.status_banner = Some(self.locale.t(
                                "Cannot delete a session while a turn is running.",
                                "当前任务运行中，暂不可删除会话。",
                            ).to_string());
                        } else if picker.confirm_delete.as_deref() == Some(chosen.value.as_str()) {
                            picker.confirm_delete = None;
                            let target_id = chosen.value.clone();
                            let short_id: String = target_id.chars().take(8).collect();
                            if let Err(err) = crate::continuity::authorize(&self.store, &target_id) {
                                picker.status_banner = Some(self.locale.continuity_error(err));
                            } else {
                                match crate::runtime_state::delete_conversation_control_state(
                                    &self.store,
                                    &crate::shared_conversation_runtime(),
                                    &target_id,
                                ) {
                                    Ok(_) => {
                                        picker.items.retain(|it| it.value != target_id);
                                        picker.clamp_selection(10);
                                        if target_id == self.session_id {
                                            self.execute_slash_command("/new", "");
                                        }
                                        picker.status_banner = Some(format!(
                                            "✓ {} #{short_id}",
                                            self.locale.t("Deleted session", "已删除会话")
                                        ));
                                    }
                                    Err(e) => {
                                        picker.status_banner = Some(format!("delete error: {e}"));
                                    }
                                }
                            }
                        } else {
                            picker.status_banner = None;
                            picker.confirm_delete = Some(chosen.value);
                        }
                    }
                    self.active_modal = Some(ActiveModal::Picker(picker));
                    return;
                }
                _ => {}
            }
        }
        picker.status_banner = None;
        match key.code {
            KeyCode::Enter => if let Some(chosen) = picker.selected_item().cloned() {
                if picker.kind == PickerKind::Session && self.running {
                    picker.confirm_delete = None;
                    picker.status_banner = Some(self.locale.t(
                        "Cannot switch sessions while a turn is running. Press Esc to stop the turn first.",
                        "当前任务运行中，暂不可切换会话。请等待结束或先按 Esc 中断任务。",
                    ).to_string());
                    self.active_modal = Some(ActiveModal::Picker(picker));
                    return;
                }
                match picker.kind {
                    PickerKind::Model => { self.cmd_model(&chosen.value); if self.interactive && !chosen.value.starts_with("bot:") { self.open_thinking_picker(Some(&chosen.label)); } }
                    PickerKind::Thinking => self.cmd_thinking(&chosen.value),
                    PickerKind::Permission => self.cmd_permissions(&chosen.value),
                    PickerKind::Expert => self.cmd_experts(&chosen.value),
                    PickerKind::Session => if chosen.value == "__new__" { self.execute_slash_command("/new", ""); } else { self.cmd_resume(&chosen.value); }
                    PickerKind::Language => self.cmd_lang(&chosen.value),
                    PickerKind::Command => self.choose_command(&chosen.value),
                    PickerKind::Task => self.open_task_actions(&chosen.value),
                    PickerKind::TaskAction | PickerKind::TaskConfirm => {
                        let (verb, target) = split_subcmd(&chosen.value);
                        if !verb.is_empty() { self.dispatched_command(verb, target, picker.kind == PickerKind::TaskConfirm); }
                    }
                    PickerKind::History => {
                        self.composer.buffer = chosen.value;
                        self.composer.cursor = self.composer.buffer.len();
                        self.reset_slash_menu();
                    }
                }
                self.advance_modal_queue();
                return;
            },
            KeyCode::Up | KeyCode::BackTab => picker.move_by(-1),
            KeyCode::Down | KeyCode::Tab => picker.move_by(1),
            KeyCode::Char('p') if ctrl => picker.move_by(-1),
            KeyCode::Char('n') if ctrl => picker.move_by(1),
            KeyCode::PageUp => picker.move_by(-5),
            KeyCode::PageDown => picker.move_by(5),
            KeyCode::Left => if picker.kind == PickerKind::Model && picker.filter.buffer.is_empty() { self.cycle_reasoning_effort(false); } else { picker.filter.move_left(); },
            KeyCode::Right => if picker.kind == PickerKind::Model && picker.filter.buffer.is_empty() { self.cycle_reasoning_effort(true); } else { picker.filter.move_right(); },
            KeyCode::Home => if picker.filter.buffer.is_empty() { picker.reset_filter_selection(); } else { picker.filter.move_home(); },
            KeyCode::End => if picker.filter.buffer.is_empty() {
                let count = picker.filtered_indices().len();
                if count > 0 { picker.selected = count - 1; picker.clamp_selection(10); }
            } else { picker.filter.move_end(); },
            KeyCode::Backspace => { picker.filter.backspace(); picker.reset_filter_selection(); }
            KeyCode::Delete => { picker.filter.delete(); picker.reset_filter_selection(); }
            KeyCode::Char('u') if ctrl => { picker.filter.clear(); picker.reset_filter_selection(); }
            KeyCode::Char(c) if is_plain_char(key) => { picker.filter.insert_char(c); picker.reset_filter_selection(); }
            _ => {}
        }
        self.active_modal = Some(ActiveModal::Picker(picker));
    }

    fn handle_key_event(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press { return; }
        self.completion_hint = None;

        if let Some(modal) = self.active_modal.take() {
            match modal {
                ActiveModal::Approval { tool_name, target_key, summary, reason, mut selected, mut scroll, reply } => {
                    let count = if reply.can_grant { 5 } else { 4 };
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    let (cols_u16, _) = terminal::size().unwrap_or((100, 30));
                    let rev_inner_w = sheet_width(cols_u16 as usize).saturating_sub(2);
                    let wrapped_review_len: usize = summary
                        .lines()
                        .map(|line| wrap_ansi_hard(line, rev_inner_w).len())
                        .sum();
                    let choice = if let Some(c) = approval_shortcut_choice(key, false) {
                        Some(c)
                    } else if matches!(key.code, KeyCode::PageUp) && scroll > 0 {
                        scroll = scroll.saturating_sub(5); None
                    } else if matches!(key.code, KeyCode::PageDown) && scroll + 1 < wrapped_review_len {
                        scroll = (scroll + 5).min(wrapped_review_len.saturating_sub(1)); None
                    } else if self.handle_modal_scroll(key) {
                        None
                    } else if ctrl && matches!(key.code, KeyCode::Char('p' | 'P')) {
                        selected = cycle_index(selected, count, false); None
                    } else if ctrl && matches!(key.code, KeyCode::Char('n' | 'N')) {
                        selected = cycle_index(selected, count, true); None
                    } else if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                        match key.code {
                            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k' | 'K') => { selected = cycle_index(selected, count, false); None }
                            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j' | 'J') => { selected = cycle_index(selected, count, true); None }
                            KeyCode::Home => { selected = 0; None }
                            KeyCode::End => { selected = count - 1; None }
                            KeyCode::Enter => Some(approval_choice_at(selected + usize::from(!reply.can_grant && selected > 0))),
                            _ => None,
                        }
                    } else { None };
                    if let Some(c) = choice.filter(|c| *c != ApprovalChoice::AllowForTargetInSession || reply.can_grant) {
                        if c == ApprovalChoice::AllowAllInSession {
                            if let Err(error) = persist_session_profile(&self.store, &self.session_id, PermissionProfile::AllowAll) {
                                self.push_error(error);
                                let _ = reply.send(ApprovalChoice::Deny);
                                self.advance_modal_queue();
                                return;
                            }
                            self.sync_permission_profile(PermissionProfile::AllowAll, true);
                            crate::shared_conversation_runtime().interactions().approve_all_pending(&self.session_id);
                            self.pending_modals.retain(|q| !matches!(q, ActiveModal::Approval { .. }));
                        } else if reply.send(c) {
                            match c {
                                ApprovalChoice::ReturnToInput => self.push_system(self.locale.format_paused_before(&tool_name, &target_key)),
                                _ => {}
                            }
                        }
                        self.advance_modal_queue();
                    } else {
                        self.active_modal = Some(ActiveModal::Approval { tool_name, target_key, summary, reason, selected, scroll, reply });
                    }
                    return;
                }
                ActiveModal::AskUser { id, question, options, mut input, mut cursor_opt, mut selected_opts, mut scroll, reply } => {
                    if is_cancel_key(key) {
                        self.pending_questions.lock().unwrap().retain(|q| q.id != id);
                        let _ = reply.send(None);
                        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C')) {
                            let now = Instant::now();
                            self.stop_current_turn();
                            self.clear_session_modals();
                            if self.last_ctrl_c_while_running.is_some_and(|p| now.duration_since(p) <= Duration::from_secs(2)) {
                                self.should_exit = true;
                            } else {
                                self.last_ctrl_c_while_running = Some(now);
                                self.completion_hint = Some(self.locale.exit_hint().to_string());
                            }
                            return;
                        }
                        self.advance_modal_queue();
                        return;
                    }
                    match key.code {
                        KeyCode::PageUp => { scroll = scroll.saturating_sub(6); }
                        KeyCode::PageDown => { scroll = scroll.saturating_add(6); }
                        KeyCode::Up if !options.is_empty() && input.buffer.is_empty() => {
                            cursor_opt = cycle_index(cursor_opt, options.len(), false);
                        }
                        KeyCode::Down if !options.is_empty() && input.buffer.is_empty() => {
                            cursor_opt = cycle_index(cursor_opt, options.len(), true);
                        }
                        KeyCode::Char(' ') if is_plain_char(key) && !options.is_empty() && input.buffer.is_empty() => {
                            if !selected_opts.remove(&cursor_opt) {
                                selected_opts.insert(cursor_opt);
                            }
                        }
                        KeyCode::Enter => {
                            let raw = input.submit();
                            let trimmed = raw.trim();
                            let answer = if !trimmed.is_empty() {
                                Some(resolve_typed_option_answer(trimmed, &options))
                            } else if !selected_opts.is_empty() {
                                let picked: Vec<String> = selected_opts
                                    .iter()
                                    .filter_map(|&idx| options.get(idx).cloned())
                                    .collect();
                                (!picked.is_empty()).then(|| picked.join(", "))
                            } else if !options.is_empty() {
                                options.get(cursor_opt).cloned()
                            } else {
                                None
                            };
                            self.pending_questions.lock().unwrap().retain(|q| q.id != id);
                            let _ = reply.send(answer);
                            self.advance_modal_queue();
                            return;
                        }
                        KeyCode::Left => input.move_left(),
                        KeyCode::Right => input.move_right(),
                        KeyCode::Home => input.move_home(),
                        KeyCode::End => input.move_end(),
                        KeyCode::Backspace => input.backspace(),
                        KeyCode::Delete => input.delete(),
                        KeyCode::Char(c) if is_plain_char(key) => input.insert_char(c),
                        _ => { let _ = self.handle_modal_scroll(key); }
                    }
                    self.active_modal = Some(ActiveModal::AskUser { id, question, options, input, cursor_opt, selected_opts, scroll, reply });
                    return;
                }
                ActiveModal::Picker(picker) => { self.handle_list_picker_key(picker, key); return; }
                ActiveModal::SideQuestion(modal) => { self.handle_side_question_key(modal, key); return; }
            }
        }

        if key.modifiers.contains(KeyModifiers::ALT) && !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('u' | 'U') => { self.scroll_transcript_up(10); return; }
                KeyCode::Char('d' | 'D') => { self.scroll_transcript_down(10); return; }
                KeyCode::Left | KeyCode::Char('b' | 'B') => { self.composer.move_word_left(); return; }
                KeyCode::Right | KeyCode::Char('f' | 'F') => { self.composer.move_word_right(); return; }
                KeyCode::Backspace => { self.composer.delete_word_backward(); self.reset_slash_menu(); return; }
                _ => {}
            }
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c' | 'C') => {
                    if self.running {
                        let now = Instant::now();
                        self.stop_current_turn();
                        if self.last_ctrl_c_while_running.is_some_and(|p| now.duration_since(p) <= Duration::from_secs(2)) {
                            self.should_exit = true;
                        } else {
                            self.last_ctrl_c_while_running = Some(now);
                            self.completion_hint = Some(self.locale.exit_hint().to_string());
                        }
                    } else {
                        self.last_ctrl_c_while_running = None;
                        if let Some(cancel) = &self.user_shell { cancel.store(true, Ordering::SeqCst); return; }
                        if !self.composer.buffer.is_empty() { self.composer.clear(); self.reset_slash_menu(); }
                        else if self.exit_armed.is_some_and(|at| at.elapsed() <= Duration::from_secs(2)) { self.should_exit = true; }
                        else {
                            self.exit_armed = Some(Instant::now());
                            self.completion_hint = Some(self.locale.exit_hint().to_string());
                        }
                    }
                    return;
                }
                KeyCode::Char('d' | 'D') => {
                    if self.composer.buffer.is_empty() {
                        if !self.running { self.should_exit = true; }
                    } else {
                        self.composer.delete();
                        self.reset_slash_menu();
                    }
                    return;
                }
                KeyCode::Char('u' | 'U') => { self.composer.kill_to_line_start(); self.reset_slash_menu(); return; }
                KeyCode::Char('a' | 'A') => { self.composer.move_line_home(); return; }
                KeyCode::Char('e' | 'E') => { self.composer.move_line_end(); return; }
                KeyCode::Char('w' | 'W') => { self.composer.delete_word_backward(); self.reset_slash_menu(); return; }
                KeyCode::Char('k' | 'K') => { self.composer.kill_to_end(); self.reset_slash_menu(); return; }
                KeyCode::Char('b' | 'B') => {
                    self.sidebar_visible = !self.sidebar_visible;
                    self.sidebar_user_dismissed = !self.sidebar_visible;
                    if self.sidebar_visible { self.refresh_cached_runtime_state(); }
                    return;
                }
                KeyCode::Char('j' | 'J') => { self.ensure_sidebar_open(); self.cycle_focus_target(true); return; }
                KeyCode::Char('p' | 'P') => { self.ensure_sidebar_open(); self.cycle_focus_target(false); return; }
                KeyCode::Char('x' | 'X') => { self.stop_focused_subagent(); return; }
                KeyCode::Char('t' | 'T') => { self.verbose_tools = !self.verbose_tools; self.entry_render_cache.clear(); return; }
                KeyCode::Char('l' | 'L') => { self.clear_transcript(); return; }
                KeyCode::Char('o' | 'O') => { self.cmd_resume(""); return; }
                KeyCode::Char('r' | 'R') => { self.open_history_picker(); return; }
                KeyCode::End => { self.scroll_offset = 0; self.auto_follow = true; return; }
                _ => {}
            }
        }

        let (cols_u16, _) = terminal::size().unwrap_or((100, 30));
        let composer_wrap_w = (cols_u16 as usize).saturating_sub(str_display_width("  › ") + 2).max(8);
        let slash_candidates = self.slash_menu_candidates();
        let slash_menu_open = self.editing_turn.is_none() && !slash_candidates.is_empty();
        match key.code {
            KeyCode::Esc => {
                if self.editing_turn.is_some() { self.cancel_message_edit(); return; }
                if slash_menu_open { self.slash_menu_dismissed = true; self.slash_menu_selected = 0; }
                else if self.running {
                    self.stop_current_turn();
                } else if let Some(cancel) = &self.user_shell {
                    cancel.store(true, Ordering::SeqCst);
                } else if !self.composer.buffer.is_empty() {
                    self.composer.clear();
                } else if self.edit_armed.take().is_some_and(|at| at.elapsed() <= Duration::from_secs(1)) {
                    self.execute_slash_command("/edit", "");
                } else if !self.first_turn {
                    self.edit_armed = Some(Instant::now());
                    self.completion_hint = Some(self.locale.pick([
                        "Press Esc again to edit your last message", "再按一次 Esc 编辑上一条消息", "再按一次 Esc 編輯上一則訊息", "もう一度 Esc で直前のメッセージを編集",
                        "Esc를 다시 누르면 마지막 메시지 편집", "Esc erneut drücken, um die letzte Nachricht zu bearbeiten", "Pulsa Esc otra vez para editar tu último mensaje",
                        "Appuyez encore sur Échap pour modifier le dernier message", "Нажмите Esc ещё раз, чтобы изменить последнее сообщение", "Pressione Esc novamente para editar sua última mensagem", "اضغط Esc مجدداً لتحرير رسالتك الأخيرة", "Premi di nuovo Esc per modificare il tuo ultimo messaggio", "अपना अंतिम संदेश संपादित करने के लिए Esc फिर से दबाएँ", "Tekan Esc lagi untuk mengedit pesan terakhir Anda",
                    ]).to_owned());
                }
            }
            KeyCode::PageUp => self.scroll_transcript_up(12),
            KeyCode::PageDown => self.scroll_transcript_down(12),
            KeyCode::Left => self.composer.move_left(),
            KeyCode::Right => self.composer.move_right(),
            KeyCode::Home => self.composer.move_line_home(),
            KeyCode::End => if self.composer.buffer.is_empty() && self.scroll_offset > 0 { self.scroll_offset = 0; self.auto_follow = true; } else { self.composer.move_line_end(); },
            KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) && !slash_menu_open => self.jump_to_adjacent_turn(true),
            KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) && !slash_menu_open => self.jump_to_adjacent_turn(false),
            KeyCode::Up => if slash_menu_open { self.slash_menu_selected = cycle_index(self.slash_menu_selected, slash_candidates.len(), false); }
                else if !self.composer.move_up_with_width(composer_wrap_w) { self.load_prompt_history(); self.composer.history_up(); },
            KeyCode::Down => if slash_menu_open { self.slash_menu_selected = cycle_index(self.slash_menu_selected, slash_candidates.len(), true); }
                else if !self.composer.move_down_with_width(composer_wrap_w) { self.composer.history_down(); },
            KeyCode::Backspace => { self.composer.backspace(); self.reset_slash_menu(); }
            KeyCode::Delete => { self.composer.delete(); self.reset_slash_menu(); }
            KeyCode::Tab => if slash_menu_open {
                let chosen = slash_candidates[self.slash_menu_selected.min(slash_candidates.len() - 1)].name;
                self.composer.buffer = format!("{chosen} ");
                self.composer.cursor = self.composer.buffer.len();
                self.slash_menu_selected = 0;
            } else {
                let candidates = self.composer.apply_tab_completion(&self.known_expert_names());
                if candidates.len() > 1 { self.completion_hint = Some(format!("Tab: {}", candidates.join("  "))); }
            },
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) || key.modifiers.contains(KeyModifiers::ALT) => {
                self.composer.insert_char('\n');
                self.reset_slash_menu();
            }
            KeyCode::Enter => {
                if let Some((from, latest, _)) = self.editing_turn.as_ref() {
                    if !self.composer.buffer.trim().is_empty() { self.submit_turn(self.composer.buffer.clone(), Some((*from, *latest))); }
                    return;
                }
                if slash_menu_open {
                    let chosen = slash_candidates[self.slash_menu_selected.min(slash_candidates.len() - 1)].name;
                    self.composer.clear();
                    self.reset_slash_menu();
                    self.execute_input(chosen);
                } else if self.composer.buffer[..self.composer.cursor].ends_with('\\') {
                    self.composer.backspace();
                    self.composer.insert_char('\n');
                    self.reset_slash_menu();
                } else {
                    match parse_user_input(&self.composer.buffer) {
                        ParsedInput::LiteralPrompt(prompt) => {
                            if self.running {
                                if !self.queue_message(&prompt) { return; }
                            } else {
                                self.start_turn(prompt);
                                if !self.running { return; }
                            }
                        }
                        ParsedInput::Slash { cmd, arg } if cmd == "/now" => {
                            if !self.send_queued_now(&arg) { return; }
                        }
                        _ => {
                            let line = self.composer.submit();
                            self.reset_slash_menu();
                            self.execute_input(&line);
                            return;
                        }
                    }
                    // Only accepted turns or queue entries consume the editor.
                    self.composer.submit();
                    self.reset_slash_menu();
                }
            }
            KeyCode::Char(c) if is_plain_char(key) => { self.composer.insert_char(c); self.reset_slash_menu(); }
            _ => {}
        }
    }
}

/// A light that passes over the words while something runs.
fn shimmer(text: &str, tick: usize, locale: TuiLocale) -> String {
    // Joined letters would fall apart between colors.
    if matches!(locale, TuiLocale::Ar | TuiLocale::Hi) { return format!("\x1b[38;5;250m{text}\x1b[0m"); }
    let width = str_display_width(text);
    let light = (tick * 2 % (width + 24)) as isize - 4;
    let (mut out, mut at, mut last) = (String::new(), 0isize, 0);
    for c in text.chars() {
        let color = match (at - light).abs() { 0..=1 => 255, 2..=3 => 252, 4..=5 => 249, _ => 246 };
        if color != last { out.push_str(&format!("\x1b[38;5;{color}m")); last = color; }
        out.push(c);
        at += char_display_width(c) as isize;
    }
    out + "\x1b[0m"
}

/// The last sentence that is complete. It stays readable, where the newest words would flicker.
fn latest_thought(text: &str) -> &str {
    let ends = |(at, c): (usize, char)| {
        let after = at + c.len_utf8();
        (matches!(c, '。' | '！' | '？' | '\n') || (matches!(c, '.' | '!' | '?') && text[after..].starts_with(char::is_whitespace))).then_some(after)
    };
    let text_end = text.trim_end().len();
    let mut ends = text.char_indices().rev().filter_map(ends).filter(|end| !text[*end..].trim().is_empty() || *end >= text_end);
    let (last, before) = (ends.next(), ends.next());
    let sentence = match (last, before) { (Some(last), before) => &text[before.unwrap_or(0)..last], _ => text };
    sentence.trim()
}

fn chars_unit(locale: TuiLocale) -> &'static str {
    locale.pick(["chars", "字", "字", "文字", "자", "Zeichen", "car.", "car.", "симв.", "caract.", "أحرف", "car.", "वर्ण", "kar."])
}

fn is_subagent_tool(name: &str) -> bool {
    matches!(name, "spawn_agent" | "delegate_expert" | "task_control" | "list_experts")
}

/// The first line says what happened. ^T shows the arguments in full.
fn finished_tool_body(
    locale: TuiLocale, workspace: &Path, name: &str, target: &str, summary: &str, status: Option<ToolCallStatus>, diff_badge: Option<&str>,
) -> String {
    let failed = status == Some(ToolCallStatus::Failed);
    // The check mark says that it worked. A change is told by the lines it touched, a command by the time it took when that was long.
    let summary = match (failed, diff_badge, command_took(summary)) {
        (false, Some(_), _) if !target.is_empty() => "",
        (false, _, Some(took)) => &if took < 1_000 { String::new() } else { format!("{:.1}s", took as f32 / 1000.0) },
        _ if summary.starts_with("approval_required: user approval denied") => locale.pick(["Denied", "已拒绝", "已拒絕", "拒否しました", "거부됨", "Abgelehnt", "Denegado", "Refusé", "Отклонено", "Negado", "مرفوض", "Negato", "अस्वीकृत", "Ditolak"]),
        _ if failed => summary.split_once(": ").filter(|(code, _)| code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).map_or(summary, |(_, text)| text),
        _ => summary,
    };
    let mut display = locale.tool_summary(name, summary).into_owned();
    if let Ok(canon) = std::fs::canonicalize(workspace) {
        let canon_prefix = format!("{}{}", canon.display(), std::path::MAIN_SEPARATOR);
        display = display.replace(&canon_prefix, "");
    }
    let workspace_prefix = format!("{}{}", workspace.display(), std::path::MAIN_SEPARATOR);
    display = display.replace(&workspace_prefix, "");
    let display = if failed { display.as_str() } else { display.lines().next().unwrap_or("") };
    let target = if display.contains(target) { "" } else { target };
    let diff = diff_badge.filter(|_| status == Some(ToolCallStatus::Completed)).map(|badge| format!("  {badge}")).unwrap_or_default();
    format_tool_result_body(target, display, failed, &diff)
}

/// The milliseconds of a command that ended well.
fn command_took(summary: &str) -> Option<u64> {
    summary.strip_prefix("Shell exited with status 0 (")?.strip_suffix("ms)")?.parse().ok()
}

/// Further lines start below the name of the tool.
fn wrap_tool_row(row: &str, width: usize) -> Vec<String> {
    wrap(row, width.saturating_sub(4).max(8)).into_iter().enumerate().map(|(i, line)| if i == 0 { line } else { format!("    {line}") }).collect()
}

fn finished_tool_row(locale: TuiLocale, name: &str, body: &str, status: Option<ToolCallStatus>, cancelled: bool) -> String {
    let label = locale.tool_label(name);
    match status {
        _ if cancelled => {
            let stopped = locale.pick(["Cancelled", "已取消", "已取消", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено", "Cancelado", "تم الإلغاء", "Annullato", "रद्द किया गया", "Dibatalkan"]);
            format!("  \x1b[38;5;246m◼ {label} · {stopped}\x1b[0m")
        }
        Some(ToolCallStatus::Failed) => format!("  \x1b[38;5;203m✗\x1b[0m \x1b[1m{label}\x1b[0m  {body}"),
        Some(ToolCallStatus::Completed) if name == "computer" && body.contains('⚠') => format!("  \x1b[1m{label}\x1b[0m  {body}"),
        Some(ToolCallStatus::Completed) if is_subagent_tool(name) => format!("  \x1b[38;5;110m↳ {label}\x1b[0m  \x1b[38;5;246m{body}\x1b[0m"),
        Some(ToolCallStatus::Completed) => format!("  \x1b[38;5;78m✓\x1b[0m \x1b[38;5;250m{label}\x1b[0m  \x1b[38;5;245m{body}\x1b[0m"),
        _ => format!("  ? {label} · {}", locale.tool_result_unavailable()),
    }
}

fn format_tool_result_body(arg_preview: &str, summary: &str, is_error: bool, diff_suffix: &str) -> String {
    match (arg_preview.is_empty(), summary.is_empty()) {
        (true, _) => format!("{summary}{diff_suffix}"),
        (_, true) => format!("{arg_preview}{diff_suffix}"),
        _ if is_error => format!("{arg_preview} — {summary}"),
        _ => format!("{arg_preview} · {summary}{diff_suffix}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_selectable_row(
    selected: bool, bg: &str, sel_prefix: &str, norm_prefix: &str, label: &str, detail: &str,
    sel_detail_sgr: &str, norm_detail_sgr: &str, inner_w: usize,
) -> String {
    if selected {
        let used = str_display_width(sel_prefix) + str_display_width(label) + str_display_width(detail);
        let pad = " ".repeat(inner_w.saturating_sub(used));
        format!("{bg}{sel_prefix}\x1b[1;38;5;255m{label}\x1b[0m{bg}{sel_detail_sgr}{detail}{pad}\x1b[0m")
    } else {
        format!("{norm_prefix}\x1b[38;5;250m{label}\x1b[0m{norm_detail_sgr}{detail}\x1b[0m")
    }
}

fn approval_shortcut_choice(key: KeyEvent, enter_denies: bool) -> Option<ApprovalChoice> {
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('c' | 'C') | KeyCode::Char('d' | 'D') if enter_denies || matches!(key.code, KeyCode::Char('c' | 'C')))
    {
        return Some(ApprovalChoice::ReturnToInput);
    }
    if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
        return match key.code {
            KeyCode::Char('1' | 'y' | 'Y') => Some(ApprovalChoice::AllowOnce),
            KeyCode::Char('2' | 'a' | 'A') => Some(ApprovalChoice::AllowForTargetInSession),
            KeyCode::Char('3' | 'r' | 'R') | KeyCode::Esc => Some(ApprovalChoice::ReturnToInput),
            KeyCode::Char('4' | 'n' | 'N') => Some(ApprovalChoice::Deny),
            KeyCode::Enter if enter_denies => Some(ApprovalChoice::Deny),
            KeyCode::Char('5' | 's' | 'S') => Some(ApprovalChoice::AllowAllInSession),
            _ => None,
        };
    }
    None
}

fn is_cancel_key(key: KeyEvent) -> bool {
    key.code == KeyCode::Esc || (key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C')))
}

fn is_plain_char(key: KeyEvent) -> bool {
    !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT)
}

fn split_subcmd(rest: &str) -> (&str, &str) {
    rest.trim().split_once(char::is_whitespace).map_or((rest.trim(), ""), |(s, b)| (s.trim(), b.trim()))
}

fn finalize_runtime_turn(
    store: &Store, rt: &nola_engine::ConversationRuntime, conv_id: &str, res: Result<AgentRunResult, nola_engine::AgentError>, mut writer: ReplyWriter, locale: TuiLocale,
) -> (Result<AgentRunResult, String>, Vec<ToolCallRecord>) {
    let result = res.map_err(|error| crate::reasons::told(error, locale).user_message);
    writer.finish(&mut |_| {});
    let artifact = match &result {
        Ok(ok) => rt.finish_turn_ok(conv_id, writer.text(&ok.final_text), ok.usage.clone(), ok.cancelled),
        Err(msg) => rt.finish_turn_error(conv_id, msg.clone()),
    };
    // The step that the engine saved holds the source of an interface. The apps show the interface itself.
    if let (Ok(ok), Some(turn)) = (&result, artifact.as_ref().filter(|turn| !turn.ui_surfaces.is_empty())) {
        let id = format!("{}:assistant", turn.run_id);
        let status = nola_engine::runtime::turn_completion_status(ok.cancelled, ok.stop_reason.as_deref(), &turn.text, true);
        let _ = store.append_event(conv_id, "chat_assistant", json!({
            "id": id, "message_id": id, "content": turn.text, "reasoning": turn.reasoning, "status": status, "stop_reason": ok.stop_reason,
            "cancelled": ok.cancelled, "uiSurfaces": turn.ui_surfaces, "usage": ok.usage,
        }), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE);
    }
    (result, artifact.map(|turn| turn.tool_calls).unwrap_or_default())
}

fn session_workspace(sess: &Session, locale: TuiLocale) -> Result<PathBuf, String> {
    let path = Path::new(&sess.workspace_root);
    path.canonicalize().ok().filter(|t| path.is_absolute() && t.is_dir()).ok_or_else(|| format!("{}: {}", locale.pick([
        "Workspace unavailable", "工作区不可用", "工作區無法使用", "ワークスペースを開けません", "작업 공간을 열 수 없습니다",
        "Arbeitsbereich nicht verfügbar", "Espacio de trabajo no disponible", "Espace de travail indisponible", "Рабочая папка недоступна", "Espaço de trabalho indisponível", "مساحة العمل غير متوفرة", "Spazio di lavoro non disponibile", "वर्कस्पेस अनुपलब्ध है", "Ruang kerja tidak tersedia",
    ]), path.display()))
}

/// With `cancel`, also the tools of MCP servers as they are now. That may take a few seconds.
fn workspace_registry(
    suite: &Arc<ModulesSuite>, db_path: &Path, subagents: &Arc<SubagentManager>, planning: &Arc<PlanningState>, session_id: &str, cancel: Option<&AtomicBool>,
) -> Arc<ToolRegistry> {
    let mut registry = suite.tool_registry();
    crate::macos_productivity::register_macos_productivity_tools(&mut registry, &suite.store, true);
    let discovered_mcp_tools = cancel.map_or_else(Vec::new, |cancel| crate::tool_catalog::register_mcp(suite, &mut registry, Some(cancel), session_id, false));
    subagents.set_tool_factory(Some(crate::build_subagent_tool_factory(suite, &registry, discovered_mcp_tools, Vec::new())));
    crate::orchestrator::tools::register_orchestration_tools(&mut registry, suite.store.clone());
    register_subagent_tools(subagents, &mut registry);
    crate::register_media_generation_tools(&mut registry, Arc::new(suite.store.clone()), db_path.parent().map(Path::to_path_buf));
    nola_engine::register_cluster_tools(subagents.cluster_bus(), subagents.cluster_blackboard(), "", String::new(), &mut registry);
    register_planning_tools(suite.store.clone(), planning, &mut registry);
    Arc::new(registry)
}

fn launch_route(
    store: &Store, cfg: &AppliedConfig, session: Option<&Session>, model: Option<&str>,
) -> Result<ModelRouteConfig, String> {
    let Some(name) = model else { return crate::conversation_model::stored_route(store, cfg, session) };
    let mut route = if name.contains(':') {
        crate::model_control::routing::chat_route(store, cfg, None, Some(name))?
    } else {
        // A bare name can repeat an inherited Bot choice with no model on the row.
        if let Some(saved) = session {
            let current = crate::conversation_model::stored_route(store, cfg, Some(saved));
            if saved.model_id.as_deref() == Some(name) || current.as_ref().is_ok_and(|r| r.model == name) {
                return current;
            }
        }
        crate::config::explicit_route(store, cfg, name)?
    };
    if let Some(saved) = session {
        let settings = store.get_kv(&format!("conv_settings:{}", saved.id)).map_err(|e| e.to_string())?;
        crate::conversation_model::Selections::default().apply_overrides(store, &mut route, settings.as_ref());
    }
    Ok(route)
}

pub fn run_tui(store: Store, suite: Arc<ModulesSuite>, workspace: &Path, launch: TuiLaunchOptions) -> Result<u8, String> {
    let saved_locale = store.get_kv("tui_locale").ok().flatten().and_then(|v| v.as_str().map(ToOwned::to_owned));
    let locale = TuiLocale::from_env_or_override(launch.lang.as_deref(), saved_locale.as_deref());
    crate::continuity::finish_interrupted_turns(&store);
    let git_root = detect_git_root(workspace);
    let (session_id, first_turn, resumed_session) = if let Some(sid) = launch.session_id.clone() {
        let sess = store.get_session(&sid).map_err(|e| e.to_string())?;
        if sess.is_some() && !store.is_user_conversation_session(&sid).unwrap_or(true) {
            return Err(locale.pick([
                "That session belongs to an automation or internal task and cannot be opened in TUI chat.",
                "该会话属于自动化执行或内部子任务，不能在终端对话界面中直接打开。",
                "該對話屬於自動化執行或內部子任務，無法在終端對話介面中直接開啟。",
                "このセッションは自動化または内部タスク用のため、TUI チャットでは開けません。",
                "이 세션은 자동화 또는 내부 작업용이므로 TUI 대화에서 열 수 없습니다.",
                "Diese Sitzung gehört zu einer Automation oder internen Aufgabe und kann hier nicht geöffnet werden.",
                "Esta sesión pertenece a una automatización o tarea interna y no puede abrirse aquí.",
                "Cette session appartient à une automatisation ou tâche interne et ne peut pas être ouverte ici.",
                "Эта сессия принадлежит автоматизации или внутренней задаче и не может быть открыта здесь.", "Essa sessão pertence a uma automação ou tarefa interna e não pode ser aberta no chat TUI.", "تنتمي تلك الجلسة إلى أتمتة أو مهمة داخلية ولا يمكن فتحها في دردشة TUI.", "Questa sessione appartiene a un'automazione o a un'attività interna e non può essere aperta nella chat TUI.", "वह सत्र किसी ऑटोमेशन या आंतरिक कार्य से संबंधित है और उसे TUI चैट में नहीं खोला जा सकता।", "Sesi tersebut milik otomasi atau tugas internal dan tidak dapat dibuka di obrolan TUI.",
            ]).into());
        }
        let exists = sess.is_some();
        (sid, !exists, sess)
    } else if launch.resume {
        match pick_best_resume_session(&store, workspace, git_root.as_deref()) {
            Some(latest) => (latest.id.clone(), false, Some(latest)),
            None => (new_id(), true, None),
        }
    } else {
        (new_id(), true, None)
    };

    if !first_turn {
        // Check before even the line-mode preview, model lookup or profile override.
        crate::continuity::authorize(&store, &session_id).map_err(|e| locale.continuity_error(e))?;
    }
    let resumed_workspace = resumed_session.as_ref().map(|s| session_workspace(s, locale)).transpose()?;
    let workspace = resumed_workspace.as_deref().unwrap_or(workspace);
    let suite = if suite.workspace_root != workspace {
        Arc::new(ModulesSuite::new(store.clone(), workspace.to_owned(), suite.user_home.clone()))
    } else { suite };
    let (git_root, git_branch) = (detect_git_root(workspace), detect_git_branch(workspace));
    let cfg = load_active_config(&store);
    let model = launch.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    let live_route = launch_route(&store, &cfg, resumed_session.as_ref(), model).ok().and_then(|mut route| {
        // Several accounts can share the endpoint. Matching it again would pick the first one.
        if let Some(endpoint) = launch.endpoint.as_deref().map(str::trim).filter(|ep| !ep.is_empty()) {
            if route.endpoint.trim_end_matches('/') != endpoint.trim_end_matches('/') {
                if model.is_some_and(|name| name.contains(':')) { return None; }
                route = cfg.endpoint_route(endpoint, &route.model, None).ok()?;
            }
        }
        crate::config::ensure_fresh_route_credentials(&store, &mut route);
        Some(route)
    });

    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let line_interactive_tty = !interactive && io::stdin().is_terminal() && io::stderr().is_terminal();
    let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
    // The TUI may outlive a connection edit. Don't retry using a startup
    // snapshot after a fallback has been disabled or removed.
    let fallback_routes = Arc::new(Mutex::new(fallback_resolver(&cfg)));
    let fallbacks: Option<nola_engine::FallbackResolver> = Some({
        let current = Arc::clone(&fallback_routes);
        Arc::new(move |route: &ModelRouteConfig| {
            let resolve = current.lock().ok().and_then(|guard| guard.clone());
            resolve.map_or_else(Vec::new, |resolve| resolve(route))
        }) as nola_engine::FallbackResolver
    });
    let last_step_usage = Arc::new(Mutex::new(None::<TokenUsage>));
    let retry_tx = Mutex::new(worker_tx.clone());
    let caller: Arc<dyn ModelCaller> = Arc::new(TuiModelCaller {
        inner: crate::config::http_model_caller(300).map_err(|e| e.user_friendly_message())?
            .with_fallbacks(fallbacks.clone())
            .with_retry_notice(move |notice| {
                let msg = notice.display_message(locale.code());
                if interactive { if let Ok(g) = retry_tx.lock() { let _ = g.send(WorkerMsg::Notice { is_error: false, text: msg }); } }
                else { eprintln!("[retry] {msg}"); }
            }),
        last_step_usage: Arc::clone(&last_step_usage),
    });
    let raw_caller: Arc<dyn ModelCaller> = Arc::new(
        crate::config::http_model_caller(300).map_err(|e| e.user_friendly_message())?
            .with_fallbacks(fallbacks),
    );
    let llm_client = LlmClient::new(120).ok();

    // Never implicitly trust repository `.nola/settings.json` or `.nola/hooks.json` in TUI!
    let workspace_trusted = false;
    let explicit_cli_profile = launch.permission_profile
        .or_else(|| std::env::var("NOLA_PERMISSION_PROFILE").ok().and_then(|s| PermissionProfile::parse_strict(&s).ok()))
        .or_else(|| launch.yes.then_some(PermissionProfile::AllowAll));
    let startup_turn_policy = crate::turn_context::resolve_turn_policy(&store, &cfg, None, None, explicit_cli_profile);
    let cli_network_denied = launch
        .network_policy
        .as_deref()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("deny"));
    let network_allowed = startup_turn_policy.network_allowed && !cli_network_denied;
    let mut base_policy = EffectivePolicy::load(workspace, suite.user_home.as_deref(), workspace_trusted, explicit_cli_profile, network_allowed);
    crate::web_api::apply_store_user_permission_rules(&store, &mut base_policy);
    if explicit_cli_profile.is_none() && base_policy.profile == PermissionProfile::default() && startup_turn_policy.effective_permission_profile != PermissionProfile::default() {
        base_policy.profile = startup_turn_policy.effective_permission_profile;
    }
    let permission_profile = base_policy.profile;

    crate::execution_backends::ensure_external_expert_runner_registered();
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&raw_caller)));
    let _ = subagents.reconcile_orphaned_tasks();
    let tx_sub = worker_tx.clone();
    subagents.set_observer(Some(Arc::new(move |snap| { let _ = tx_sub.send(WorkerMsg::SubagentUpdate(snap)); })));

    let cancel = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&cancel));
    let pending_questions: Arc<Mutex<Vec<PendingQuestionRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let active_turn_session_id = Arc::new(Mutex::new(String::new()));
    let planning = Arc::new(PlanningState::default());
    if interactive || line_interactive_tty {
        let (tx_q, pq, turn_sid, cancel_q) = (
            worker_tx.clone(),
            Arc::clone(&pending_questions),
            Arc::clone(&active_turn_session_id),
            Arc::clone(&cancel),
        );
        let hub_q = crate::shared_conversation_runtime().interactions();
        planning.set_user_input_callback(Some(Arc::new(move |question, options| {
            if cancel_q.load(Ordering::Acquire) {
                return None;
            }
            let current_sid = turn_sid.lock().map(|g| g.clone()).unwrap_or_default();
            let qid = new_id();
            let hub_rx = hub_q.register_question_for_run(
                qid.clone(),
                current_sid.clone(),
                None,
                question.to_string(),
                options.to_vec(),
                Some(now_ms() + 300_000),
            );
            pq.lock().unwrap_or_else(|e| e.into_inner()).push(PendingQuestionRecord {
                id: qid.clone(),
                question: question.to_string(),
                options: options.to_vec(),
            });
            let ans = if interactive {
                let (reply_tx, reply_rx) = mpsc::channel();
                if tx_q.send(WorkerMsg::UserQuestion {
                    session_id: current_sid.clone(),
                    id: qid.clone(),
                    question: question.to_string(),
                    options: options.to_vec(),
                    reply: reply_tx,
                }).is_err() {
                    None
                } else {
                    let deadline = Instant::now() + Duration::from_secs(300);
                    loop {
                        if cancel_q.load(Ordering::Acquire) || Instant::now() >= deadline {
                            break None;
                        }
                        if let Ok(hub_ans) = hub_rx.try_recv() {
                            break hub_ans;
                        }
                        match reply_rx.recv_timeout(Duration::from_millis(80)) {
                            Ok(val) => break val,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                        }
                    }
                }
            } else {
                prompt_question_line_mode_cancellable(question, options, &cancel_q)
            };
            hub_q.remove_interaction(&current_sid, &qid);
            pq.lock().unwrap_or_else(|e| e.into_inner()).retain(|q| q.id != qid);
            ans
        })));
    }
    let registry = workspace_registry(&suite, &launch.db_path, &subagents, &planning, &session_id, None);
    // Connections stay open between messages.
    let mcp = crate::mcp_control::manager(&store);
    if interactive {
        crate::mcp_control::follow_store(&store, &suite);
        for server in crate::mcp_control::servers_to_run(&store, &suite.workspace_root) { drop(mcp.discover(server)); }
    }

    let mut ctx = ToolContext::new(workspace);
    ctx.interactive_user_input = interactive || line_interactive_tty;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = permission_profile;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.session_id = session_id.clone();

    let terminate_signal = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&terminate_signal));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&terminate_signal));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&cancel));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&cancel));
    }
    let initial_plan_mode = is_plan_mode(&store, &session_id);
    base_policy.plan_mode = initial_plan_mode;
    let session_inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    subagents.set_parent_inbox_for(&session_id, Arc::clone(&session_inbox));
    let initial_subagents = subagents.list_for_parent(&session_id);
    let initial_todos = nola_engine::planning::session_todo_items(&load_session_todos(&store, &session_id));
    let initial_session_usage = if first_turn { TokenUsage::default() } else { load_session_usage(&store, &session_id) };
    let default_sidebar_visible = initial_subagents.iter().any(|s| s.status == TaskStatus::Running);
    if let Ok(mut sid) = active_turn_session_id.lock() { *sid = session_id.clone(); }

    let before_bot = resumed_session.as_ref().filter(|session| crate::bot_conversation::conversation_bot_record(&store, &session.id).is_some())
        .and_then(|_| std::env::current_dir().ok());
    let mut app = TuiApp {
        before_bot,
        store, suite, workspace: workspace.to_path_buf(), git_root, git_branch, db_path: launch.db_path, cfg,
        live_route, agent: None, fallback_routes, last_step_usage, caller, planning, default_permission: permission_profile, raw_caller, llm_client,
        registry, _mcp: mcp, subagents, ctx, permission_profile, base_policy, network_allowed, workspace_trusted,
        session_id: session_id.clone(), session_title: resumed_session.as_ref().map(|s| s.title.clone()).filter(|t| !t.trim().is_empty()),
        active_turn_session_id, first_turn, pin_new_model: model.is_some(), cancel,
        pending_questions, session_inbox, active_expert: None, pending_attachments: Vec::new(), session_drafts: HashMap::new(),
        verbose_tools: false, locale, running: false, authorized_queue_head: None, turn_started_at: None, active_tools: Vec::new(), spinner_idx: 0,
        transcript: Vec::new(), entry_render_cache: Vec::new(), light_terminal: false, live_markdown: LiveMarkdown::default(), user_starts: Vec::new(), last_turn: None, exit_armed: None, edit_armed: None, history_loaded: false, user_shell: None, focused: true, stream_shown: 0, stream_carry: 0.0, stream_tick: Instant::now(), stream_arrived: Instant::now(), streaming_text: String::new(), streaming_reasoning: String::new(),
        scroll_offset: 0, auto_follow: true, new_result: None, last_max_scroll: 0, last_viewport_height: 24, cached_bg_jobs_count: 0, dispatched: Default::default(), last_frame_rows: Vec::new(), last_frame_size: (0, 0),
        last_cursor_pos: None,
        pending_subagent_wakeup: false, composer: ComposerState::default(),
        slash_menu_selected: 0, slash_menu_dismissed: false, completion_hint: None, active_modal: None,
        pending_modals: VecDeque::new(), worker_tx, worker_rx, last_usage: None, last_reply_usage: None,
        session_usage: initial_session_usage, cached_plan_mode: initial_plan_mode, compacting: Arc::new(AtomicBool::new(false)),
        cached_subagents: initial_subagents, cached_todos: initial_todos, last_runtime_sync: Instant::now(),
        sidebar_visible: default_sidebar_visible, sidebar_user_dismissed: false, focused_task_id: None, should_exit: false, exit_error: None,
        last_ctrl_c_while_running: None, editing_turn: None, interactive, mouse_capture_enabled: true,
        pending_mouse_capture: None, terminate_signal,
    };
    app.load_chat_agent();
    app.configure_parent();
    app.refresh_dispatched_quietly();
    if app.dispatched.active_count() == 0 { app.sidebar_visible = default_sidebar_visible; }
    app.subagents.set_approval_callback(app.ctx.interactive_user_input.then(|| app.build_approval_callback()));

    if !first_turn {
        if let Some(sess) = resumed_session {
            app.restore_session(&sess, true, explicit_cli_profile.is_some())?;
            if explicit_cli_profile.is_some() { let _ = persist_session_profile(&app.store, &sess.id, app.permission_profile); }
        } else {
            if explicit_cli_profile.is_some() { let _ = persist_session_profile(&app.store, &session_id, app.permission_profile); }
            app.push_system(format!("{} {session_id}", app.locale.t("Resuming session", "正在恢复会话")));
            app.load_session_preview(&session_id);
        }
    } else if launch.resume {
        app.push_system(app.locale.t("No previous session found for this workspace; started a new session.", "当前工作区暂无可恢复的历史会话，已开启新会话。"));
    } else if !interactive {
        app.push_system(format!(
            "{} | model={} | permission={} | workspace={}",
            locale.t("Nola v2 Interactive TUI", "Nola v2 交互式终端"), app.model_label(), permission_profile.as_canonical_str(), workspace.display()
        ));
    }
    if first_turn && app.live_route.is_none() && app.agent.is_none() {
        app.push_system(format!("/model · {}", app.model_unavailable_notice()));
    }
    let loop_res = if interactive { run_interactive_loop(&mut app) } else { run_line_fallback_loop(&mut app) };
    app.shutdown();
    loop_res?;
    if let Some(error) = app.exit_error { return Err(error); }
    Ok(0)
}

const HANDOFF_REFRESH: Duration = Duration::from_millis(500);

// The terminal has no blur layer. Replace the entire alternate screen and
// discard keys and bracketed paste events until Core returns this chat.
fn wait_for_handoff_return(app: &mut TuiApp, message: &str) -> Result<bool, String> {
    app.authorized_queue_head = None;
    if let Some(ActiveModal::SideQuestion(ref m)) = app.active_modal {
        m.abort_in_flight();
        app.active_modal = None;
    }
    app.last_frame_rows.clear();
    app.last_cursor_pos = None;
    let redraw = || -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.queue(Hide)?.queue(Clear(ClearType::All))?.queue(MoveTo(0, 0))?;
        write!(out, "🔒 {message}   [Esc]")?;
        out.flush()
    };
    redraw().map_err(|e| e.to_string())?;
    let mut refreshed = Instant::now();
    while !app.terminate_signal.load(Ordering::Acquire) {
        if event::poll(HANDOFF_REFRESH.saturating_sub(refreshed.elapsed())).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(key) if key.kind == KeyEventKind::Press && is_cancel_key(key) => return Ok(false),
                Event::Resize(_, _) => redraw().map_err(|e| e.to_string())?,
                _ => {}
            }
        }
        if refreshed.elapsed() < HANDOFF_REFRESH { continue; }
        refreshed = Instant::now();
        match crate::continuity::authorize(&app.store, &app.session_id) {
            Err(("conversation_locked", _)) => continue,
            Err(e) => return Err(app.locale.continuity_error(e)),
            Ok(()) => {}
        }
        let session = app.store.get_session(&app.session_id).map_err(|e| e.to_string())?
            .ok_or_else(|| app.locale.t("No saved sessions to resume.", "暂无可恢复的历史会话。").to_owned())?;
        app.cancel_message_edit();
        app.restore_session(&session, false, false)?;
        return Ok(true);
    }
    Ok(false)
}

fn run_interactive_loop(app: &mut TuiApp) -> Result<(), String> {
    app.light_terminal = theme::has_light_background();
    let mut guard = InteractiveTerminalGuard::enter_with_mouse(app.mouse_capture_enabled).map_err(|e| e.to_string())?;
    const STREAM_FRAME_INTERVAL: Duration = Duration::from_millis(33);
    let (mut last_tick, mut last_draw) = (Instant::now(), Instant::now() - STREAM_FRAME_INTERVAL);
    let (mut dirty, mut immediate_redraw) = (true, true);
    let mut in_front: Option<String> = None;
    let (mut draft_text, mut draft_owner, mut draft_changed_at) = (app.composer.buffer.clone(), app.session_id.clone(), None);
    let mut handoff_check = Instant::now() - HANDOFF_REFRESH;

    while !app.should_exit {
        if app.terminate_signal.load(Ordering::Acquire) {
            app.shutdown();
            app.should_exit = true;
            break;
        }
        // Active TUI turns hold a process-wide permit. Idle sessions can be
        // handed off by another process even when no terminal events arrive.
        if !app.first_turn && !app.running && handoff_check.elapsed() >= HANDOFF_REFRESH {
            handoff_check = Instant::now();
            if let Err(error) = crate::continuity::authorize(&app.store, &app.session_id) {
                if error.0 != "conversation_locked" { return Err(app.locale.continuity_error(error)); }
                let message = app.locale.continuity_error(error);
                if !wait_for_handoff_return(app, &message)? { return Ok(()); }
                if draft_changed_at.take().is_some() && draft_owner == app.session_id {
                    // Keep an unsaved edit local without overwriting a phone draft on return.
                    app.composer.clear();
                    app.composer.insert_str(&draft_text);
                }
                draft_owner.clone_from(&app.session_id);
                draft_text.clone_from(&app.composer.buffer);
                dirty = true;
                immediate_redraw = true;
                continue;
            }
        }
        if let Some(enabled) = app.pending_mouse_capture.take() {
            guard.set_mouse_capture(enabled).map_err(|e| e.to_string())?;
        }
        if app.drain_worker_messages() {
            dirty = true;
            if !app.running || app.active_modal.is_some() { immediate_redraw = true; }
        }
        if app.maybe_trigger_subagent_wakeup() { dirty = true; immediate_redraw = true; }

        let visible_draft = if let Some((_, _, draft)) = &app.editing_turn { draft.as_str() }
            else if app.composer.buffer.starts_with('/') && !app.composer.buffer.starts_with("//") { "" } else { &app.composer.buffer };
        if draft_owner != app.session_id {
            let restored_text = visible_draft.to_owned();
            if draft_changed_at.take().is_some() { app.save_composer_draft(&draft_owner, &draft_text); }
            draft_owner.clone_from(&app.session_id);
            draft_text = restored_text;
        } else if draft_text != visible_draft {
            draft_text = visible_draft.to_owned();
            draft_changed_at = Some(Instant::now());
        }
        if draft_changed_at.is_some_and(|at| draft_text.is_empty() || at.elapsed() >= Duration::from_millis(200)) {
            if !app.first_turn || app.running { app.save_composer_draft(&draft_owner, &draft_text); }
            draft_changed_at = None;
        }
        let any_active = app.running
            || app.active_subagent_count() > 0
            || app.compacting.load(Ordering::Relaxed)
            || app.user_shell.is_some()
            || matches!(app.active_modal, Some(ActiveModal::SideQuestion(ref m)) if m.asking);
        if any_active && last_tick.elapsed() >= Duration::from_millis(100) {
            app.spinner_idx = app.spinner_idx.wrapping_add(1);
            last_tick = Instant::now();
            dirty = true;
        }
        // Other programs can change this conversation while nothing happens here.
        if app.last_runtime_sync.elapsed() >= Duration::from_millis(if any_active { 600 } else { 2_000 }) && app.refresh_cached_runtime_state() {
            dirty = true;
        }
        dirty |= app.tell_dispatch_news();
        dirty |= app.stream_pending();
        let now_in_front = app.focused.then(|| app.session_id.clone());
        if in_front != now_in_front {
            crate::notices::show_in_terminal(&app.store, now_in_front.as_deref());
            in_front = now_in_front;
        }
        if dirty && (immediate_redraw || !any_active || last_draw.elapsed() >= STREAM_FRAME_INTERVAL) {
            app.draw_screen().map_err(|e| e.to_string())?;
            (dirty, immediate_redraw, last_draw) = (false, false, Instant::now());
        }

        let poll_timeout = if dirty && any_active {
            STREAM_FRAME_INTERVAL.saturating_sub(last_draw.elapsed()).max(Duration::from_millis(4))
        } else if any_active { Duration::from_millis(16) } else { Duration::from_millis(50) };
        if event::poll(poll_timeout).unwrap_or(false) {
            let mut drained = 0usize;
            loop {
                match event::read() {
                    Ok(Event::Key(key)) => { app.handle_key_event(key); dirty = true; immediate_redraw = true; }
                    Ok(Event::Mouse(mouse)) => match mouse.kind {
                        MouseEventKind::ScrollUp => {
                            match app.active_modal {
                                Some(ActiveModal::Picker(ref mut p)) => p.move_by(-1),
                                Some(ActiveModal::SideQuestion(ref mut m)) => { m.scroll = m.scroll.saturating_sub(3); }
                                Some(ActiveModal::Approval { ref mut scroll, .. }) => { *scroll = scroll.saturating_sub(3); }
                                Some(ActiveModal::AskUser { ref mut scroll, .. }) => { *scroll = scroll.saturating_sub(3); }
                                _ => app.scroll_transcript_up(3),
                            }
                            dirty = true; immediate_redraw = true;
                        }
                        MouseEventKind::ScrollDown => {
                            match app.active_modal {
                                Some(ActiveModal::Picker(ref mut p)) => p.move_by(1),
                                Some(ActiveModal::SideQuestion(ref mut m)) => { m.scroll = m.scroll.saturating_add(3); }
                                Some(ActiveModal::Approval { ref mut scroll, ref summary, .. }) => {
                                    let max_s = summary.lines().count().saturating_sub(1);
                                    *scroll = scroll.saturating_add(3).min(max_s);
                                }
                                Some(ActiveModal::AskUser { ref mut scroll, .. }) => { *scroll = scroll.saturating_add(3); }
                                _ => app.scroll_transcript_down(3),
                            }
                            dirty = true; immediate_redraw = true;
                        }
                        _ => {}
                    },
                    Ok(Event::Paste(text)) => { app.handle_paste(&text); dirty = true; immediate_redraw = true; }
                    Ok(Event::Resize(_, _)) => { dirty = true; immediate_redraw = true; }
                    Ok(Event::FocusGained) => app.focused = true,
                    Ok(Event::FocusLost) => app.focused = false,
                    Err(_) => { app.should_exit = true; break; }
                }
                drained += 1;
                if app.should_exit || drained >= 64 || !event::poll(Duration::ZERO).unwrap_or(false) {
                    break;
                }
            }
        }
    }
    if draft_changed_at.is_some() && (!app.first_turn || app.running) { app.save_composer_draft(&draft_owner, &draft_text); }
    drop(guard);
    Ok(())
}

fn run_line_fallback_loop(app: &mut TuiApp) -> Result<(), String> {
    let (stdin, mut input) = (io::stdin(), String::new());
    while !app.should_exit {
        if app.terminate_signal.load(Ordering::Acquire) {
            app.shutdown();
            app.should_exit = true;
            break;
        }
        print!("nola> ");
        let _ = io::stdout().flush();
        #[cfg(unix)]
        {
            // Poll stdin fd 0 in short slices so SIGINT/SIGTERM are observed promptly even
            // when signal_hook registers handlers with SA_RESTART.
            let mut pfd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
            let mut interrupted_by_sig = false;
            loop {
                if app.terminate_signal.load(Ordering::Acquire) {
                    app.shutdown();
                    app.should_exit = true;
                    interrupted_by_sig = true;
                    break;
                }
                if app.cancel.swap(false, Ordering::SeqCst) {
                    println!();
                    interrupted_by_sig = true;
                    break;
                }
                let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
                if rc > 0 { break; }
                if rc < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted { continue; }
                    break;
                }
            }
            if app.should_exit { break; }
            if interrupted_by_sig { continue; }
        }
        input.clear();
        match stdin.read_line(&mut input) {
            Ok(0) => break,
            Ok(_) => app.execute_input(&input),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => { app.cancel.store(false, Ordering::Relaxed); println!(); }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

// ============================================================================
// Helper Functions
// ============================================================================

fn print_entry_line_mode(entry: &TranscriptEntry, locale: TuiLocale) {
    match entry.kind {
        TranscriptKind::User => {}
        TranscriptKind::Assistant if !entry.title.is_empty() => println!("\n[{}] {}", entry.title, entry.body),
        TranscriptKind::Assistant | TranscriptKind::System => println!("{}", entry.body),
        TranscriptKind::Reasoning => println!("{} {}", locale.t("[reasoning]", "[思考过程]"), entry.body),
        TranscriptKind::Tool { .. } | TranscriptKind::RunningTool { .. } => eprintln!("[{}] {}", entry.title, entry.body),
        TranscriptKind::Error => eprintln!("error: {}", entry.body),
    }
}

fn extract_git_stdout(res: &nola_types::ToolExecutionResult) -> String {
    let val = res.payload.to_model_value();
    val.str_any(&["output"])
        .or_else(|| val.str_any(&["stdout"]).filter(|s| !s.is_empty()))
        .or_else(|| val.str_any(&["stderr"]).filter(|s| !s.is_empty()))
        .or_else(|| val.str_any(&["message"]))
        .map_or_else(|| res.payload.to_model_string(), ToOwned::to_owned)
}

struct TempFileCleanupGuard(PathBuf);
impl Drop for TempFileCleanupGuard { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }

fn compose_prompt_in_editor(original: &str) -> Result<Option<String>, String> {
    let editor_cmd = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok().filter(|s| !s.trim().is_empty())
        .or_else(|| ["vi", "nano"].iter().find(|b| find_binary_on_path(b).is_some()).map(|s| (*s).to_string()))
        .ok_or_else(|| "no editor found: set $VISUAL or $EDITOR (or install vi/nano)".to_string())?;
    let mut parts = editor_cmd.split_whitespace();
    let program = parts.next().ok_or_else(|| "empty $VISUAL/$EDITOR command".to_string())?;
    let extra_args: Vec<&str> = parts.collect();

    let tmp_path = std::env::temp_dir().join(format!("nola-prompt-{}.txt", new_id()));
    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts.open(&tmp_path).map_err(|e| format!("failed to create temp prompt file '{}': {e}", tmp_path.display()))?;
    let _cleanup_guard = TempFileCleanupGuard(tmp_path.clone());
    file.write_all(original.as_bytes()).map_err(|e| e.to_string())?;
    drop(file);

    let status = Command::new(program).args(&extra_args).arg(&tmp_path).status()
        .map_err(|e| format!("failed to launch editor '{program}': {e}"))?;
    let content = fs::read_to_string(&tmp_path).map_err(|e| e.to_string())?;
    if !status.success() { return Err(format!("editor '{program}' exited with status {status}")); }
    let trimmed = content.trim();
    Ok((!trimmed.is_empty() && trimmed != original.trim()).then(|| trimmed.to_string()))
}

/// A question on the error stream, set apart from the reply by a coloured edge.
fn print_line_mode_card(edge: &str, title: &str, body: &[String]) {
    let edge = format!("  {edge}│\x1b[0m ");
    let width = reply_printer::terminal_size().0.saturating_sub(5);
    reply_printer::clear_line();
    eprintln!();
    for line in std::iter::once(&format!("\x1b[1m{title}\x1b[0m")).chain(body).flat_map(|line| if line.is_empty() { vec![String::new()] } else { wrap_ansi_hard(line, width) }) {
        eprintln!("{}", reply_printer::for_stderr(&format!("{edge}{line}")));
    }
}

fn resolve_typed_option_answer(trimmed: &str, options: &[String]) -> String {
    if options.is_empty() {
        return trimmed.to_string();
    }
    if trimmed.contains(',') {
        let mut chosen = Vec::new();
        let mut all_valid = true;
        for part in trimmed.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match part.parse::<usize>() {
                Ok(num) if num >= 1 && num <= options.len() => chosen.push(options[num - 1].clone()),
                _ => {
                    all_valid = false;
                    break;
                }
            }
        }
        if all_valid && !chosen.is_empty() {
            return chosen.join(", ");
        }
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if num >= 1 {
            if let Some(opt) = options.get(num - 1) {
                return opt.clone();
            }
        }
    }
    trimmed.to_string()
}

fn read_stdin_line_cancellable(cancel: &AtomicBool, timeout: Duration) -> Option<String> {
    if !io::stdin().is_terminal() || cancel.load(Ordering::Acquire) {
        return None;
    }
    #[cfg(unix)]
    {
        let deadline = Instant::now() + timeout;
        let mut pfd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                return None;
            }
            let rc = unsafe { libc::poll(&mut pfd, 1, 80) };
            if rc > 0 { break; }
            if rc < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted { continue; }
                return None;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = timeout;
    let mut ans = String::new();
    match io::stdin().read_line(&mut ans) {
        Ok(0) | Err(_) => None,
        Ok(_) if cancel.load(Ordering::Acquire) => None,
        Ok(_) => Some(ans),
    }
}

pub(crate) fn prompt_question_line_mode_cancellable(
    question: &str,
    options: &[String],
    cancel: &AtomicBool,
) -> Option<String> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() || cancel.load(Ordering::Acquire) {
        return None;
    }
    let locale = TuiLocale::detect();
    let mut body: Vec<String> = strip_untrusted_terminal_escapes(question).lines().map(str::to_owned).collect();
    if !options.is_empty() { body.push(String::new()); }
    body.extend(options.iter().enumerate().map(|(i, option)| format!("\x1b[1;38;5;110m{}.\x1b[0m {}", i + 1, strip_untrusted_terminal_escapes(option))));
    print_line_mode_card("\x1b[38;5;110m", locale.t("Agent Question", "助手提问"), &body);
    eprint!("  › ");
    let _ = io::stderr().flush();
    let ans = read_stdin_line_cancellable(cancel, Duration::from_secs(300))?;
    let t = ans.trim();
    if t.is_empty() {
        None
    } else {
        Some(resolve_typed_option_answer(t, options))
    }
}

fn prompt_approval_line_mode(
    tool_name: &str,
    target_key: &str,
    summary: &str,
    reason: &str,
    locale: TuiLocale,
    can_grant: bool,
    cancel: &AtomicBool,
) -> ApprovalChoice {
    let labels = [
        (ApprovalChoice::AllowOnce, "1", locale.t("Allow once", "允许一次")),
        (ApprovalChoice::AllowForTargetInSession, "2", locale.t("Allow in session", "本会话始终允许")),
        (ApprovalChoice::ReturnToInput, "3", locale.t("Return", "返回")),
        (ApprovalChoice::Deny, "4", locale.t("Deny", "拒绝")),
        (ApprovalChoice::AllowAllInSession, "5", locale.t("Allow all in session", "本会话全部允许")),
    ];
    let field = |name: &str, value: &str| format!("\x1b[38;5;245m{name}\x1b[0m  {value}");
    let mut body = Vec::new();
    if !matches!(tool_name, "bash" | "pty_exec") && target_key != tool_name { body.push(field(locale.t("Target", "目标"), &strip_untrusted_terminal_escapes(target_key))); }
    if !summary.trim().is_empty() {
        body.push(String::new());
        body.extend(strip_untrusted_terminal_escapes(summary).lines().map(|line| {
            let style = if line.starts_with("+ ") { "\x1b[38;5;114m" } else if line.starts_with("- ") { "\x1b[38;5;203m" } else { "" };
            format!("  {style}{line}\x1b[0m")
        }));
        body.push(String::new());
    }
    if let Some(text) = crate::approval_words::explanation(reason, locale) {
        body.push(field(locale.t("Reason", "原因"), &text));
        body.push(String::new());
    }
    body.push(labels.iter().filter(|(choice, ..)| can_grant || *choice != ApprovalChoice::AllowForTargetInSession)
        .map(|(_, key, label)| format!("\x1b[1;38;5;215m{key}\x1b[0m {label}")).collect::<Vec<_>>().join("   "));
    print_line_mode_card("\x1b[38;5;215m", &crate::approval_words::heading(locale.tool_label(tool_name), locale), &body);
    eprint!("  › ");
    let _ = io::stderr().flush();

    if let Some(_raw_guard) = RawModeGuard::enter() {
        let deadline = Instant::now() + Duration::from_secs(300);
        let choice = loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                break ApprovalChoice::Deny;
            }
            match event::poll(Duration::from_millis(80)) {
                Ok(true) => match event::read() {
                    Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => {
                        if let Some(c) = approval_shortcut_choice(k, true).filter(|c| can_grant || *c != ApprovalChoice::AllowForTargetInSession) { break c; }
                    }
                    Ok(_) => {}
                    Err(_) => break ApprovalChoice::Deny,
                },
                Ok(false) => continue,
                Err(_) => break ApprovalChoice::Deny,
            }
        };
        drop(_raw_guard);
        eprintln!("{}", labels.iter().find(|row| row.0 == choice).map_or("", |row| row.2));
        return choice;
    }
    let Some(ans) = read_stdin_line_cancellable(cancel, Duration::from_secs(300)) else {
        return ApprovalChoice::Deny;
    };
    match ans.trim().to_ascii_lowercase().as_str() {
        "1" | "y" | "yes" => ApprovalChoice::AllowOnce,
        "2" | "a" | "session" => ApprovalChoice::AllowForTargetInSession,
        "always" | "allow_always" => ApprovalChoice::AllowAlways,
        "3" | "r" | "return" => ApprovalChoice::ReturnToInput,
        "5" | "s" | "all" => ApprovalChoice::AllowAllInSession,
        _ => ApprovalChoice::Deny,
    }
}

/// The terminal owns presentation only. The interaction queue owns the request and
/// the full target, so cropped display strings never participate in permission checks.
struct TerminalApproval {
    session_id: String,
    request_id: String,
    can_grant: bool,
    cancel: Arc<AtomicBool>,
}

impl TerminalApproval {
    fn send(&self, choice: ApprovalChoice) -> bool {
        use nola_engine::ApprovalResolution;
        let resolution = match choice {
            ApprovalChoice::Deny | ApprovalChoice::ReturnToInput => ApprovalResolution::Deny,
            ApprovalChoice::AllowForTargetInSession if self.can_grant => ApprovalResolution::AllowSession,
            ApprovalChoice::AllowAlways if self.can_grant => ApprovalResolution::AllowAlways,
            ApprovalChoice::AllowAlways | ApprovalChoice::AllowForTargetInSession => return false,
            _ => ApprovalResolution::AllowOnce,
        };
        if !crate::shared_conversation_runtime().interactions()
            .resolve_approval(&self.session_id, &self.request_id, resolution) { return false; }
        if choice == ApprovalChoice::ReturnToInput { self.cancel.store(true, Ordering::SeqCst); }
        true
    }
}

fn terminal_approval_callback(
    store: Store, session_id: String, workspace: PathBuf, cancel: Arc<AtomicBool>,
    tx: Option<mpsc::Sender<WorkerMsg>>, locale: TuiLocale,
) -> ApprovalCallback {
    let closed = tx.clone();
    let hub = crate::shared_conversation_runtime().interactions();
    crate::turn_context::build_hub_approval_callback(
        store.clone(), hub, session_id.clone(), None, workspace, "terminal-".into(), Duration::from_secs(300),
        Arc::clone(&cancel), None,
        move |request| {
            let tool = request.tool_name;
            let target = format_approval_target(tool, request.review_args);
            let summary = approval_review(tool, request.review_args);
            let reply = TerminalApproval {
                session_id: session_id.clone(), request_id: request.request_id.to_owned(),
                can_grant: request.meta.allow_session_grant, cancel: Arc::clone(&cancel),
            };
            if let Some(tx) = tx.as_ref() {
                return tx.send(WorkerMsg::ApprovalRequest {
                    session_id: session_id.clone(), tool_name: tool.to_owned(), target_key: target,
                    summary, reason: request.reason.to_owned(), reply,
                }).is_ok();
            }
            if stored_permission_profile(&store, &session_id).ok().flatten() == Some(PermissionProfile::AllowAll) {
                return reply.send(ApprovalChoice::AllowOnce);
            }
            if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
                return reply.send(ApprovalChoice::Deny);
            }
            let choice = prompt_approval_line_mode(tool, &target, &summary, request.reason, locale, reply.can_grant, &cancel);
            if choice == ApprovalChoice::AllowAllInSession
                && persist_session_profile(&store, &session_id, PermissionProfile::AllowAll).is_err() {
                return false;
            }
            reply.send(choice)
        },
        move |id, _, _, _| {
            if let Some(tx) = &closed { let _ = tx.send(WorkerMsg::ApprovalClosed(id.to_owned())); }
        },
    )
}

pub(crate) fn build_line_mode_approval_callback(
    store: Store, session_id: String, workspace: PathBuf, cancel: Arc<AtomicBool>,
) -> ApprovalCallback {
    terminal_approval_callback(store, session_id, workspace, cancel, None, TuiLocale::detect())
}

fn find_git_metadata_dirs(workspace: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut dir = workspace.to_path_buf();
    loop {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() { return Some((dir, dot_git)); }
        if dot_git.is_file() {
            if let Ok(raw) = fs::read_to_string(&dot_git) {
                if let Some(rest) = raw.lines().find_map(|l| l.trim().strip_prefix("gitdir:")).map(str::trim).filter(|s| !s.is_empty()) {
                    let git_dir = Path::new(rest);
                    return Some((dir.clone(), if git_dir.is_absolute() { git_dir.to_path_buf() } else { dir.join(git_dir) }));
                }
            }
        }
        if !dir.pop() { return None; }
    }
}

fn detect_git_root(workspace: &Path) -> Option<PathBuf> { find_git_metadata_dirs(workspace).map(|(r, _)| r) }

fn detect_git_branch(workspace: &Path) -> Option<String> {
    let (_, git_dir) = find_git_metadata_dirs(workspace)?;
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let r = head.trim().strip_prefix("ref:")?.trim();
    let branch = r.strip_prefix("refs/heads/").unwrap_or(r);
    (!branch.is_empty() && branch != "HEAD").then(|| branch.to_string())
}

fn approval_choice_at(index: usize) -> ApprovalChoice {
    match index {
        0 => ApprovalChoice::AllowOnce,
        1 => ApprovalChoice::AllowForTargetInSession,
        2 => ApprovalChoice::ReturnToInput,
        3 => ApprovalChoice::Deny,
        _ => ApprovalChoice::AllowAllInSession,
    }
}

fn compute_cache_hit_pct(usage: &TokenUsage, protocol: ModelProtocol) -> Option<f64> {
    usage.cache_hit_rate_bps_normalized(protocol == ModelProtocol::AnthropicMessages).map(|bps| bps as f64 / 100.0)
}

fn to_superscript_digits(raw: &str) -> String {
    const FROM: &str = "0123456789-()";
    const TO: &[char] = &['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹', '⁻', '⁽', '⁾'];
    raw.chars().map(|ch| FROM.find(ch).map_or(ch, |i| TO[i])).collect()
}

fn format_footer_cache_rate(
    last_reply: Option<&TokenUsage>, session: &TokenUsage, protocol: ModelProtocol, locale: TuiLocale,
) -> (String, String) {
    let last_pct = last_reply.and_then(|u| compute_cache_hit_pct(u, protocol));
    let total_pct = compute_cache_hit_pct(session, protocol);
    let total_str = total_pct.map_or_else(|| "--".into(), |p| format!("{p:.0}%"));
    // The rate of the last reply, when it is not the same.
    let last = last_pct.map(|p| format!("{p:.0}%")).filter(|last| *last != total_str);
    let last_sup = last.map(|p| format!(" {}", to_superscript_digits(&format!("({})", p.trim_end_matches('%'))))).unwrap_or_default();
    let label = locale.t("cache", "缓存");
    let tint = match total_pct {
        Some(p) if p >= 60.0 => "\x1b[38;5;78m",
        Some(p) if p >= 20.0 => "\x1b[38;5;110m",
        Some(_) => "\x1b[38;5;248m",
        None => "\x1b[38;5;245m",
    };
    (format!("{label} {total_str}{last_sup}"), format!("\x1b[38;5;245m{label} \x1b[0m{tint}{total_str}\x1b[0m\x1b[2;38;5;246m{last_sup}\x1b[0m"))
}

fn format_elapsed_ms(started_at_ms: i64, ended_at_ms: Option<i64>) -> String {
    let secs = (ended_at_ms.unwrap_or_else(now_ms).saturating_sub(started_at_ms).max(0) as f64) / 1000.0;
    if secs < 60.0 { format!("{secs:.1}s") } else { let t = secs as u64; format!("{}m{:02}s", t / 60, t % 60) }
}

fn pad_ansi_to_width(s: &str, width: usize) -> String {
    let clipped = truncate_to_width(s, width);
    let w = str_display_width(&clipped);
    if w >= width { clipped } else { format!("{clipped}{}", " ".repeat(width - w)) }
}

#[derive(Debug, Clone)]
struct MissionControlContext {
    locale: TuiLocale,
    main_model: String,
    main_running: bool,
    main_elapsed_secs: Option<f32>,
    main_active_tool: Option<String>,
    active_expert: Option<String>,
    focused_task_id: Option<String>,
    spinner: &'static str,
    tasks: Vec<SubagentTaskSnapshot>,
    todos: Vec<TodoItem>,
}

fn render_mission_control_sidebar(ctx: &MissionControlContext, dispatched: &dispatch::Dispatched, width: usize, height: usize) -> Vec<String> {
    let inner_w = width.saturating_sub(3).max(18);
    let mut lines: Vec<String> = Vec::with_capacity(height);
    let active_subs: Vec<&SubagentTaskSnapshot> = ctx.tasks.iter().filter(|t| t.status == TaskStatus::Running).collect();
    let focused_task = ctx.focused_task_id.as_deref()
        .and_then(|id| ctx.tasks.iter().find(|t| t.task_id == id)).or_else(|| active_subs.first().copied());
    let active_todo = ctx.todos.iter().find(|t| t.status.eq_ignore_ascii_case("in_progress") || t.status.eq_ignore_ascii_case("running"))
        .or_else(|| ctx.todos.iter().find(|t| t.status.eq_ignore_ascii_case("pending")));
    let task_badge = |status: &TaskStatus| match status {
        TaskStatus::Running => (ctx.spinner, "\x1b[38;5;110m", ctx.locale.t("running", "运行中")),
        TaskStatus::Completed => ("✓", "\x1b[38;5;78m", ctx.locale.t("done", "完成")),
        TaskStatus::Failed => ("✗", "\x1b[38;5;203m", ctx.locale.t("failed", "失败")),
        TaskStatus::Stopped | TaskStatus::Interrupted => ("■", "\x1b[38;5;215m", ctx.locale.t("stopped", "已停止")),
    };

    lines.push(String::new());
    lines.push(format!("  \x1b[38;5;245m{}\x1b[0m", ctx.locale.t("Focus", "当前专注")));
    if let Some(task) = focused_task {
        let (glyph, color, status_lbl) = task_badge(&task.status);
        let elapsed = format_elapsed_ms(task.started_at_ms, task.ended_at_ms);
        lines.push(format!("  {color}{glyph}\x1b[0m \x1b[1;38;5;255m@{}\x1b[0m \x1b[38;5;246m· {status_lbl} · {elapsed}\x1b[0m", truncate_to_width(&task.role, inner_w.saturating_sub(18).max(8))));
        if let Some(ref tool) = task.active_tool {
            lines.push(format!("    \x1b[38;5;110m{}\x1b[0m \x1b[38;5;245m· step {}\x1b[0m", truncate_to_width(tool, inner_w.saturating_sub(12).max(8)), task.steps));
        } else if let Some(ref summary) = task.last_event_summary {
            lines.push(format!("    \x1b[38;5;246m{}\x1b[0m", truncate_to_width(summary, inner_w.saturating_sub(4).max(10))));
        }
        if let Some(ref br) = task.branch { lines.push(format!("    \x1b[38;5;245m{}\x1b[0m", truncate_to_width(br, inner_w.saturating_sub(4).max(10)))); }
        let preview_src = task.error.as_deref().filter(|s| !s.is_empty())
            .or_else(|| task.output.lines().find(|l| !l.trim().is_empty()).map(str::trim))
            .or(task.prompt_summary.as_deref()).unwrap_or("");
        if !preview_src.is_empty() {
            lines.extend(wrap(&format!("\x1b[38;5;246m{preview_src}\x1b[0m"), inner_w.saturating_sub(4).max(12)).into_iter().take(2).map(|l| format!("    {l}")));
        }
    } else if let Some(todo) = active_todo {
        lines.push(format!("  \x1b[38;5;110m▶\x1b[0m \x1b[1;38;5;255m{}\x1b[0m", ctx.locale.t("Plan step", "当前计划")));
        lines.extend(wrap(&format!("\x1b[38;5;250m{}\x1b[0m", todo.title), inner_w.saturating_sub(4).max(12)).into_iter().take(2).map(|l| format!("    {l}")));
    } else {
        if ctx.main_running {
            let elapsed = ctx.main_elapsed_secs.map(|s| format!(" · {s:.1}s")).unwrap_or_default();
            lines.push(format!("  \x1b[38;5;110m{}\x1b[0m \x1b[1;38;5;255m{}\x1b[0m\x1b[38;5;246m{elapsed}\x1b[0m", ctx.spinner, ctx.locale.t("Main Session", "主会话执行中")));
        } else {
            lines.push(format!("  \x1b[38;5;78m●\x1b[0m \x1b[1;38;5;255m{}\x1b[0m \x1b[38;5;246m· {}\x1b[0m", ctx.locale.t("Main Session", "主会话"), ctx.locale.t("ready", "就绪")));
        }
        if let Some(ref tool) = ctx.main_active_tool {
            lines.push(format!("    \x1b[38;5;110m{}\x1b[0m", truncate_to_width(tool, inner_w.saturating_sub(4).max(10))));
        } else {
            let persona = ctx.active_expert.as_deref().map(|name| format!("{name} · ")).unwrap_or_default();
            lines.push(format!("    \x1b[38;5;245m{persona}{}\x1b[0m", truncate_to_width(&ctx.main_model, inner_w.saturating_sub(4).max(10))));
        }
    }

    if !ctx.tasks.is_empty() || dispatched.is_empty() {
        lines.push(String::new());
        lines.push(if !active_subs.is_empty() {
            format!("  \x1b[38;5;245m{}\x1b[0m  \x1b[38;5;110m{} {}\x1b[0m", ctx.locale.t("Agents", "委派关系"), active_subs.len(), ctx.locale.t("active", "运行中"))
        } else {
            format!("  \x1b[38;5;245m{}\x1b[0m", ctx.locale.t("Agents", "委派关系"))
        });
        let main_focused = ctx.focused_task_id.is_none();
        let main_state = if !active_subs.is_empty() { format!("\x1b[38;5;110m{}\x1b[0m", ctx.locale.t("coordinating", "协调中")) }
            else if ctx.main_running { format!("\x1b[38;5;110m{}\x1b[0m", ctx.locale.t("running", "运行中")) }
            else { format!("\x1b[38;5;245m{}\x1b[0m", ctx.locale.t("ready", "就绪")) };
        lines.push(format!(
            "  {} {}{}\x1b[0m \x1b[38;5;240m·\x1b[0m {main_state}",
            if main_focused { "\x1b[38;5;110m●\x1b[0m" } else { "\x1b[38;5;246m●\x1b[0m" },
            if main_focused { "\x1b[1;38;5;255m" } else { "\x1b[38;5;250m" },
            ctx.locale.t("Main · Nola", "主会话 · Nola")
        ));

        if ctx.tasks.is_empty() {
            lines.push(format!("    \x1b[38;5;238m└─\x1b[0m \x1b[38;5;245m{}\x1b[0m", ctx.locale.t("None yet", "暂无委派")));
        } else {
            let task_ids: BTreeSet<&str> = ctx.tasks.iter().map(|t| t.task_id.as_str()).collect();
            let roots: Vec<&SubagentTaskSnapshot> = ctx.tasks.iter().filter(|t| t.parent_task_id.as_deref().is_none_or(|pid| !task_ids.contains(pid))).collect();
            fn append_branch(lines: &mut Vec<String>, ctx: &MissionControlContext, task: &SubagentTaskSnapshot, prefix: &str, is_last: bool, inner_w: usize, depth: usize) {
                let connector = if is_last { "└─" } else { "├─" };
                let child_prefix = format!("{prefix}{}", if is_last { "   " } else { "│  " });
                let (glyph, color) = match task.status {
                    TaskStatus::Running => (ctx.spinner, "\x1b[38;5;110m"),
                    TaskStatus::Completed => ("✓", "\x1b[38;5;78m"),
                    TaskStatus::Failed => ("✗", "\x1b[38;5;203m"),
                    TaskStatus::Stopped | TaskStatus::Interrupted => ("■", "\x1b[38;5;215m"),
                };
                let meta = format_elapsed_ms(task.started_at_ms, task.ended_at_ms);
                let role_txt = truncate_to_width(&task.role, inner_w.saturating_sub(str_display_width(prefix) + str_display_width(&meta) + 8).max(6));
                let name_style = if ctx.focused_task_id.as_deref() == Some(task.task_id.as_str()) { "\x1b[1;38;5;255m" } else { "\x1b[38;5;250m" };
                lines.push(format!("  {prefix}\x1b[38;5;238m{connector}\x1b[0m {color}{glyph}\x1b[0m {name_style}@{role_txt}\x1b[0m \x1b[38;5;245m{meta}\x1b[0m"));
                if let Some(sub_info) = task.active_tool.as_deref().map(|t| format!("{t} · step {}", task.steps))
                    .or_else(|| task.last_event_summary.clone()).or_else(|| task.prompt_summary.clone())
                {
                    let sub_budget = inner_w.saturating_sub(str_display_width(&child_prefix) + 4).max(8);
                    lines.push(format!("  \x1b[38;5;238m{child_prefix}\x1b[0m\x1b[38;5;245m{}\x1b[0m", truncate_to_width(&sub_info, sub_budget)));
                }
                if depth < 3 {
                    let children: Vec<_> = ctx.tasks.iter().filter(|c| c.parent_task_id.as_deref() == Some(task.task_id.as_str())).collect();
                    for (cidx, child) in children.iter().enumerate() {
                        append_branch(lines, ctx, child, &child_prefix, cidx + 1 == children.len(), inner_w, depth + 1);
                    }
                }
            }
            for (idx, root) in roots.iter().enumerate() {
                append_branch(&mut lines, ctx, root, " ", idx + 1 == roots.len(), inner_w, 0);
            }
        }
    }
    if !dispatched.is_empty() {
        let room = height.saturating_sub(lines.len() + 1);
        lines.extend(dispatch::sidebar_lines(dispatched, ctx.locale, ctx.spinner, inner_w, room));
    }

    if !ctx.todos.is_empty() && lines.len() + 4 < height {
        lines.push(String::new());
        let done = ctx.todos.iter().filter(|t| t.status.eq_ignore_ascii_case("completed") || t.status.eq_ignore_ascii_case("done")).count();
        lines.push(format!("  \x1b[38;5;245m{}  {done}/{}\x1b[0m", ctx.locale.t("Plan", "计划"), ctx.todos.len()));
        for todo in ctx.todos.iter().take(height.saturating_sub(lines.len() + 2).min(4)) {
            let glyph = match todo.status.to_ascii_lowercase().as_str() {
                "completed" | "done" => "\x1b[38;5;78m✓\x1b[0m",
                "in_progress" | "running" => "\x1b[38;5;110m▶\x1b[0m",
                _ => "\x1b[38;5;245m○\x1b[0m",
            };
            lines.push(format!("  {glyph} \x1b[38;5;248m{}\x1b[0m", truncate_to_width(&todo.title, inner_w.saturating_sub(4).max(8))));
        }
    }
    if height >= 4 {
        let legend = if inner_w >= 30 { ctx.locale.t("^J/^P focus · ^X stop · ^B close", "^J/^P 切换 · ^X 停止 · ^B 收起") }
            else { ctx.locale.t("^J/^P · ^X stop · ^B", "^J/^P · ^X 停 · ^B 关") };
        lines.truncate(height.saturating_sub(1));
        lines.resize(height - 1, String::new());
        lines.push(format!("  \x1b[38;5;240m{}\x1b[0m", truncate_to_width(legend, inner_w)));
    } else {
        lines.resize(height, String::new());
    }
    lines
}

/// Word-aware wrap for plain modal text: breaks at spaces when possible and only hard-splits
/// tokens that are wider than the available width.
pub(crate) fn wrap_modal_words(line: &str, width: usize) -> Vec<String> {
    let (mut out, mut current, mut cur_w) = (Vec::new(), String::new(), 0usize);
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        let ww = str_display_width(word);
        if ww > width {
            if !current.is_empty() { out.push(std::mem::take(&mut current)); cur_w = 0; }
            let mut pieces = wrap_ansi_hard(word, width);
            if let Some(last) = pieces.pop() {
                out.extend(pieces);
                cur_w = str_display_width(&last);
                current = last;
            }
            continue;
        }
        let needed = if current.is_empty() { ww } else { cur_w + 1 + ww };
        if needed > width {
            out.push(std::mem::take(&mut current));
            current.push_str(word);
            cur_w = ww;
        } else {
            if !current.is_empty() { current.push(' '); }
            current.push_str(word);
            cur_w = needed;
        }
    }
    if !current.is_empty() || out.is_empty() { out.push(current); }
    out
}

/// Wrap a paragraph for modal display with a bounded maximum number of lines (ellipsis if clipped).
fn wrap_modal_paragraph(text: &str, max_width: usize, max_lines: usize) -> Vec<String> {
    let (width, cap) = (max_width.max(12), max_lines.max(1));
    let normalized = sanitize_display_text(&text.replace("\r\n", "\n").replace('\r', "\n")).into_owned();
    let mut wrapped = Vec::new();
    for raw_line in normalized.split('\n') {
        if raw_line.is_empty() { wrapped.push(String::new()); } else { wrapped.extend(wrap_modal_words(raw_line, width)); }
    }
    if wrapped.is_empty() { wrapped.push(String::new()); }
    if wrapped.len() > cap {
        wrapped.truncate(cap);
        if let Some(last) = wrapped.last_mut() { *last = format!("{}…", truncate_to_width(last, width.saturating_sub(1))); }
    }
    wrapped
}

/// Format a `Label:  <value>` modal field with multi-line wrapping and hanging indentation.
fn wrap_modal_labeled_field(label: &str, value: &str, inner_w: usize, max_lines: usize, bold_value: bool) -> Vec<String> {
    let label_w = str_display_width(&format!("{label}:  "));
    let indent = " ".repeat(label_w);
    wrap_modal_paragraph(value, inner_w.saturating_sub(label_w).max(12), max_lines).into_iter().enumerate().map(|(idx, line)| {
        let styled_val = if bold_value { format!("\x1b[1m{line}\x1b[0m") } else { line };
        if idx == 0 { format!("\x1b[2m{label}:\x1b[0m  {styled_val}") } else { format!("{indent}{styled_val}") }
    }).collect()
}

fn clip_restore_body(text: &str) -> String {
    const MAX_RESTORE_CHARS: usize = 12_000;
    if text.chars().count() > MAX_RESTORE_CHARS { format!("{}\n…", text.chars().take(MAX_RESTORE_CHARS).collect::<String>()) }
    else { text.to_string() }
}

fn summarize_restored_tool_payload(payload: &ToolModelPayload, name: &str, locale: TuiLocale) -> String {
    let display;
    let raw = match payload {
        ToolModelPayload::Structured { ui_summary, .. } if !ui_summary.trim().is_empty() => {
            display = locale.tool_summary(name, ui_summary);
            display.as_ref()
        }
        ToolModelPayload::Structured { model_data, .. } => return truncate_with_ellipsis(&model_data.to_string().replace('\n', " "), 160),
        ToolModelPayload::Text(s) => s.as_str(),
    };
    truncate_with_ellipsis(raw.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(""), 160)
}

fn reconstruct_session_transcript(
    store: &Store, sid: &str, model_label: &str, tail_events: &[nola_types::SessionEvent], locale: TuiLocale,
) -> Vec<TranscriptEntry> {
    const MAX_RESTORED_ENTRIES: usize = 120;
    let push_entry = |entries: &mut Vec<TranscriptEntry>, kind, title: &str, body: String, attribution: Option<nola_types::ReplyAttribution>| {
        entries.push(TranscriptEntry { kind, title: title.to_string(), body, attribution });
    };
    let mut entries = Vec::new();
    let state_history = store.get_kv(&format!("session_state:{sid}")).ok().flatten()
        .and_then(|val| val.get("history").cloned())
        .and_then(|h| serde_json::from_value::<Vec<HistoryMessage>>(h).ok()).unwrap_or_default();

    // The model history can contain native tools and omit external calls in
    // the very same conversation. Use the shared projection for mixed runs.
    let has_native_steps = state_history.iter().any(|msg| matches!(msg,
        HistoryMessage::Tool { .. } | HistoryMessage::Assistant { reasoning: Some(_), .. }));
    let use_projection = state_history.is_empty()
        || ChatAgent::of(store, sid).is_some()
        || tail_events.iter().any(|ev| {
            matches!(ev.kind.as_str(), "chat_assistant" | "assistant_message")
                && (ev.payload.get("reply_attribution").is_some()
                    || ev.payload.arr_any(&["uiSurfaces"]).is_some_and(|shown| !shown.is_empty())
                    || (ev.payload.arr_any(&["toolCalls", "tool_calls"]).is_some_and(|tools| !tools.is_empty())
                        && (!has_native_steps || crate::execution_backends::is_external_backend(
                            ev.payload.str_non_empty(&["execution_backend", "executionBackend"])))))
        });
    if !use_projection {
        // The model needs a cancellation result for every requested call, even
        // for serial siblings that never started. Only show cancellations that
        // also have a real call in the same Core projection as other clients.
        let has_cancellations = state_history.iter().any(|msg| {
            matches!(msg, HistoryMessage::Tool { payload, is_error, .. } if payload.reports_cancellation(*is_error))
        });
        let mut admitted = BTreeSet::new();
        if has_cancellations {
            let projected = crate::web_api::history_slice(store, sid, |total| (total.saturating_sub(MAX_RESTORED_ENTRIES), total));
            for row in &projected.rows {
                for tool in row["toolCalls"].as_array().into_iter().flatten() {
                    if tool["cancelled"] != true { continue; }
                    if let (Some(id), Some(name)) = (tool["callId"].as_str(), tool["name"].as_str()) {
                        admitted.insert((id.to_owned(), name.to_owned()));
                    }
                }
            }
        }
        let mut arg_previews = HashMap::new();
        for msg in &state_history {
            match msg {
                HistoryMessage::User { content, media } => {
                    let body = if !content.trim().is_empty() { clip_restore_body(content) }
                        else if !media.is_empty() { format!("[{} attachment(s)]", media.len()) } else { continue };
                    push_entry(&mut entries, TranscriptKind::User, "you", body, None);
                }
                HistoryMessage::Assistant { content, reasoning, tool_calls, .. } => {
                    if let Some(r) = reasoning.as_deref().filter(|s| !s.trim().is_empty()) {
                        push_entry(&mut entries, TranscriptKind::Reasoning, "reasoning", clip_restore_body(r), None);
                    }
                    for tc in tool_calls {
                        arg_previews.insert(tc.call_id.clone(), (
                            summarize_tool_args(&tc.name, &tc.arguments),
                            Some(clip_restore_body(&PrivacyRedactor::redact_text(&tc.arguments.to_string()))),
                        ));
                    }
                    if !content.trim().is_empty() {
                        push_entry(&mut entries, TranscriptKind::Assistant, model_label, clip_restore_body(content), None);
                    }
                }
                HistoryMessage::Tool { call_id, tool_name, payload, is_error, .. } => {
                    let (arg_preview, arguments) = arg_previews.remove(call_id).unwrap_or_default();
                    let cancelled = payload.reports_cancellation(*is_error);
                    if cancelled && !admitted.remove(&(call_id.clone(), tool_name.clone())) { continue; }
                    let status = Some(if *is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed });
                    let summary = if tool_name == "computer" && (*is_error || payload.ui_summary().starts_with('⚠')) {
                        truncate_with_ellipsis(payload.ui_summary(), 800)
                    } else { summarize_restored_tool_payload(payload, tool_name, locale) };
                    let body = format_tool_result_body(&arg_preview, &summary, *is_error, "");
                    push_entry(&mut entries, TranscriptKind::Tool { status, cancelled, arguments }, tool_name, body, None);
                }
            }
        }
        if let Some(err) = tail_events.iter().rev()
            .find(|ev| matches!(ev.kind.as_str(), "turn_failed" | "turn_completed" | "chat_assistant"))
            .filter(|ev| ev.kind == "turn_failed")
            .and_then(|ev| ev.payload["error"].as_str().or_else(|| ev.payload["message"].as_str()))
            .map(str::trim).filter(|s| !s.is_empty())
        {
            push_entry(&mut entries, TranscriptKind::Error, "ERR", clip_restore_body(err), None);
        }
        if let Some(reason) = tail_events.iter().rev()
            .find(|ev| matches!(ev.kind.as_str(), "chat_user" | "user_message" | "turn_completed" | "chat_assistant"))
            .and_then(|ev| ev.payload["stop_reason"].as_str())
        {
            push_entry(&mut entries, TranscriptKind::System, "", locale.reply_ending(reason).into(), None);
        }
    } else {
        // Reuse the same turn merging, stable call order and cancellation
        // metadata as Web and native history. A rewind can intentionally
        // exclude the freshly edited last user message from this preview.
        let Some(end) = tail_events.last().map(|event| event.seq) else { return entries };
        let projected = crate::web_api::history_slice(store, sid, |total| (total.saturating_sub(MAX_RESTORED_ENTRIES), total));
        for row in projected.rows {
            if row["seq"].as_i64().is_some_and(|seq| seq > end) { continue; }
            let text = row["content"].as_str().unwrap_or_default();
            if row["role"] == "user" {
                if !text.trim().is_empty() { push_entry(&mut entries, TranscriptKind::User, "you", clip_restore_body(text), None); }
                continue;
            }
            if row["role"] != "assistant" { continue; }
            let error = row.str_non_empty(&["error"]);
            let said = if error == Some(text) { "" } else { text };
            let calls = row["toolCalls"].as_array().map(Vec::as_slice).unwrap_or_default();
            let model = row.str_or(&["model_id", "model"], model_label);
            let attribution = row.val_any(&["reply_attribution", "replyAttribution"])
                .and_then(|v| serde_json::from_value::<nola_types::ReplyAttribution>(v.clone()).ok())
                .or_else(|| Some(nola_types::ReplyAttribution::resolve(
                    row.str_non_empty(&["expert_id", "expertId"]), row.str_non_empty(&["expert_name", "expertName"]),
                    row.str_non_empty(&["execution_backend", "executionBackend"]), Some(model),
                )))
                .filter(|by| by.kind != nola_types::ReplyAttributionKind::Nola);
            let interfaces = row["uiSurfaces"].as_array().map(Vec::as_slice).unwrap_or_default();
            for piece in reply_pieces(row.str_or(&["reasoning"], ""), said, calls, interfaces) {
                let tool = match piece {
                    ReplyPiece::Reasoning(_, words) => {
                        push_entry(&mut entries, TranscriptKind::Reasoning, "reasoning", clip_restore_body(words.trim()), None);
                        continue;
                    }
                    ReplyPiece::Text(_, words) => {
                        push_entry(&mut entries, TranscriptKind::Assistant, model, clip_restore_body(words.trim()), attribution.clone());
                        continue;
                    }
                    ReplyPiece::Interface(shown) => {
                        let words = serde_json::from_value(shown.clone()).map(|s| nola_modules::a2ui_text::as_markdown(&s)).unwrap_or_default();
                        if !words.is_empty() { push_entry(&mut entries, TranscriptKind::Assistant, model, clip_restore_body(&words), attribution.clone()); }
                        continue;
                    }
                    ReplyPiece::Tool(call) => call,
                };
                let Some(name) = tool.str_non_empty(&["name"]) else { continue };
                let args = &tool["arguments"];
                if name == "context.compacted" {
                    if let (Some(before), Some(after)) = (args["tokens_before"].as_u64(), args["tokens_after"].as_u64()) {
                        push_entry(&mut entries, TranscriptKind::System, "", locale.format_compacted_context(before as usize, after as usize), None);
                    }
                    continue;
                }
                let cancelled = tool["cancelled"] == true || tool["status"] == "cancelled";
                let status = match tool["status"].as_str() {
                    _ if cancelled => Some(ToolCallStatus::Failed),
                    Some("failed" | "error") => Some(ToolCallStatus::Failed),
                    Some("completed" | "sealed") => Some(ToolCallStatus::Completed),
                    None if tool["is_error"] == true || tool["ok"] == false => Some(ToolCallStatus::Failed),
                    None if tool["is_error"] == false || tool["ok"] == true => Some(ToolCallStatus::Completed),
                    _ => None,
                };
                let arguments = (!args.is_null()).then(|| clip_restore_body(&PrivacyRedactor::redact_text(&args.to_string())));
                let summary = locale.tool_summary(name, tool.str_or(&["summary"], ""));
                // The first line says what was done. Only a failure needs its details here.
                let shown = if status == Some(ToolCallStatus::Completed) { summary.lines().find(|line| !line.trim().is_empty()).unwrap_or("") } else { &summary };
                let display = truncate_with_ellipsis(&PrivacyRedactor::redact_text(shown), 800);
                let body = format_tool_result_body(&summarize_tool_args(name, args), &display, status == Some(ToolCallStatus::Failed), "");
                push_entry(&mut entries, TranscriptKind::Tool { status, cancelled, arguments }, name, body, None);
            }
            if row["status"] == "cancelled" {
                push_entry(&mut entries, TranscriptKind::System, "", locale.t("Turn cancelled.", "当前轮次已中断。").into(), None);
            } else if let Some(detail) = error {
                push_entry(&mut entries, TranscriptKind::Error, "ERR", clip_restore_body(detail), None);
            } else if let Some(reason) = row.str_non_empty(&["stop_reason"]) {
                push_entry(&mut entries, TranscriptKind::System, "", locale.reply_ending(reason).into(), None);
            }
        }
    }
    if entries.len() > MAX_RESTORED_ENTRIES { entries.drain(0..(entries.len() - MAX_RESTORED_ENTRIES)); }
    entries
}

pub(crate) fn detect_git_root_for_resume(workspace: &Path) -> Option<PathBuf> { detect_git_root(workspace) }

pub(crate) fn format_relative_time(updated_at_ms: i64, now_ms: i64, locale: TuiLocale) -> String {
    let diff_secs = ((now_ms - updated_at_ms) / 1000).max(0);
    if diff_secs < 60 { return locale.t("just now", "刚刚").to_string(); }
    let ago = |count: i64, texts: [&str; 14]| locale.fmt(texts, &[("{0}", &count.to_string())]);
    if diff_secs < 3600 {
        return ago(diff_secs / 60, ["{0}m ago", "{0}分钟前", "{0}分鐘前", "{0}分前", "{0}분 전", "vor {0} Min.", "hace {0} min", "il y a {0} min", "{0} мин назад", "há {0}min", "منذ {0} د", "{0}m fa", "{0} मिनट पहले", "{0}m lalu"]);
    }
    if diff_secs < 86_400 {
        return ago(diff_secs / 3600, ["{0}h ago", "{0}小时前", "{0}小時前", "{0}時間前", "{0}시간 전", "vor {0} Std.", "hace {0} h", "il y a {0} h", "{0} ч назад", "há {0}h", "منذ {0} س", "{0}h fa", "{0} घंटे पहले", "{0}j lalu"]);
    }
    if diff_secs < 172_800 { return locale.t("yesterday", "昨天").to_string(); }
    if diff_secs < 604_800 {
        return ago(diff_secs / 86_400, ["{0}d ago", "{0}天前", "{0}天前", "{0}日前", "{0}일 전", "vor {0} Tagen", "hace {0} días", "il y a {0} j", "{0} дн. назад", "há {0}d", "منذ {0} ي", "{0}g fa", "{0} दिन पहले", "{0}hr lalu"]);
    }
    let iso = crate::web_api::ms_to_rfc3339(updated_at_ms);
    iso.get(5..10).unwrap_or(&iso).to_string()
}

/// The messages every client shows, and the start of the last one as their lists show it.
pub(crate) fn session_message_count_and_preview(store: &Store, sid: &str) -> (usize, String) {
    let preview = crate::web_api::conversation_preview_text(store, sid).unwrap_or_default();
    (session_message_count(store, sid), truncate_with_ellipsis(&sanitize_display_text(&preview), 96))
}

pub(crate) fn session_message_count(store: &Store, sid: &str) -> usize {
    let shown = crate::web_api::reconstruct_v2_messages_only(store, sid).len();
    if shown > 0 { return shown; }
    // Some older chats have a history for the model but no events.
    store.get_kv(&format!("session_state:{sid}")).ok().flatten().and_then(|state| {
        Some(state.arr_any(&["history"])?.iter().filter(|m| matches!(m["role"].as_str(), Some("user" | "assistant"))).count())
    }).unwrap_or(0)
}

pub(crate) fn pick_best_resume_session(store: &Store, workspace: &Path, git_root: Option<&Path>) -> Option<Session> {
    let mut list = store.list_root_sessions(200).ok()?;
    list.retain(|s| !crate::web_api::session_is_archived(store, s));
    let ws_canon = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let root_canon = git_root.map(|r| fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf()));
    let canon_ws = |s: &Session| -> Option<PathBuf> {
        (!s.workspace_root.trim().is_empty()).then(|| {
            let sp = PathBuf::from(&s.workspace_root);
            fs::canonicalize(&sp).unwrap_or(sp)
        })
    };
    let matches_exact = |s: &&Session| canon_ws(s).is_some_and(|p| p == ws_canon);
    let matches_repo = |s: &&Session| root_canon.as_ref().is_some_and(|rc| canon_ws(s).is_some_and(|p| p.starts_with(rc)));
    list.iter().find(|s| matches_exact(s) && session_message_count(store, &s.id) > 0)
        .or_else(|| list.iter().find(|s| matches_repo(s) && session_message_count(store, &s.id) > 0))
        .or_else(|| list.iter().find(matches_exact))
        .or_else(|| list.iter().find(matches_repo))
        .cloned()
}

fn summarize_file_change_badge(tool_name: &str, args: &Value) -> Option<String> {
    match tool_name {
        "edit_file" => {
            let old_s = args.str_any(&["old_string", "old_text", "oldString"]).unwrap_or("");
            let new_s = args.str_any(&["new_string", "new_text", "newString"]).unwrap_or("");
            if old_s.is_empty() && new_s.is_empty() { return None; }
            let removed = if old_s.is_empty() { 0 } else { old_s.lines().count().max(1) };
            let added = if new_s.is_empty() { 0 } else { new_s.lines().count().max(1) };
            Some(format!("\x1b[38;5;114m+{added}\x1b[0m \x1b[38;5;203m-{removed}\x1b[0m"))
        }
        "write_file" => {
            let content = args.str_any(&["content", "text"])?;
            Some(format!("\x1b[38;5;114m+{}\x1b[0m", if content.is_empty() { 0 } else { content.lines().count().max(1) }))
        }
        "apply_patch" => {
            let patch = patch_text(args)?;
            let count = |sign: char, header: &str| patch.lines().filter(|line| line.starts_with(sign) && !line.starts_with(header)).count();
            Some(format!("\x1b[38;5;114m+{}\x1b[0m \x1b[38;5;203m-{}\x1b[0m", count('+', "+++ "), count('-', "--- ")))
        }
        _ => None,
    }
}

fn patch_text(args: &Value) -> Option<&str> { args.as_str().or_else(|| args.str_any(&["patch"])).filter(|text| !text.trim().is_empty()) }

/// The files that a patch touches, in both of the ways to write one.
fn patched_files(patch: &str) -> Vec<&str> {
    let mut files: Vec<&str> = Vec::new();
    for line in patch.lines() {
        let named = ["*** Update File: ", "*** Add File: ", "*** Delete File: ", "+++ b/"].iter().find_map(|lead| line.strip_prefix(lead));
        if let Some(file) = named.map(str::trim).filter(|file| !files.contains(file)) { files.push(file); }
    }
    files
}

fn summarize_tool_args(tool_name: &str, args: &Value) -> String {
    let raw = match tool_name {
        "bash" | "shell" | "run_command" | "execute_command" | "pty_exec" => {
            // The person's own terminal. What ran matters more here than a caption that fits a shared screen.
            let command = if args["sensitive"] == true { "" } else { args.str_any(&["command", "cmd"]).unwrap_or("").trim() };
            let mut lines = command.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("set -"));
            let first = lines.next().unwrap_or("").to_owned();
            if lines.next().is_some() { format!("{first} …") } else { first }
        }
        "git" => {
            let (action, path) = (args.str_any(&["action"]).unwrap_or(""), args.str_any(&["path", "target"]).unwrap_or(""));
            if path.is_empty() { action.into() } else { format!("{action} {path}") }
        }
        "list_dir" => args.str_any(&["path"]).filter(|path| *path != ".").unwrap_or("").into(),
        "read_file" | "write_file" | "edit_file" | "multi_edit_file" | "delete_file" => args.str_any(&["path", "file_path"]).unwrap_or("").into(),
        "apply_patch" => match patched_files(patch_text(args).unwrap_or("")).as_slice() {
            [] => String::new(),
            [file] => (*file).into(),
            [file, more @ ..] => format!("{file} +{}", more.len()),
        },
        "grep" | "glob" | "web_search" => args.str_any(&["pattern", "query"]).unwrap_or("").into(),
        "web_fetch" => args.str_any(&["url"]).unwrap_or("").into(),
        "spawn_agent" | "delegate_expert" => {
            let (role, task) = (args.str_any(&["expert", "role"]).unwrap_or("subagent"), args.str_any(&["prompt", "task"]).unwrap_or(""));
            if task.is_empty() { format!("@{role}") } else { format!("@{role}: {task}") }
        }
        "task_control" => {
            let (action, tid) = (args.str_any(&["action"]).unwrap_or("list"), args.str_any(&["task_id"]).unwrap_or(""));
            if tid.is_empty() { action.into() } else { format!("{action} {tid}") }
        }
        "list_experts" => "saved experts".into(),
        "todo_write" => format!("{} todo(s)", args.arr_any(&["todos"]).map_or(0, Vec::len)),
        _ => String::new(),
    };
    let single_line = PrivacyRedactor::redact_text(&raw).split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_with_ellipsis(&single_line, 64)
}

fn format_approval_target(tool_name: &str, args: &Value) -> String {
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args.str_any(&["command"]).map(str::trim).filter(|s| !s.is_empty()) {
            let norm = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
            return truncate_to_width(&PrivacyRedactor::redact_text(&norm), 120);
        }
    }
    extract_target_key(tool_name, args)
}

fn format_hashed_command_target(cmd: &str) -> String {
    let norm = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
    let preview: String = PrivacyRedactor::redact_text(&norm).chars().take(80).collect();
    format!("{preview} [sha256:{}]", &sha256_hex(norm.as_bytes())[..16])
}

fn extract_target_key(tool_name: &str, args: &Value) -> String {
    let cmd_str = args.str_any(&["command"]).map(str::trim).filter(|s| !s.is_empty());
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = cmd_str { return format_hashed_command_target(cmd); }
    }
    if let Some(val) = args.str_any(&["path", "file_path", "target_path", "destination", "url", "endpoint", "server_id", "repo"])
        .map(str::trim).filter(|s| !s.is_empty())
    {
        return PrivacyRedactor::redact_text(val).chars().take(120).collect();
    }
    cmd_str.map_or_else(|| tool_name.to_string(), format_hashed_command_target)
}

/// The command or the change that is being approved, in full.
fn approval_review(tool_name: &str, args: &Value) -> String {
    let marked = |mark: &str, text: &str| text.lines().map(|line| format!("{mark} {line}")).collect::<Vec<_>>().join("\n");
    let raw = match tool_name {
        "bash" | "pty_exec" => args.str_any(&["command", "cmd"]).unwrap_or_default().trim().to_string(),
        "edit_file" => [
            marked("-", args.str_any(&["old_string", "old_text", "oldString"]).unwrap_or_default()),
            marked("+", args.str_any(&["new_string", "new_text", "newString"]).unwrap_or_default()),
        ].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"),
        "write_file" => marked("+", args.str_any(&["content", "text"]).unwrap_or_default()),
        "delete_file" | "move_file" | "web_search" => String::new(),
        "apply_patch" => args.str_any(&["patch", "input"]).unwrap_or_default().to_string(),
        _ => nola_engine::dispatched_work_text(tool_name, args, true).or_else(|| nola_engine::spoken_arguments(tool_name, args)).unwrap_or_default(),
    };
    strip_untrusted_terminal_escapes(&PrivacyRedactor::redact_text(&raw)).into_owned()
}

fn print_context_usage_footer(route: &ModelRouteConfig, latest_usage: &TokenUsage, locale: TuiLocale) {
    let mut out = io::stdout().lock();
    let _ = out.queue(SetAttribute(Attribute::Dim))
        .and_then(|o| write!(o, "{}", locale.format_context_usage_line(route, latest_usage)).map(|()| o))
        .and_then(|o| o.queue(SetAttribute(Attribute::NormalIntensity)))
        .and_then(|o| o.flush());
}

fn compact_outcome_notice(res: Result<Value, String>, locale: TuiLocale) -> (bool, String) {
    match res {
        Ok(val) if val["compacted"] == false => (false, locale.pick([
            "No space saved. Conversation unchanged.", "未节省上下文空间，已保留原对话。", "未節省上下文空間，已保留原對話。",
            "容量を削減できなかったため、会話をそのまま保持しました。", "공간을 절약할 수 없어 대화를 그대로 유지했습니다.",
            "Kein Platz gespart. Gespräch unverändert.", "No se ahorró espacio. Conversación sin cambios.",
            "Aucun espace gagné. Conversation inchangée.", "Место не сэкономлено. Диалог не изменён.", "Nenhum espaço economizado. Conversa inalterada.", "لم يتم توفير أي مساحة. لم تتغير المحادثة.", "Nessuno spazio risparmiato. Conversazione invariata.", "कोई स्थान नहीं बचा। बातचीत अपरिवर्तित है।", "Tidak ada ruang yang dihemat. Percakapan tidak berubah.",
        ]).to_owned()),
        Ok(val) => (false, locale.format_compacted_session(
            val["before_messages"].as_u64().unwrap_or(0), val["after_messages"].as_u64().unwrap_or(0), val["summary"].as_str().unwrap_or(""),
        )),
        Err(e) => (true, format!("{}: {e}", locale.t("compact error", "压缩上下文失败"))),
    }
}

fn stored_permission_profile(store: &Store, sid: &str) -> Result<Option<PermissionProfile>, String> {
    let meta = store.get_kv(&crate::web_api::session_meta_key(sid)).map_err(|e| e.to_string())?;
    meta.as_ref().and_then(|v| v.get("permissionProfile").or_else(|| v.get("permission_profile")))
        .map(|value| PermissionProfile::parse_strict(value.as_str().unwrap_or_default()).map_err(|e| e.to_string())).transpose()
}

fn persist_session_profile(store: &Store, session_id: &str, profile: PermissionProfile) -> Result<(), String> {
    crate::runtime_state::patch_control_ack(store, &crate::shared_conversation_runtime(),
        session_id, &json!({"permission_profile": profile.as_canonical_str()})).map(|_| ()).map_err(|(_, message)| message)
}

pub(crate) fn tool_locale(lang: Option<&str>) -> &'static str {
    TuiLocale::from_env_or_override(lang, None).code()
}

pub(crate) fn memory_revision_changed(lang: Option<&str>) -> String {
    TuiLocale::from_env_or_override(lang, None).pick([
        "Memory changed. Reload and retry.", "记忆已变更，请重新读取后重试。", "記憶已變更，請重新載入後重試。",
        "メモリが変更されました。再読み込みしてください。", "메모리가 변경되었습니다. 다시 불러오세요.",
        "Erinnerung geändert. Bitte neu laden.", "El recuerdo ha cambiado. Vuelve a cargarlo.",
        "Le souvenir a changé. Rechargez-le.", "Запись изменилась. Обновите её и повторите попытку.", "Memória alterada. Recarregue e tente novamente.", "تغيرت الذاكرة. أعد التحميل وحاول مجددًا.", "Memoria modificata. Ricarica e riprova.", "मेमोरी बदल गई है। पुनः लोड करें और फिर प्रयास करें।", "Memori berubah. Muat ulang dan coba lagi.",
    ]).to_owned()
}

pub(crate) fn memory_not_found(id: &str, lang: Option<&str>) -> String {
    let message = TuiLocale::from_env_or_override(lang, None).pick([
        "Memory not found", "未找到记忆", "找不到記憶", "メモリが見つかりません",
        "메모리를 찾을 수 없습니다", "Erinnerung nicht gefunden", "No se encontró el recuerdo",
        "Souvenir introuvable", "Запись памяти не найдена", "Memória não encontrada", "الذاكرة غير موجودة", "Memoria non trovata", "मेमोरी नहीं मिली", "Memori tidak ditemukan",
    ]);
    format!("{message}: {id}")
}

// ============================================================================
// Unit Tests
// ============================================================================
