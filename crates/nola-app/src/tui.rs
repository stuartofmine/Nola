// SPDX-License-Identifier: AGPL-3.0-only
//! Full interactive crossterm terminal UI for Nola v2 with:
//! - Fullscreen alternate-screen scrollable viewport (with automatic non-TTY line fallback)
//! - Non-blocking background `AgentEngine` worker + per-turn model and reasoning settings,
//!   `/guide` inbox steering, and instant `Esc`/`Ctrl+C` interruptible cancellation
//! - Clean ANSI Markdown rendering, toggleable dimmed reasoning (`/verbose`),
//!   interactive Approval (with durable session grants) & `ask_user` modals
//! - File/image attachments (`/attach`, `@<path>`, `/paste`), Tab completion,
//!   command history, EN/ZH-Hans i18n, and full 35+ slash command parity.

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
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use crossterm::style::{Attribute, SetAttribute};
use crossterm::terminal::{
    self, disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::QueueableCommand;
use nola_engine::{
    compact_session_now, is_plan_mode, load_session_plan, load_session_todos,
    load_session_usage, register_planning_tools, register_subagent_tools,
    AgentEngine, AgentEvent, AgentRunConfig, AgentRunResult, ApprovalCallback, EffectivePolicy,
    ForceToolSet, HttpModelCaller, ModelCaller, PlanningState, SubagentManager,
    SubagentTaskSnapshot, TaskStatus, TodoItem, ToolCallRecord, ToolCallStatus,
};
use nola_llm::{CallParams, LlmClient, LlmError, PrivacyRedactor};
use nola_mcp::{
    run_interactive_oauth_flow_with_options, DEFAULT_OAUTH_CALLBACK_TIMEOUT,
};
use nola_modules::local_models_plugins::find_binary_on_path;
use nola_modules::{
    effective_mcp_servers,
    built_in_role_templates, index_data_source, save_memory_v2, search_memory_v2,
    ExtendedGoalRecord, GoalWorker, MemoryKind, MemoryMetadata, MemoryOwner, MemoryProvenance,
    MemoryScope, MemorySearchFilter, MemorySensitivity, ModulesSuite, RoomRuntime,
};
use nola_store::{Store, Vault};
use nola_tools::{
    extract_document_text_from_bytes, SandboxMode, ToolContext, ToolRegistry,
};
use nola_types::{
    new_id, now_ms, sha256_hex, AgentRoom, ExpertPeer, GoalStatus,
    HistoryMessage, HostCapabilities, MediaAttachment, MemoryItem,
    ModelProtocol, ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse, PermissionProfile,
    Session, StructuredModelRequest, TokenUsage, ToolModelPayload,
    reveal::reveal_step,
};
use serde_json::{json, Value};

use crate::config::{
    connection_has_api_key, default_vault_path, load_active_config,
    fallback_resolver, AppliedConfig,
};

pub(crate) mod i18n;
mod markdown;
pub(crate) mod reply_printer;
mod theme;
use i18n::{slash_command_description, slash_commands, TuiLocale, COMMAND_GROUPS};
use markdown::{render_markdown, wrap, Lines, LiveMarkdown};

const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone)]
pub struct TuiLaunchOptions {
    pub db_path: PathBuf,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub permission_profile: Option<PermissionProfile>,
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
    let _ = out.queue(Show).and_then(|o| o.queue(DisableBracketedPaste))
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
        let _panic_hook = ScopedTerminalPanicHook::install();
        enable_raw_mode()?;
        // Construct guard immediately after enable_raw_mode() so any partial-init failure
        // invokes Drop -> restore_terminal_best_effort() instead of leaving the shell in raw mode.
        let guard = Self { active: true, mouse_capture, _panic_hook };
        let mut out = io::stdout();
        out.queue(EnterAlternateScreen)?;
        if mouse_capture { out.queue(EnableMouseCapture)?; }
        out.queue(EnableBracketedPaste)?.queue(Hide)?.flush()?;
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
        (io::stdin().is_terminal() && enable_raw_mode().is_ok()).then_some(Self { active: true })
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
}

fn parse_user_input(raw: &str) -> ParsedInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return ParsedInput::Empty; }
    if let Some(escaped) = trimmed.strip_prefix("//") { return ParsedInput::LiteralPrompt(format!("/{escaped}")); }
    if trimmed.starts_with('/') {
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").trim().to_string();
        return ParsedInput::Slash { cmd, arg };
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
        let matches = slash_commands().filter(|c| c.starts_with(&lower)).map(str::to_string).collect();
        return build_completion(token_start, safe_cursor, token, matches);
    }

    let trimmed_before = before.trim_start();
    if trimmed_before.starts_with('/') {
        let cmd = trimmed_before.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let static_opts: &[&str] = match cmd.as_str() {
            "/model" => &["stop"],
            "/plan" => &["on", "off", "show", "approve"],
            "/allow" => &["workspace_auto", "cautious", "allow_all"],
            "/thinking" => &["none", "low", "medium", "high", "automatic"],
            "/goal" | "/goals" => &["list", "create", "run", "pause", "cancel", "status"],
            "/worktree" => &["list", "create", "remove", "integrate"],
            "/sources" => &["list", "add", "index", "search", "enable", "disable"],
            "/mcp" => &["list", "tools", "auth"],
            "/memory" => &["list", "search", "save"],
            "/attach" => &["list", "clear"],
            "/lang" => &["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru"],
            "/tasks" => &["list", "read", "wait", "stop"],
            "/verbose" | "/sidebar" => &["on", "off"],
            _ => &[],
        };
        let mut sub_options: Vec<String> = static_opts.iter().map(|s| (*s).to_string()).collect();
        if cmd == "/agent" {
            sub_options.push("clear".to_string());
            sub_options.extend(expert_names.iter().cloned());
        }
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

    fn move_left(&mut self) {
        if let Some((idx, _)) = self.buffer[..self.cursor].char_indices().next_back() { self.cursor = idx; }
    }

    fn move_right(&mut self) {
        if let Some(ch) = self.buffer[self.cursor..].chars().next() { self.cursor += ch.len_utf8(); }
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

    fn line_byte_at_char_col(line: &str, col_chars: usize) -> usize {
        line.char_indices().nth(col_chars).map_or(line.len(), |(off, _)| off)
    }

    fn prev_word_boundary(&self) -> usize {
        let before = &self.buffer[..self.cursor];
        let trimmed_end = before.trim_end_matches(char::is_whitespace).len();
        if trimmed_end == 0 { 0 } else {
            before[..trimmed_end].rfind(char::is_whitespace)
                .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8))
        }
    }

    fn move_up(&mut self) -> bool {
        let Some(cur_nl) = self.buffer[..self.cursor].rfind('\n') else { return false; };
        let col_chars = self.buffer[cur_nl + 1..self.cursor].chars().count();
        let prev_start = self.buffer[..cur_nl].rfind('\n').map_or(0, |i| i + 1);
        self.cursor = prev_start + Self::line_byte_at_char_col(&self.buffer[prev_start..cur_nl], col_chars);
        true
    }

    fn move_down(&mut self) -> bool {
        let Some(next_nl_rel) = self.buffer[self.cursor..].find('\n') else { return false; };
        let cur_start = self.buffer[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        let col_chars = self.buffer[cur_start..self.cursor].chars().count();
        let next_start = self.cursor + next_nl_rel + 1;
        let next_end = self.buffer[next_start..].find('\n').map_or(self.buffer.len(), |r| next_start + r);
        self.cursor = next_start + Self::line_byte_at_char_col(&self.buffer[next_start..next_end], col_chars);
        true
    }

    fn backspace(&mut self) {
        if let Some((idx, _)) = self.buffer[..self.cursor].char_indices().next_back() {
            self.buffer.drain(idx..self.cursor);
            self.cursor = idx;
            self.history_idx = None;
        }
    }

    fn delete(&mut self) {
        if let Some(ch) = self.buffer[self.cursor..].chars().next() {
            self.buffer.drain(self.cursor..self.cursor + ch.len_utf8());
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

fn is_generic_session_title(title: &str) -> bool {
    let t = title.trim();
    if t.is_empty() || matches!(t, "New Conversation" | "新对话" | "新對話") { return true; }
    let lower = t.trim_end_matches(['!', '！', '.', '。', '?', '？', '~', '～']).to_ascii_lowercase();
    matches!(lower.as_str(), "hi" | "hello" | "hey" | "yo" | "test" | "ping" | "你好" | "您好" | "哈喽" | "在吗" | "在嗎" | "测试" | "測試" | "こんにちは" | "안녕")
}

fn layout_multiline_composer(buffer: &str, cursor: usize, avail: usize, max_visible_rows: usize) -> ComposerLayout {
    let (width, max_rows, clamped_cursor) = (avail.max(4), max_visible_rows.max(1), cursor.min(buffer.len()));
    let (mut all_lines, mut abs_row, mut abs_col, mut placed, mut logical_start) = (Vec::new(), 0, 0, false, 0);

    for logical in buffer.split('\n') {
        let logical_end = logical_start + logical.len();
        let (mut cur_line, mut cur_w) = (String::new(), 0usize);
        for (rel_idx, ch) in logical.char_indices() {
            let abs_idx = logical_start + rel_idx;
            if !placed && abs_idx == clamped_cursor {
                (abs_row, abs_col, placed) = (all_lines.len(), cur_w, true);
            }
            if ch == '\r' { continue; }
            let cw = char_display_width(ch);
            if cur_w + cw > width && cur_w > 0 {
                all_lines.push(std::mem::take(&mut cur_line));
                cur_w = 0;
                if placed && abs_row + 1 == all_lines.len() && abs_idx == clamped_cursor {
                    (abs_row, abs_col) = (all_lines.len(), 0);
                }
            }
            if ch == '\t' { cur_line.push_str("    "); } else { cur_line.push(ch); }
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

pub(crate) fn str_display_width(s: &str) -> usize {
    let (mut w, mut chars) = (0usize, s.chars().peekable());
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') { let _ = consume_csi(&mut chars); continue; }
        w += char_display_width(c);
    }
    w
}

/// ANSI-aware truncation to exact terminal display columns.
fn truncate_to_width(s: &str, max_width: usize) -> String {
    if max_width == 0 { return String::new(); }
    let clean = sanitize_display_text(s);
    let (mut out, mut w, mut has_sgr, mut chars) = (String::new(), 0usize, false, clean.chars().peekable());
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let seq = consume_csi(&mut chars);
            if seq == "\x1b[0m" { has_sgr = false; } else if seq.ends_with('m') { has_sgr = true; }
            out.push_str(&seq);
            continue;
        }
        let cw = char_display_width(c);
        if w + cw > max_width { break; }
        out.push(c);
        w += cw;
    }
    if has_sgr && !out.ends_with("\x1b[0m") { out.push_str("\x1b[0m"); }
    out
}

fn render_box_border(
    border_sgr: &str, left: char, right: char, label: Option<&str>, label_sgr: &str, total_w: usize,
) -> String {
    match label.filter(|s| !s.is_empty()) {
        Some(text) => {
            let clipped = truncate_to_width(text, total_w.saturating_sub(6));
            let fill = total_w.saturating_sub(5 + str_display_width(&clipped));
            format!("{border_sgr}{left}─ {label_sgr}{clipped}\x1b[0m{border_sgr} {}{right}\x1b[0m", "─".repeat(fill))
        }
        None => format!("{border_sgr}{left}{}{right}\x1b[0m", "─".repeat(total_w - 2)),
    }
}

/// Render a full 4-sided rounded box (`╭─...─╮`, `│ ... │`, `╰─...─╯`) with exact column alignment.
fn render_rounded_box(
    border_sgr: &str, title: &str, body_lines: &[String], footer_hint: Option<&str>, box_width: usize,
) -> Vec<String> {
    let (total_w, inner_w) = (box_width.max(20), box_width.max(20).saturating_sub(4));
    let mut out = Vec::with_capacity(body_lines.len() + 2);
    out.push(render_box_border(border_sgr, '╭', '╮', Some(title), "\x1b[1m", total_w));
    for row in body_lines {
        let clipped = truncate_to_width(row, inner_w);
        let pad = inner_w.saturating_sub(str_display_width(&clipped));
        out.push(format!("{border_sgr}│\x1b[0m {clipped}{} {border_sgr}│\x1b[0m", " ".repeat(pad)));
    }
    out.push(render_box_border(border_sgr, '╰', '╯', footer_hint, "\x1b[2m", total_w));
    out
}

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
    let (mut result, mut current, mut cur_width, mut active_sgr) = (Vec::new(), String::new(), 0usize, String::new());
    let mut chars = clean.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let seq = consume_csi(&mut chars);
            if seq == "\x1b[0m" { active_sgr.clear(); } else if seq.ends_with('m') { active_sgr.push_str(&seq); }
            current.push_str(&seq);
            continue;
        }
        let cw = char_display_width(c);
        if cur_width + cw > width && cur_width > 0 {
            if !active_sgr.is_empty() { current.push_str("\x1b[0m"); }
            result.push(std::mem::take(&mut current));
            if !active_sgr.is_empty() { current.push_str(&active_sgr); }
            cur_width = 0;
        }
        current.push(c);
        cur_width += cw;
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
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("image/png"); }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) { return Some("image/jpeg"); }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") { return Some("image/gif"); }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" { return Some("image/webp"); }
    match Path::new(filename).extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum AttachmentKind {
    Image(MediaAttachment),
    Document { filename: String, text: String },
}

#[derive(Debug, Clone)]
struct PendingAttachment {
    display_name: String,
    kind: AttachmentKind,
}

impl PendingAttachment {
    fn from_image(filename: String, mime: &str, bytes: &[u8]) -> Self {
        let display_name = format!("{filename} ({mime}, {} KB)", bytes.len().div_ceil(1024));
        Self {
            display_name,
            kind: AttachmentKind::Image(MediaAttachment {
                mime_type: mime.to_string(), filename, bytes_base64: encode_base64(bytes),
                sha256: sha256_hex(bytes), raw_bytes_len: bytes.len(),
            }),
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
    let extracted = extract_document_text_from_bytes(&filename, "", &bytes).ok_or_else(|| {
        format!("unsupported binary file '{filename}' (supported: PNG/JPEG/GIF/WEBP images, UTF-8 text, PDF, DOCX, XLSX)")
    })?;
    Ok(PendingAttachment {
        display_name: format!("{filename} ({} chars)", extracted.chars().count()),
        kind: AttachmentKind::Document { filename, text: extracted },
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
    AssistantEntry { title: String, body: String },
    SubagentUpdate(SubagentTaskSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerKind { Model, Thinking, Permission, Expert, Session, Language, Command }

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
        let selected = items.iter().position(|it| it.is_current).unwrap_or(0);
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
        }
    }

    fn asking(ticket: String, question: String) -> Self {
        Self {
            ticket: Some(ticket),
            question,
            answer: String::new(),
            error: None,
            asking: true,
            copied: false,
            scroll: 0,
            input: ComposerState::default(),
        }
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
}

#[derive(Debug, Clone)]
struct ActiveExpert {
    name: String,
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
struct TurnSummary { seconds: f32, tools: usize, failed: bool, cancelled: bool }

/// The lines of a conversation. Entries that did not change share their lines between frames.
#[derive(Default)]
struct TranscriptView { parts: Vec<Lines>, total: usize, user_starts: Vec<usize> }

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
        if let Some(last) = lines.last_mut().filter(|line| !line.contains(['╯', '─'])) { last.push_str(CARET); }
        self.parts.push(lines.into());
    }
}

struct TuiApp {
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace: PathBuf,
    git_root: Option<PathBuf>,
    git_branch: Option<String>,
    db_path: PathBuf,
    cfg: AppliedConfig,
    fallback_routes: Arc<Mutex<Option<nola_engine::FallbackResolver>>>,
    live_route: Option<ModelRouteConfig>,
    last_step_usage: Arc<Mutex<Option<TokenUsage>>>,
    caller: Arc<dyn ModelCaller>,
    planning: Arc<PlanningState>,
    default_permission: PermissionProfile,
    raw_caller: Arc<dyn ModelCaller>,
    llm_client: Option<LlmClient>,
    registry: Arc<ToolRegistry>,
    engine: Arc<AgentEngine>,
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
    stream_shown: usize,
    stream_carry: f64,
    stream_tick: Instant,
    stream_arrived: Instant,
    streaming_text: String,
    streaming_reasoning: String,
    scroll_offset: usize,
    auto_follow: bool,
    last_max_scroll: usize,
    last_viewport_height: usize,
    cached_experts_count: usize,
    cached_bg_jobs_count: usize,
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
        self.live_route.as_ref().map_or("—", |route| route.model.as_str())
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
        if self.live_route.is_none() { self.route_error(self.locale.unavailable_model()); }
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
        self.push_system(self.locale.queue_hint(list.len(), true));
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
            crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).steer(&head.id, Some(&run))
        } else {
            crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).enqueue(text, "steer", Some(&run))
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

    fn push_entry(&mut self, kind: TranscriptKind, title: impl Into<String>, body: impl Into<String>) {
        let entry = TranscriptEntry { kind, title: title.into(), body: body.into() };
        if !self.interactive { print_entry_line_mode(&entry, self.locale); }
        self.transcript.push(entry);
        self.entry_render_cache.push(None);
        if self.auto_follow { self.scroll_offset = 0; }
    }

    fn clear_transcript(&mut self) {
        // Ctrl+L clears scrollback even during a turn. Keep the visible slots
        // for in-flight calls so late results cannot overwrite a new entry.
        self.transcript.retain(|entry| matches!(entry.kind, TranscriptKind::RunningTool { .. }));
        for (row, call) in self.active_tools.iter_mut().enumerate() { call.row = row; }
        self.entry_render_cache.clear();
        self.scroll_offset = 0;
        self.auto_follow = true;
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

    fn push_system(&mut self, msg: impl Into<String>) { self.push_entry(TranscriptKind::System, "", msg); }
    fn push_error(&mut self, msg: impl Into<String>) { self.push_entry(TranscriptKind::Error, "ERR", msg); }

    fn callable_experts(&self) -> Result<Vec<ExpertPeer>, String> {
        self.suite.list_records::<Value>("expert_peer").map_err(|e| e.to_string())?
            .into_iter().filter(nola_engine::subagents::is_callable_expert_record)
            .map(|v| serde_json::from_value(v).map_err(|e| e.to_string())).collect()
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
                "Experte nicht verfügbar", "Experto no disponible", "Expert indisponible", "Эксперт недоступен",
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
        self.sync_workspace_from_store();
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
        changed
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
            "Все фоновые субагенты завершены. Кратко обобщи их результаты для пользователя.",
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
    fn active_subagent_count(&self) -> usize { self.cached_subagents.iter().filter(|s| s.status == TaskStatus::Running).count() }

    fn active_background_count(&self) -> usize {
        self.active_subagent_count() + self.cached_bg_jobs_count
    }

    fn shutdown(&mut self) {
        if self.running {
            self.stop_current_turn();
        } else {
            self.cancel.store(true, Ordering::SeqCst);
        }
        self.clear_session_modals();
        self.ctx.pty.close_all();
        self.ctx.shell.close_for_conversation(&self.session_id);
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
        if let Some(tid) = target_id { self.cmd_stop(&tid); }
        else if self.running {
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
        for entry in restored { self.push_entry(entry.kind, entry.title, entry.body); }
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
                ActiveModal::Picker(_) | ActiveModal::SideQuestion(_) => {}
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
                    let mapped = if single_line && ch == '\n' { ' ' } else { ch };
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
    }

    fn save_composer_draft(&mut self, id: &str, text: &str) {
        if let Err((_, error)) = crate::runtime_state::patch_control_ack(
            &self.store, &crate::shared_conversation_runtime(), id, &json!({"draft_text": text}),
        ) { self.push_error(error); }
    }

    fn switch_session_draft(&mut self, next: &str) {
        if next == self.session_id { return; }
        self.authorized_queue_head = None;
        self.cancel_message_edit();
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
        if target != self.ctx.workspace_root {
            self.ctx.pty.close_all();
            self.workspace = target.clone();
            self.suite = Arc::new(ModulesSuite::new(self.store.clone(), target.clone(), self.suite.user_home.clone()));
            self.registry = workspace_registry(&self.suite, &self.db_path, &self.subagents, &self.planning, &self.session_id);
            self.engine = Arc::new(crate::turn_context::conversation_engine(self.store.clone(), self.registry.clone(), self.caller.clone()));
            (self.git_root, self.git_branch) = (detect_git_root(&target), detect_git_branch(&target));
            self.ctx = ToolContext::new(target);
            self.ctx.interactive_user_input = true;
            self.ctx.network_allowed = self.network_allowed;
            self.ctx.permission_profile = self.permission_profile;
            self.ctx.sandbox_mode = SandboxMode::from_env();
        }
        self.switch_session_draft(&sess.id);
        self.clear_session_modals();
        self.clear_transcript();
        self.load_composer_draft(&sess.id);
        self.session_id = sess.id.clone();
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
        self.push_system(format!("{} {} ({})", self.locale.t("Resumed session", "已恢复会话"), short_id, sess.title));
        self.load_session_preview(&sess.id);
        if self.live_route.is_none() { self.push_system(format!("/model · {}", self.locale.unavailable_model())); }
        Ok(())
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

    fn cmd_resume(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() {
            match self.store.list_root_sessions(50) {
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
                        let msgs_unit = self.locale.pick(["msgs", "条", "則", "件", "개", "Nachr.", "msjs", "msgs", "сообщ."]);
                        let here_tag = self.locale.t("here", "本目录");
                        let empty_preview = self.locale.t("(no messages yet)", "（暂无消息）");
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
                                    format!("{rel} · {count}{msgs_unit} · {ws_tag}"),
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
                    } else if let Some(latest) = pick_best_resume_session(&self.store, &self.workspace, self.git_root.as_deref()) {
                        self.resume_session(&latest);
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
            Ok(Some(sess)) => self.resume_session(&sess),
            Ok(None) => match self.store.list_sessions(200) {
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

    fn sync_workspace_from_store(&mut self) {
        if let Ok(Some(sess)) = self.store.get_session(&self.session_id) {
            let persisted = PathBuf::from(&sess.workspace_root);
            if persisted.is_dir() && persisted != self.workspace {
                self.workspace = persisted.clone();
                self.ctx.workspace_root = persisted;
                self.reload_base_policy(self.permission_profile, self.cached_plan_mode);
            }
        }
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
        let items = COMMAND_GROUPS.iter().flat_map(|(_, commands)| commands.iter()).map(|(name, usage)| {
            PickerItem::new(*name, format!("{name} {usage}").trim_end().to_owned(), slash_command_description(name, self.locale), false)
        }).collect();
        self.open_picker(PickerKind::Command, self.locale.pick([
            "Commands", "命令", "命令", "コマンド", "명령어", "Befehle", "Comandos", "Commandes", "Команды",
        ]), items);
    }

    /// Runs a command, or writes it into the editor when it needs arguments.
    fn choose_command(&mut self, name: &str) {
        let needs_arguments = COMMAND_GROUPS.iter().flat_map(|(_, commands)| commands.iter()).any(|(n, usage)| *n == name && usage.starts_with('<'));
        if needs_arguments {
            self.composer.buffer = format!("{name} ");
            self.composer.cursor = self.composer.buffer.len();
        } else { self.execute_slash_command(name, ""); }
    }

    fn flush_streaming_reasoning(&mut self) {
        if !self.streaming_reasoning.is_empty() {
            let body = std::mem::take(&mut self.streaming_reasoning);
            self.transcript.push(TranscriptEntry { kind: TranscriptKind::Reasoning, title: "reasoning".into(), body });
        }
    }

    fn submit_turn(&mut self, raw_prompt: String, edit: Option<(i64, i64)>) {
        self.submit_turn_inner(raw_prompt, edit, true, None);
    }

    fn submit_turn_inner(&mut self, raw_prompt: String, edit: Option<(i64, i64)>, show_user_bubble: bool, queued_id: Option<&str>) {
        if let Err(error) = crate::continuity::authorize(&self.store, &self.session_id) {
            return self.push_error(self.locale.continuity_error(error));
        }
        let Some(route) = self.route_for_send() else { return };
        // Respect external-agent session isolation: never silently fall back to Nola's chat model
        // when a resumed conversation is pinned to an external execution backend.
        let session_backend = self.store.get_kv(&format!("conv_meta:{}", self.session_id)).ok().flatten()
            .and_then(|v| v.str_non_empty(&["executionBackend", "execution_backend"]).map(str::to_owned));
        if crate::execution_backends::is_external_backend(session_backend.as_deref()) {
            let b = session_backend.unwrap_or_default();
            return self.push_error(format!(
                "This conversation is pinned to external backend '{b}', which cannot fall back to the built-in Nola model in TUI."
            ));
        }
        self.sync_workspace_from_store();
        let turn_policy = match crate::turn_context::resolve_session_turn_policy(
            &self.store, &self.cfg, &self.session_id, None, Some(self.permission_profile), None,
        ) {
            Ok(policy) => policy,
            Err(error) => { self.push_error(error.to_string()); return; }
        };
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
            match self.store.replace_user_turn(&self.session_id, from, latest, json!({"content": raw_prompt})) {
                Ok(true) => {
                    self.cancel_message_edit();
                    self.clear_transcript();
                    let mut history = self.read_tail_events(&self.session_id, 400).unwrap_or_default();
                    history.retain(|event| event.seq < from);
                    for entry in reconstruct_session_transcript(&self.store, &self.session_id, self.model_label(), &history, self.locale) {
                        self.push_entry(entry.kind, entry.title, entry.body);
                    }
                }
                Ok(false) => {
                    self.cancel_message_edit();
                    self.push_error(self.locale.pick(["Conversation changed. Reopen the message.", "会话已更新，请重新打开要编辑的消息。", "對話已更新，請重新開啟訊息。", "会話が更新されました。メッセージを開き直してください。", "대화가 변경되었습니다. 메시지를 다시 여세요.", "Unterhaltung geändert. Nachricht erneut öffnen.", "La conversación cambió. Vuelve a abrir el mensaje.", "La conversation a changé. Rouvrez le message.", "Диалог изменился. Откройте сообщение снова."]));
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

        let mut input = crate::turn_attachments::TurnAttachments::default();
        let (mut media_attachments, mut attached_labels) = (Vec::new(), Vec::new());
        for att in all_attachments {
            attached_labels.push(att.display_name.clone());
            match att.kind {
                AttachmentKind::Image(m) => media_attachments.push(m),
                AttachmentKind::Document { filename, text } => input.add_document(&filename, text),
            }
        }

        let user_header = if attached_labels.is_empty() { "you".into() } else { format!("you [{}]", attached_labels.join(", ")) };
        self.pending_subagent_wakeup = false;
        if show_user_bubble {
            self.push_entry(TranscriptKind::User, user_header, raw_prompt.clone());
            if self.session_title.as_deref().is_none_or(is_generic_session_title) {
                if let Some(first_line) = raw_prompt.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
                    let next_title = truncate_with_ellipsis(first_line, 48);
                    self.session_title = Some(next_title.clone());
                    if let Ok(Some(mut sess)) = self.store.get_session(&self.session_id) {
                        if is_generic_session_title(&sess.title) && !is_generic_session_title(&next_title) {
                            sess.title = next_title;
                            let _ = self.store.upsert_session(&sess);
                        }
                    }
                }
            }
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
        frozen_blocks.extend(nola_modules::source_access::conversation_source_blocks(
            &self.store, &self.session_id, self.caller.discloses_externally(&route),
        ));
        let approval_cb = self.build_approval_callback();
        self.subagents.set_approval_callback(Some(Arc::clone(&approval_cb)));

        let mut effective_turn_policy = self.base_policy.clone();
        effective_turn_policy.network_allowed = turn_policy.network_allowed;
        crate::turn_context::apply_local_dev_tools_policy(&mut effective_turn_policy, turn_policy.enable_local_dev_tools);
        crate::turn_context::apply_security_domain_policies(&mut effective_turn_policy, &turn_policy);

        let run_cfg = AgentRunConfig {
            session_id: Some(self.session_id.clone()),
            resume: !self.first_turn,
            route,
            frozen_system_blocks: frozen_blocks,
            host_capabilities: HostCapabilities { interactive_user_input: true, network_allowed: turn_policy.network_allowed },
            policy: effective_turn_policy,
            hooks,
            approval: Some(approval_cb),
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
        let final_prompt = input.render(&raw_prompt, self.registry.get("read_file").map(|_| &mut ctx));
        let rt_conv_id = self.session_id.clone();
        rt.begin_turn(&rt_conv_id, nola_types::new_id(), run_cfg.route.model.clone(), Arc::clone(&self.cancel));

        if self.interactive {
            let engine = Arc::clone(&self.engine);
            let pin_new_model = self.pin_new_model;
            let tx = self.worker_tx.clone();
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let (tx_ev, rt_ev, conv_ev) = (tx.clone(), Arc::clone(&rt), rt_conv_id.clone());
                    let res = engine.run_with_model_selection(&ctx, &final_prompt, media_attachments, run_cfg, None, pin_new_model, move |ev| {
                        rt_ev.apply_event(&conv_ev, &ev);
                        let _ = tx_ev.send(WorkerMsg::AgentEvent(ev));
                    });
                    finalize_runtime_turn(&rt, &rt_conv_id, res)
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
            let mut rows = (!verbose).then(|| reply_printer::ToolRows::new(self.locale, &self.workspace)).flatten();
            let res = self.engine.run_with_model_selection(&ctx, &final_prompt, media_attachments, run_cfg, None, self.pin_new_model, |ev| {
                rt.apply_event(&rt_conv_id, &ev);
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
            });
            drop((printer, rows));
            let (result, tools) = finalize_runtime_turn(&rt, &rt_conv_id, res);
            drop(slot);
            self.finish_turn(result, tools);
        }
    }

    fn finish_turn(&mut self, result: Result<AgentRunResult, String>, tools: Vec<ToolCallRecord>) {
        self.running = false;
        if let Some(started) = self.turn_started_at.take() {
            self.last_turn = Some(TurnSummary {
                seconds: started.elapsed().as_secs_f32(),
                tools: tools.len(),
                failed: result.is_err(),
                cancelled: self.cancel.load(Ordering::Acquire) || result.as_ref().is_ok_and(|res| res.cancelled),
            });
        }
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
        let completed = !self.cancel.load(Ordering::Acquire) && result.as_ref().is_ok_and(|res| {
            let visible = if streamed_text.trim().is_empty() { &res.final_text } else { &streamed_text };
            nola_engine::runtime::turn_completion_status(res.cancelled, res.stop_reason.as_deref(), visible, false) == "completed"
        });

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
                    self.transcript.push(TranscriptEntry { kind: TranscriptKind::Assistant, title: model, body: final_body });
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
                    self.push_system(incomplete_turn_notice(reason, Some(self.locale.code())));
                }
                if !self.interactive {
                    println!();
                    if let Some(route) = &self.live_route { print_context_usage_footer(route, &step_usage, self.locale); }
                    println!();
                }
            }
            Err(e) => {
                if !streamed_text.trim().is_empty() {
                    let model = self.model_label().to_owned();
                    self.transcript.push(TranscriptEntry { kind: TranscriptKind::Assistant, title: model, body: streamed_text });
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
        self.drain_next_queued_turn(completed, cancelled);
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
                    AgentEvent::StreamReset => {
                        self.take_streaming_text();
                        self.streaming_reasoning.clear();
                    }
                    AgentEvent::ToolStarted { call_id, name, arguments, .. } => {
                        if self.active_tools.iter().any(|active| active.call_id == call_id) { continue; }
                        self.flush_streaming_reasoning();
                        if !self.streaming_text.is_empty() {
                            let body = self.take_streaming_text();
                            self.transcript.push(TranscriptEntry { kind: TranscriptKind::Assistant, title: self.model_label().to_owned(), body });
                        }
                        self.active_tools.push(ActiveToolCall {
                            call_id,
                            row: self.transcript.len(),
                            diff_badge: summarize_file_change_badge(&name, &arguments),
                            arguments: clip_restore_body(&PrivacyRedactor::redact_text(&arguments.to_string())),
                        });
                        // Parallel calls finish independently. Allocate in start
                        // order and update this exact row when the result arrives.
                        self.transcript.push(TranscriptEntry {
                            kind: TranscriptKind::RunningTool { started: Instant::now() },
                            body: summarize_tool_args(&name, &arguments), title: name,
                        });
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
                    }
                    AgentEvent::Compacted { tokens_before, tokens_after, .. } => {
                        self.push_system(self.locale.format_compacted_context(tokens_before, tokens_after));
                    }
                    _ => {}
                },
                WorkerMsg::ApprovalRequest { session_id, tool_name, target_key, summary, reason, reply } => {
                    if session_id != self.session_id { let _ = reply.send(ApprovalChoice::Deny); }
                    else { self.open_or_queue_modal(ActiveModal::Approval { tool_name, target_key, summary, reason, selected: 0, scroll: 0, reply }); }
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
                    else { self.open_or_queue_modal(ActiveModal::AskUser { id, question, options, input: ComposerState::default(), reply }); }
                }
                WorkerMsg::TurnFinished { result, tools } => self.finish_turn(result, tools),
                WorkerMsg::Notice { is_error, text } => if is_error { self.push_error(text) } else { self.push_system(text) },
                WorkerMsg::AssistantEntry { title, body } => self.push_entry(TranscriptKind::Assistant, title, body),
                WorkerMsg::SubagentUpdate(snap) => self.upsert_subagent_snapshot(snap),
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

    fn execute_input(&mut self, raw: &str) {
        match parse_user_input(raw) {
            ParsedInput::Empty => {}
            ParsedInput::LiteralPrompt(prompt) => self.start_turn(prompt),
            ParsedInput::Slash { cmd, arg } => self.execute_slash_command(&cmd, &arg),
        }
    }

    fn execute_slash_command(&mut self, cmd: &str, rest: &str) {
        // A piped command may arrive long after the prompt was printed.
        if !self.first_turn && !matches!(cmd, "/exit" | "/quit" | "/resume" | "/new") {
            if let Err(error) = crate::continuity::authorize(&self.store, &self.session_id) {
                return self.push_error(self.locale.continuity_error(error));
            }
        }
        // Commands allowed live while a turn is actively running
        if self.running && !matches!(
            cmd,
            "/help" | "/btw" | "/sessions" | "/model" | "/thinking" | "/lang" | "/guide" | "/now" | "/stop" | "/tasks" | "/sidebar"
                | "/focus" | "/delegate" | "/experts" | "/jobs" | "/status" | "/questions" | "/verbose"
                | "/mouse" | "/copy" | "/clear" | "/plan" | "/exit" | "/quit"
        ) {
            self.push_error(self.locale.t(
                "Command unavailable while a turn is running. Live mid-run commands: /model, /thinking, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear.",
                "当前轮次运行中不可执行该命令。运行中可用命令：/model、/thinking、/guide、/stop、/tasks、/sidebar、/focus、/delegate、/experts、/jobs、/status、/questions、/verbose、/mouse、/copy、/plan show、/clear。",
            ));
            return;
        }
        match cmd {
            "/exit" | "/quit" => {
                self.stop_current_turn();
                self.clear_session_modals();
                self.should_exit = true;
            }
            "/help" if self.interactive => self.open_command_picker(),
            "/help" => self.push_system(self.locale.format_tui_help()),
            "/clear" => self.clear_transcript(),
            "/verbose" => {
                match rest.trim().to_ascii_lowercase().as_str() {
                    "" => self.verbose_tools = !self.verbose_tools,
                    "on" => self.verbose_tools = true,
                    "off" => self.verbose_tools = false,
                    other => return self.push_error(format!("Unknown /verbose option '{other}'. Usage: /verbose [on|off]")),
                }
                let state = if self.verbose_tools { self.locale.t("expanded", "已展开") } else { self.locale.t("compact", "已折叠") };
                self.push_system(format!("{}: {state}", self.locale.t("Reasoning & tool detail display", "思考过程与工具详情显示")));
            }
            "/mouse" => self.cmd_mouse(rest),
            "/copy" => self.cmd_copy(),
            "/cancel-edit" => self.cancel_message_edit(),
            "/edit" => {
                if let Some(message) = self.turn_blocker() { return self.push_error(message); }
                let seq = if rest.is_empty() { None } else if let Ok(v) = rest.parse::<i64>() { Some(v) } else { return self.push_error("/edit [seq]"); };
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
                    Ok(None) => self.push_error(self.locale.pick(["No matching message.", "未找到对应消息。", "找不到對應訊息。", "該当するメッセージがありません。", "해당 메시지가 없습니다.", "Keine passende Nachricht.", "Mensaje no encontrado.", "Message introuvable.", "Сообщение не найдено."])),
                    Err(error) => self.push_error(error.to_string()),
                }
            }
            "/new" => {
                self.load_session_route(None);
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
                if self.live_route.is_none() { self.push_system(format!("/model · {}", self.locale.unavailable_model())); }
            }
            "/resume" => self.cmd_resume(rest),
            "/sessions" => {
                if self.interactive && rest.trim().is_empty() {
                    self.cmd_resume("");
                } else {
                    match self.store.list_root_sessions(rest.trim().parse::<usize>().unwrap_or(15).clamp(1, 50)) {
                        Ok(list) if !list.is_empty() => {
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_millis() as i64);
                            let msgs_unit = self.locale.pick(["msgs", "条", "則", "件", "개", "Nachr.", "msjs", "msgs", "сообщ."]);
                            let lines: Vec<String> = list.into_iter().map(|s| {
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
                        Ok(_) => self.push_system(self.locale.t("No sessions recorded yet.", "暂无历史会话记录。")),
                        Err(e) => self.push_err_t("sessions error", "会话列表错误", e),
                    }
                }
            }
            "/now" => { self.send_queued_now(rest.trim()); }
            "/compact" => self.cmd_compact(),
            "/model" => self.cmd_model(rest),
            "/thinking" => self.cmd_thinking(rest),
            "/lang" => self.cmd_lang(rest),
            "/allow" => self.cmd_allow(rest),
            "/config" => {
                let Some(route) = &self.live_route else { return self.push_system(self.locale.unavailable_model()); };
                self.push_system(format_redacted_tui_config(&self.cfg, route, self.permission_profile, &self.workspace, &self.db_path));
            }
            "/plan" => self.cmd_plan(rest),
            "/checkpoint" => match self.ctx.checkpoints.create(&self.workspace, if rest.is_empty() { "tui" } else { rest }) {
                Ok((id, files)) => self.push_system(self.locale.fmt(
                    ["Created checkpoint {0} ({1} files)", "已创建检查点 {0}（{1} 个文件）", "已建立檢查點 {0}（{1} 個檔案）",
                     "チェックポイント {0} を作成しました（{1} ファイル）", "체크포인트 {0} 생성됨 ({1}개 파일)", "Prüfpunkt {0} erstellt ({1} Dateien)",
                     "Punto de control {0} creado ({1} archivos)", "Point de contrôle {0} créé ({1} fichiers)", "Создана точка восстановления {0} ({1} файлов)"],
                    &[("{0}", &id), ("{1}", &files.to_string())],
                )),
                Err(e) => self.push_err_t("checkpoint error", "创建检查点失败", e),
            },
            "/checkpoints" => {
                let list = self.ctx.checkpoints.list_in(&self.workspace);
                let (undo_d, redo_d) = self.ctx.checkpoints.stack_depths(&self.workspace);
                let (ud, rd) = (undo_d.to_string(), redo_d.to_string());
                if list.is_empty() {
                    self.push_system(self.locale.fmt(
                        ["No checkpoints found. (undo_depth={0}, redo_depth={1})", "暂无检查点（可撤销={0}，可重做={1}）",
                         "暫無檢查點（可復原={0}，可重做={1}）", "チェックポイントがありません（元に戻す={0}、やり直す={1}）",
                         "체크포인트가 없습니다 (실행 취소={0}, 다시 실행={1})", "Keine Prüfpunkte gefunden (Rückgängig={0}, Wiederholen={1})",
                         "No hay puntos de control (deshacer={0}, rehacer={1})", "Aucun point de contrôle (annuler={0}, rétablir={1})",
                         "Точки восстановления не найдены (отмена={0}, повтор={1})"],
                        &[("{0}", &ud), ("{1}", &rd)],
                    ));
                } else {
                    let unit = self.locale.t("files", "个文件");
                    let mut lines = vec![self.locale.fmt(
                        ["Checkpoints (undo_depth={0}, redo_depth={1}):", "检查点列表（可撤销={0}，可重做={1}）：",
                         "檢查點列表（可復原={0}，可重做={1}）：", "チェックポイント一覧（元に戻す={0}、やり直す={1}）：",
                         "체크포인트 목록 (실행 취소={0}, 다시 실행={1}):", "Prüfpunkte (Rückgängig={0}, Wiederholen={1}):",
                         "Puntos de control (deshacer={0}, rehacer={1}):", "Points de contrôle (annuler={0}, rétablir={1}) :",
                         "Точки восстановления (отмена={0}, повтор={1}):"],
                        &[("{0}", &ud), ("{1}", &rd)],
                    )];
                    lines.extend(list.into_iter().map(|cp| format!(
                        "  {}  [{}]  ({} {unit})", cp["id"].as_str().unwrap_or(""), cp["label"].as_str().unwrap_or(""), cp["files"].as_u64().unwrap_or(0)
                    )));
                    self.push_system(lines.join("\n"));
                }
            }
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
                             "Отменено из {0} ({1} изм. файлов)."]
                        } else {
                            ["Redo applied from {0} ({1} file change(s)).", "已从检查点 {0} 重做（{1} 处文件变更）。",
                             "已從檢查點 {0} 重做（{1} 處檔案變更）。", "チェックポイント {0} からやり直しました（{1} 件の変更）。",
                             "체크포인트 {0}에서 다시 실행됨 ({1}개 파일 변경).", "Änderungen von {0} wiederhergestellt ({1} Dateiänderung(en)).",
                             "Rehecho desde {0} ({1} cambio(s) de archivo).", "Rétablissement appliqué depuis {0} ({1} modification(s)).",
                             "Повторено из {0} ({1} изм. файлов)."]
                        };
                        self.push_system(self.locale.fmt(msgs, &[("{0}", &id), ("{1}", &effects.len().to_string())]));
                    }
                    Err(e) => self.push_err_t(if is_undo { "undo error" } else { "redo error" }, if is_undo { "撤销失败" } else { "重做失败" }, e),
                }
            }
            "/diff" => self.cmd_diff(rest),
            "/worktree" => self.cmd_worktree(rest),
            "/tasks" | "/jobs" => self.cmd_tasks(rest),
            "/sidebar" => self.cmd_sidebar(rest),
            "/focus" => self.cmd_focus(rest),
            "/delegate" => self.cmd_delegate(rest),
            "/experts" => self.cmd_experts(rest),
            "/stop" => self.cmd_stop(rest),
            "/goal" | "/goals" => self.cmd_goal(rest),
            "/sources" => self.cmd_sources(rest),
            "/mcp" => self.cmd_mcp(rest),
            "/memory" => self.cmd_memory(rest),
            "/agent" => self.cmd_agent(rest),
            "/guide" => self.cmd_guide(rest),
            "/questions" => self.cmd_questions(),
            "/btw" => self.cmd_side_question(rest),
            "/history" => self.cmd_history(rest),
            "/status" => self.cmd_status(),
            "/continue" => self.start_turn(if rest.is_empty() { "Continue from where you left off.".into() } else { format!("Continue: {rest}") }),
            "/export" => self.cmd_export(rest),
            "/attach" => self.cmd_attach(rest),
            "/paste" => self.cmd_paste(),
            "/skills" => {
                let skills = nola_modules::skills::discover_skills_detailed(&self.store, &self.workspace, self.suite.user_home.as_deref());
                if skills.is_empty() {
                    self.push_system(self.locale.t("No skills discovered.", "暂未发现可用技能。"));
                } else {
                    self.push_system(skills.into_iter().map(|s| {
                        let state = if s["enabled"].as_bool().unwrap_or(true) { self.locale.t("on", "启用") } else { self.locale.t("off", "停用") };
                        format!("  [{state}] {} — {}", s["name"].as_str().unwrap_or(""), s["description"].as_str().unwrap_or(""))
                    }).collect::<Vec<_>>().join("\n"));
                }
            }
            "/tools" => {
                let specs = if rest.is_empty() { self.registry.all_specs() } else { self.registry.search_specs(rest) };
                let lines: Vec<String> = specs.into_iter().map(|s| format!("  [{:?}] {} — {}", s.tier, s.schema.name, s.schema.description)).collect();
                self.push_system(if lines.is_empty() { self.locale.t("No matching tools.", "没有匹配的工具。").to_string() } else { lines.join("\n") });
            }
            "/rooms" => self.cmd_list_rooms(),
            "/room" => self.cmd_room(rest),
            other => self.push_error(self.locale.format_unknown_slash(other)),
        }
    }

    fn collect_model_picker_items(&mut self) -> Vec<PickerItem> {
        self.refresh_route_config();
        let (mut items, mut seen) = (Vec::new(), BTreeSet::new());
        let current = self.live_route.as_ref();
        for conn in &self.cfg.llm.connections {
            for m in &conn.models {
                if seen.insert((conn.id.clone(), m.id.clone())) {
                    let value = format!("{}:{}", conn.id, m.id);
                    let detail = m.context_window.map_or_else(|| conn.endpoint.clone(), |ctx| format!("{} · ctx={}k", conn.endpoint, ctx / 1000));
                    items.push(PickerItem::new(value.clone(), value, detail, current.is_some_and(|route| conn.id == route.connection_id && m.id == route.model)));
                }
            }
        }
        let Some(route) = current else { return items };
        if !route.model.is_empty() && seen.insert((route.connection_id.clone(), route.model.clone())) {
            let value = if route.connection_id.is_empty() { route.model.clone() } else { format!("{}:{}", route.connection_id, route.model) };
            items.insert(0, PickerItem::new(value.clone(), value, format!("{} · ctx={}k", route.endpoint, route.context_window / 1000), true));
        }
        items
    }

    fn cmd_model(&mut self, arg: &str) {
        let trimmed_arg = arg.trim();
        if trimmed_arg.is_empty() {
            let items = self.collect_model_picker_items();
            if self.interactive && !items.is_empty() {
                self.open_picker(PickerKind::Model, self.locale.t("Select Model", "选择模型"), items);
                return;
            }
            let mut lines = vec![self.live_route.as_ref().map_or_else(|| self.locale.unavailable_model().to_owned(), |route| format!(
                "Active model: {}:{} ({}, ctx={}k, thinking={})",
                route.connection_id, route.model, route.protocol.as_str(),
                route.context_window / 1000, route.reasoning_effort.as_deref().unwrap_or("automatic")
            ))];
            lines.extend(items.iter().map(|it| format!("  {} {}  ({})", if it.is_current { "*" } else { " " }, it.label, it.detail)));
            return self.push_system(lines.join("\n"));
        }

        let mut arg_parts = trimmed_arg.split_whitespace();
        let arg = arg_parts.next().unwrap_or(trimmed_arg);
        if arg.eq_ignore_ascii_case("stop") {
            match crate::model_control::local::stop_local_models_everywhere(&self.store, arg_parts.next()) {
                Ok(res) => {
                    let count = res.u64_any(&["stopped_count"]).unwrap_or(0);
                    if count == 0 {
                        self.push_system(self.locale.pick([
                            "No running local model process found.", "未发现正在运行的本地模型进程。", "未發現正在執行的本機模型進程。",
                            "実行中のローカルモデルプロセスは見つかりませんでした。", "실행 중인 로컬 모델 프로세스를 찾을 수 없습니다.",
                            "Kein laufender lokaler Modellprozess gefunden.", "No se encontró ningún proceso de modelo local en ejecución.",
                            "Aucun processus de modèle local en cours d'exécution.", "Запущенные процессы локальных моделей не найдены.",
                        ]));
                    } else {
                        let count_str = count.to_string();
                        self.push_system(self.locale.fmt([
                            "Stopped {0} local model process(es).", "已停止 {0} 个本地模型进程。", "已停止 {0} 個本機模型進程。",
                            "{0} 件のローカルモデルプロセスを停止しました。", "로컬 모델 프로세스 {0}개를 중지했습니다.", "{0} lokale(n) Modellprozess(e) gestoppt.",
                            "Se detuvieron {0} proceso(s) de modelo local.", "{0} processus de modèle local arrêté(s).", "Остановлено процессов локальных моделей: {0}.",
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
                    Err(_) => return self.route_error(self.locale.unavailable_model()),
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
                return self.push_system(format!("/model · {}", self.locale.unavailable_model()));
            };
            if next.reasoning_effort.is_none() { next.reasoning_effort = current.and_then(|r| r.reasoning_effort.clone()); }
            next
        } else {
            // An uncatalogued name requires a valid, already selected connection.
            let Some(mut route) = current.filter(|r| !arg.contains(':') && arg != r.model).cloned() else {
                return self.route_error(self.locale.unavailable_model());
            };
            route.model = arg.to_owned();
            route
        };
        if let Some(ref eff) = inline_effort {
            match eff.as_str() {
                "none" | "off" => route.reasoning_effort = Some("none".into()),
                "low" | "medium" | "high" => route.reasoning_effort = Some(eff.clone()),
                "auto" | "automatic" | "default" => route.reasoning_effort = None,
                _ => {}
            }
        }
        let msg = if matched {
            self.locale.format_switched_model(&route.connection_id, &route.model, route.reasoning_effort.as_deref(), self.running)
        } else {
            self.locale.fmt([
                "Temporarily switched session model to {0}:{1} (unrecognized model ID; default_model was not overwritten)",
                "已为当前会话临时切换模型为 {0}:{1}（未在已配置列表中，未写入默认配置）", "已為目前工作階段暫時切換模型為 {0}:{1}（未在已設定列表中，未寫入預設設定）",
                "現在のセッションのモデルを一時的に {0}:{1} に切り替えました（未登録のため既定設定は未変更）", "현재 세션 모델을 {0}:{1}(으)로 임시 전환했습니다 (미등록 모델 ID; 기본 설정 유지)",
                "Sitzungsmodell vorübergehend auf {0}:{1} umgestellt (unbekannte Modell-ID; Standard unverändert)", "Modelo de sesión cambiado temporalmente a {0}:{1} (ID no reconocido; no se sobrescribió el predeterminado)",
                "Modèle de session temporairement changé vers {0}:{1} (ID non reconnu ; modèle par défaut conservé)", "Модель сессии временно переключена на {0}:{1} (неизвестный ID; модель по умолчанию не изменена)",
            ], &[("{0}", &route.connection_id), ("{1}", &route.model)])
        };
        crate::config::ensure_fresh_route_credentials(&self.store, &mut route);
        if self.first_turn { self.pin_new_model = !inherit; }
        self.update_route(route);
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
            "Последний ответ скопирован в буфер через OSC 52 ({0} симв.).",
        ], &[("{0}", &chars)]));
    }

    fn cycle_reasoning_effort(&mut self, forward: bool) {
        const LEVELS: [Option<&str>; 5] = [None, Some("none"), Some("low"), Some("medium"), Some("high")];
        let Some(mut route) = self.live_route.clone() else { return self.push_error(self.locale.unavailable_model()); };
        let cur_idx = LEVELS.iter().position(|lvl| *lvl == route.reasoning_effort.as_deref()).unwrap_or(0);
        route.reasoning_effort = LEVELS[cycle_index(cur_idx, LEVELS.len(), forward)].map(ToOwned::to_owned);
        self.update_route(route);
    }

    fn open_thinking_picker(&mut self, for_model: Option<&str>) {
        let Some(route) = &self.live_route else { return };
        let cur = route.reasoning_effort.as_deref().unwrap_or("automatic");
        let items = [
            ("automatic", "automatic", "自动 (auto)", "Follow model default", "跟随模型默认推理策略"),
            ("none", "none", "关闭 (none)", "Disable extended reasoning", "关闭深度思考"),
            ("low", "low", "轻度 (low)", "Fast brief reasoning", "快速轻量思考"),
            ("medium", "medium", "中等 (medium)", "Balanced depth and speed", "兼顾速度与思考深度"),
            ("high", "high", "深度 (high)", "Maximum reasoning budget", "最大深度推理预算"),
        ].into_iter().map(|(val, l_en, l_zh, d_en, d_zh)| {
            PickerItem::new(val, self.locale.t(l_en, l_zh), self.locale.t(d_en, d_zh), cur.eq_ignore_ascii_case(val))
        }).collect();
        let title = for_model.map_or_else(
            || self.locale.t("Select Reasoning Effort", "选择思考强度").to_string(),
            |m| format!("{} · {}", self.locale.t("Reasoning Effort", "选择思考强度"), truncate_with_ellipsis(m, 32)),
        );
        self.open_picker(PickerKind::Thinking, title, items);
    }

    fn cmd_thinking(&mut self, arg: &str) {
        let Some(mut route) = self.live_route.clone() else { return self.push_error(self.locale.unavailable_model()); };
        if arg.is_empty() {
            if self.interactive { self.open_thinking_picker(None); return; }
            let cur_label = self.locale.effort_label(route.reasoning_effort.as_deref());
            return self.push_system(self.locale.fmt([
                "Reasoning effort: {0} (options: none | low | medium | high | automatic)", "当前思考强度：{0}（可选：none | low | medium | high | auto）",
                "目前思考強度：{0}（可選：none | low | medium | high | auto）", "現在の思考強度：{0}（選択：none | low | medium | high | auto）",
                "현재 사고 강도: {0} (옵션: none | low | medium | high | auto)", "Aktuelle Denktiefe: {0} (Optionen: none | low | medium | high | auto)",
                "Intensidad de razonamiento: {0} (opciones: none | low | medium | high | auto)", "Intensité de réflexion : {0} (options : none | low | medium | high | auto)",
                "Глубина мышления: {0} (варианты: none | low | medium | high | auto)",
            ], &[("{0}", cur_label)]));
        }
        match arg.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => route.reasoning_effort = Some("none".into()),
            lvl @ ("low" | "medium" | "high") => route.reasoning_effort = Some(lvl.into()),
            "auto" | "automatic" | "default" => route.reasoning_effort = None,
            other => return self.push_error(self.locale.fmt([
                "Invalid thinking level '{0}'. Expected: none | low | medium | high | automatic", "无效的思考强度 '{0}'，可选：none | low | medium | high | auto",
                "無效的思考強度 '{0}'，可選：none | low | medium | high | auto", "無効な思考強度 '{0}'。指定可能：none | low | medium | high | auto",
                "잘못된 사고 강도 '{0}'. 사용 가능: none | low | medium | high | auto", "Ungültige Denktiefe '{0}'. Erwartet: none | low | medium | high | auto",
                "Nivel de razonamiento inválido '{0}'. Esperado: none | low | medium | high | auto", "Niveau de réflexion invalide '{0}'. Attendu : none | low | medium | high | auto",
                "Недопустимый уровень мышления '{0}'. Доступно: none | low | medium | high | auto",
            ], &[("{0}", other)])),
        }
        let eff_opt = route.reasoning_effort.clone();
        self.update_route(route);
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
            let codes: Vec<&str> = TuiLocale::ALL.iter().map(|l| l.code()).collect();
            self.push_error(format!("Unsupported language '{arg}'. Available: system | {}", codes.join(" | ")));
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

    fn cmd_allow(&mut self, rest: &str) {
        if rest.is_empty() {
            if self.interactive {
                let cur = self.permission_profile.as_canonical_str();
                let items = [
                    ("workspace_auto", "workspace_auto", "工作区自主 (workspace_auto)", "Auto-approve in-workspace edits & sandboxed commands", "自动放行工作区编辑与沙盒命令，高风险操作需确认"),
                    ("cautious", "cautious", "谨慎模式 (cautious)", "Ask before write/exec/network actions", "写文件/执行命令/联网操作前需确认"),
                    ("allow_all", "allow_all", "全部允许 (allow_all)", "Auto-approve workspace tools without prompts", "自动放行工作区工具调用（免确认）"),
                ].into_iter().map(|(val, l_en, l_zh, d_en, d_zh)| {
                    PickerItem::new(val, self.locale.t(l_en, l_zh), self.locale.t(d_en, d_zh), cur == val)
                }).collect();
                self.open_picker(PickerKind::Permission, self.locale.t("Select Permission Mode", "选择权限模式"), items);
                return;
            }
            let perm_label = self.locale.permission_label(self.permission_profile);
            return self.push_system(self.locale.fmt([
                "Active permission profile: {0} (use `/allow workspace_auto`, `/allow cautious`, or `/allow allow_all`)",
                "当前权限模式：{0}（可用 `/allow workspace_auto`、`/allow cautious` 或 `/allow allow_all` 切换）",
                "目前權限模式：{0}（可用 `/allow workspace_auto`、`/allow cautious` 或 `/allow allow_all` 切換）",
                "現在の権限モード：{0}（`/allow workspace_auto`、`/allow cautious`、`/allow allow_all` で切替）",
                "현재 권한 모드: {0} (`/allow workspace_auto`, `/allow cautious`, `/allow allow_all` 로 전환)",
                "Aktiver Berechtigungsmodus: {0} (`/allow workspace_auto`, `/allow cautious` oder `/allow allow_all`)",
                "Perfil de permisos activo: {0} (usa `/allow workspace_auto`, `/allow cautious` o `/allow allow_all`)",
                "Mode de permissions actif : {0} (`/allow workspace_auto`, `/allow cautious` ou `/allow allow_all`)",
                "Активный режим разрешений: {0} (`/allow workspace_auto`, `/allow cautious` или `/allow allow_all`)",
            ], &[("{0}", perm_label)]));
        }
        match PermissionProfile::parse_strict(rest) {
            Ok(next) => self.apply_permission_profile(next, true),
            Err(e) => self.push_error(e),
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
                let (plan, todos) = (load_session_plan(&self.store, &self.session_id), load_session_todos(&self.store, &self.session_id));
                let mut out = format!("{}: {}\n", self.locale.t("Plan Mode", "计划模式"),
                    if self.current_plan_mode() { self.locale.t("ON", "已开启") } else { self.locale.t("OFF", "已关闭") });
                if plan.is_null() {
                    out.push_str(self.locale.t("No proposed plan yet.", "暂无待审批计划。"));
                } else {
                    out.push_str(&format!("{} v{} [{}]: {}\n{}", self.locale.t("Plan", "计划"),
                        plan["revision"].as_u64().unwrap_or(1), plan["status"].as_str().unwrap_or("proposed"),
                        plan["title"].as_str().unwrap_or("Plan"), plan["content"].as_str().unwrap_or("")));
                }
                let items = nola_engine::planning::session_todo_items(&todos);
                if !items.is_empty() {
                    out.push_str(self.locale.t("\n\nTodos:", "\n\n待办清单："));
                    for t in items { out.push_str(&format!("\n  [{}] {}", t.status, t.title)); }
                }
                self.push_system(out);
            }
            "approve" => match crate::runtime_state::change_plan(&self.store, &self.session_id, nola_engine::planning::PlanChange::Approve).map_err(|(_, m)| m) {
                Ok(plan) => {
                    (self.base_policy.plan_mode, self.cached_plan_mode) = (false, false);
                    let (rev_s, title) = (plan["revision"].as_u64().unwrap_or(1).to_string(), plan["title"].as_str().unwrap_or("Plan"));
                    self.push_system(self.locale.fmt([
                        "Approved plan rev {0} ({1}) and exited Plan Mode.", "已批准计划 v{0}（{1}）并退出计划模式。", "已核准計畫 v{0}（{1}）並退出計畫模式。",
                        "計画 v{0}（{1}）を承認し、プランモードを終了しました。", "계획 v{0} ({1}) 승인됨 — 플랜 모드를 종료합니다.", "Plan v{0} ({1}) freigegeben und Planmodus beendet.",
                        "Plan v{0} ({1}) aprobado y Modo Plan cerrado.", "Plan v{0} ({1}) approuvé et Mode Plan quitté.", "План v{0} ({1}) утверждён, выход из режима плана.",
                    ], &[("{0}", &rev_s), ("{1}", title)]));
                }
                Err(e) => self.push_err_t("plan approve error", "批准计划失败", e),
            },
            other => self.push_error(self.locale.fmt([
                "Unknown /plan option '{0}'. Usage: /plan [on|off|show|approve]", "未知 /plan 参数 '{0}'。用法：/plan [on|off|show|approve]",
                "未知 /plan 參數 '{0}'。用法：/plan [on|off|show|approve]", "不明な /plan オプション '{0}'。使用法：/plan [on|off|show|approve]",
                "알 수 없는 /plan 옵션 '{0}'. 사용법: /plan [on|off|show|approve]", "Unbekannte /plan-Option '{0}'. Verwendung: /plan [on|off|show|approve]",
                "Opción /plan desconocida '{0}'. Uso: /plan [on|off|show|approve]", "Option /plan inconnue '{0}'. Usage : /plan [on|off|show|approve]",
                "Неизвестный параметр /plan '{0}'. Использование: /plan [on|off|show|approve]",
            ], &[("{0}", other)])),
        }
    }

    fn cmd_diff(&mut self, rest: &str) {
        let staged = match rest.trim() {
            "" => false,
            "--staged" | "--cached" => true,
            _ => return self.push_error(self.locale.t("Usage: /diff [--staged]", "用法：/diff [--staged]")),
        };
        let status_res = self.registry.execute("git", &self.ctx, json!({"action": "status"}));
        if status_res.is_error {
            let hint = self.locale.t("Open a Git working tree to view changes with /diff.", "请在 Git 工作目录中打开 Nola，再用 /diff 查看改动。");
            return self.push_error(format!("{}\n{hint}", extract_git_stdout(&status_res)));
        }
        let diff_res = self.registry.execute("git", &self.ctx, json!({"action": "diff", "staged": staged, "stat_only": true}));
        if diff_res.is_error { return self.push_error(extract_git_stdout(&diff_res)); }
        let (status_txt, diff_txt) = (extract_git_stdout(&status_res), extract_git_stdout(&diff_res));
        self.push_system(format!(
            "=== git status ===\n{}\n=== git diff --stat ===\n{}",
            if status_txt.trim().is_empty() { self.locale.t("(clean)\n", "（干净）\n") } else { &status_txt },
            if diff_txt.trim().is_empty() { self.locale.t("(no diff)", "（无差异）") } else { &diff_txt }
        ));
    }

    fn cmd_worktree(&mut self, rest: &str) {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        let sub = parts.first().copied().unwrap_or("list");
        let args = match sub {
            "list" => json!({"action": "worktree_list"}),
            "create" => {
                let Some(target) = parts.get(1) else { return self.push_error(self.locale.t("Usage: /worktree create <path> [branch]", "用法：/worktree create <路径> [分支]")); };
                match parts.get(2) {
                    Some(branch) => json!({"action": "worktree_create", "target": target, "branch": branch}),
                    None => json!({"action": "worktree_create", "target": target}),
                }
            }
            "remove" => {
                let Some(target) = parts.get(1) else { return self.push_error(self.locale.t("Usage: /worktree remove <path>", "用法：/worktree remove <路径>")); };
                json!({"action": "worktree_remove", "target": target})
            }
            "integrate" => {
                let Some(target) = parts.get(1) else { return self.push_error(self.locale.t("Usage: /worktree integrate <path> [merge|cherry_pick]", "用法：/worktree integrate <路径> [merge|cherry_pick]")); };
                json!({"action": "worktree_integrate", "target": target, "strategy": parts.get(2).copied().unwrap_or("merge")})
            }
            other => return self.push_error(self.locale.fmt([
                "Unknown /worktree action '{0}'. Usage: /worktree [list|create|remove|integrate]", "未知 /worktree 操作 '{0}'。用法：/worktree [list|create|remove|integrate]",
                "未知 /worktree 操作 '{0}'。用法：/worktree [list|create|remove|integrate]", "不明な /worktree 操作 '{0}'。使用法：/worktree [list|create|remove|integrate]",
                "알 수 없는 /worktree 작업 '{0}'. 사용법: /worktree [list|create|remove|integrate]", "Unbekannte /worktree-Aktion '{0}'. Verwendung: /worktree [list|create|remove|integrate]",
                "Acción /worktree desconocida '{0}'. Uso: /worktree [list|create|remove|integrate]", "Action /worktree inconnue '{0}'. Usage : /worktree [list|create|remove|integrate]",
                "Неизвестное действие /worktree '{0}'. Использование: /worktree [list|create|remove|integrate]",
            ], &[("{0}", other)])),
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
                "Субагент '{0}' не найден. Введите `/tasks` для списка.",
            ], &[("{0}", target)]));
        }
    }

    fn cmd_delegate(&mut self, rest: &str) {
        let (raw_role, prompt) = split_subcmd(rest);
        let raw_role = raw_role.trim_start_matches('@');
        if raw_role.is_empty() || prompt.is_empty() {
            return self.push_error(self.locale.t("Usage: /delegate <@expert_or_role> <task prompt>", "用法：/delegate <@专家或角色名> <委派任务内容>"));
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

    fn cmd_experts(&mut self, rest: &str) {
        if rest.trim().is_empty() && self.interactive { self.open_expert_picker(); } else { self.cmd_agent(rest); }
    }

    fn open_expert_picker(&mut self) {
        let mut items = vec![PickerItem::new(
            "clear", self.locale.t("Default Assistant (Nola)", "默认主助手（Nola）"),
            self.locale.t("Clear active expert persona", "恢复默认主会话助手"), self.active_expert.is_none(),
        )];
        if let Ok(peers) = self.callable_experts() {
            for p in peers {
                let tools_note = if p.allowed_tools.is_empty() { self.locale.t("all tools", "全部工具").to_string() }
                    else { self.locale.format_tools_count(p.allowed_tools.len()) };
                items.push(PickerItem::new(
                    p.id.clone(), format!("@{}", p.name), format!("{} · {tools_note}", p.role),
                    self.active_expert.as_ref().is_some_and(|a| a.id == p.id),
                ));
            }
        }
        for tpl in built_in_role_templates() {
            let id = tpl["id"].as_str().unwrap_or("");
            if id.is_empty() || items.iter().any(|it| it.value == format!("builtin-{id}")) { continue; }
            items.push(PickerItem::new(
                id, format!("@{id} ({})", tpl["name"].as_str().unwrap_or(id)),
                tpl["description"].as_str().unwrap_or(""),
                self.active_expert.as_ref().is_some_and(|a| a.role.eq_ignore_ascii_case(id)),
            ));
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
        match sub.to_ascii_lowercase().as_str() {
            "" | "list" => {}
            "read" | "wait" | "stop" if arg.is_empty() => return self.push_error(format!("Usage: /tasks {sub} <task_id>")),
            "read" => return match self.find_task_snapshot(arg) {
                Some(snap) => self.push_system(self.format_task_detail(&snap, true)),
                None => self.push_error(self.locale.fmt([
                    "Task '{0}' not found. Run `/tasks` to list tasks.", "未找到任务 '{0}'，输入 `/tasks` 查看当前列表。",
                    "找不到任務 '{0}'，輸入 `/tasks` 查看目前列表。", "タスク '{0}' が見つかりません。`/tasks` で一覧を確認してください。",
                    "작업 '{0}'을(를) 찾을 수 없습니다. `/tasks` 로 목록을 확인하세요.", "Aufgabe '{0}' nicht gefunden. `/tasks` zeigt alle Aufgaben.",
                    "Tarea '{0}' no encontrada. Usa `/tasks` para ver la lista.", "Tâche '{0}' introuvable. Utilisez `/tasks` pour la liste.",
                    "Задача '{0}' не найдена. Введите `/tasks` для списка.",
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
                        "Tâche shell {0} arrêtée.", "Фоновая задача {0} остановлена.",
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
                        "Субагент {0} остановлен (статус={1}, шагов={2})",
                    ],
                    &[("{0}", &snap.task_id), ("{1}", st), ("{2}", &steps_s)],
                ));
            }
            Err(e) => self.push_err_t("stop error", "停止任务失败", e),
        }
    }

    fn cmd_goal(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        let goal_not_found = |locale: TuiLocale, id: &str| locale.fmt(
            ["Goal '{0}' not found.", "未找到目标 '{0}'。", "找不到目標 '{0}'。", "目標 '{0}' が見つかりません。",
             "목표 '{0}'을(를) 찾을 수 없습니다.", "Ziel '{0}' nicht gefunden.", "Objetivo '{0}' no encontrado.",
             "Objectif '{0}' introuvable.", "Цель '{0}' не найдена."], &[("{0}", id)],
        );
        match sub {
            "" | "list" => match self.suite.list_records::<ExtendedGoalRecord>("goal") {
                Ok(list) if !list.is_empty() => self.push_system(list.into_iter().map(|g| {
                    let needs = g.needs_user_question.as_deref().map(|q| format!(" [NEEDS_USER: {q}]")).unwrap_or_default();
                    format!("  {} [{:?}] {} — {}{needs}", g.id, g.status, g.title, g.objective)
                }).collect::<Vec<_>>().join("\n")),
                Ok(_) => self.push_system(self.locale.t("No goals found. Create one with `/goal create <title> | <objective>`.", "暂无自主目标，可用 `/goal create <标题> | <目标>` 创建。")),
                Err(e) => self.push_err_t("goal list error", "获取目标列表失败", e),
            },
            "create" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /goal create <title> | <objective>", "用法：/goal create <标题> | <目标>")); }
                let (title, objective) = body.split_once('|').map_or((body, body), |(t, o)| (t.trim(), o.trim()));
                if title.is_empty() || objective.is_empty() {
                    return self.push_error(self.locale.t("Goal title and objective must not be empty.", "目标标题和内容不能为空。"));
                }
                let ts = now_ms();
                let rec = ExtendedGoalRecord {
                    id: new_id(), title: title.into(), objective: objective.into(), workspace_root: self.workspace.display().to_string(),
                    status: GoalStatus::Pending, progress_notes: Vec::new(), created_at_ms: ts, updated_at_ms: ts,
                    lease_until_ms: None, retry_count: 0, next_retry_at_ms: None, needs_user_question: None,
                    acceptance_criteria: Vec::new(), accepted: false,
                };
                match self.suite.upsert_record("goal", &rec.id, &rec) {
                    Ok(()) => self.push_system(self.locale.fmt(
                        ["Created goal {0} — {1}", "已创建目标 {0} — {1}", "已建立目標 {0} — {1}", "目標を作成しました {0} — {1}",
                         "목표 생성됨 {0} — {1}", "Ziel erstellt {0} — {1}", "Objetivo creado {0} — {1}", "Objectif créé {0} — {1}", "Создана цель {0} — {1}"],
                        &[("{0}", &rec.id), ("{1}", &rec.title)],
                    )),
                    Err(e) => self.push_err_t("goal create error", "创建目标失败", e),
                }
            }
            "status" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /goal status <goal-id>", "用法：/goal status <目标ID>")); }
                match self.suite.get_record::<ExtendedGoalRecord>("goal", body) {
                    Ok(Some(g)) => {
                        let notes = if g.progress_notes.is_empty() { self.locale.t("(none)", "（无）").into() } else { g.progress_notes.join("\n  - ") };
                        let (st, rt, ac) = (format!("{:?}", g.status), g.retry_count.to_string(), g.accepted.to_string());
                        self.push_system(self.locale.fmt(
                            ["Goal {0} [{1}]\nTitle: {2}\nObjective: {3}\nRetries: {4}\nAccepted: {5}\nNotes:\n  - {6}",
                             "目标 {0} [{1}]\n标题：{2}\n目标内容：{3}\n重试次数：{4}\n已验收：{5}\n记录：\n  - {6}",
                             "目標 {0} [{1}]\n標題：{2}\n目標內容：{3}\n重試次數：{4}\n已驗收：{5}\n記錄：\n  - {6}",
                             "目標 {0} [{1}]\nタイトル：{2}\n目的：{3}\nリトライ：{4}\n承認済み：{5}\nメモ：\n  - {6}",
                             "목표 {0} [{1}]\n제목: {2}\n목표 내용: {3}\n재시도: {4}\n승인됨: {5}\n메모:\n  - {6}",
                             "Ziel {0} [{1}]\nTitel: {2}\nZielsetzung: {3}\nWiederholungen: {4}\nAkzeptiert: {5}\nNotizen:\n  - {6}",
                             "Objetivo {0} [{1}]\nTítulo: {2}\nObjetivo: {3}\nReintentos: {4}\nAceptado: {5}\nNotas:\n  - {6}",
                             "Objectif {0} [{1}]\nTitre : {2}\nObjectif : {3}\nEssais : {4}\nAccepté : {5}\nNotes :\n  - {6}",
                             "Цель {0} [{1}]\nНазвание: {2}\nОписание: {3}\nПовторы: {4}\nПринято: {5}\nЗаметки:\n  - {6}"],
                            &[("{0}", &g.id), ("{1}", &st), ("{2}", &g.title), ("{3}", &g.objective), ("{4}", &rt), ("{5}", &ac), ("{6}", &notes)],
                        ));
                    }
                    Ok(None) => self.push_error(goal_not_found(self.locale, body)),
                    Err(e) => self.push_err_t("goal status error", "获取目标状态失败", e),
                }
            }
            "pause" | "cancel" => {
                let is_pause = sub == "pause";
                if body.is_empty() { return self.push_error(format!("{}: /goal {sub} <goal-id>", self.locale.t("Usage", "用法"))); }
                let (err_en, err_zh) = if is_pause { ("goal pause error", "暂停目标失败") } else { ("goal cancel error", "取消目标失败") };
                match self.suite.get_record::<ExtendedGoalRecord>("goal", body) {
                    Ok(Some(mut g)) => {
                        g.status = if is_pause { GoalStatus::Paused } else { GoalStatus::Failed };
                        g.lease_until_ms = None;
                        if !is_pause { g.progress_notes.push("[cancelled by user in TUI]".into()); }
                        g.updated_at_ms = now_ms();
                        match self.suite.upsert_record("goal", &g.id, &g) {
                            Ok(()) => self.push_system(self.locale.fmt(if is_pause {
                                ["Paused goal {0}", "已暂停目标 {0}", "已暫停目標 {0}", "目標 {0} を一時停止しました", "목표 {0} 일시 중지됨", "Ziel {0} pausiert", "Objetivo {0} pausado", "Objectif {0} mis en pause", "Цель {0} приостановлена"]
                            } else {
                                ["Cancelled goal {0}", "已取消目标 {0}", "已取消目標 {0}", "目標 {0} をキャンセルしました", "목표 {0} 취소됨", "Ziel {0} abgebrochen", "Objetivo {0} cancelado", "Objectif {0} annulé", "Цель {0} отменена"]
                            }, &[("{0}", &g.id)])),
                            Err(e) => self.push_err_t(err_en, err_zh, e),
                        }
                    }
                    Ok(None) => self.push_error(goal_not_found(self.locale, body)),
                    Err(e) => self.push_err_t(err_en, err_zh, e),
                }
            }
            "run" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /goal run <goal-id>", "用法：/goal run <目标ID>")); }
                let Some(route) = self.route_for_send() else { return };
                let (suite, caller, policy) = (Arc::clone(&self.suite), Arc::clone(&self.raw_caller), self.base_policy.clone());
                let (goal_id, max_steps, cancel, locale) = (body.to_string(), self.cfg.max_iterations.unwrap_or(24), Arc::new(AtomicBool::new(false)), self.locale);
                if self.interactive {
                    let tx = self.worker_tx.clone();
                    self.push_system(locale.fmt(
                        ["Started autonomous goal {0} in background...", "已在后台启动自主目标 {0}...", "已在背景啟動自主目標 {0}...",
                         "自律目標 {0} をバックグラウンドで開始しました...", "자율 목표 {0}을(를) 백그라운드에서 시작했습니다...",
                         "Autonomes Ziel {0} im Hintergrund gestartet...", "Objetivo autónomo {0} iniciado en segundo plano...",
                         "Objectif autonome {0} démarré en arrière-plan...", "Автономная цель {0} запущена в фоне..."],
                        &[("{0}", &goal_id)],
                    ));
                    thread::spawn(move || {
                        let msg = match GoalWorker::execute_goal_ext(&suite, caller, route, policy, &goal_id, max_steps, cancel) {
                            Ok(g) => WorkerMsg::Notice {
                                is_error: false,
                                text: locale.fmt(
                                    ["Goal {0} finished with status {1}", "目标 {0} 执行结束，状态：{1}", "目標 {0} 執行結束，狀態：{1}",
                                     "目標 {0} が完了しました（状態：{1}）", "목표 {0} 완료됨 (상태: {1})", "Ziel {0} abgeschlossen (Status: {1})",
                                     "Objetivo {0} finalizado con estado {1}", "Objectif {0} terminé (statut : {1})", "Цель {0} завершена со статусом {1}"],
                                    &[("{0}", &g.id), ("{1}", &format!("{:?}", g.status))],
                                ),
                            },
                            Err(e) => WorkerMsg::Notice {
                                is_error: true,
                                text: locale.fmt(
                                    ["Goal {0} error: {1}", "目标 {0} 执行出错：{1}", "目標 {0} 執行出錯：{1}",
                                     "目標 {0} エラー：{1}", "목표 {0} 오류: {1}", "Ziel {0} Fehler: {1}",
                                     "Error del objetivo {0}: {1}", "Erreur de l'objectif {0} : {1}", "Ошибка цели {0}: {1}"],
                                    &[("{0}", &goal_id), ("{1}", &e.to_string())],
                                ),
                            },
                        };
                        let _ = tx.send(msg);
                    });
                } else {
                    match GoalWorker::execute_goal_ext(&suite, caller, route, policy, &goal_id, max_steps, cancel) {
                        Ok(g) => self.push_system(locale.fmt(
                            ["Goal {0} status: {1}", "目标 {0} 状态：{1}", "目標 {0} 狀態：{1}", "目標 {0} の状態：{1}",
                             "목표 {0} 상태: {1}", "Ziel {0} Status: {1}", "Estado del objetivo {0}: {1}", "Statut de l'objectif {0} : {1}", "Статус цели {0}: {1}"],
                            &[("{0}", &g.id), ("{1}", &format!("{:?}", g.status))],
                        )),
                        Err(e) => self.push_err_t("goal run error", "执行目标失败", e),
                    }
                }
            }
            _ => self.push_error(self.locale.t(
                "Usage: /goal [list|create <title> | <objective>|run <id>|pause <id>|cancel <id>|status <id>]",
                "用法：/goal [list|create <标题> | <目标>|run <id>|pause <id>|cancel <id>|status <id>]",
            )),
        }
    }

    fn cmd_sources(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        match sub {
            "" | "list" => match self.suite.list_records::<Value>("data_source") {
                Ok(raw_list) => {
                    let lines: Vec<String> = raw_list.into_iter()
                        .filter(|v| v.get("deleted_at_ms").is_none_or(Value::is_null))
                        .map(|ds| {
                            let id = ds.str_or(&["id"], "");
                            let loc = ds.pointer("/configuration/location").or_else(|| ds.get("location")).and_then(Value::as_str).unwrap_or("");
                            format!("  {id}  [{}]  {}  -> {loc} (chunks={})", ds.str_or(&["kind"], "unknown"), ds.str_any(&["name"]).unwrap_or(id), ds.pointer("/metadata/indexed_chunks").and_then(Value::as_u64).unwrap_or(0))
                        }).collect();
                    if lines.is_empty() {
                        self.push_system(self.locale.t("No data sources registered. Use `/sources add <name> <dir|file> <path>`.", "暂未注册数据源，可用 `/sources add <名称> <dir|file> <路径>` 添加。"));
                    } else { self.push_system(lines.join("\n")); }
                }
                Err(e) => self.push_err_t("sources list error", "获取数据源列表失败", e),
            },
            "enable" | "disable" => {
                if body.is_empty() { return self.push_error("/sources enable|disable <source-id>"); }
                match crate::set_conversation_source(&self.store, &self.suite, &self.session_id, body, sub == "enable") {
                    Ok(()) => self.push_system(format!("✓ {sub} {body}")),
                    Err((_, message)) => self.push_error(message),
                }
            }
            "add" => {
                let toks: Vec<&str> = body.splitn(3, char::is_whitespace).collect();
                if toks.len() < 3 {
                    return self.push_error(self.locale.t("Usage: /sources add <name> <dir|file|url> <location>", "用法：/sources add <名称> <dir|file|url> <位置>"));
                }
                let (id, name, kind, location, ts) = (new_id(), toks[0].trim(), toks[1].trim(), toks[2].trim(), now_ms());
                let (connector_id, location_kind) = match kind.to_ascii_lowercase().as_str() {
                    "dir" | "folder" | "localfolder" | "local_folder" => ("local_folder", "local_path"),
                    "file" | "localfile" | "local_file" => ("local_file", "local_path"),
                    _ => ("generic", "http_url"),
                };
                let rec = json!({
                    "id": id, "name": name, "kind": kind, "location": location,
                    "configuration": {"connector_id": connector_id, "location_kind": location_kind, "location": location, "parameters": {}, "secret_references": []},
                    "access_policy": "read_only", "default_enabled": true, "lifecycle": "ready", "revision": 1,
                    "metadata": {}, "usage_count": 0, "created_at_ms": ts, "updated_at_ms": ts, "deleted_at_ms": Value::Null
                });
                match self.suite.upsert_record("data_source", &id, &rec) {
                    Ok(()) => self.push_system(self.locale.fmt(
                        ["Added data source {0} ({1} -> {2}). Run `/sources index {0}` to index.", "已添加数据源 {0}（{1} -> {2}）。运行 `/sources index {0}` 建立索引。",
                         "已新增資料來源 {0}（{1} -> {2}）。執行 `/sources index {0}` 建立索引。", "データソース {0} を追加しました（{1} -> {2}）。`/sources index {0}` でインデックス化できます。",
                         "데이터 소스 {0} 추가됨 ({1} -> {2}). `/sources index {0}` 로 인덱싱하세요.", "Datenquelle {0} hinzugefügt ({1} -> {2}). `/sources index {0}` zum Indexieren.",
                         "Fuente de datos {0} añadida ({1} -> {2}). Usa `/sources index {0}` para indexar.", "Source de données {0} ajoutée ({1} -> {2}). Lancez `/sources index {0}`.",
                         "Добавлен источник данных {0} ({1} -> {2}). Запустите `/sources index {0}`."],
                        &[("{0}", &id), ("{1}", name), ("{2}", location)],
                    )),
                    Err(e) => self.push_err_t("sources add error", "添加数据源失败", e),
                }
            }
            "index" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /sources index <source-id>", "用法：/sources index <数据源ID>")); }
                match index_data_source(&self.store, body) {
                    Ok(chunks) => self.push_system(self.locale.fmt(
                        ["Indexed data source {0}: {1} chunk(s).", "已索引数据源 {0}：共 {1} 个片段。", "已索引資料來源 {0}：共 {1} 個片段。",
                         "データソース {0} をインデックス化しました：{1} チャンク。", "데이터 소스 {0} 인덱싱 완료: {1}개 청크.", "Datenquelle {0} indexiert: {1} Abschnitt(e).",
                         "Fuente de datos {0} indexada: {1} fragmento(s).", "Source de données {0} indexée : {1} fragment(s).", "Источник {0} проиндексирован: {1} фрагм."],
                        &[("{0}", body), ("{1}", &chunks.to_string())],
                    )),
                    Err(e) => self.push_err_t("sources index error", "索引数据源失败", e),
                }
            }
            "search" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /sources search <query>", "用法：/sources search <关键词>")); }
                match self.store.search_doc_chunks(None, body, 8) {
                    Ok(hits) if !hits.is_empty() => self.push_system(hits.into_iter().map(|h| {
                        format!("  [{}#{}] {}: {}", h.source_id, h.chunk_index, h.path, h.content.replace('\n', " ").chars().take(160).collect::<String>())
                    }).collect::<Vec<_>>().join("\n")),
                    Ok(_) => self.push_system(self.locale.fmt(
                        ["No document chunks matched '{0}'.", "未找到匹配 '{0}' 的文档片段。", "找不到符合 '{0}' 的文件片段。", "'{0}' に一致するドキュメントが見つかりません。",
                         "'{0}'와(과) 일치하는 문서 청크가 없습니다.", "Keine Dokumentabschnitte für '{0}' gefunden.", "No se encontraron fragmentos para '{0}'.",
                         "Aucun fragment de document ne correspond à '{0}'.", "Фрагменты документов по запросу '{0}' не найдены."],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_err_t("sources search error", "检索数据源失败", e),
                }
            }
            _ => self.push_error(self.locale.t(
                "Usage: /sources [list|add <name> <kind> <location>|index <id>|search <query>]",
                "用法：/sources [list|add <名称> <类型> <位置>|index <id>|search <关键词>]",
            )),
        }
    }

    fn cmd_mcp(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        match sub {
            "" | "list" => match effective_mcp_servers(&self.store, &self.workspace) {
                Ok(servers) if !servers.is_empty() => self.push_system(servers.into_iter().map(|s| {
                    format!("  [{}] {} ({:?}) — {} ({})", if s.enabled { "on" } else { "off" }, s.id, s.transport, s.name, s.url.or(s.command).unwrap_or_else(|| "-".into()))
                }).collect::<Vec<_>>().join("\n")),
                Ok(_) => self.push_system(self.locale.t("No MCP servers configured.", "暂未配置 MCP 服务。")),
                Err(e) => self.push_err_t("mcp list error", "获取 MCP 列表失败", e),
            },
            "tools" => {
                let prefix = if body.is_empty() { "mcp__".into() } else { format!("mcp__{body}__") };
                let matched: Vec<String> = self.registry.all_specs().into_iter()
                    .filter(|s| s.schema.name.starts_with(&prefix))
                    .map(|s| format!("  {} — {}", s.schema.name, s.schema.description)).collect();
                self.push_system(if matched.is_empty() { self.locale.t("No discovered MCP tools matched.", "未匹配到已发现的 MCP 工具。").into() } else { matched.join("\n") });
            }
            "auth" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /mcp auth <server-id>", "用法：/mcp auth <服务ID>")); }
                let servers = match effective_mcp_servers(&self.store, &self.workspace) {
                    Ok(s) => s,
                    Err(e) => return self.push_err_t("mcp auth error", "MCP 授权失败", e),
                };
                let Some(srv) = servers.into_iter().find(|s| s.id == body) else {
                    return self.push_error(self.locale.fmt(
                        ["MCP server '{0}' not found.", "未找到 MCP 服务 '{0}'。", "找不到 MCP 服務 '{0}'。", "MCP サーバー '{0}' が見つかりません。",
                         "MCP 서버 '{0}'을(를) 찾을 수 없습니다.", "MCP-Server '{0}' nicht gefunden.", "Servidor MCP '{0}' no encontrado.",
                         "Serveur MCP '{0}' introuvable.", "Сервер MCP '{0}' не найден."], &[("{0}", body)],
                    ));
                };
                let Some(url) = srv.url.clone() else {
                    return self.push_error(self.locale.fmt(
                        ["MCP server '{0}' has no HTTP/SSE URL for OAuth.", "MCP 服务 '{0}' 未配置用于 OAuth 的 HTTP/SSE 地址。",
                         "MCP 服務 '{0}' 未設定用於 OAuth 的 HTTP/SSE 位址。", "MCP サーバー '{0}' に OAuth 用の HTTP/SSE URL がありません。",
                         "MCP 서버 '{0}'에 OAuth용 HTTP/SSE URL이 없습니다.", "MCP-Server '{0}' hat keine HTTP/SSE-URL für OAuth.",
                         "El servidor MCP '{0}' no tiene URL HTTP/SSE para OAuth.", "Le serveur MCP '{0}' n'a pas d'URL HTTP/SSE pour OAuth.",
                         "У сервера MCP '{0}' нет HTTP/SSE URL для OAuth."], &[("{0}", body)],
                    ));
                };
                let vault = match Vault::open(default_vault_path(&self.db_path)) {
                    Ok(v) => Arc::new(v),
                    Err(e) => return self.push_err_t("failed to open vault", "打开凭据库失败", e),
                };
                let locale = self.locale;
                let fmt_auth_url = move |sid: &str, auth_url: &str| locale.fmt(
                    ["Open this URL to authorize MCP '{0}':\n{1}", "请打开以下链接以授权 MCP '{0}'：\n{1}", "請開啟以下連結以授權 MCP '{0}'：\n{1}",
                     "MCP '{0}' を認可するため次の URL を開いてください：\n{1}", "MCP '{0}' 인증을 위해 다음 URL을 여세요:\n{1}",
                     "Öffne diese URL zur Autorisierung von MCP '{0}':\n{1}", "Abre esta URL para autorizar MCP '{0}':\n{1}",
                     "Ouvrez cette URL pour autoriser MCP '{0}' :\n{1}", "Откройте эту ссылку для авторизации MCP '{0}':\n{1}"],
                    &[("{0}", sid), ("{1}", auth_url)],
                );
                let fmt_ok = move |sid: &str| locale.fmt(
                    ["MCP OAuth succeeded for '{0}' and saved tokens to Vault.", "MCP '{0}' OAuth 授权成功，令牌已保存至凭据库。",
                     "MCP '{0}' OAuth 授權成功，權杖已儲存至金庫。", "MCP '{0}' の OAuth 認証に成功し、トークンを保存しました。",
                     "MCP '{0}' OAuth 인증 성공, 토큰이 저장되었습니다.", "MCP-OAuth für '{0}' erfolgreich; Token im Vault gespeichert.",
                     "MCP OAuth completado para '{0}'; tokens guardados.", "OAuth MCP réussi pour '{0}' ; jetons enregistrés.",
                     "MCP OAuth для '{0}' выполнен; токены сохранены."], &[("{0}", sid)],
                );
                if self.interactive {
                    let (tx, sid, client_id, scopes) = (self.worker_tx.clone(), srv.id, srv.oauth_client_id, srv.oauth_scopes);
                    self.push_system(locale.fmt(
                        ["Starting MCP OAuth 2.1 flow for '{0}'...", "正在为 '{0}' 启动 MCP OAuth 2.1 授权流程...", "正在為 '{0}' 啟動 MCP OAuth 2.1 授權流程...",
                         "'{0}' の MCP OAuth 2.1 フローを開始しています...", "'{0}'의 MCP OAuth 2.1 흐름을 시작하는 중...",
                         "Starte MCP-OAuth-2.1-Flow für '{0}'...", "Iniciando flujo MCP OAuth 2.1 para '{0}'...",
                         "Démarrage du flux MCP OAuth 2.1 pour '{0}'...", "Запуск потока MCP OAuth 2.1 для '{0}'..."], &[("{0}", &sid)],
                    ));
                    thread::spawn(move || {
                        let (tx_url, sid_url) = (tx.clone(), sid.clone());
                        let res = run_interactive_oauth_flow_with_options(
                            &sid, &url, vault, client_id.as_deref(), &scopes, DEFAULT_OAUTH_CALLBACK_TIMEOUT,
                            move |auth_url| { let _ = tx_url.send(WorkerMsg::Notice { is_error: false, text: fmt_auth_url(&sid_url, auth_url) }); },
                        );
                        let notice = match res {
                            Ok(_) => WorkerMsg::Notice { is_error: false, text: fmt_ok(&sid) },
                            Err(e) => WorkerMsg::Notice {
                                is_error: true,
                                text: locale.fmt(
                                    ["MCP OAuth failed for '{0}': {1}", "MCP '{0}' OAuth 授权失败：{1}", "MCP '{0}' OAuth 授權失敗：{1}",
                                     "MCP '{0}' の OAuth 認証に失敗：{1}", "MCP '{0}' OAuth 인증 실패: {1}", "MCP-OAuth für '{0}' fehlgeschlagen: {1}",
                                     "Error de MCP OAuth para '{0}': {1}", "Échec OAuth MCP pour '{0}' : {1}", "Ошибка MCP OAuth для '{0}': {1}"],
                                    &[("{0}", &sid), ("{1}", &e.to_string())],
                                ),
                            },
                        };
                        let _ = tx.send(notice);
                    });
                } else {
                    match run_interactive_oauth_flow_with_options(
                        &srv.id, &url, vault, srv.oauth_client_id.as_deref(), &srv.oauth_scopes, DEFAULT_OAUTH_CALLBACK_TIMEOUT,
                        |auth_url| println!("{}", fmt_auth_url(&srv.id, auth_url)),
                    ) {
                        Ok(_) => self.push_system(fmt_ok(&srv.id)),
                        Err(e) => self.push_err_t("MCP OAuth failed", "MCP OAuth 授权失败", e),
                    }
                }
            }
            _ => self.push_error(self.locale.t("Usage: /mcp [list|tools [server-id]|auth <server-id>]", "用法：/mcp [list|tools [服务ID]|auth <服务ID>]")),
        }
    }

    fn cmd_memory(&mut self, rest: &str) {
        let (sub, body) = split_subcmd(rest);
        match sub {
            "" | "list" => match search_memory_v2(&self.store, "", &MemorySearchFilter::default(), 15) {
                Ok(items) if !items.is_empty() => self.push_system(items.into_iter().map(|r| {
                    format!("  [{}|{}|{}] {}: {}", r.kind.as_str(), r.owner.as_str(), r.scope.as_string(), r.item.title, r.item.content.chars().take(120).collect::<String>())
                }).collect::<Vec<_>>().join("\n")),
                Ok(_) => self.push_system(self.locale.t("No memories saved yet.", "暂无已保存的记忆。")),
                Err(e) => self.push_err_t("memory list error", "读取记忆失败", e),
            },
            "search" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /memory search <query>", "用法：/memory search <关键词>")); }
                match search_memory_v2(&self.store, body, &MemorySearchFilter::default(), 10) {
                    Ok(items) if !items.is_empty() => self.push_system(items.into_iter().map(|r| {
                        format!("  [{}] {}: {}", r.kind.as_str(), r.item.title, r.item.content.chars().take(160).collect::<String>())
                    }).collect::<Vec<_>>().join("\n")),
                    Ok(_) => self.push_system(self.locale.fmt(
                        ["No memory records matched '{0}'.", "未找到匹配 '{0}' 的记忆记录。", "找不到符合 '{0}' 的記憶記錄。", "'{0}' に一致するメモリ記録がありません。",
                         "'{0}'와(과) 일치하는 메모리 기록이 없습니다.", "Keine Speichereinträge für '{0}' gefunden.", "No hay registros de memoria para '{0}'.",
                         "Aucun souvenir ne correspond à '{0}'.", "Записи памяти по запросу '{0}' не найдены."], &[("{0}", body)],
                    )),
                    Err(e) => self.push_err_t("memory search error", "检索记忆失败", e),
                }
            }
            "save" => {
                if body.is_empty() { return self.push_error(self.locale.t("Usage: /memory save <title> | <content>", "用法：/memory save <标题> | <内容>")); }
                let (title, content) = body.split_once('|').map_or_else(
                    || (body.chars().take(48).collect::<String>(), body.to_string()),
                    |(t, c)| (t.trim().to_string(), c.trim().to_string()),
                );
                let ts = now_ms();
                let item = MemoryItem { id: new_id(), namespace: "tui".into(), title, content, tags: vec!["tui".into()], created_at_ms: ts, updated_at_ms: ts };
                let meta = MemoryMetadata {
                    owner: MemoryOwner::User, scope: MemoryScope::Workspace(self.workspace.display().to_string()),
                    kind: MemoryKind::Fact, confidence: 0.95, importance: 0.75, sensitivity: MemorySensitivity::Normal,
                    provenance: MemoryProvenance { source: "tui_manual".into(), session_id: Some(self.session_id.clone()), turn_id: None, supersedes: Vec::new() },
                    ..Default::default()
                };
                match save_memory_v2(&self.store, item, meta) {
                    Ok(saved) => self.push_system(format!("{} {} ({})", self.locale.t("Saved Memory v2 record", "已保存记忆"), saved.item.id, saved.item.title)),
                    Err(e) => self.push_err_t("memory save error", "保存记忆失败", e),
                }
            }
            _ => self.push_error(self.locale.t("Usage: /memory [list|search <query>|save <title> | <content>]", "用法：/memory [list|search <关键词>|save <标题> | <内容>]")),
        }
    }

    fn cmd_agent(&mut self, rest: &str) {
        let arg = rest.trim().trim_start_matches('@');
        if arg.is_empty() {
            if self.interactive { return self.open_expert_picker(); }
            let mut lines = vec![match &self.active_expert {
                Some(active) => format!("{}: @{} ({})", self.locale.t("Active expert", "当前专家"), active.name, active.role),
                None => self.locale.t("Active expert: (default assistant)", "当前专家：（默认主助手）").to_string(),
            }, self.locale.t("Built-in roles:", "内置角色：").to_string()];
            lines.extend(built_in_role_templates().into_iter().map(|t| format!("  @{} — {}", t["id"].as_str().unwrap_or(""), t["description"].as_str().unwrap_or(""))));
            if let Ok(peers) = self.callable_experts() {
                if !peers.is_empty() {
                    lines.push(self.locale.t("Custom ExpertPeers:", "自定义专家：").to_string());
                    lines.extend(peers.into_iter().map(|p| format!("  @{} ({})", p.name, p.role)));
                }
            }
            return self.push_system(lines.join("\n"));
        }
        if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
            self.active_expert = None;
            return self.push_system(self.locale.t("Cleared active expert role (back to default assistant).", "已清除专家角色，恢复默认主助手。"));
        }
        match self.resolve_expert(arg) {
            Ok(Some(p)) => {
                self.push_system(format!("{} @{} ({})", self.locale.t("Selected expert", "已选择专家"), p.name, p.role));
                self.active_expert = Some(ActiveExpert { id: p.id, name: p.name, role: p.role });
            }
            Err(error) => self.push_error(error),
            Ok(None) => self.push_error(self.locale.fmt(
                ["Expert '{0}' not found. Run `/experts` to list available experts.", "未找到专家 '{0}'，输入 `/experts` 查看可用列表。",
                 "找不到專家 '{0}'，輸入 `/experts` 查看可用列表。", "エキスパート '{0}' が見つかりません。`/experts` で一覧を確認してください。",
                 "전문가 '{0}'을(를) 찾을 수 없습니다. `/experts` 로 목록을 확인하세요.", "Experte '{0}' nicht gefunden. `/experts` listet verfügbare Experten.",
                 "Experto '{0}' no encontrado. Usa `/experts` para ver los disponibles.", "Expert '{0}' introuvable. Utilisez `/experts` pour la liste.",
                 "Эксперт '{0}' не найден. Введите `/experts` для списка."], &[("{0}", arg)],
            )),
        }
    }

    fn cmd_guide(&mut self, rest: &str) {
        if rest.is_empty() {
            return self.push_error(self.locale.t("Usage: /guide <steering message>", "用法：/guide <实时引导内容>"));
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
            lines.push("Pending interactive questions:".to_string());
            for q in pending {
                lines.push(format!("  [{}] {}", q.id, q.question));
                lines.extend(q.options.iter().enumerate().map(|(i, opt)| format!("    {}. {opt}", i + 1)));
            }
        }
        if let Ok(goals) = self.suite.list_records::<ExtendedGoalRecord>("goal") {
            let goal_qs: Vec<_> = goals.into_iter().filter(|g| g.is_needs_user()).collect();
            if !goal_qs.is_empty() {
                lines.push("Goals awaiting user input:".to_string());
                lines.extend(goal_qs.into_iter().map(|g| format!("  [goal:{}] {}: {}", g.id, g.title, g.needs_user_question.as_deref().unwrap_or(""))));
            }
        }
        if lines.is_empty() {
            self.push_system(self.locale.t("No pending user questions.", "暂无待回答的提问。"));
        } else {
            self.push_system(lines.join("\n"));
        }
    }

    fn cmd_history(&mut self, rest: &str) {
        let limit = rest.parse::<usize>().unwrap_or(20).clamp(1, 100);
        match self.read_tail_events(&self.session_id, limit) {
            Ok(events) if !events.is_empty() => self.push_system(events.into_iter().map(|e| {
                let snippet: String = e.payload.str_or(&["final_text", "summary", "name"], "").replace('\n', " ").chars().take(100).collect();
                format!("  #{} [{}] {snippet}", e.seq, e.kind)
            }).collect::<Vec<_>>().join("\n")),
            Ok(_) => self.push_system(self.locale.t("No persisted events in current session yet.", "当前会话暂无已持久化事件。")),
            Err(e) => self.push_err_t("history error", "读取历史事件失败", e),
        }
    }

    fn cmd_status(&mut self) {
        let route = self.live_route.as_ref();
        let (undo_d, redo_d) = self.ctx.checkpoints.stack_depths(&self.workspace);
        let expert = self.active_expert.as_ref().map(|e| format!("@{} ({})", e.name, e.role))
            .unwrap_or_else(|| self.locale.t("default", "默认主助手").to_string());
        let usage_line = self.last_usage.as_ref().zip(route)
            .map(|(u, route)| self.locale.format_context_usage_line(route, u))
            .unwrap_or_else(|| self.locale.t("Context: n/a", "上下文：暂无数据").to_string());
        self.push_system(self.locale.format_status_overview(
            &self.session_id, route, self.permission_profile, self.current_plan_mode(),
            &expert, self.running, self.active_background_count(), undo_d, redo_d,
            self.pending_attachments.len(), &usage_line,
        ));
    }

    fn spawn_side_question_request(&self, ticket: String, question: String) {
        let (store, session, lang) = (self.store.clone(), self.session_id.clone(), self.locale);
        let tx = self.worker_tx.clone();
        thread::spawn(move || {
            let result = crate::continuity::side_question(&store, &session, &question, Some(lang.code()))
                .map_err(|error| lang.continuity_error(error));
            let _ = tx.send(WorkerMsg::SideReply { ticket, result });
        });
    }

    fn cmd_side_question(&mut self, rest: &str) {
        if self.route_for_send().is_none() { return; }
        let trimmed = rest.trim();
        if !self.interactive {
            if trimmed.is_empty() {
                println!("{}", sanitize_display_text(slash_command_description("/btw", self.locale)));
                return;
            }
            let out = crate::continuity::side_question(&self.store, &self.session_id, trimmed, Some(self.locale.code()))
                .unwrap_or_else(|error| self.locale.continuity_error(error));
            println!("{}", sanitize_display_text(&out));
            return;
        }
        if trimmed.is_empty() {
            self.active_modal = Some(ActiveModal::SideQuestion(SideQuestionModal::empty()));
            return;
        }
        let ticket = nola_types::new_id();
        self.active_modal = Some(ActiveModal::SideQuestion(SideQuestionModal::asking(ticket.clone(), trimmed.to_owned())));
        self.spawn_side_question_request(ticket, trimmed.to_owned());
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
                    "Файл уже существует. Выберите другое имя.",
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
                "Se eliminaron {0} adjunto(s) pendiente(s).", "{0} pièce(s) jointe(s) effacée(s).", "Очищено вложений: {0}.",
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
                        "Se pegaron {0} caracteres en el editor.", "{0} caractères collés dans la saisie.", "Вставлено {0} симв. в поле ввода.",
                    ], &[("{0}", &preview_s)]));
                } else {
                    self.pending_attachments.push(PendingAttachment {
                        display_name: format!("clipboard.txt ({preview_len} chars)"),
                        kind: AttachmentKind::Document {
                            filename: "clipboard.txt".to_string(),
                            text: text.chars().take(nola_tools::binary_docs::MAX_DOCUMENT_CHARS).collect(),
                        },
                    });
                    self.push_system(self.locale.fmt([
                        "Attached pasted clipboard text ({0} chars) to next prompt.", "已将剪贴板文本（{0} 字）作为下条消息附件。", "已將剪貼簿文字（{0} 字）作為下則訊息附件。",
                        "クリップボードのテキスト（{0} 文字）を次の送信に添付しました。", "클립보드 텍스트({0}자)를 다음 메시지에 첨부했습니다.", "Zwischenablage-Text ({0} Zeichen) an nächste Nachricht angehängt.",
                        "Texto del portapapeles ({0} car.) adjuntado al próximo mensaje.", "Texte du presse-papiers ({0} car.) joint au prochain message.", "Текст из буфера ({0} симв.) прикреплён к следующему сообщению.",
                    ], &[("{0}", &preview_s)]));
                }
            }
            Err(e) => self.push_err_t("paste error", "粘贴失败", e),
        }
    }

    fn cmd_list_rooms(&mut self) {
        match self.suite.list_records::<AgentRoom>("agent_room") {
            Ok(list) if !list.is_empty() => self.push_system(list.into_iter().map(|r| format!("  {} — {}", r.id, r.name)).collect::<Vec<_>>().join("\n")),
            Ok(_) => self.push_system(self.locale.t("No agent rooms found.", "暂无多智能体协作房间。")),
            Err(e) => self.push_err_t("room list error", "获取协作房间失败", e),
        }
    }

    fn cmd_room(&mut self, rest: &str) {
        if rest.is_empty() || rest == "list" {
            return self.cmd_list_rooms();
        }
        let usage = || self.locale.t("Usage: /room <room-id> [@recipient] <message>", "用法：/room <房间ID> [@接收者] <消息>");
        let mut parts = rest.splitn(2, char::is_whitespace);
        let (room_id, tail) = (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("").trim());
        if room_id.is_empty() || tail.is_empty() { return self.push_error(usage()); }
        let (recipient, message) = if let Some(after_at) = tail.strip_prefix('@') {
            let mut rparts = after_at.splitn(2, char::is_whitespace);
            let (rec, msg) = (rparts.next().unwrap_or("").trim(), rparts.next().unwrap_or("").trim());
            if rec.is_empty() || msg.is_empty() { return self.push_error(usage()); }
            (Some(rec), msg)
        } else {
            (None, tail)
        };
        let Some(route) = self.route_for_send() else { return };
        if self.interactive {
            let (suite, caller, policy, tx) = (Arc::clone(&self.suite), Arc::clone(&self.raw_caller), self.base_policy.clone(), self.worker_tx.clone());
            let (rid, msg, rec) = (room_id.to_string(), message.to_string(), recipient.map(ToString::to_string));
            self.push_system(format!("Sending message to room {room_id} in background..."));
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

    fn slash_menu_candidates(&self) -> Vec<&'static str> {
        if self.active_modal.is_some() || self.slash_menu_dismissed { return Vec::new(); }
        let buf = self.composer.buffer.as_str();
        if !buf.starts_with('/') || buf.starts_with("//") || buf.contains(char::is_whitespace) { return Vec::new(); }
        let lower = buf.to_ascii_lowercase();
        slash_commands().filter(|cmd| cmd.starts_with(&lower)).collect()
    }

    fn build_slash_menu_lines(&self, cols: usize, max_rows: usize) -> Vec<String> {
        let candidates = self.slash_menu_candidates();
        if candidates.is_empty() { return Vec::new(); }
        let (max_visible, total) = (max_rows.saturating_sub(3).clamp(1, 7), candidates.len());
        let selected = self.slash_menu_selected.min(total - 1);
        let scroll = selected.saturating_sub(max_visible.saturating_sub(1));
        let end = (scroll + max_visible).min(total);
        let box_w = modal_box_width(cols);
        let inner_w = box_w.saturating_sub(4);
        let cmd_col_w = if inner_w < 54 { 12usize } else { 15usize };
        let mut rows: Vec<String> = candidates[scroll..end].iter().enumerate().map(|(offset, cmd)| {
            let desc = slash_command_description(cmd, self.locale);
            let pad = cmd_col_w.saturating_sub(cmd.len()).max(1);
            let clipped = truncate_with_ellipsis(desc, inner_w.saturating_sub(2 + cmd.len() + pad));
            let label = format!("{cmd}{}", " ".repeat(pad));
            render_selectable_row(scroll + offset == selected, "\x1b[48;5;237m", "\x1b[36m› ", "  ", &label, &clipped, "\x1b[38;5;250m", "\x1b[2m", inner_w)
        }).collect();
        if total > max_visible { rows.push(format!("\x1b[2m  … {}-{end} / {total}\x1b[0m", scroll + 1)); }
        let hint = self.locale.t("↑↓ Select · Tab Complete · Enter Run · Esc Dismiss", "↑↓ 选择 · Tab 补全 · Enter 执行 · Esc 收起");
        render_rounded_box("\x1b[38;5;245m", &format!("{} ({total})", self.composer.buffer), &rows, Some(hint), box_w)
            .into_iter().map(|l| format!(" {l}")).collect()
    }

    fn render_welcome_lines(&self, width: usize) -> Vec<String> {
        let content_w = width.saturating_sub(6).max(24);
        let branch_txt = self.git_branch.as_deref().map(|b| format!(" · {b}")).unwrap_or_default();
        let experts_n = self.cached_experts_count;
        let expert_note = if experts_n > 0 { self.locale.format_experts_badge(experts_n) } else { String::new() };
        let mut lines = vec![
            String::new(), String::new(),
            format!("   \x1b[1mnola\x1b[0m   \x1b[38;5;246m{}{branch_txt}\x1b[0m", abbreviate_path_with_ellipsis(&self.workspace, content_w.saturating_sub(14).max(16))),
            format!("   \x1b[38;5;110m{}\x1b[0m \x1b[38;5;245m· {} · {}:{}{expert_note}\x1b[0m",
                truncate_with_ellipsis(self.model_label(), content_w.saturating_sub(28).max(16)),
                self.locale.permission_label(self.permission_profile), self.locale.t("think", "思考"),
                self.locale.effort_label(self.live_route.as_ref().and_then(|r| r.reasoning_effort.as_deref()))),
        ];
        if let Some(root) = self.git_root.as_ref().filter(|r| *r != &self.workspace) {
            lines.push(format!("   \x1b[38;5;215m{}\x1b[0m \x1b[38;5;245m{}\x1b[0m",
                self.locale.t("git root", "仓库根"), abbreviate_path_with_ellipsis(root, content_w.saturating_sub(20).max(16))));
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
                out.extend(render_markdown(&safe_body, width));
                out.push(String::new());
            }
            TranscriptKind::Reasoning if verbose_tools => {
                out.push(format!("\x1b[38;5;245m  {}\x1b[0m", locale.t("Reasoning", "思考过程")));
                out.extend(wrap_beside("\x1b[38;5;240m  │ ", "\x1b[38;5;246m", &safe_body, width));
            }
            TranscriptKind::Reasoning => {
                let thought = locale.pick(["Thought", "已思考", "已思考", "思考済み", "생각 완료", "Gedacht", "Pensó", "Réfléchi", "Обдумано"]);
                out.push(truncate_to_width(&format!("\x1b[38;5;245m  ◦ {thought} · {} {}\x1b[0m", safe_body.chars().count(), chars_unit(locale)), width));
            }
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
                    out.extend(wrap_beside("    ", "", &format!("{safe_title} {safe_args}"), width));
                }
            }
            TranscriptKind::System => {
                out.extend(wrap_beside("\x1b[38;5;238m  │ ", "\x1b[38;5;246m", &safe_body, width));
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
        self.stream_shown += reveal_step(waiting, elapsed, self.stream_arrived.elapsed().as_secs_f64(), &mut self.stream_carry);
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
        let author = |model: &str| vec![truncate_to_width(&format!("\x1b[1mnola\x1b[0m  \x1b[38;5;245m{}\x1b[0m", strip_untrusted_terminal_escapes(model)), width)];
        let route_model = self.model_label().to_owned();
        let mut named = false;
        for (idx, count) in groups {
            let entry = &self.transcript[idx];
            match entry.kind {
                TranscriptKind::User => { named = false; view.gap(); view.user_starts.push(view.len()); }
                TranscriptKind::System | TranscriptKind::Error => {}
                _ => {
                    if !named {
                        let model = self.transcript[idx..].iter().take_while(|e| !matches!(e.kind, TranscriptKind::User))
                            .find(|e| matches!(e.kind, TranscriptKind::Assistant)).map_or(route_model.as_str(), |e| e.title.as_str());
                        view.push(author(model));
                        named = true;
                    } else if matches!(entry.kind, TranscriptKind::Assistant) { view.gap(); }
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
                locale.pick(["Thinking...", "思考中...", "思考中...", "思考中...", "생각 중...", "Denkt nach...", "Pensando...", "Réflexion...", "Думает..."]))]);
        }
        if !self.streaming_reasoning.is_empty() {
            if !named { view.push(author(&route_model)); named = true; }
            let safe_r = strip_untrusted_terminal_escapes(&self.streaming_reasoning);
            if verbose {
                view.push(wrap_beside("\x1b[38;5;240m  │ ", "\x1b[38;5;246m", &safe_r, width));
            } else {
                let thinking = locale.pick(["Thinking", "思考中", "思考中", "思考中", "생각 중", "Denkt nach", "Pensando", "Réflexion", "Думает"]);
                view.push(vec![truncate_to_width(&format!("\x1b[38;5;245m  ◦ {thinking} · {} {} (^T)\x1b[0m", safe_r.chars().count(), chars_unit(locale)), width)]);
            }
        }
        if self.stream_shown > 0 {
            if named { view.gap(); } else { view.push(author(&route_model)); }
            let shown = strip_untrusted_terminal_escapes(&self.streaming_text[..self.stream_shown]);
            for lines in self.live_markdown.update(&shown, width, true) { view.push(lines); }
            view.mark_live();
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
            main_active_tool: active_tool_label, active_expert_role: self.active_expert.as_ref().map(|e| e.role.clone()),
            focused_task_id: self.focused_task_id.clone(), spinner: SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()],
            tasks: self.session_subagents().into_iter().cloned().collect(), todos: self.cached_todos.clone(),
        };
        render_mission_control_sidebar(&ctx, width, height)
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
        let expert_badge = self.active_expert.as_ref().map(|e| format!(" · @{}", e.role)).unwrap_or_default();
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
        let status_want = usize::from(self.running || active_subagents > 0 || is_compacting || self.last_turn.is_some());
        let attach_want = usize::from(!self.pending_attachments.is_empty() && self.active_modal.is_none());

        let overlay_budget = fit_screen_rows(rows, composer_want, usize::MAX / 4, status_want, attach_want).overlay;
        let mut overlay_lines = if self.active_modal.is_some() { self.build_modal_lines(cols, overlay_budget) } else { self.build_slash_menu_lines(cols, overlay_budget) };
        let fit = fit_screen_rows(rows, composer_want, overlay_lines.len(), status_want, attach_want);
        overlay_lines.truncate(fit.overlay);
        if fit.composer < composer_want {
            multiline_layout = Some(layout_multiline_composer(&self.composer.buffer, self.composer.cursor, avail, fit.composer));
        }

        self.advance_stream();
        let all_lines = self.render_transcript(main_pane_cols.saturating_sub(3), fit.status > 0);
        self.user_starts.clone_from(&all_lines.user_starts);
        let max_scroll = all_lines.len().saturating_sub(fit.viewport);
        self.reconcile_scroll_anchor(all_lines.len(), fit.viewport);
        let end_idx = all_lines.len().saturating_sub(self.scroll_offset);
        let start_idx = end_idx.saturating_sub(fit.viewport);
        let sidebar_lines = if show_sidebar { self.build_sidebar_lines(sidebar_width, fit.viewport) } else { Vec::new() };

        let mut frame_rows: Vec<String> = Vec::with_capacity(rows);
        if fit.header >= 1 {
            let short_sid: String = self.session_id.chars().take(8).collect();
            let session_badge = self.session_title.as_deref()
                .map_or_else(|| format!(" · #{short_sid}"), |t| format!(" · #{short_sid} {}", truncate_to_width(&t.replace('\n', " "), 24)));
            let left_h = format!("  \x1b[1mnola\x1b[0m  \x1b[38;5;246m{ws_name}{branch_badge}\x1b[0m\x1b[38;5;245m{session_badge}{plan_badge}{expert_badge}\x1b[0m");
            let right_h = if cols >= 80 { format!("\x1b[38;5;246m{} · {}\x1b[0m  ", truncate_to_width(self.model_label(), 24), self.locale.permission_label(self.permission_profile)) } else { String::new() };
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
        let left_budget = main_pane_cols.saturating_sub(if needs_sb { 2 } else { 1 });
        for row_idx in 0..fit.viewport {
            let raw_left = all_lines.get(start_idx + row_idx);
            let sb_glyph = if row_idx >= thumb_top && row_idx < thumb_top + thumb_len { "\x1b[38;5;246m┃\x1b[0m" } else { "\x1b[38;5;236m│\x1b[0m" };
            if show_sidebar {
                let pl = pad_ansi_to_width(raw_left, left_budget);
                let pr = pad_ansi_to_width(sidebar_lines.get(row_idx).map_or("", String::as_str), sidebar_width);
                frame_rows.push(format!(" {pl}{}\x1b[38;5;238m│\x1b[0m{pr}\x1b[0m", if needs_sb { sb_glyph } else { "" }));
            } else if needs_sb {
                frame_rows.push(format!(" {}{sb_glyph}", pad_ansi_to_width(raw_left, left_budget)));
            } else if !raw_left.is_empty() {
                frame_rows.push(format!(" {}\x1b[0m", truncate_to_width(raw_left, left_budget)));
            } else {
                frame_rows.push(String::new());
            }
        }
        frame_rows.extend(overlay_lines.iter().map(|l| format!("{l}\x1b[0m")));

        if fit.status > 0 {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let phase = if self.running && self.cancel.load(Ordering::Acquire) {
                self.locale.pick(["Stopping", "正在停止", "正在停止", "停止中", "중지하는 중", "Wird gestoppt", "Deteniendo", "Arrêt en cours", "Остановка"])
            } else if matches!(self.active_modal, Some(ActiveModal::Approval { .. } | ActiveModal::AskUser { .. })) {
                self.locale.pick(["Waiting for you", "等待你的确认", "等待你的確認", "確認待ち", "확인 대기 중", "Wartet auf dich", "Esperando tu respuesta", "En attente de votre réponse", "Ждёт вашего ответа"])
            } else if is_compacting {
                self.locale.pick(["Compacting context", "正在压缩上下文", "正在壓縮上下文", "コンテキスト圧縮中", "컨텍스트 압축 중", "Kontext wird komprimiert", "Compactando contexto", "Compression du contexte", "Сжатие контекста"])
            } else if !self.active_tools.is_empty() {
                self.locale.pick(["Running tools", "工具执行中", "工具執行中", "ツール実行中", "도구 실행 중", "Tools laufen", "Ejecutando", "Outils actifs", "Инструменты"])
            } else if !self.streaming_text.is_empty() {
                self.locale.pick(["Responding", "输出中", "輸出中", "応答中", "응답 중", "Antwortet", "Respondiendo", "Réponse", "Отвечает"])
            } else {
                self.locale.pick(["Thinking", "思考中", "思考中", "思考中", "생각 중", "Denkt nach", "Pensando", "Réflexion", "Думает"])
            };
            let elapsed = self.turn_started_at.map(|t| format!(" · {:.1}s", t.elapsed().as_secs_f32())).unwrap_or_default();
            let tool_suffix = self.active_tools.last().map(|c| {
                let entry = &self.transcript[c.row];
                let lbl = self.locale.tool_label(&entry.title);
                if entry.body.is_empty() { format!(" · {lbl}") } else { format!(" · {lbl}: {}", truncate_with_ellipsis(&entry.body, 28)) }
            }).unwrap_or_default();
            let sub_suffix = if active_subagents > 0 { format!(" · {active_subagents} {}", self.locale.t("agents", "子任务")) } else { String::new() };
            let status_left = if let Some(turn) = self.last_turn.as_ref().filter(|_| !self.running && !is_compacting && active_subagents == 0) {
                let (mark, label) = if turn.cancelled { ("\x1b[38;5;246m◼", self.locale.pick(["Stopped", "已停止", "已停止", "停止しました", "중지됨", "Gestoppt", "Detenido", "Arrêté", "Остановлено"])) }
                    else if turn.failed { ("\x1b[38;5;203m✗", self.locale.pick(["Failed", "失败", "失敗", "失敗しました", "실패", "Fehlgeschlagen", "Error", "Échec", "Ошибка"])) }
                    else { ("\x1b[38;5;78m✓", self.locale.pick(["Done", "已完成", "已完成", "完了", "완료", "Fertig", "Listo", "Terminé", "Готово"])) };
                let tools = if turn.tools > 0 { format!(" · {}", self.locale.format_tools_count(turn.tools)) } else { String::new() };
                format!("  {mark}\x1b[0m \x1b[38;5;246m{label} · {:.1}s{tools}\x1b[0m", turn.seconds)
            } else if self.running || is_compacting {
                format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;250m{phase}\x1b[0m\x1b[38;5;246m{elapsed}{tool_suffix}{sub_suffix}\x1b[0m")
            } else {
                format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;246m{active_subagents} {} · ^B\x1b[0m", self.locale.pick([
                    "agents running", "个后台子任务运行中", "個背景子任務執行中", "件のバックグラウンドタスク実行中",
                    "개 백그라운드 작업 실행 중", "Hintergrund-Agenten aktiv", "agentes en segundo plano",
                    "agents en arrière-plan", "фоновых агентов активно",
                ]))
            };
            let hint_right = if self.running {
                format!("\x1b[38;5;240m{}\x1b[0m  ", self.locale.pick(["Esc stop", "Esc 停止", "Esc 停止", "Esc 停止", "Esc 중지", "Esc Stopp", "Esc detener", "Esc arrêter", "Esc стоп"]))
            } else { String::new() };
            let hrw = str_display_width(&hint_right);
            let cl = truncate_with_ellipsis(&status_left, cols.saturating_sub(hrw + 1));
            frame_rows.push(format!("{cl}{}{hint_right}", " ".repeat(cols.saturating_sub(str_display_width(&cl) + hrw))));
        }

        if fit.attach > 0 {
            let names: Vec<&str> = self.pending_attachments.iter().map(|a| a.display_name.as_str()).collect();
            let bar = format!("  \x1b[36m+\x1b[0m \x1b[2m{}\x1b[0m {}  \x1b[2m(/attach clear)\x1b[0m", self.locale.t("Attached:", "已附加:"), names.join(" · "));
            frame_rows.push(format!("{}\x1b[0m", truncate_with_ellipsis(&bar, cols.saturating_sub(1))));
        }

        frame_rows.push(if self.scroll_offset > 0 {
            let pill = truncate_to_width(&self.locale.format_scrollback_pill(self.scroll_offset), cols.saturating_sub(6));
            let pw = str_display_width(&pill);
            let left_d = cols.saturating_sub(pw) / 2;
            format!("\x1b[38;5;238m{}\x1b[33m{pill}\x1b[38;5;238m{}\x1b[0m", "─".repeat(left_d), "─".repeat(cols.saturating_sub(pw + left_d)))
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
                        "Enter pone en cola · /guide guía este turno", "Entrée met en file · /guide oriente ce tour", "Enter — в очередь · /guide — направить",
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
                let inner_avail = avail.saturating_sub(2).max(6);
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
                format!("  {}", self.locale.pick(["Enter to resend · Esc to cancel", "回车重发 · Esc 取消", "按 Enter 重送 · Esc 取消", "Enter で再送 · Esc で取消", "Enter 재전송 · Esc 취소", "Enter zum Senden · Esc zum Abbrechen", "Enter para reenviar · Esc para cancelar", "Entrée pour renvoyer · Échap pour annuler", "Enter — отправить · Esc — отменить"]))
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
        } else {
            frame_rows.push(truncate_with_ellipsis(&format!("  /model · {}", self.locale.unavailable_model()), cols));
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
        let (box_w, inner_w) = (modal_box_width(cols), modal_box_width(cols).saturating_sub(4));
        let raw_box = match modal {
            ActiveModal::Approval { tool_name, target_key, summary, reason, selected, scroll, reply } => {
                let base_title = self.locale.t("Permission Approval", "权限审批");
                let title = if self.pending_modals.is_empty() { base_title.to_string() } else { format!("{base_title} (1/{})", self.pending_modals.len() + 1) };
                let prompt = self.locale.t("↑↓ Select · Enter Confirm · 1/y 2/a 3/r/Esc 4/n 5/s", "↑↓ 选择 · Enter 确认 · 快捷键 1/y 2/a 3/r/Esc 4/n 5/s");
                let prompt = if reply.can_grant { prompt.to_owned() } else { prompt.replace(" 2/a", "") };
                let localized_tool = localized_tool_title(self.locale, tool_name);
                let localized_reason = self.locale.localize_approval_reason(reason);
                let mut body = wrap_modal_labeled_field(self.locale.t("Tool", "工具"), &localized_tool, inner_w, 1, true);
                if !matches!(tool_name.as_str(), "bash" | "pty_exec") {
                    body.extend(wrap_modal_labeled_field(self.locale.t("Target", "目标"), target_key, inner_w, 3, false));
                }
                let reason_lines = wrap_modal_labeled_field(self.locale.t("Reason", "原因"), &localized_reason, inner_w, 3, false);
                // Nothing that is being approved may be cut off without saying so.
                let review: Vec<String> = summary.lines().flat_map(|line| {
                    let style = if line.starts_with("+ ") { "\x1b[38;5;114m" } else if line.starts_with("- ") { "\x1b[38;5;203m" } else { "\x1b[38;5;255m" };
                    wrap_ansi_hard(&format!("{style}{line}\x1b[0m"), inner_w.saturating_sub(2))
                }).collect();
                let room = max_rows.saturating_sub(body.len() + reason_lines.len() + 9).clamp(1, 14);
                let start = (*scroll).min(review.len().saturating_sub(room));
                let end = (start + room).min(review.len());
                if !review.is_empty() { body.push(String::new()); }
                body.extend(review[start..end].iter().map(|line| format!("  {line}")));
                if review.len() > room {
                    body.push(format!("  \x1b[38;5;215m{}-{end} / {} · PgUp/PgDn\x1b[0m", start + 1, review.len()));
                }
                if !review.is_empty() { body.push(String::new()); }
                body.extend(reason_lines);
                body.push(String::new());
                let options = [
                    ("1", "Allow once", "允许一次", "Run this tool call once", "仅放行本次工具调用"),
                    ("2", "Allow in session", "本会话始终允许", "Grant for this target in session", "本会话对该目标自动放行"),
                    ("3", "Pause & return", "暂停并返回输入", "Cancel turn and return to prompt", "暂停当前轮次回到输入框"),
                    ("4", "Deny", "拒绝", "Reject this tool call", "拒绝本次工具执行"),
                    ("5", "Allow all in session", "本会话全部自动放行", "Switch this session to allow_all (no more prompts)", "将本会话切至全部允许模式（不再重复弹窗）"),
                ];
                let sel_idx = *selected;
                for (idx, (num, l_en, l_zh, d_en, d_zh)) in options.iter().filter(|row| reply.can_grant || row.0 != "2").enumerate() {
                    let row_text = format!("{num}. {}", self.locale.t(l_en, l_zh));
                    let detail_budget = inner_w.saturating_sub(6 + str_display_width(&row_text));
                    let detail = if detail_budget >= 8 { format!("  {}", truncate_with_ellipsis(self.locale.t(d_en, d_zh), detail_budget.saturating_sub(2))) } else { String::new() };
                    body.push(render_selectable_row(idx == sel_idx, "\x1b[48;5;238m", "\x1b[1;38;5;110m› ", "  ", &row_text, &detail, "\x1b[38;5;248m", "\x1b[38;5;245m", inner_w));
                }
                render_rounded_box("\x1b[38;5;215m", &title, &body, Some(&prompt), box_w)
            }
            ActiveModal::AskUser { question, options, .. } => {
                let mut body = wrap_modal_paragraph(question, inner_w, 6);
                for (i, opt) in options.iter().enumerate() {
                    let prefix = format!("  \x1b[1;35m{}.\x1b[0m ", i + 1);
                    let pw = str_display_width(&prefix);
                    for (li, l) in wrap_modal_paragraph(opt, inner_w.saturating_sub(pw).max(10), 2).into_iter().enumerate() {
                        body.push(if li == 0 { format!("{prefix}{l}") } else { format!("{}{l}", " ".repeat(pw)) });
                    }
                }
                let hint = self.locale.t("Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel", "输入选项编号或内容 · Enter 提交 · PgUp/PgDn 滚动 · Esc 取消");
                render_rounded_box("\x1b[35m", self.locale.t("Agent Question", "助手提问"), &body, Some(hint), box_w)
            }
            ActiveModal::Picker(picker) => self.draw_list_picker_modal(picker, box_w, inner_w, max_rows),
            ActiveModal::SideQuestion(modal) => self.draw_side_question_modal(modal, box_w, inner_w, max_rows),
        };
        raw_box.into_iter().map(|l| format!(" {l}")).collect()
    }

    fn draw_side_question_modal(&self, modal: &SideQuestionModal, box_w: usize, inner_w: usize, max_rows: usize) -> Vec<String> {
        let base_title = self.locale.t("/btw · Side Question · Not saved to chat", "/btw · 临时提问 · 不写入当前会话");
        let title = if modal.asking {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            format!("{base_title}  {spinner}")
        } else if modal.copied {
            format!("{base_title}  \x1b[38;5;78m✓ {}\x1b[0m", self.locale.t("Copied", "已复制"))
        } else {
            base_title.to_string()
        };
        let mut body: Vec<String> = Vec::new();
        if !modal.question.trim().is_empty() {
            let q_prefix = self.locale.t("Q: ", "问：");
            let q_line = format!("  \x1b[1;38;5;255m{q_prefix}\x1b[0m{}", truncate_with_ellipsis(&sanitize_display_text(&modal.question), inner_w.saturating_sub(str_display_width(q_prefix) + 3)));
            body.push(q_line);
            body.push(format!("  \x1b[38;5;238m{}\x1b[0m", "─".repeat(inner_w.saturating_sub(4).max(8))));
        }

        let answer_budget = max_rows.saturating_sub(body.len() + 3).clamp(3, 14);
        if modal.asking {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            body.push(format!("  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;248m{}\x1b[0m", self.locale.t("Answering with current conversation context…", "正在结合当前会话作答…")));
        } else if let Some(ref err) = modal.error {
            for line in wrap_modal_paragraph(err, inner_w.saturating_sub(4).max(12), 4) {
                body.push(format!("  \x1b[38;5;203m⚠ {line}\x1b[0m"));
            }
        } else if !modal.answer.trim().is_empty() {
            let safe_answer = strip_untrusted_terminal_escapes(&modal.answer);
            let rendered = render_markdown(&safe_answer, inner_w.saturating_sub(2).max(16));
            let total = rendered.len();
            let scroll = modal.scroll.min(total.saturating_sub(answer_budget.min(total)));
            let end = (scroll + answer_budget).min(total);
            body.extend(rendered[scroll..end].iter().cloned());
            if total > answer_budget {
                body.push(format!("  \x1b[2m… {}-{end} / {total} ({})\x1b[0m", scroll + 1, self.locale.t("PgUp/PgDn scroll", "PgUp/PgDn 滚动")));
            }
        } else {
            let guide = self.locale.t(
                "Ask about this chat without interrupting the task or polluting history. After Nola answers, press Ctrl+P to promote into a formal conversation.",
                "可结合当前会话随时提问，不打断主任务、也不写入会话历史。回答完成后按 Ctrl+P 可一键提升为正式会话。",
            );
            for line in wrap_modal_paragraph(guide, inner_w.saturating_sub(4).max(16), 4) {
                body.push(format!("  \x1b[38;5;246m{line}\x1b[0m"));
            }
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
        render_rounded_box("\x1b[38;5;110m", &title, &body, Some(hint), box_w)
    }

    fn draw_list_picker_modal(&self, picker: &PickerState, box_w: usize, inner_w: usize, max_rows: usize) -> Vec<String> {
        let filtered = picker.filtered_indices();
        let show_session_preview = picker.kind == PickerKind::Session && max_rows >= 8;
        let preview_reserve = if show_session_preview { 3 } else { 0 };
        let (total, max_visible) = (filtered.len(), max_rows.saturating_sub(3 + preview_reserve).clamp(1, 10));
        let mut scroll = picker.scroll.min(total.saturating_sub(max_visible.min(total)));
        if total > 0 {
            let sel = picker.selected.min(total - 1);
            if sel < scroll { scroll = sel; } else if sel >= scroll + max_visible { scroll = sel + 1 - max_visible; }
        }
        let end = (scroll + max_visible).min(total);
        let count_badge = if total == 0 { format!("0/{}", picker.items.len()) } else { format!("{}/{total}", picker.selected.min(total - 1) + 1) };
        let title = if picker.kind == PickerKind::Model {
            format!("{} · {}: {} ({count_badge})", picker.title, self.locale.t("think", "思考强度"), self.locale.effort_label(self.live_route.as_ref().and_then(|r| r.reasoning_effort.as_deref())))
        } else { format!("{} ({count_badge})", picker.title) };
        // The details start in one column. A long name moves only its own row.
        let column = filtered.iter().map(|&i| str_display_width(&picker.items[i].label)).max().unwrap_or(0).min(inner_w * 2 / 5);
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
                let sel_prefix = if item.is_current { "\x1b[1;36m› \x1b[32m●\x1b[38;5;255m " } else { "\x1b[1;36m›   " };
                let norm_prefix = if item.is_current { "  \x1b[32m●\x1b[0m " } else { "    " };
                body.push(render_selectable_row(scroll + pos == picker.selected, "\x1b[48;5;238m", sel_prefix, norm_prefix, &label, &detail, "\x1b[38;5;250m", "\x1b[2m", inner_w));
            }
            if scroll > 0 || end < total { body.push(format!("\x1b[2m  … {}-{end} / {total}\x1b[0m", scroll + 1)); }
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
        let hint = if picker.kind == PickerKind::Model {
            self.locale.t("↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel", "↑↓ 选择模型 · ←→ 切换思考强度 · 输入过滤 · Enter 下一步 · Esc 取消")
        } else if picker.kind == PickerKind::Session {
            if self.running {
                self.locale.t("↑↓ Browse · Type to filter · Ctrl+Y Copy ID · Esc Close", "↑↓ 浏览 · 输入过滤 · Ctrl+Y 复制 ID · Esc 关闭（任务结束后可切换）")
            } else {
                self.locale.t("↑↓ Select · Type to filter · Enter Switch · Ctrl+Y Copy ID · Ctrl+D Delete · Esc Cancel", "↑↓ 选择 · 输入过滤 · Enter 切换 · Ctrl+Y 复制 ID · Ctrl+D 删除 · Esc 取消")
            }
        } else if picker.kind == PickerKind::Command {
            self.locale.t("↑↓ Select · Type to filter · Enter Run · Esc Close", "↑↓ 选择 · 输入过滤 · Enter 执行 · Esc 关闭")
        } else {
            self.locale.t("↑↓ Select · Type to filter · Enter Confirm · Esc Cancel", "↑↓ 选择 · 输入关键字过滤 · Enter 确认切换 · Esc 取消")
        };
        render_rounded_box("\x1b[38;5;110m", &title, &body, Some(hint), box_w)
    }

    fn handle_side_question_key(&mut self, mut modal: SideQuestionModal, key: KeyEvent) {
        if is_cancel_key(key) {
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
                        let ticket = nola_types::new_id();
                        modal.ticket = Some(ticket.clone());
                        modal.question = q.clone();
                        modal.answer.clear();
                        modal.error = None;
                        modal.asking = true;
                        modal.copied = false;
                        modal.scroll = 0;
                        self.spawn_side_question_request(ticket, q);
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
                    PickerKind::Model => { self.cmd_model(&chosen.value); if self.interactive { self.open_thinking_picker(Some(&chosen.label)); } }
                    PickerKind::Thinking => self.cmd_thinking(&chosen.value),
                    PickerKind::Permission => self.cmd_allow(&chosen.value),
                    PickerKind::Expert => self.cmd_agent(&chosen.value),
                    PickerKind::Session => if chosen.value == "__new__" { self.execute_slash_command("/new", ""); } else { self.cmd_resume(&chosen.value); }
                    PickerKind::Language => self.cmd_lang(&chosen.value),
                    PickerKind::Command => self.choose_command(&chosen.value),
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
                    let choice = if let Some(c) = approval_shortcut_choice(key, false) {
                        Some(c)
                    } else if matches!(key.code, KeyCode::PageUp) && scroll > 0 {
                        scroll = scroll.saturating_sub(5); None
                    } else if matches!(key.code, KeyCode::PageDown) && scroll + 5 < summary.len().div_ceil(20).max(summary.lines().count()) {
                        scroll += 5; None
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
                                ApprovalChoice::Deny => self.push_system(self.locale.format_denied_tool(&tool_name, &target_key)),
                                _ => {}
                            }
                        }
                        self.advance_modal_queue();
                    } else {
                        self.active_modal = Some(ActiveModal::Approval { tool_name, target_key, summary, reason, selected, scroll, reply });
                    }
                    return;
                }
                ActiveModal::AskUser { id, question, options, mut input, reply } => {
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
                    if !self.handle_modal_scroll(key) {
                        match key.code {
                            KeyCode::Enter => {
                                let raw = input.submit();
                                let trimmed = raw.trim();
                                let answer = if trimmed.is_empty() { None }
                                    else if let Ok(num) = trimmed.parse::<usize>() { Some(options.get(num.wrapping_sub(1)).cloned().unwrap_or_else(|| trimmed.to_string())) }
                                    else { Some(trimmed.to_string()) };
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
                            _ => {}
                        }
                    }
                    self.active_modal = Some(ActiveModal::AskUser { id, question, options, input, reply });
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
                KeyCode::End => { self.scroll_offset = 0; self.auto_follow = true; return; }
                _ => {}
            }
        }

        let slash_candidates = self.slash_menu_candidates();
        let slash_menu_open = self.editing_turn.is_none() && !slash_candidates.is_empty();
        match key.code {
            KeyCode::Esc => {
                if self.editing_turn.is_some() { self.cancel_message_edit(); return; }
                if slash_menu_open { self.slash_menu_dismissed = true; self.slash_menu_selected = 0; }
                else if self.running {
                    self.stop_current_turn();
                } else { self.composer.clear(); }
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
                else if !self.composer.move_up() { self.composer.history_up(); },
            KeyCode::Down => if slash_menu_open { self.slash_menu_selected = cycle_index(self.slash_menu_selected, slash_candidates.len(), true); }
                else if !self.composer.move_down() { self.composer.history_down(); },
            KeyCode::Backspace => { self.composer.backspace(); self.reset_slash_menu(); }
            KeyCode::Delete => { self.composer.delete(); self.reset_slash_menu(); }
            KeyCode::Tab => if slash_menu_open {
                let chosen = slash_candidates[self.slash_menu_selected.min(slash_candidates.len() - 1)];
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
                    if self.composer.buffer.trim() == "/cancel-edit" { self.cancel_message_edit(); return; }
                    if !self.composer.buffer.trim().is_empty() { self.submit_turn(self.composer.buffer.clone(), Some((*from, *latest))); }
                    return;
                }
                if slash_menu_open {
                    let chosen = slash_candidates[self.slash_menu_selected.min(slash_candidates.len() - 1)].to_string();
                    self.composer.clear();
                    self.reset_slash_menu();
                    self.execute_input(&chosen);
                } else if self.composer.buffer[..self.composer.cursor].ends_with('\\') {
                    self.composer.backspace();
                    self.composer.insert_char('\n');
                    self.reset_slash_menu();
                } else {
                    match parse_user_input(&self.composer.buffer) {
                        ParsedInput::LiteralPrompt(prompt) => {
                            if self.running {
                                let rt = crate::shared_conversation_runtime();
                                match crate::runtime_state::queue::Queue::new(&self.store, &rt, &self.session_id).enqueue(&prompt, "queue", None) {
                                    Ok((item, list, _)) => {
                                        if !self.cancel.load(Ordering::Acquire) && list.first().is_some_and(|head| head.id == item.id) {
                                            self.authorized_queue_head = Some(item.id);
                                        }
                                        self.push_system(self.locale.queue_hint(list.len(), self.authorized_queue_head.is_none()));
                                    }
                                    Err(code) => { self.push_error(self.locale.queue_error(code)); return; }
                                }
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

fn chars_unit(locale: TuiLocale) -> &'static str {
    locale.pick(["chars", "字", "字", "文字", "자", "Zeichen", "car.", "car.", "симв."])
}

fn is_subagent_tool(name: &str) -> bool {
    matches!(name, "spawn_agent" | "delegate_expert" | "task_control" | "list_experts")
}

fn localized_tool_title(locale: TuiLocale, tool_name: &str) -> String {
    let lbl = locale.tool_label(tool_name);
    if lbl == tool_name { tool_name.to_string() } else { format!("{lbl} ({tool_name})") }
}

/// The first line says what happened. ^T shows the arguments in full.
fn finished_tool_body(
    locale: TuiLocale, workspace: &Path, name: &str, target: &str, summary: &str, status: Option<ToolCallStatus>, diff_badge: Option<&str>,
) -> String {
    let failed = status == Some(ToolCallStatus::Failed);
    let workspace = format!("{}{}", workspace.display(), std::path::MAIN_SEPARATOR);
    let display = locale.tool_summary(name, summary).replace(&workspace, "");
    let display = if failed { display.as_str() } else { display.lines().next().unwrap_or("") };
    let target = if display.contains(target) { "" } else { target };
    let diff = diff_badge.filter(|_| status == Some(ToolCallStatus::Completed)).map(|badge| format!("  {badge}")).unwrap_or_default();
    format_tool_result_body(target, display, failed, &diff)
}

/// Further lines start below the name of the tool.
fn wrap_tool_row(row: &str, width: usize) -> Vec<String> {
    wrap(row, width.saturating_sub(4).max(8)).into_iter().enumerate().map(|(i, line)| if i == 0 { line } else { format!("    {line}") }).collect()
}

fn finished_tool_row(locale: TuiLocale, name: &str, body: &str, status: Option<ToolCallStatus>, cancelled: bool) -> String {
    let label = locale.tool_label(name);
    match status {
        _ if cancelled => {
            let stopped = locale.pick(["Cancelled", "已取消", "已取消", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено"]);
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

fn modal_box_width(cols: usize) -> usize { cols.saturating_sub(2).max(8).min(cols.saturating_sub(1).max(1)) }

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
    rt: &nola_engine::ConversationRuntime, conv_id: &str, res: Result<AgentRunResult, nola_engine::AgentError>,
) -> (Result<AgentRunResult, String>, Vec<ToolCallRecord>) {
    let result = res.map_err(|error| error.user_friendly_message());
    let artifact = match &result {
        Ok(ok) => rt.finish_turn_ok(conv_id, &ok.final_text, ok.usage.clone(), ok.cancelled),
        Err(msg) => rt.finish_turn_error(conv_id, msg.clone()),
    };
    (result, artifact.map(|turn| turn.tool_calls).unwrap_or_default())
}

fn session_workspace(sess: &Session, locale: TuiLocale) -> Result<PathBuf, String> {
    let path = Path::new(&sess.workspace_root);
    path.canonicalize().ok().filter(|t| path.is_absolute() && t.is_dir()).ok_or_else(|| format!("{}: {}", locale.pick([
        "Workspace unavailable", "工作区不可用", "工作區無法使用", "ワークスペースを開けません", "작업 공간을 열 수 없습니다",
        "Arbeitsbereich nicht verfügbar", "Espacio de trabajo no disponible", "Espace de travail indisponible", "Рабочая папка недоступна",
    ]), path.display()))
}

fn workspace_registry(
    suite: &Arc<ModulesSuite>, db_path: &Path, subagents: &Arc<SubagentManager>, planning: &Arc<PlanningState>, _session_id: &str,
) -> Arc<ToolRegistry> {
    let mut registry = suite.tool_registry();
    let discovered_mcp_tools = crate::tool_catalog::local_mcp(suite, &mut registry, db_path, _session_id);
    subagents.set_tool_factory(Some(crate::build_subagent_tool_factory(suite, discovered_mcp_tools, Vec::new())));
    crate::continuity::register_history_tool(&mut registry, suite.store.clone());
    crate::verify_runtime::register_verification_tool(&mut registry, suite.store.clone());
    register_subagent_tools(subagents, &mut registry);
    let mut img_tool = crate::image_gen_tool::ImageGenerationTool::new(Arc::new(suite.store.clone()));
    if let Some(dir) = db_path.parent() { img_tool = img_tool.with_store_dir(dir.to_path_buf()); }
    registry.register(Arc::new(img_tool));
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
        crate::conversation_model::Selections::default().apply_limits(store, &mut route, settings.as_ref());
    }
    Ok(route)
}

pub fn run_tui(store: Store, suite: Arc<ModulesSuite>, workspace: &Path, launch: TuiLaunchOptions) -> Result<u8, String> {
    let saved_locale = store.get_kv("tui_locale").ok().flatten().and_then(|v| v.as_str().map(ToOwned::to_owned));
    let locale = TuiLocale::from_env_or_override(launch.lang.as_deref(), saved_locale.as_deref());
    let git_root = detect_git_root(workspace);
    let (session_id, first_turn, resumed_session) = if let Some(sid) = launch.session_id.clone() {
        let sess = store.get_session(&sid).map_err(|e| e.to_string())?;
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
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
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
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
            .with_fallbacks(fallbacks),
    );
    let llm_client = LlmClient::new(120).ok();

    // Never implicitly trust repository `.nola/settings.json` or `.nola/hooks.json` in TUI!
    let workspace_trusted = false;
    let explicit_cli_profile = launch.permission_profile
        .or_else(|| std::env::var("NOLA_PERMISSION_PROFILE").ok().and_then(|s| PermissionProfile::parse_strict(&s).ok()))
        .or_else(|| launch.yes.then_some(PermissionProfile::AllowAll));
    let startup_turn_policy = crate::turn_context::resolve_turn_policy(&store, &cfg, None, None, explicit_cli_profile);
    let network_allowed = startup_turn_policy.network_allowed;
    let mut base_policy = EffectivePolicy::load(workspace, suite.user_home.as_deref(), workspace_trusted, explicit_cli_profile, network_allowed);
    crate::web_api::apply_store_user_permission_rules(&store, &mut base_policy);
    crate::turn_context::apply_local_dev_tools_policy(&mut base_policy, startup_turn_policy.enable_local_dev_tools);
    if explicit_cli_profile.is_none() && base_policy.profile == PermissionProfile::default() && startup_turn_policy.effective_permission_profile != PermissionProfile::default() {
        base_policy.profile = startup_turn_policy.effective_permission_profile;
    }
    let permission_profile = base_policy.profile;

    crate::execution_backends::ensure_external_expert_runner_registered();
    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&raw_caller)).with_source_delivery_check(crate::check_source_delivery));
    let _ = subagents.reconcile_orphaned_tasks();
    let tx_sub = worker_tx.clone();
    subagents.set_observer(Some(Arc::new(move |snap| { let _ = tx_sub.send(WorkerMsg::SubagentUpdate(snap)); })));

    let cancel = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&cancel));
    let pending_questions: Arc<Mutex<Vec<PendingQuestionRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let active_turn_session_id = Arc::new(Mutex::new(String::new()));
    let planning = Arc::new(PlanningState::default());
    {
        let (tx_q, pq, turn_sid, cancel_q) = (
            worker_tx.clone(),
            Arc::clone(&pending_questions),
            Arc::clone(&active_turn_session_id),
            Arc::clone(&cancel),
        );
        planning.set_user_input_callback(Some(Arc::new(move |question, options| {
            if cancel_q.load(Ordering::Acquire) {
                return None;
            }
            let qid = new_id();
            pq.lock().unwrap_or_else(|e| e.into_inner()).push(PendingQuestionRecord { id: qid.clone(), question: question.to_string(), options: options.to_vec() });
            let ans = if interactive {
                let (reply_tx, reply_rx) = mpsc::channel();
                let current_sid = turn_sid.lock().map(|g| g.clone()).unwrap_or_default();
                if tx_q.send(WorkerMsg::UserQuestion { session_id: current_sid, id: qid.clone(), question: question.to_string(), options: options.to_vec(), reply: reply_tx }).is_err() {
                    None
                } else {
                    let deadline = Instant::now() + Duration::from_secs(300);
                    loop {
                        if cancel_q.load(Ordering::Acquire) || Instant::now() >= deadline {
                            break None;
                        }
                        match reply_rx.recv_timeout(Duration::from_millis(80)) {
                            Ok(val) => break val,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                        }
                    }
                }
            } else { prompt_question_line_mode(question, options) };
            pq.lock().unwrap_or_else(|e| e.into_inner()).retain(|q| q.id != qid);
            ans
        })));
    }
    let registry = workspace_registry(&suite, &launch.db_path, &subagents, &planning, &session_id);
    let engine = Arc::new(crate::turn_context::conversation_engine(store.clone(), Arc::clone(&registry), Arc::clone(&caller)));

    let mut ctx = ToolContext::new(workspace);
    ctx.interactive_user_input = true;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = permission_profile;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.session_id = session_id.clone();

    let terminate_signal = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&terminate_signal));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&terminate_signal));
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

    let initial_experts_count = suite.list_records::<ExpertPeer>("expert_peer").map_or(0, |v| v.len());
    let mut app = TuiApp {
        store, suite, workspace: workspace.to_path_buf(), git_root, git_branch, db_path: launch.db_path, cfg,
        live_route, fallback_routes, last_step_usage, caller, planning, default_permission: permission_profile, raw_caller, llm_client,
        registry, engine, subagents, ctx, permission_profile, base_policy, network_allowed, workspace_trusted,
        session_id: session_id.clone(), session_title: resumed_session.as_ref().map(|s| s.title.clone()).filter(|t| !t.trim().is_empty()),
        active_turn_session_id, first_turn, pin_new_model: model.is_some(), cancel,
        pending_questions, session_inbox, active_expert: None, pending_attachments: Vec::new(), session_drafts: HashMap::new(),
        verbose_tools: false, locale, running: false, authorized_queue_head: None, turn_started_at: None, active_tools: Vec::new(), spinner_idx: 0,
        transcript: Vec::new(), entry_render_cache: Vec::new(), light_terminal: false, live_markdown: LiveMarkdown::default(), user_starts: Vec::new(), last_turn: None, exit_armed: None, stream_shown: 0, stream_carry: 0.0, stream_tick: Instant::now(), stream_arrived: Instant::now(), streaming_text: String::new(), streaming_reasoning: String::new(),
        scroll_offset: 0, auto_follow: true, last_max_scroll: 0, last_viewport_height: 24, cached_experts_count: initial_experts_count, cached_bg_jobs_count: 0, last_frame_rows: Vec::new(), last_frame_size: (0, 0),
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
    app.configure_parent();
    app.subagents.set_approval_callback(Some(app.build_approval_callback()));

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
    if first_turn && app.live_route.is_none() { app.push_system(format!("/model · {}", locale.unavailable_model())); }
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
    if matches!(app.active_modal, Some(ActiveModal::SideQuestion(_))) {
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
            || app.has_running_subagents()
            || app.compacting.load(Ordering::Relaxed)
            || matches!(app.active_modal, Some(ActiveModal::SideQuestion(ref m)) if m.asking);
        if any_active && last_tick.elapsed() >= Duration::from_millis(100) {
            app.spinner_idx = app.spinner_idx.wrapping_add(1);
            last_tick = Instant::now();
            dirty = true;
        }
        if any_active && app.last_runtime_sync.elapsed() >= Duration::from_millis(600) {
            if app.refresh_cached_runtime_state() {
                dirty = true;
            }
        }
        dirty |= app.stream_pending();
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
                                _ => app.scroll_transcript_up(3),
                            }
                            dirty = true; immediate_redraw = true;
                        }
                        MouseEventKind::ScrollDown => {
                            match app.active_modal {
                                Some(ActiveModal::Picker(ref mut p)) => p.move_by(1),
                                Some(ActiveModal::SideQuestion(ref mut m)) => { m.scroll = m.scroll.saturating_add(3); }
                                _ => app.scroll_transcript_down(3),
                            }
                            dirty = true; immediate_redraw = true;
                        }
                        _ => {}
                    },
                    Ok(Event::Paste(text)) => { app.handle_paste(&text); dirty = true; immediate_redraw = true; }
                    Ok(Event::Resize(_, _)) => { dirty = true; immediate_redraw = true; }
                    Ok(_) => {}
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

pub(crate) fn prompt_question_line_mode(question: &str, options: &[String]) -> Option<String> {
    let locale = TuiLocale::detect();
    let mut body: Vec<String> = strip_untrusted_terminal_escapes(question).lines().map(str::to_owned).collect();
    if !options.is_empty() { body.push(String::new()); }
    body.extend(options.iter().enumerate().map(|(i, option)| format!("\x1b[1;35m{}.\x1b[0m {}", i + 1, strip_untrusted_terminal_escapes(option))));
    print_line_mode_card("\x1b[35m", locale.t("Agent Question", "助手提问"), &body);
    eprint!("  › ");
    let _ = io::stderr().flush();
    let mut ans = String::new();
    io::stdin().read_line(&mut ans).ok()?;
    let t = ans.trim();
    if t.is_empty() { None }
    else if let Ok(num) = t.parse::<usize>() { Some(options.get(num.wrapping_sub(1)).cloned().unwrap_or_else(|| t.to_string())) }
    else { Some(t.to_string()) }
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
        (ApprovalChoice::AllowAllInSession, "5", locale.t("Allow all in session", "本会话全部自动放行")),
    ];
    let field = |name: &str, value: &str| format!("\x1b[38;5;245m{name}\x1b[0m  {value}");
    let mut body = Vec::new();
    if !matches!(tool_name, "bash" | "pty_exec") { body.push(field(locale.t("Target", "目标"), &strip_untrusted_terminal_escapes(target_key))); }
    if !summary.trim().is_empty() {
        body.push(String::new());
        body.extend(strip_untrusted_terminal_escapes(summary).lines().map(|line| {
            let style = if line.starts_with("+ ") { "\x1b[38;5;114m" } else if line.starts_with("- ") { "\x1b[38;5;203m" } else { "" };
            format!("  {style}{line}\x1b[0m")
        }));
        body.push(String::new());
    }
    body.push(field(locale.t("Reason", "原因"), &locale.localize_approval_reason(reason)));
    body.push(String::new());
    body.push(labels.iter().filter(|(choice, ..)| can_grant || *choice != ApprovalChoice::AllowForTargetInSession)
        .map(|(_, key, label)| format!("\x1b[1;38;5;215m{key}\x1b[0m {label}")).collect::<Vec<_>>().join("   "));
    print_line_mode_card("\x1b[38;5;215m", &format!("{} · {}", locale.t("Permission Approval", "权限审批"), localized_tool_title(locale, tool_name)), &body);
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
    let mut ans = String::new();
    if io::stdin().read_line(&mut ans).is_err() { return ApprovalChoice::Deny; }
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
    active_expert_role: Option<String>,
    focused_task_id: Option<String>,
    spinner: &'static str,
    tasks: Vec<SubagentTaskSnapshot>,
    todos: Vec<TodoItem>,
}

fn render_mission_control_sidebar(ctx: &MissionControlContext, width: usize, height: usize) -> Vec<String> {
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
            let persona = ctx.active_expert_role.as_deref().map(|r| format!("@{r} · ")).unwrap_or_default();
            lines.push(format!("    \x1b[38;5;245m{persona}{}\x1b[0m", truncate_to_width(&ctx.main_model, inner_w.saturating_sub(4).max(10))));
        }
    }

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
    let push_entry = |entries: &mut Vec<TranscriptEntry>, kind, title: &str, body: String| {
        entries.push(TranscriptEntry { kind, title: title.to_string(), body });
    };
    let mut entries = Vec::new();
    let state_history = store.get_kv(&format!("session_state:{sid}")).ok().flatten()
        .and_then(|val| val.get("history").cloned())
        .and_then(|h| serde_json::from_value::<Vec<HistoryMessage>>(h).ok()).unwrap_or_default();

    // The model history can contain native tools and omit external calls in
    // the very same conversation. Use the shared projection for mixed runs.
    let has_native_steps = state_history.iter().any(|msg| matches!(msg,
        HistoryMessage::Tool { .. } | HistoryMessage::Assistant { reasoning: Some(_), .. }));
    let use_projection = state_history.is_empty() || tail_events.iter().any(|ev| {
        matches!(ev.kind.as_str(), "chat_assistant" | "assistant_message")
            && ev.payload.arr_any(&["toolCalls", "tool_calls"]).is_some_and(|tools| !tools.is_empty())
            && (!has_native_steps || crate::execution_backends::is_external_backend(
                ev.payload.str_non_empty(&["execution_backend", "executionBackend"])))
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
                    push_entry(&mut entries, TranscriptKind::User, "you", body);
                }
                HistoryMessage::Assistant { content, reasoning, tool_calls, .. } => {
                    if let Some(r) = reasoning.as_deref().filter(|s| !s.trim().is_empty()) {
                        push_entry(&mut entries, TranscriptKind::Reasoning, "reasoning", clip_restore_body(r));
                    }
                    for tc in tool_calls {
                        arg_previews.insert(tc.call_id.clone(), (
                            summarize_tool_args(&tc.name, &tc.arguments),
                            Some(clip_restore_body(&PrivacyRedactor::redact_text(&tc.arguments.to_string()))),
                        ));
                    }
                    if !content.trim().is_empty() { push_entry(&mut entries, TranscriptKind::Assistant, model_label, clip_restore_body(content)); }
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
                    push_entry(&mut entries, TranscriptKind::Tool { status, cancelled, arguments }, tool_name, body);
                }
            }
        }
        if let Some(err) = tail_events.iter().rev()
            .find(|ev| matches!(ev.kind.as_str(), "turn_failed" | "turn_completed" | "chat_assistant"))
            .filter(|ev| ev.kind == "turn_failed")
            .and_then(|ev| ev.payload["error"].as_str().or_else(|| ev.payload["message"].as_str()))
            .map(str::trim).filter(|s| !s.is_empty())
        {
            push_entry(&mut entries, TranscriptKind::Error, "ERR", clip_restore_body(err));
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
                if !text.trim().is_empty() { push_entry(&mut entries, TranscriptKind::User, "you", clip_restore_body(text)); }
                continue;
            }
            if row["role"] != "assistant" { continue; }
            if let Some(reasoning) = row.str_non_empty(&["reasoning"]) {
                push_entry(&mut entries, TranscriptKind::Reasoning, "reasoning", clip_restore_body(reasoning));
            }
            for tool in row["toolCalls"].as_array().into_iter().flatten() {
                let Some(name) = tool.str_non_empty(&["name"]) else { continue };
                let args = &tool["arguments"];
                if name == "context.compacted" {
                    if let (Some(before), Some(after)) = (args["tokens_before"].as_u64(), args["tokens_after"].as_u64()) {
                        push_entry(&mut entries, TranscriptKind::System, "", locale.format_compacted_context(before as usize, after as usize));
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
                let display = truncate_with_ellipsis(&PrivacyRedactor::redact_text(&summary), 800);
                let body = format_tool_result_body(&summarize_tool_args(name, args), &display, status == Some(ToolCallStatus::Failed), "");
                push_entry(&mut entries, TranscriptKind::Tool { status, cancelled, arguments }, name, body);
            }
            let error = row.str_non_empty(&["error"]);
            if !text.trim().is_empty() && error != Some(text) {
                push_entry(&mut entries, TranscriptKind::Assistant, row.str_or(&["model_id"], model_label), clip_restore_body(text));
            }
            if row["status"] == "cancelled" {
                push_entry(&mut entries, TranscriptKind::System, "", locale.t("Turn cancelled.", "当前轮次已中断。").into());
            } else if let Some(detail) = error {
                push_entry(&mut entries, TranscriptKind::Error, "ERR", clip_restore_body(detail));
            } else if let Some(reason) = row.str_non_empty(&["stop_reason"]) {
                push_entry(&mut entries, TranscriptKind::System, "", incomplete_turn_notice(reason, Some(locale.code())).into());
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
    let ago = |count: i64, texts: [&str; 9]| locale.fmt(texts, &[("{0}", &count.to_string())]);
    if diff_secs < 3600 {
        return ago(diff_secs / 60, ["{0}m ago", "{0}分钟前", "{0}分鐘前", "{0}分前", "{0}분 전", "vor {0} Min.", "hace {0} min", "il y a {0} min", "{0} мин назад"]);
    }
    if diff_secs < 86_400 {
        return ago(diff_secs / 3600, ["{0}h ago", "{0}小时前", "{0}小時前", "{0}時間前", "{0}시간 전", "vor {0} Std.", "hace {0} h", "il y a {0} h", "{0} ч назад"]);
    }
    if diff_secs < 172_800 { return locale.t("yesterday", "昨天").to_string(); }
    if diff_secs < 604_800 {
        return ago(diff_secs / 86_400, ["{0}d ago", "{0}天前", "{0}天前", "{0}日前", "{0}일 전", "vor {0} Tagen", "hace {0} días", "il y a {0} j", "{0} дн. назад"]);
    }
    let iso = crate::web_api::ms_to_rfc3339(updated_at_ms);
    iso.get(5..10).unwrap_or(&iso).to_string()
}

/// The messages every client shows, and the start of the last one.
pub(crate) fn session_message_count_and_preview(store: &Store, sid: &str) -> (usize, String) {
    let messages = crate::web_api::reconstruct_v2_messages_only(store, sid);
    let preview = messages.iter().rev().find_map(|message| {
        let compact = message.str_any(&["content", "text"])?.split_whitespace().collect::<Vec<_>>().join(" ");
        (!compact.is_empty()).then(|| truncate_with_ellipsis(&sanitize_display_text(&compact), 96))
    }).unwrap_or_default();
    (if messages.is_empty() { session_message_count(store, sid) } else { messages.len() }, preview)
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
    let list = store.list_root_sessions(200).ok()?;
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
        _ => None,
    }
}

fn summarize_tool_args(tool_name: &str, args: &Value) -> String {
    let raw = match tool_name {
        "bash" | "shell" | "run_command" | "execute_command" | "pty_exec" => {
            nola_types::presentation::command_program_preview(args).unwrap_or_default()
        }
        "git" => {
            let (action, path) = (args.str_any(&["action"]).unwrap_or(""), args.str_any(&["path", "target"]).unwrap_or(""));
            if path.is_empty() { action.into() } else { format!("{action} {path}") }
        }
        "read_file" | "write_file" | "edit_file" | "delete_file" | "list_dir" => args.str_any(&["path", "file_path"]).unwrap_or("").into(),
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
    truncate_to_width(&single_line, 64)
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
        _ => serde_json::to_string_pretty(args).unwrap_or_default(),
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

fn format_redacted_tui_config(
    cfg: &AppliedConfig, route: &ModelRouteConfig, profile: PermissionProfile, workspace: &Path, db_path: &Path,
) -> String {
    let connections: Vec<Value> = cfg.llm.connections.iter().map(|c| json!({
        "id": c.id, "endpoint": c.endpoint, "protocol": c.protocol,
        "has_api_key": connection_has_api_key(c),
        "models": c.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>()
    })).collect();
    serde_json::to_string_pretty(&json!({
        "workspace": workspace.display().to_string(), "db_path": db_path.display().to_string(),
        "permission_profile": profile.as_canonical_str(),
        "active_route": {
            "connection_id": route.connection_id, "model": route.model, "protocol": route.protocol.as_str(),
            "endpoint": route.endpoint, "context_window": route.context_window,
            "reasoning_effort": route.reasoning_effort, "has_api_key": !route.api_key.is_empty()
        },
        "network_policy": cfg.network_policy, "max_iterations": cfg.max_iterations, "connections": connections
    })).unwrap_or_else(|_| "{}".into())
}

fn compact_outcome_notice(res: Result<Value, String>, locale: TuiLocale) -> (bool, String) {
    match res {
        Ok(val) if val["compacted"] == false => (false, locale.pick([
            "No space saved. Conversation unchanged.", "未节省上下文空间，已保留原对话。", "未節省上下文空間，已保留原對話。",
            "容量を削減できなかったため、会話をそのまま保持しました。", "공간을 절약할 수 없어 대화를 그대로 유지했습니다.",
            "Kein Platz gespart. Gespräch unverändert.", "No se ahorró espacio. Conversación sin cambios.",
            "Aucun espace gagné. Conversation inchangée.", "Место не сэкономлено. Диалог не изменён.",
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

pub(crate) fn incomplete_turn_notice(reason: &str, lang: Option<&str>) -> &'static str {
    let locale = TuiLocale::from_env_or_override(lang, None);
    match reason {
        "max_steps" => locale.pick([
            "Step limit reached before completion.", "已达到步数上限，任务尚未完成。", "已達步數上限，任務尚未完成。",
            "ステップ数の上限に達したため、タスクは未完了です。", "단계 한도에 도달해 작업이 완료되지 않았습니다.",
            "Das Schrittlimit wurde vor Abschluss erreicht.", "Se alcanzó el límite de pasos antes de terminar.",
            "La limite d’étapes a été atteinte avant la fin.", "Достигнут предел шагов. Задача не завершена.",
        ]),
        "no_progress" => locale.pick([
            "Repeated tool calls made no progress. The task stopped.", "工具重复调用后仍无进展，任务已停止。", "工具重複呼叫後仍無進展，任務已停止。",
            "ツールを繰り返し呼び出しても進展がなく、タスクを停止しました。", "도구 호출을 반복해도 진전이 없어 작업을 중단했습니다.",
            "Wiederholte Werkzeugaufrufe brachten keinen Fortschritt. Die Aufgabe wurde gestoppt.",
            "Las llamadas repetidas a herramientas no dieron resultado. La tarea se detuvo.",
            "Les appels répétés aux outils n’ont permis aucun progrès. La tâche a été arrêtée.",
            "Повторные вызовы инструментов не дали результата. Задача остановлена.",
        ]),
        _ => locale.pick([
            "The task stopped before completion.", "任务提前停止。", "任務提前停止。", "完了前にタスクが停止しました。",
            "완료 전에 작업이 중단되었습니다.", "Die Aufgabe endete vorzeitig.", "La tarea se detuvo antes de terminar.",
            "La tâche s’est arrêtée avant la fin.", "Задача остановлена до завершения.",
        ]),
    }
}

pub(crate) fn memory_revision_changed(lang: Option<&str>) -> String {
    TuiLocale::from_env_or_override(lang, None).pick([
        "Memory changed. Reload and retry.", "记忆已变更，请重新读取后重试。", "記憶已變更，請重新載入後重試。",
        "メモリが変更されました。再読み込みしてください。", "메모리가 변경되었습니다. 다시 불러오세요.",
        "Erinnerung geändert. Bitte neu laden.", "El recuerdo ha cambiado. Vuelve a cargarlo.",
        "Le souvenir a changé. Rechargez-le.", "Запись изменилась. Обновите её и повторите попытку.",
    ]).to_owned()
}

pub(crate) fn memory_not_found(id: &str, lang: Option<&str>) -> String {
    let message = TuiLocale::from_env_or_override(lang, None).pick([
        "Memory not found", "未找到记忆", "找不到記憶", "メモリが見つかりません",
        "메모리를 찾을 수 없습니다", "Erinnerung nicht gefunden", "No se encontró el recuerdo",
        "Souvenir introuvable", "Запись памяти не найдена",
    ]);
    format!("{message}: {id}")
}

// ============================================================================
// Unit Tests
// ============================================================================
