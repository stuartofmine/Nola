// SPDX-License-Identifier: Apache-2.0
//! Full interactive crossterm terminal UI for Nola v2 with:
//! - Fullscreen alternate-screen scrollable viewport (with automatic non-TTY line fallback)
//! - Non-blocking background `AgentEngine` worker + per-turn model and reasoning settings,
//!   `/guide` inbox steering, and instant `Esc`/`Ctrl+C` interruptible cancellation
//! - Clean ANSI Markdown rendering, toggleable dimmed reasoning (`/verbose`),
//!   interactive Approval (with durable session grants) & `ask_user` modals
//! - File/image attachments (`/attach`, `@<path>`, `/paste`), Tab completion,
//!   command history, EN/ZH-Hans i18n, and full 35+ slash command parity.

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
    ForceToolSet, HookRunner, HttpModelCaller, ModelCaller, PlanningState, SubagentManager,
    SubagentTaskSnapshot, TaskStatus, TodoItem,
};
use nola_llm::{CallParams, LlmClient, LlmError, PrivacyRedactor};
use nola_mcp::{
    run_interactive_oauth_flow_with_options, McpManager, DEFAULT_OAUTH_CALLBACK_TIMEOUT,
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
    extract_document_text_from_bytes, SandboxMode, ToolContext, ToolHandler, ToolRegistry,
};
use nola_types::{
    new_id, now_ms, sha256_hex, AgentRoom, ExpertPeer, FrozenSystemBlock, GoalStatus,
    HistoryMessage, HostCapabilities, MediaAttachment, MemoryItem, ModelCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStreamDelta, NormalizedModelResponse, PermissionProfile,
    Session, StructuredModelRequest, TokenUsage, ToolModelPayload,
};
use serde_json::{json, Value};

use crate::config::{
    connection_has_api_key, default_vault_path, load_active_config,
    resolve_fallback_routes, resolve_model_route, AppliedConfig, DefaultModelSelection,
};

pub(crate) mod i18n;
use i18n::{slash_command_description, TuiLocale};

const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOC_ATTACHMENT_CHARS: usize = 32_000;
const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const SLASH_COMMANDS: &[&str] = &[
    "/help",
    "/exit",
    "/quit",
    "/new",
    "/resume",
    "/sessions",
    "/compact",
    "/model",
    "/thinking",
    "/lang",
    "/allow",
    "/config",
    "/verbose",
    "/edit",
    "/cancel-edit",
    "/skills",
    "/tools",
    "/room",
    "/rooms",
    "/plan",
    "/checkpoint",
    "/checkpoints",
    "/undo",
    "/redo",
    "/diff",
    "/worktree",
    "/tasks",
    "/sidebar",
    "/focus",
    "/delegate",
    "/experts",
    "/jobs",
    "/stop",
    "/goal",
    "/goals",
    "/sources",
    "/mcp",
    "/memory",
    "/agent",
    "/guide",
    "/questions",
    "/clear",
    "/history",
    "/status",
    "/continue",
    "/export",
    "/attach",
    "/paste",
    "/copy",
    "/mouse",
];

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
            if let Ok(mut guard) = self.last_step_usage.lock() {
                *guard = Some(usage.clone());
            }
        }
    }
}

impl ModelCaller for TuiModelCaller {
    fn discloses_externally(&self, route: &ModelRouteConfig) -> bool {
        self.inner.discloses_externally(route)
    }


    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let resp = self.inner.call(route, req, stream, on_delta)?;
        self.record_usage(&resp.usage);
        Ok(resp)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let resp = self
            .inner
            .call_cancellable(route, req, call_params, stream, on_delta)?;
        self.record_usage(&resp.usage);
        Ok(resp)
    }
}

// ============================================================================
// Terminal Guards, Panic Hook & OSC 52 Clipboard
// ============================================================================

fn restore_terminal_best_effort() {
    let mut out = io::stdout();
    let _ = out.queue(Show);
    let _ = out.queue(DisableBracketedPaste);
    let _ = out.queue(DisableMouseCapture);
    let _ = out.queue(LeaveAlternateScreen);
    let _ = out.flush();
    let _ = disable_raw_mode();
}

type BoxedPanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync + 'static>;

/// Scoped panic hook that restores raw mode / alternate screen / mouse capture BEFORE
/// delegating to the original panic hook so panic diagnostics remain visible and the
/// user's terminal is never left corrupted after a crash.
struct ScopedTerminalPanicHook {
    active: Arc<AtomicBool>,
    prev_hook: Arc<Mutex<Option<BoxedPanicHook>>>,
}

impl ScopedTerminalPanicHook {
    fn install() -> Self {
        Self::install_with_cleanup(restore_terminal_best_effort)
    }

    fn install_with_cleanup<F>(cleanup: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let prev = std::panic::take_hook();
        let active = Arc::new(AtomicBool::new(true));
        let prev_hook: Arc<Mutex<Option<BoxedPanicHook>>> = Arc::new(Mutex::new(Some(prev)));
        let hook_active = Arc::clone(&active);
        let hook_prev = Arc::clone(&prev_hook);
        std::panic::set_hook(Box::new(move |info| {
            if hook_active.load(Ordering::Acquire) {
                cleanup();
            }
            if let Ok(guard) = hook_prev.lock() {
                if let Some(ref orig) = *guard {
                    orig(info);
                }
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
                if let Some(prev) = guard.take() {
                    std::panic::set_hook(prev);
                }
            }
        }
    }
}

/// Format an OSC 52 escape sequence to write `text` into the terminal clipboard.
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
        let panic_hook = ScopedTerminalPanicHook::install();
        enable_raw_mode()?;
        let mut out = io::stdout();
        out.queue(EnterAlternateScreen)?;
        if mouse_capture {
            out.queue(EnableMouseCapture)?;
        }
        out.queue(EnableBracketedPaste)?;
        out.queue(Hide)?;
        out.flush()?;
        Ok(Self {
            active: true,
            mouse_capture,
            _panic_hook: panic_hook,
        })
    }

    fn set_mouse_capture(&mut self, enabled: bool) -> io::Result<()> {
        self.mouse_capture = enabled;
        if self.active {
            let mut out = io::stdout();
            if enabled {
                out.queue(EnableMouseCapture)?;
            } else {
                out.queue(DisableMouseCapture)?;
            }
            out.flush()?;
        }
        Ok(())
    }

    fn suspend(&mut self) {
        if self.active {
            // Always disable mouse capture regardless of toggle state so drop never leaks it.
            restore_terminal_best_effort();
            self.active = false;
        }
    }


}

impl Drop for InteractiveTerminalGuard {
    fn drop(&mut self) {
        self.suspend();
    }
}

struct RawModeGuard {
    active: bool,
}

impl RawModeGuard {
    fn enter() -> Option<Self> {
        if io::stdin().is_terminal() && enable_raw_mode().is_ok() {
            Some(Self { active: true })
        } else {
            None
        }
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = disable_raw_mode();
            self.active = false;
        }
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
    if trimmed.is_empty() {
        return ParsedInput::Empty;
    }
    if let Some(escaped) = trimmed.strip_prefix("//") {
        return ParsedInput::LiteralPrompt(format!("/{escaped}"));
    }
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
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix = first.clone();
    for item in &items[1..] {
        let mut matched_bytes = 0usize;
        for (a, b) in prefix.chars().zip(item.chars()) {
            if a == b {
                matched_bytes += a.len_utf8();
            } else {
                break;
            }
        }
        prefix.truncate(matched_bytes);
        if prefix.is_empty() {
            break;
        }
    }
    prefix
}

fn complete_composer_input(
    buffer: &str,
    cursor: usize,
    expert_names: &[String],
) -> CompletionResult {
    let safe_cursor = cursor.min(buffer.len());
    let before = &buffer[..safe_cursor];

    // Find start of current whitespace-delimited token
    let token_start = before
        .rfind(char::is_whitespace)
        .map(|idx| idx + before[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let token = &before[token_start..];

    // 1. `@expert` mention completion anywhere on the line
    if let Some(prefix_name) = token.strip_prefix('@') {
        let lower = prefix_name.to_ascii_lowercase();
        let mut matches: Vec<String> = expert_names
            .iter()
            .filter(|name| name.to_ascii_lowercase().starts_with(&lower))
            .map(|name| format!("@{name}"))
            .collect();
        matches.sort();
        matches.dedup();
        return build_completion(token_start, safe_cursor, token, matches);
    }

    // 2. Leading slash command completion
    if token_start == 0 && token.starts_with('/') {
        let lower = token.to_ascii_lowercase();
        let matches: Vec<String> = SLASH_COMMANDS
            .iter()
            .filter(|c| c.starts_with(&lower))
            .map(|c| (*c).to_string())
            .collect();
        return build_completion(token_start, safe_cursor, token, matches);
    }

    // 3. Subcommand completions for common slash commands
    let trimmed_before = before.trim_start();
    if trimmed_before.starts_with('/') {
        let cmd = trimmed_before
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let sub_options: Vec<String> = match cmd.as_str() {
            "/plan" => ["on", "off", "show", "approve"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/allow" => ["workspace_auto", "cautious", "allow_all"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/thinking" => ["none", "low", "medium", "high", "automatic"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/goal" | "/goals" => ["list", "create", "run", "pause", "cancel", "status"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/worktree" => ["list", "create", "remove", "integrate"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/sources" => ["list", "add", "index", "search", "enable", "disable"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/mcp" => ["list", "tools", "auth"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/memory" => ["list", "search", "save"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/attach" => ["list", "clear"].iter().map(|s| (*s).to_string()).collect(),
            "/lang" => [
                "en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru",
            ]
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
            "/tasks" => ["list", "read", "wait", "stop"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            "/verbose" | "/sidebar" => ["on", "off"].iter().map(|s| (*s).to_string()).collect(),
            "/agent" => {
                let mut opts = vec!["clear".to_string()];
                opts.extend(expert_names.iter().cloned());
                opts
            }
            _ => Vec::new(),
        };
        if !sub_options.is_empty() {
            let lower = token.to_ascii_lowercase();
            let mut matches: Vec<String> = sub_options
                .into_iter()
                .filter(|opt| opt.to_ascii_lowercase().starts_with(&lower))
                .collect();
            matches.sort();
            matches.dedup();
            return build_completion(token_start, safe_cursor, token, matches);
        }
    }

    CompletionResult {
        replacement: None,
        candidates: Vec::new(),
    }
}

fn build_completion(
    token_start: usize,
    cursor: usize,
    current_token: &str,
    matches: Vec<String>,
) -> CompletionResult {
    if matches.is_empty() {
        return CompletionResult {
            replacement: None,
            candidates: Vec::new(),
        };
    }
    if matches.len() == 1 {
        let completed = format!("{} ", matches[0]);
        return CompletionResult {
            replacement: Some((token_start, cursor, completed)),
            candidates: matches,
        };
    }
    let lcp = longest_common_prefix(&matches);
    let replacement = if lcp.len() > current_token.len() {
        Some((token_start, cursor, lcp))
    } else {
        None
    };
    CompletionResult {
        replacement,
        candidates: matches,
    }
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
        if s.is_empty() {
            return;
        }
        self.buffer.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.history_idx = None;
    }

    fn move_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some((idx, _)) = self.buffer[..self.cursor].char_indices().next_back() {
            self.cursor = idx;
        }
    }

    fn move_right(&mut self) {
        if self.cursor >= self.buffer.len() {
            return;
        }
        if let Some(ch) = self.buffer[self.cursor..].chars().next() {
            self.cursor += ch.len_utf8();
        }
    }

    fn move_home(&mut self) {
        self.cursor = 0;
    }

    fn move_end(&mut self) {
        self.cursor = self.buffer.len();
    }

    fn move_line_home(&mut self) {
        if !self.buffer.contains('\n') {
            self.cursor = 0;
            return;
        }
        let line_start = self.buffer[..self.cursor]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        if self.cursor == line_start {
            self.cursor = 0;
        } else {
            self.cursor = line_start;
        }
    }

    fn move_line_end(&mut self) {
        if !self.buffer.contains('\n') {
            self.cursor = self.buffer.len();
            return;
        }
        let line_end = self.buffer[self.cursor..]
            .find('\n')
            .map(|rel| self.cursor + rel)
            .unwrap_or(self.buffer.len());
        if self.cursor == line_end {
            self.cursor = self.buffer.len();
        } else {
            self.cursor = line_end;
        }
    }

    /// Move cursor up one logical line in a multiline buffer.
    /// Returns `false` if already on the first line (so caller can fall back to history).
    fn move_up(&mut self) -> bool {
        let Some(cur_nl) = self.buffer[..self.cursor].rfind('\n') else {
            return false;
        };
        let cur_line_start = cur_nl + 1;
        let col_chars = self.buffer[cur_line_start..self.cursor].chars().count();
        let prev_line_start = self.buffer[..cur_nl]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let prev_line = &self.buffer[prev_line_start..cur_nl];
        let mut target = prev_line_start;
        for (i, (byte_off, ch)) in prev_line.char_indices().enumerate() {
            if i == col_chars {
                target = prev_line_start + byte_off;
                break;
            }
            target = prev_line_start + byte_off + ch.len_utf8();
        }
        self.cursor = target;
        true
    }

    /// Move cursor down one logical line in a multiline buffer.
    /// Returns `false` if already on the last line (so caller can fall back to history).
    fn move_down(&mut self) -> bool {
        let Some(next_nl_rel) = self.buffer[self.cursor..].find('\n') else {
            return false;
        };
        let cur_line_start = self.buffer[..self.cursor]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let col_chars = self.buffer[cur_line_start..self.cursor].chars().count();
        let next_line_start = self.cursor + next_nl_rel + 1;
        let next_line_end = self.buffer[next_line_start..]
            .find('\n')
            .map(|rel| next_line_start + rel)
            .unwrap_or(self.buffer.len());
        let next_line = &self.buffer[next_line_start..next_line_end];
        let mut target = next_line_start;
        for (i, (byte_off, ch)) in next_line.char_indices().enumerate() {
            if i == col_chars {
                target = next_line_start + byte_off;
                break;
            }
            target = next_line_start + byte_off + ch.len_utf8();
        }
        self.cursor = target;
        true
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some((idx, _)) = self.buffer[..self.cursor].char_indices().next_back() {
            self.buffer.drain(idx..self.cursor);
            self.cursor = idx;
            self.history_idx = None;
        }
    }

    fn delete(&mut self) {
        if self.cursor >= self.buffer.len() {
            return;
        }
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
        if self.cursor == 0 {
            return;
        }
        let before = &self.buffer[..self.cursor];
        let trimmed_end = before.trim_end_matches(char::is_whitespace).len();
        let new_cursor = if trimmed_end == 0 {
            0
        } else {
            before[..trimmed_end]
                .rfind(char::is_whitespace)
                .map(|idx| idx + before[idx..].chars().next().map_or(1, char::len_utf8))
                .unwrap_or(0)
        };
        self.buffer.drain(new_cursor..self.cursor);
        self.cursor = new_cursor;
        self.history_idx = None;
    }

    /// Readline Ctrl+U: delete from the start of the current line up to the cursor.
    fn kill_to_line_start(&mut self) {
        let line_start = self.buffer[..self.cursor]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        if line_start < self.cursor {
            self.buffer.drain(line_start..self.cursor);
            self.cursor = line_start;
            self.history_idx = None;
        }
    }

    fn kill_to_end(&mut self) {
        if self.cursor < self.buffer.len() {
            let rest = &self.buffer[self.cursor..];
            if let Some(rel_nl) = rest.find('\n') {
                if rel_nl == 0 {
                    self.buffer.drain(self.cursor..self.cursor + 1);
                } else {
                    self.buffer.drain(self.cursor..self.cursor + rel_nl);
                }
            } else {
                self.buffer.truncate(self.cursor);
            }
            self.history_idx = None;
        }
    }

    fn submit(&mut self) -> String {
        let text = self.buffer.clone();
        let trimmed = text.trim();
        if !trimmed.is_empty()
            && self
                .history
                .last()
                .map(|last| last != trimmed)
                .unwrap_or(true)
        {
            self.history.push(trimmed.to_string());
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
        self.buffer.clear();
        self.cursor = 0;
        self.history_idx = None;
        self.draft.clear();
        text
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => {
                self.draft = self.buffer.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        self.buffer = self.history[next_idx].clone();
        self.cursor = self.buffer.len();
    }

    fn history_down(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 >= self.history.len() {
            self.history_idx = None;
            self.buffer = self.draft.clone();
            self.cursor = self.buffer.len();
        } else {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            self.buffer = self.history[next_idx].clone();
            self.cursor = self.buffer.len();
        }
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
    total_lines: usize,
    first_visible_line: usize,
}

/// Row allocation for one frame; `header + viewport + overlay + attach + 1 (separator) +
/// composer + 1 (status)` never exceeds `rows` (for `rows >= 3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScreenRows {
    header: usize,
    viewport: usize,
    overlay: usize,
    attach: usize,
    composer: usize,
}

fn fit_screen_rows(
    rows: usize,
    composer_want: usize,
    overlay_want: usize,
    attach_want: usize,
) -> ScreenRows {
    // Mandatory: status bar, composer separator, one composer row.
    let mut left = rows.saturating_sub(3);
    let mut take = |want: usize| {
        let n = want.min(left);
        left -= n;
        n
    };
    let viewport_min = take(1);
    let header = take(2);
    let overlay = take(overlay_want);
    let attach = take(attach_want);
    let extra_composer = take(composer_want.saturating_sub(1));
    ScreenRows {
        header,
        viewport: viewport_min + left,
        overlay,
        attach,
        composer: 1 + extra_composer,
    }
}

fn layout_multiline_composer(
    buffer: &str,
    cursor: usize,
    avail: usize,
    max_visible_rows: usize,
) -> ComposerLayout {
    let width = avail.max(4);
    let max_rows = max_visible_rows.max(1);
    let clamped_cursor = cursor.min(buffer.len());

    let mut all_lines: Vec<String> = Vec::new();
    let mut abs_cursor_row = 0usize;
    let mut abs_cursor_col = 0usize;
    let mut cursor_placed = false;

    let mut logical_start = 0usize;
    for logical in buffer.split('\n') {
        let logical_end = logical_start + logical.len();
        let mut cur_line = String::new();
        let mut cur_w = 0usize;

        for (rel_idx, ch) in logical.char_indices() {
            let abs_idx = logical_start + rel_idx;
            if !cursor_placed && abs_idx == clamped_cursor {
                abs_cursor_row = all_lines.len();
                abs_cursor_col = cur_w;
                cursor_placed = true;
            }
            if ch == '\r' {
                continue;
            }
            let rendered_piece: Cow<'_, str> = if ch == '\t' {
                Cow::Borrowed("    ")
            } else {
                Cow::Owned(ch.to_string())
            };
            let cw = if ch == '\t' {
                4
            } else {
                char_display_width(ch)
            };
            if cur_w + cw > width && cur_w > 0 {
                all_lines.push(std::mem::take(&mut cur_line));
                cur_w = 0;
                if cursor_placed
                    && abs_cursor_row + 1 == all_lines.len()
                    && abs_idx == clamped_cursor
                {
                    abs_cursor_row = all_lines.len();
                    abs_cursor_col = 0;
                }
            }
            cur_line.push_str(&rendered_piece);
            cur_w += cw;
        }

        if !cursor_placed && clamped_cursor == logical_end {
            abs_cursor_row = all_lines.len();
            abs_cursor_col = cur_w.min(width);
            cursor_placed = true;
        }
        all_lines.push(cur_line);
        logical_start = logical_end.saturating_add(1);
    }

    if all_lines.is_empty() {
        all_lines.push(String::new());
    }
    if !cursor_placed {
        abs_cursor_row = all_lines.len().saturating_sub(1);
        abs_cursor_col =
            str_display_width(all_lines.last().map(String::as_str).unwrap_or("")).min(width);
    }

    let total_lines = all_lines.len();
    let first_visible_line = if total_lines <= max_rows {
        0
    } else {
        abs_cursor_row
            .saturating_sub(max_rows - 1)
            .min(total_lines - max_rows)
    };
    let end_visible = (first_visible_line + max_rows).min(total_lines);
    let visible_lines = all_lines[first_visible_line..end_visible].to_vec();
    let cursor_row = abs_cursor_row.saturating_sub(first_visible_line);

    ComposerLayout {
        lines: visible_lines,
        cursor_row,
        cursor_col: abs_cursor_col.min(width),
        total_lines,
        first_visible_line,
    }
}

// ============================================================================
// ANSI Markdown Renderer & Display-Width Wrapping
// ============================================================================

/// Expand `\t` into 4 spaces and strip `\r` so rendered columns match `str_display_width` exactly.
fn sanitize_display_text(s: &str) -> Cow<'_, str> {
    if !s.contains('\t') && !s.contains('\r') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' => {}
            '\t' => out.push_str("    "),
            _ => out.push(ch),
        }
    }
    Cow::Owned(out)
}

fn char_display_width(c: char) -> usize {
    if c == '\t' {
        return 4;
    }
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

fn str_display_width(s: &str) -> usize {
    let mut w = 0usize;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for esc in chars.by_ref() {
                if ('@'..='~').contains(&esc) {
                    break;
                }
            }
            continue;
        }
        w += char_display_width(c);
    }
    w
}

/// ANSI-aware truncation to exact terminal display columns.
fn truncate_to_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let clean = sanitize_display_text(s);
    let mut out = String::new();
    let mut w = 0usize;
    let mut has_sgr = false;
    let mut chars = clean.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let mut seq = String::from("\x1b[");
            chars.next();
            for esc in chars.by_ref() {
                seq.push(esc);
                if ('@'..='~').contains(&esc) {
                    break;
                }
            }
            if seq == "\x1b[0m" {
                has_sgr = false;
            } else if seq.ends_with('m') {
                has_sgr = true;
            }
            out.push_str(&seq);
            continue;
        }
        let cw = char_display_width(c);
        if w + cw > max_width {
            break;
        }
        out.push(c);
        w += cw;
    }
    if has_sgr && !out.ends_with("\x1b[0m") {
        out.push_str("\x1b[0m");
    }
    out
}

/// Render a full 4-sided rounded box (`╭─...─╮`, `│ ... │`, `╰─...─╯`) with exact column alignment.
fn render_rounded_box(
    border_sgr: &str,
    title: &str,
    body_lines: &[String],
    footer_hint: Option<&str>,
    box_width: usize,
) -> Vec<String> {
    let total_w = box_width.max(20);
    let inner_w = total_w.saturating_sub(4); // "│ " + content + " │"
    let mut out = Vec::with_capacity(body_lines.len() + 2);

    // Top border: ╭─ <title> ──────╮
    let top = if title.is_empty() {
        format!("{border_sgr}╭{}╮\x1b[0m", "─".repeat(total_w - 2))
    } else {
        let max_title_w = total_w.saturating_sub(6);
        let clipped_title = truncate_to_width(title, max_title_w);
        let tw = str_display_width(&clipped_title);
        let fill = total_w.saturating_sub(5 + tw); // "╭─ " (3) + title + " " (1) + "╮" (1)
        format!(
            "{border_sgr}╭─ \x1b[1m{clipped_title}\x1b[0m{border_sgr} {}╮\x1b[0m",
            "─".repeat(fill)
        )
    };
    out.push(top);

    // Body rows: │ <content padded to inner_w> │
    for row in body_lines {
        let clipped = truncate_to_width(row, inner_w);
        let vw = str_display_width(&clipped);
        let pad = inner_w.saturating_sub(vw);
        out.push(format!(
            "{border_sgr}│\x1b[0m {clipped}{} {border_sgr}│\x1b[0m",
            " ".repeat(pad)
        ));
    }

    // Bottom border: ╰─ <footer_hint> ──────╯
    let bottom = match footer_hint.filter(|h| !h.is_empty()) {
        Some(hint) => {
            let max_hint_w = total_w.saturating_sub(6);
            let clipped_hint = truncate_to_width(hint, max_hint_w);
            let hw = str_display_width(&clipped_hint);
            let fill = total_w.saturating_sub(5 + hw);
            format!(
                "{border_sgr}╰─ \x1b[2m{clipped_hint}\x1b[0m{border_sgr} {}╯\x1b[0m",
                "─".repeat(fill)
            )
        }
        None => format!("{border_sgr}╰{}╯\x1b[0m", "─".repeat(total_w - 2)),
    };
    out.push(bottom);
    out
}

/// Render a user prompt block with a subtle full-width background tint and left accent bar (no "You" label).
fn render_user_tinted_lines(body: &str, width: usize) -> Vec<String> {
    let total_w = width.max(20);
    let text_w = total_w.saturating_sub(4).max(12); // "▎ " (2) + text + " " (1) + right margin (1)
    let mut wrapped: Vec<String> = Vec::new();
    for raw_line in body.lines() {
        if raw_line.is_empty() {
            wrapped.push(String::new());
        } else {
            wrapped.extend(wrap_ansi_line(raw_line, text_w));
        }
    }
    if wrapped.is_empty() {
        wrapped.push(String::new());
    }
    let bg = "\x1b[48;5;236m";
    let accent = "\x1b[38;5;75m";
    let fg = "\x1b[38;5;255m";
    let mut out = Vec::with_capacity(wrapped.len());
    for line in wrapped {
        let clipped = truncate_to_width(&line, text_w);
        let vw = str_display_width(&clipped);
        let pad = total_w.saturating_sub(2 + vw);
        out.push(format!(
            "{bg}{accent}▎ {fg}{clipped}{}\x1b[0m",
            " ".repeat(pad)
        ));
    }
    out
}

fn wrap_ansi_line(line: &str, max_width: usize) -> Vec<String> {
    let width = max_width.max(8);
    let clean = sanitize_display_text(line);
    if str_display_width(&clean) <= width {
        return vec![clean.into_owned()];
    }
    let mut result = Vec::new();
    let mut current = String::new();
    let mut cur_width = 0usize;
    let mut active_sgr = String::new();

    let mut chars = clean.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let mut seq = String::from("\x1b[");
            chars.next();
            for esc in chars.by_ref() {
                seq.push(esc);
                if ('@'..='~').contains(&esc) {
                    break;
                }
            }
            if seq == "\x1b[0m" {
                active_sgr.clear();
            } else if seq.ends_with('m') {
                active_sgr.push_str(&seq);
            }
            current.push_str(&seq);
            continue;
        }
        let cw = char_display_width(c);
        if cur_width + cw > width && cur_width > 0 {
            if !active_sgr.is_empty() {
                current.push_str("\x1b[0m");
            }
            result.push(std::mem::take(&mut current));
            if !active_sgr.is_empty() {
                current.push_str(&active_sgr);
            }
            cur_width = 0;
        }
        current.push(c);
        cur_width += cw;
    }
    if !current.is_empty() || result.is_empty() {
        if !active_sgr.is_empty() && !current.ends_with("\x1b[0m") {
            current.push_str("\x1b[0m");
        }
        result.push(current);
    }
    result
}

/// ANSI-aware truncation to exact terminal display columns, with trailing `…` if clipped.
fn truncate_with_ellipsis(s: &str, max_width: usize) -> String {
    let clean = sanitize_display_text(s);
    if str_display_width(&clean) <= max_width {
        return clean.into_owned();
    }
    if max_width <= 1 {
        return truncate_to_width(&clean, max_width);
    }
    let clipped = truncate_to_width(&clean, max_width - 1);
    format!("{clipped}…")
}

/// Abbreviate a filesystem path by collapsing `$HOME` to `~` and middle-truncating with `…`.
fn abbreviate_path_with_ellipsis(path: &Path, max_width: usize) -> String {
    let raw = path.display().to_string();
    let display = if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() && raw.starts_with(&home) {
            let rest = &raw[home.len()..];
            if rest.is_empty() || rest.starts_with('/') {
                format!("~{rest}")
            } else {
                raw
            }
        } else {
            raw
        }
    } else {
        raw
    };
    if str_display_width(&display) <= max_width || max_width < 8 {
        return truncate_with_ellipsis(&display, max_width);
    }
    let keep_tail = (max_width / 2).max(4);
    let keep_head = max_width.saturating_sub(keep_tail + 1).max(3);
    let head = truncate_to_width(&display, keep_head);
    // Collect trailing characters fitting within `keep_tail` columns
    let mut tail_chars = Vec::new();
    let mut tw = 0usize;
    for ch in display.chars().rev() {
        let cw = char_display_width(ch);
        if tw + cw > keep_tail {
            break;
        }
        tail_chars.push(ch);
        tw += cw;
    }
    tail_chars.reverse();
    let tail: String = tail_chars.into_iter().collect();
    format!("{head}…{tail}")
}

fn render_inline_markdown_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 24);
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    let mut in_bold = false;
    let mut in_italic = false;
    let mut in_code = false;

    while i < chars.len() {
        if chars[i] == '`' {
            in_code = !in_code;
            if in_code {
                out.push_str("\x1b[48;5;237;38;5;222m ");
            } else {
                out.push_str(" \x1b[0m");
                if in_bold {
                    out.push_str("\x1b[1m");
                }
                if in_italic {
                    out.push_str("\x1b[3m");
                }
            }
            i += 1;
            continue;
        }
        if !in_code && chars[i] == '[' {
            // Markdown link: [label](url)
            if let Some(close_bracket) = chars[i + 1..].iter().position(|&c| c == ']') {
                let cb_idx = i + 1 + close_bracket;
                if cb_idx + 1 < chars.len() && chars[cb_idx + 1] == '(' {
                    if let Some(close_paren) = chars[cb_idx + 2..].iter().position(|&c| c == ')') {
                        let cp_idx = cb_idx + 2 + close_paren;
                        let label: String = chars[i + 1..cb_idx].iter().collect();
                        let url: String = chars[cb_idx + 2..cp_idx].iter().collect();
                        if !label.is_empty()
                            && !url.is_empty()
                            && !url.contains(char::is_whitespace)
                        {
                            out.push_str(&format!(
                                "\x1b[4;36m{label}\x1b[0m \x1b[2m({url})\x1b[0m"
                            ));
                            if in_bold {
                                out.push_str("\x1b[1m");
                            }
                            if in_italic {
                                out.push_str("\x1b[3m");
                            }
                            i = cp_idx + 1;
                            continue;
                        }
                    }
                }
            }
        }
        if !in_code && i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            in_bold = !in_bold;
            if in_bold {
                out.push_str("\x1b[1m");
            } else {
                out.push_str("\x1b[22m");
            }
            i += 2;
            continue;
        }
        if !in_code && chars[i] == '*' {
            let prev_is_space = i == 0 || chars[i - 1].is_whitespace();
            let next_is_space = i + 1 >= chars.len() || chars[i + 1].is_whitespace();
            if (!in_italic && !next_is_space) || (in_italic && !prev_is_space) {
                in_italic = !in_italic;
                if in_italic {
                    out.push_str("\x1b[3m");
                } else {
                    out.push_str("\x1b[23m");
                }
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    if in_bold || in_italic || in_code {
        if in_code {
            out.push(' ');
        }
        out.push_str("\x1b[0m");
    }
    out
}

fn is_markdown_hr(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn split_table_cells(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    if !t.contains('|') {
        return None;
    }
    let stripped = t.strip_prefix('|').unwrap_or(t);
    let stripped = stripped.strip_suffix('|').unwrap_or(stripped);
    let cells: Vec<String> = stripped.split('|').map(|c| c.trim().to_string()).collect();
    if cells.len() >= 2 {
        Some(cells)
    } else {
        None
    }
}

fn is_table_separator_row(line: &str) -> bool {
    let Some(cells) = split_table_cells(line) else {
        return false;
    };
    cells.iter().all(|cell| {
        let c = cell.trim();
        !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')) && c.contains('-')
    })
}

fn render_markdown_table_ansi(rows: &[Vec<String>], max_width: usize) -> Vec<String> {
    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if col_count == 0 {
        return Vec::new();
    }
    let border = "\x1b[38;5;240m";
    let overhead = 3 * col_count + 1;
    let avail = max_width.saturating_sub(overhead).max(col_count * 3);
    let mut col_widths = vec![3usize; col_count];
    for row in rows {
        for (idx, cell) in row.iter().enumerate() {
            let styled = render_inline_markdown_ansi(cell);
            col_widths[idx] = col_widths[idx].max(str_display_width(&styled));
        }
    }
    let sum_w: usize = col_widths.iter().sum();
    if sum_w > avail {
        let mut excess = sum_w - avail;
        while excess > 0 {
            if let Some((max_i, &max_val)) = col_widths.iter().enumerate().max_by_key(|&(_, w)| w) {
                if max_val <= 4 {
                    break;
                }
                col_widths[max_i] -= 1;
                excess -= 1;
            } else {
                break;
            }
        }
    }

    let make_rule = |left: &str, mid: &str, right: &str| -> String {
        let segs: Vec<String> = col_widths.iter().map(|&w| "─".repeat(w + 2)).collect();
        format!("{border}{left}{}{right}\x1b[0m", segs.join(mid))
    };

    let mut out = Vec::with_capacity(rows.len() + 3);
    out.push(make_rule("┌", "┬", "┐"));
    for (r_idx, row) in rows.iter().enumerate() {
        let mut line = format!("{border}│\x1b[0m");
        for (c_idx, &cw) in col_widths.iter().enumerate() {
            let raw_cell = row.get(c_idx).map(|s| s.as_str()).unwrap_or("");
            let styled = render_inline_markdown_ansi(raw_cell);
            let clipped = truncate_with_ellipsis(&styled, cw);
            let vw = str_display_width(&clipped);
            let pad = cw.saturating_sub(vw);
            if r_idx == 0 {
                line.push_str(&format!(
                    " \x1b[1;38;5;255m{clipped}\x1b[0m{} {border}│\x1b[0m",
                    " ".repeat(pad)
                ));
            } else {
                line.push_str(&format!(" {clipped}{} {border}│\x1b[0m", " ".repeat(pad)));
            }
        }
        out.push(line);
        if r_idx == 0 && rows.len() > 1 {
            out.push(make_rule("├", "┼", "┤"));
        }
    }
    out.push(make_rule("└", "┴", "┘"));
    out
}

fn parse_ordered_list_prefix(trimmed: &str) -> Option<(&str, &str)> {
    let dot_idx = trimmed.find(". ")?;
    if dot_idx == 0 || dot_idx > 4 {
        return None;
    }
    let num = &trimmed[..dot_idx];
    if num.chars().all(|c| c.is_ascii_digit()) {
        Some((num, &trimmed[dot_idx + 2..]))
    } else {
        None
    }
}

fn render_markdown_ansi(markdown: &str, width: usize) -> Vec<String> {
    let safe_w = width.max(20);
    let mut lines = Vec::new();
    let mut in_code_block = false;
    let mut code_lang = String::new();
    let mut code_lines: Vec<String> = Vec::new();
    let raw_lines: Vec<&str> = markdown.lines().collect();
    let mut idx = 0usize;

    while idx < raw_lines.len() {
        let raw_line = raw_lines[idx];
        let trimmed = raw_line.trim_start();
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            if !in_code_block {
                in_code_block = true;
                let lang = fence_rest.trim();
                code_lang = if lang.is_empty() {
                    "code".to_string()
                } else {
                    lang.to_string()
                };
                code_lines.clear();
            } else {
                in_code_block = false;
                let inner_w = safe_w.saturating_sub(4).max(16);
                let mut wrapped_code = Vec::new();
                for cl in &code_lines {
                    for wline in wrap_ansi_line(&format!("\x1b[38;5;252m{cl}\x1b[0m"), inner_w) {
                        wrapped_code.push(wline);
                    }
                }
                if wrapped_code.is_empty() {
                    wrapped_code.push(String::new());
                }
                let header = if code_lines.is_empty() {
                    code_lang.clone()
                } else {
                    format!("{code_lang} · {} lines", code_lines.len())
                };
                lines.extend(render_rounded_box(
                    "\x1b[38;5;240m",
                    &header,
                    &wrapped_code,
                    None,
                    safe_w,
                ));
                code_lines.clear();
            }
            idx += 1;
            continue;
        }

        if in_code_block {
            code_lines.push(raw_line.to_string());
            idx += 1;
            continue;
        }

        // GFM Table block: header row followed by |---|---| separator
        if idx + 1 < raw_lines.len() && is_table_separator_row(raw_lines[idx + 1]) {
            if let Some(header_cells) = split_table_cells(raw_line) {
                let mut table_rows = vec![header_cells];
                idx += 2;
                while idx < raw_lines.len() {
                    if let Some(row_cells) = split_table_cells(raw_lines[idx]) {
                        table_rows.push(row_cells);
                        idx += 1;
                    } else {
                        break;
                    }
                }
                lines.extend(render_markdown_table_ansi(&table_rows, safe_w));
                continue;
            }
        }

        if is_markdown_hr(trimmed) {
            lines.push(format!("\x1b[38;5;238m{}\x1b[0m", "─".repeat(safe_w)));
        } else if let Some(h) = trimmed.strip_prefix("### ") {
            let styled = format!("\x1b[1;36m### {}\x1b[0m", render_inline_markdown_ansi(h));
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else if let Some(h) = trimmed.strip_prefix("## ") {
            let styled = format!("\x1b[1;34m## {}\x1b[0m", render_inline_markdown_ansi(h));
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else if let Some(h) = trimmed.strip_prefix("# ") {
            let styled = format!("\x1b[1;35m# {}\x1b[0m", render_inline_markdown_ansi(h));
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else if let Some(q) = trimmed.strip_prefix("> ") {
            let styled = format!(
                "\x1b[38;5;242m▎\x1b[0m \x1b[2m{}\x1b[0m",
                render_inline_markdown_ansi(q)
            );
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else if let Some((num, item)) = parse_ordered_list_prefix(trimmed) {
            let indent_len = raw_line.len().saturating_sub(trimmed.len());
            let indent = &raw_line[..indent_len];
            let styled = format!(
                "{indent}\x1b[36m{num}.\x1b[0m {}",
                render_inline_markdown_ansi(item)
            );
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let indent_len = raw_line.len().saturating_sub(trimmed.len());
            let indent = &raw_line[..indent_len];
            let styled = format!(
                "{indent}\x1b[36m•\x1b[0m {}",
                render_inline_markdown_ansi(item)
            );
            lines.extend(wrap_ansi_line(&styled, safe_w));
        } else {
            let styled = render_inline_markdown_ansi(raw_line);
            lines.extend(wrap_ansi_line(&styled, safe_w));
        }
        idx += 1;
    }

    if in_code_block {
        let inner_w = safe_w.saturating_sub(4).max(16);
        let mut wrapped_code = Vec::new();
        for cl in &code_lines {
            for wline in wrap_ansi_line(&format!("\x1b[38;5;252m{cl}\x1b[0m"), inner_w) {
                wrapped_code.push(wline);
            }
        }
        if wrapped_code.is_empty() {
            wrapped_code.push(String::new());
        }
        lines.extend(render_rounded_box(
            "\x1b[38;5;240m",
            &code_lang,
            &wrapped_code,
            None,
            safe_w,
        ));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

// ============================================================================
// Base64, Image Sniffing, File Attachments & Clipboard Helpers
// ============================================================================

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn sniff_image_mime(filename: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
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

fn resolve_attachment_path(workspace: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        p
    } else {
        workspace.join(p)
    }
}

fn load_file_attachment(workspace: &Path, raw_path: &str) -> Result<PendingAttachment, String> {
    let path = resolve_attachment_path(workspace, raw_path);
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let meta =
        fs::metadata(&path).map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "file '{}' exceeds 16 MiB attachment limit",
            path.display()
        ));
    }
    let bytes = fs::read(&path).map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment")
        .to_string();

    if let Some(mime) = sniff_image_mime(&filename, &bytes) {
        let media = MediaAttachment {
            mime_type: mime.to_string(),
            filename: filename.clone(),
            bytes_base64: encode_base64(&bytes),
            sha256: sha256_hex(&bytes),
            raw_bytes_len: bytes.len(),
        };
        return Ok(PendingAttachment {
            display_name: format!("{filename} ({mime}, {} KB)", bytes.len().div_ceil(1024)),
            kind: AttachmentKind::Image(media),
        });
    }

    let extracted = extract_document_text_from_bytes(&filename, "", &bytes).ok_or_else(|| {
        format!(
            "unsupported binary file '{}' (supported: PNG/JPEG/GIF/WEBP images, UTF-8 text, PDF, DOCX, XLSX)",
            filename
        )
    })?;
    let truncated: String = extracted.chars().take(MAX_DOC_ATTACHMENT_CHARS).collect();
    Ok(PendingAttachment {
        display_name: format!("{filename} ({} chars)", truncated.chars().count()),
        kind: AttachmentKind::Document {
            filename,
            text: truncated,
        },
    })
}

fn extract_inline_path_attachments(
    workspace: &Path,
    prompt: &str,
    expert_names: &[String],
) -> (Vec<PendingAttachment>, Vec<String>) {
    let mut attachments = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = BTreeSet::new();

    for raw_tok in prompt.split_whitespace() {
        let Some(after_at) = raw_tok.strip_prefix('@') else {
            continue;
        };
        let cleaned = after_at.trim_end_matches([',', ';', ')', ']', '.']);
        if cleaned.is_empty() {
            continue;
        }
        if expert_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(cleaned))
        {
            continue;
        }
        let candidate = resolve_attachment_path(workspace, cleaned);
        if candidate.is_file() && seen.insert(candidate.clone()) {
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
    // 1. On macOS, check for image on clipboard via osascript -> temp PNG
    if cfg!(target_os = "macos") && find_binary_on_path("osascript").is_some() {
        let tmp_png = std::env::temp_dir().join(format!("nola-clip-{}.png", new_id()));
        let _cleanup = TempFileCleanupGuard(tmp_png.clone());
        if let Ok(out) = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "try",
                "-e",
                "set theData to the clipboard as «class PNGf»",
                "-e",
                "set p to POSIX file (item 1 of argv)",
                "-e",
                "set outFile to open for access p with write permission",
                "-e",
                "write theData to outFile",
                "-e",
                "close access outFile",
                "-e",
                "return \"ok\"",
                "-e",
                "on error",
                "-e",
                "try",
                "-e",
                "close access outFile",
                "-e",
                "end try",
                "-e",
                "return \"none\"",
                "-e",
                "end try",
                "-e",
                "end run",
                "--",
            ])
            .arg(&tmp_png)
            .output()
        {
            if out.status.success()
                && String::from_utf8_lossy(&out.stdout).trim() == "ok"
                && tmp_png.is_file()
            {
                if let Ok(bytes) = fs::read(&tmp_png) {
                    if !bytes.is_empty() && bytes.len() <= MAX_ATTACHMENT_BYTES {
                        let media = MediaAttachment {
                            mime_type: "image/png".to_string(),
                            filename: "clipboard.png".to_string(),
                            bytes_base64: encode_base64(&bytes),
                            sha256: sha256_hex(&bytes),
                            raw_bytes_len: bytes.len(),
                        };
                        return Ok(ClipboardPayload::Image(PendingAttachment {
                            display_name: format!(
                                "clipboard.png (image/png, {} KB)",
                                bytes.len().div_ceil(1024)
                            ),
                            kind: AttachmentKind::Image(media),
                        }));
                    }
                }
            }
        }
    }

    // 2. Fallback to text clipboard (`pbpaste`, `wl-paste`, or `xclip`)
    let text_cmds: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbpaste", &[])]
    } else {
        &[
            ("wl-paste", &["-n"]),
            ("xclip", &["-o", "-selection", "clipboard"]),
        ]
    };
    for (bin, args) in text_cmds {
        if find_binary_on_path(bin).is_none() {
            continue;
        }
        if let Ok(out) = Command::new(bin).args(*args).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).to_string();
                if !text.trim().is_empty() {
                    return Ok(ClipboardPayload::Text(text));
                }
                return Err("clipboard is empty".to_string());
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
    ApprovalRequest {
        session_id: String,
        tool_name: String,
        target_key: String,
        summary: String,
        reason: String,
        reply: mpsc::Sender<ApprovalChoice>,
    },
    UserQuestion {
        session_id: String,
        id: String,
        question: String,
        options: Vec<String>,
        reply: mpsc::Sender<Option<String>>,
    },
    TurnFinished {
        prompt: String,
        result: Result<AgentRunResult, String>,
    },
    Notice {
        is_error: bool,
        text: String,
    },
    AssistantEntry {
        title: String,
        body: String,
    },
    SubagentUpdate(SubagentTaskSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    Model,
    Thinking,
    Permission,
    Expert,
    Session,
    Language,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PickerItem {
    value: String,
    label: String,
    detail: String,
    is_current: bool,
}

#[derive(Debug, Clone)]
struct PickerState {
    kind: PickerKind,
    title: String,
    items: Vec<PickerItem>,
    selected: usize,
    scroll: usize,
    filter: ComposerState,
}

impl PickerState {
    fn new(kind: PickerKind, title: String, items: Vec<PickerItem>) -> Self {
        let initial_selected = items.iter().position(|it| it.is_current).unwrap_or(0);
        Self {
            kind,
            title,
            items,
            selected: initial_selected,
            scroll: 0,
            filter: ComposerState::default(),
        }
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.filter.buffer.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..self.items.len()).collect();
        }
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.label.to_ascii_lowercase().contains(&q)
                    || item.value.to_ascii_lowercase().contains(&q)
                    || item.detail.to_ascii_lowercase().contains(&q)
            })
            .map(|(idx, _)| idx)
            .collect()
    }

    fn clamp_selection(&mut self, max_visible: usize) {
        let count = self.filtered_indices().len();
        if count == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= count {
            self.selected = count - 1;
        }
        let window = max_visible.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + window {
            self.scroll = self.selected + 1 - window;
        }
        let max_scroll = count.saturating_sub(window);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn move_up(&mut self, step: usize) {
        let count = self.filtered_indices().len();
        if count == 0 {
            return;
        }
        if step == 1 && self.selected == 0 {
            self.selected = count - 1;
        } else {
            self.selected = self.selected.saturating_sub(step);
        }
        self.clamp_selection(10);
    }

    fn move_down(&mut self, step: usize) {
        let count = self.filtered_indices().len();
        if count == 0 {
            return;
        }
        if step == 1 && self.selected + 1 >= count {
            self.selected = 0;
        } else {
            self.selected = (self.selected + step).min(count - 1);
        }
        self.clamp_selection(10);
    }

    fn selected_item(&self) -> Option<&PickerItem> {
        let filtered = self.filtered_indices();
        let idx = *filtered.get(self.selected)?;
        self.items.get(idx)
    }
}

enum ActiveModal {
    Approval {
        tool_name: String,
        target_key: String,
        summary: String,
        reason: String,
        selected: usize,
        reply: mpsc::Sender<ApprovalChoice>,
    },
    AskUser {
        id: String,
        question: String,
        options: Vec<String>,
        input: ComposerState,
        reply: mpsc::Sender<Option<String>>,
    },
    Picker(PickerState),
}

#[derive(Debug, Clone)]
enum TranscriptKind {
    User,
    Assistant,
    Reasoning,
    Tool { is_error: bool, arguments: Option<String> },
    System,
    Error,
}

struct ActiveToolCall {
    call_id: String,
    name: String,
    preview: String,
    started: Instant,
    arguments: String,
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

struct TuiApp {
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace: PathBuf,
    git_root: Option<PathBuf>,
    git_branch: Option<String>,
    db_path: PathBuf,
    cfg: AppliedConfig,
    live_route: Arc<Mutex<ModelRouteConfig>>,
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
    cancel: Arc<AtomicBool>,
    session_grants: Arc<Mutex<BTreeSet<(String, String)>>>,
    pending_questions: Arc<Mutex<Vec<PendingQuestionRecord>>>,
    session_inbox: Arc<Mutex<Vec<String>>>,
    active_expert: Option<ActiveExpert>,
    pending_attachments: Vec<PendingAttachment>,
    session_drafts: HashMap<String, SessionDraft>,
    verbose_tools: bool,
    locale: TuiLocale,
    running: bool,
    turn_started_at: Option<Instant>,
    active_tools: Vec<ActiveToolCall>,
    spinner_idx: usize,
    transcript: Vec<TranscriptEntry>,
    entry_render_cache: Vec<Option<(usize, bool, Vec<String>)>>,
    streaming_text: String,
    streaming_reasoning: String,
    scroll_offset: usize,
    auto_follow: bool,
    last_rendered_line_count: usize,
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
    last_ctrl_c_while_running: Option<Instant>,
    editing_turn: Option<(i64, i64, String)>,
    interactive: bool,
    mouse_capture_enabled: bool,
    pending_mouse_capture: Option<bool>,
    terminate_signal: Arc<AtomicBool>,
}

impl TuiApp {
    fn route_snapshot(&self) -> ModelRouteConfig {
        self.live_route.lock().unwrap().clone()
    }

    fn update_route(&self, next: ModelRouteConfig) {
        *self.live_route.lock().unwrap() = next.clone();
        self.subagents
            .configure_parent(next, self.base_policy.clone());
    }

    fn build_approval_callback(&self) -> ApprovalCallback {
        let grants = Arc::clone(&self.session_grants);
        let store_for_grant = self.store.clone();
        let ws_for_grant = self.workspace.clone();
        let sid_for_grant = self.session_id.clone();
        let cancel_for_prompt = Arc::clone(&self.cancel);
        let tx_for_approval = self.worker_tx.clone();
        let interactive_mode = self.interactive;
        let locale_for_approval = self.locale;

        Arc::new(
            move |spec: &nola_types::ToolSpec, args: &Value, reason: &str| {
                let approval_meta =
                    nola_engine::classify_approval_metadata(&spec.schema.name, args, reason);
                let target_key = extract_target_key(&spec.schema.name, args);
                let grant_prefix = extract_session_grant_key(&spec.schema.name, args);
                let exact_key = (spec.schema.name.clone(), target_key.clone());
                let prefix_key = (spec.schema.name.clone(), grant_prefix.clone());
                if approval_meta.allow_session_grant {
                    let guard = grants.lock().unwrap();
                    if guard.contains(&exact_key) || guard.contains(&prefix_key) {
                        return true;
                    }
                }
                let display_target = format_approval_target(&spec.schema.name, args);
                let summary = format_permission_summary(&spec.schema.name, &display_target, args);

                let choice = if interactive_mode {
                    let (reply_tx, reply_rx) = mpsc::channel();
                    if tx_for_approval
                        .send(WorkerMsg::ApprovalRequest {
                            session_id: sid_for_grant.clone(),
                            tool_name: spec.schema.name.clone(),
                            target_key: display_target.clone(),
                            summary,
                            reason: reason.to_string(),
                            reply: reply_tx,
                        })
                        .is_err()
                    {
                        return false;
                    }
                    reply_rx.recv().unwrap_or(ApprovalChoice::Deny)
                } else {
                    prompt_approval_line_mode(
                        &spec.schema.name,
                        &display_target,
                        &summary,
                        reason,
                        TuiLocale::detect(),
                    )
                };

                match choice {
                    ApprovalChoice::AllowOnce => true,
                    ApprovalChoice::AllowForTargetInSession => {
                        if approval_meta.allow_session_grant {
                            {
                                let mut guard = grants.lock().unwrap();
                                guard.insert(exact_key);
                                guard.insert(prefix_key);
                            }
                            let _ = nola_engine::policy::persist_session_target_approval(
                                &store_for_grant,
                                &sid_for_grant,
                                &ws_for_grant,
                                &spec.schema.name,
                                args,
                            );
                        }
                        true
                    }
                    ApprovalChoice::AllowAlways => {
                        if approval_meta.allow_session_grant {
                            {
                                let mut guard = grants.lock().unwrap();
                                guard.insert(exact_key);
                                guard.insert(prefix_key);
                            }
                            crate::web_api::persist_always_allow_rule(
                                &store_for_grant,
                                &ws_for_grant,
                                &spec.schema.name,
                                args,
                            );
                            let _ = nola_engine::policy::persist_session_target_approval(
                                &store_for_grant,
                                &sid_for_grant,
                                &ws_for_grant,
                                &spec.schema.name,
                                args,
                            );
                        }
                        true
                    }
                    ApprovalChoice::AllowAllInSession => {
                        persist_session_profile(
                            &store_for_grant,
                            &sid_for_grant,
                            PermissionProfile::AllowAll,
                        ).is_ok()
                    }
                    ApprovalChoice::ReturnToInput => {
                        cancel_for_prompt.store(true, Ordering::SeqCst);
                        let _ = tx_for_approval.send(WorkerMsg::Notice {
                            is_error: false,
                            text: locale_for_approval
                                .format_paused_before(&spec.schema.name, &display_target),
                        });
                        false
                    }
                    ApprovalChoice::Deny => {
                        let _ = tx_for_approval.send(WorkerMsg::Notice {
                            is_error: false,
                            text: locale_for_approval
                                .format_denied_tool(&spec.schema.name, &display_target),
                        });
                        false
                    }
                }
            },
        )
    }

    fn push_entry(
        &mut self,
        kind: TranscriptKind,
        title: impl Into<String>,
        body: impl Into<String>,
    ) {
        let entry = TranscriptEntry {
            kind,
            title: title.into(),
            body: body.into(),
        };
        if !self.interactive {
            print_entry_line_mode(&entry, self.locale);
        }
        self.transcript.push(entry);
        self.entry_render_cache.push(None);
        if self.auto_follow {
            self.scroll_offset = 0;
        }
    }

    fn clear_transcript(&mut self) {
        self.transcript.clear();
        self.entry_render_cache.clear();
        self.scroll_offset = 0;
        self.auto_follow = true;
        self.last_rendered_line_count = 0;
    }

    /// Hold the user's exact reading viewport rock-steady while new lines stream in
    /// whenever `!self.auto_follow`, by growing `scroll_offset` by the added line delta.
    fn reconcile_scroll_anchor(&mut self, new_total_lines: usize, viewport_height: usize) {
        let max_scroll = new_total_lines.saturating_sub(viewport_height);
        if self.auto_follow {
            self.scroll_offset = 0;
        } else {
            if new_total_lines > self.last_rendered_line_count && self.last_rendered_line_count > 0
            {
                let added = new_total_lines - self.last_rendered_line_count;
                self.scroll_offset = self.scroll_offset.saturating_add(added);
            }
            if self.scroll_offset > max_scroll {
                self.scroll_offset = max_scroll;
            }
        }
        self.last_rendered_line_count = new_total_lines;
    }

    fn push_system(&mut self, msg: impl Into<String>) {
        self.push_entry(TranscriptKind::System, "", msg);
    }

    fn push_error(&mut self, msg: impl Into<String>) {
        self.push_entry(TranscriptKind::Error, "ERR", msg);
    }

    fn callable_experts(&self) -> Result<Vec<ExpertPeer>, String> {
        let records = self
            .suite
            .list_records::<Value>("expert_peer")
            .map_err(|e| e.to_string())?;
        records
            .into_iter()
            .filter(nola_engine::subagents::is_callable_expert_record)
            .map(|value| serde_json::from_value(value).map_err(|e| e.to_string()))
            .collect()
    }

    fn resolve_expert(&self, target: &str) -> Result<Option<ExpertPeer>, String> {
        use nola_engine::subagents::find_callable_expert;
        if let Some((peer, _)) = find_callable_expert(&self.store, target)? {
            return Ok(Some(peer));
        }
        if target.contains('_') {
            if let Some((peer, _)) = find_callable_expert(&self.store, &target.replace('_', " "))? {
                return Ok(Some(peer));
            }
        }
        let Some(template) = built_in_role_templates().into_iter().find(|t| {
            ["id", "name"].iter().any(|k| {
                t[*k]
                    .as_str()
                    .is_some_and(|v| v.eq_ignore_ascii_case(target))
            })
        }) else {
            return Ok(None);
        };
        let id = format!("builtin-{}", template["id"].as_str().unwrap_or_default());
        if self
            .store
            .get_module_record::<Value>("expert_peer", &id)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            let mut payload = template.clone();
            payload["allowed_tools"] = template["suggested_tools"].clone();
            payload["expected_agent_revision"] = json!(0);
            if let Err((code, error)) = self.suite.save_expert(&id, &payload, "specialist") {
                if code != "revision_conflict" {
                    return Err(error);
                }
            }
        }
        Ok(find_callable_expert(&self.store, &id)?.map(|(peer, _)| peer))
    }

    fn selected_experts_for_turn(&self, prompt: &str) -> Result<BTreeSet<String>, String> {
        let mut selected = BTreeSet::new();
        for token in prompt
            .split_whitespace()
            .filter_map(|token| token.strip_prefix('@'))
        {
            let target = token.trim_end_matches([
                ',', ';', ')', ']', '.', '!', '?', ':', '，', '。', '！', '？', '、', '：',
            ]);
            if let Some(peer) = self.resolve_expert(target)? {
                selected.insert(peer.id);
            }
        }
        if let Some(active) = &self.active_expert {
            let peer = self.resolve_expert(&active.id)?.ok_or_else(|| {
                format!(
                    "{}: {}",
                    self.locale.pick([
                        "Expert unavailable",
                        "专家不可用",
                        "專家無法使用",
                        "専門家を利用できません",
                        "전문가를 사용할 수 없습니다",
                        "Experte nicht verfügbar",
                        "Experto no disponible",
                        "Expert indisponible",
                        "Эксперт недоступен",
                    ]),
                    active.name
                )
            })?;
            selected.insert(peer.id);
        }
        Ok(selected)
    }

    fn known_expert_names(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for tpl in built_in_role_templates() {
            if let Some(id) = tpl.get("id").and_then(|v| v.as_str()) {
                names.insert(id.to_string());
            }
        }
        if let Ok(peers) = self.callable_experts() {
            for p in peers {
                if !p.name.trim().is_empty() {
                    names.insert(p.id);
                    names.insert(p.name.replace(' ', "_"));
                }
            }
        }
        names.into_iter().collect()
    }

    fn parse_session_todos(raw: Value) -> Vec<TodoItem> {
        serde_json::from_value::<Vec<TodoItem>>(raw).unwrap_or_default()
    }

    fn refresh_cached_runtime_state(&mut self) {
        self.sync_workspace_from_store();
        self.cached_plan_mode = is_plan_mode(&self.store, &self.session_id);
        self.cached_subagents = self.subagents.list_for_parent(&self.session_id);
        self.cached_todos =
            Self::parse_session_todos(load_session_todos(&self.store, &self.session_id));
        self.last_runtime_sync = Instant::now();
    }

    fn upsert_subagent_snapshot(&mut self, snap: SubagentTaskSnapshot) {
        if snap.parent_session_id.as_deref() != Some(self.session_id.as_str()) { return; }
        let was_running = self
            .cached_subagents
            .iter()
            .find(|s| s.task_id == snap.task_id)
            .map(|s| s.status == TaskStatus::Running)
            .unwrap_or(false);
        let is_new = !self
            .cached_subagents
            .iter()
            .any(|s| s.task_id == snap.task_id);
        if let Some(existing) = self
            .cached_subagents
            .iter_mut()
            .find(|s| s.task_id == snap.task_id)
        {
            *existing = snap.clone();
        } else {
            self.cached_subagents.push(snap.clone());
        }
        if is_new && snap.status == TaskStatus::Running && !self.sidebar_user_dismissed {
            self.sidebar_visible = true;
        }
        // Surface a crisp completion notice when a background subagent finishes while main turn is idle
        if was_running && snap.status != TaskStatus::Running && !self.running {
            let status_txt = match snap.status {
                TaskStatus::Completed => self.locale.t("completed", "已完成"),
                TaskStatus::Failed => self.locale.t("failed", "失败"),
                TaskStatus::Stopped => self.locale.t("stopped", "已停止"),
                TaskStatus::Interrupted => self.locale.t("interrupted", "已中断"),
                TaskStatus::Running => self.locale.t("running", "运行中"),
            };
            let elapsed = format_elapsed_ms(snap.started_at_ms, snap.ended_at_ms);
            let detail = snap
                .error
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|e| format!(" — {e}"))
                .or_else(|| {
                    let first = snap
                        .output
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("")
                        .trim();
                    (!first.is_empty()).then(|| format!(" · {}", truncate_to_width(first, 64)))
                })
                .unwrap_or_default();
            let step_unit = self.locale.t("steps", "步");
            self.push_system(format!(
                "↳ @{} [{}] {} ({} {step_unit} · {}){detail}",
                snap.role, snap.task_id, status_txt, snap.steps, elapsed
            ));
        }
    }

    fn session_subagents(&self) -> Vec<&SubagentTaskSnapshot> {
        let mut items: Vec<&SubagentTaskSnapshot> = self
            .cached_subagents
            .iter()
            .filter(|s| {
                s.status == TaskStatus::Running
                    || s.parent_session_id.as_deref() == Some(self.session_id.as_str())
                    || s.parent_task_id.as_deref().is_some_and(|pid| {
                        self.cached_subagents.iter().any(|p| {
                            p.task_id == pid
                                && p.parent_session_id.as_deref() == Some(self.session_id.as_str())
                        })
                    })
            })
            .collect();
        if items.is_empty() {
            // Fall back to recent tasks (up to 6) if no tasks carry explicit session linkage yet
            let start = self.cached_subagents.len().saturating_sub(6);
            items = self.cached_subagents[start..].iter().collect();
        }
        items
    }

    fn has_running_subagents(&self) -> bool {
        self.cached_subagents
            .iter()
            .any(|s| s.status == TaskStatus::Running)
    }

    fn active_subagent_count(&self) -> usize {
        self.cached_subagents
            .iter()
            .filter(|s| s.status == TaskStatus::Running)
            .count()
    }

    fn active_background_count(&self) -> usize {
        let active_jobs = self
            .ctx
            .shell
            .list_jobs()
            .into_iter()
            .filter(|j| j.get("running").and_then(|v| v.as_bool()).unwrap_or(false))
            .count();
        self.active_subagent_count() + active_jobs
    }

    fn current_plan_mode(&self) -> bool {
        self.cached_plan_mode
    }

    fn cycle_focus_target(&mut self, forward: bool) {
        let ids: Vec<Option<String>> = std::iter::once(None)
            .chain(
                self.session_subagents()
                    .into_iter()
                    .map(|s| Some(s.task_id.clone())),
            )
            .collect();
        if ids.len() <= 1 {
            self.focused_task_id = None;
            return;
        }
        let pos = ids
            .iter()
            .position(|id| id == &self.focused_task_id)
            .unwrap_or(0);
        let next = if forward {
            (pos + 1) % ids.len()
        } else if pos == 0 {
            ids.len() - 1
        } else {
            pos - 1
        };
        self.focused_task_id = ids[next].clone();
    }

    fn stop_focused_subagent(&mut self) {
        let target_id = self.focused_task_id.clone().or_else(|| {
            self.session_subagents()
                .into_iter()
                .find(|s| s.status == TaskStatus::Running)
                .map(|s| s.task_id.clone())
        });
        if let Some(tid) = target_id {
            self.cmd_stop(&tid);
        } else if self.running {
            self.cancel.store(true, Ordering::SeqCst);
            self.push_system(
                self.locale
                    .t("Cancelling active turn...", "正在中断当前执行轮次..."),
            );
        } else {
            self.push_system(self.locale.t(
                "No active subagent focused to stop.",
                "当前没有可停止的运行中子智能体。",
            ));
        }
    }

    fn read_tail_events(
        &self,
        sid: &str,
        limit: usize,
    ) -> Result<Vec<nola_store::StoredEvent>, nola_store::StoreError> {
        let mut tail = std::collections::VecDeque::with_capacity(limit.max(1));
        let mut next_seq = 1i64;
        loop {
            let batch = self.store.read_event_range(sid, next_seq, 500)?;
            if batch.is_empty() {
                break;
            }
            let count = batch.len();
            let last_seq = batch.last().map(|e| e.seq).unwrap_or(next_seq);
            for ev in batch {
                if tail.len() >= limit.max(1) {
                    tail.pop_front();
                }
                tail.push_back(ev);
            }
            if count < 500 || last_seq < next_seq {
                break;
            }
            next_seq = last_seq.saturating_add(1);
        }
        Ok(tail.into_iter().collect())
    }

    fn load_session_preview(&mut self, sid: &str) {
        let events = self.read_tail_events(sid, 400).unwrap_or_default();
        let mut latest_turn_usage: Option<TokenUsage> = None;
        for ev in &events {
            if ev.kind == "turn_completed" {
                if let Ok(u) = serde_json::from_value::<TokenUsage>(ev.payload["usage"].clone()) {
                    if u.input_tokens > 0 || u.cache_read_tokens > 0 {
                        latest_turn_usage = Some(u);
                    }
                }
            }
        }
        if let Some(u) = latest_turn_usage {
            self.last_usage = Some(u.clone());
            self.last_reply_usage = Some(u);
        }

        let model_label = self.route_snapshot().model;
        let restored = reconstruct_session_transcript(&self.store, sid, &model_label, &events);
        let shown = restored.len();
        for entry in restored {
            self.push_entry(entry.kind, entry.title, entry.body);
        }
        if shown > 0 {
            self.push_system(format!(
                "{} ({shown})",
                self.locale.t("Loaded recent messages", "已加载最近消息")
            ));
        }
    }

    fn open_or_queue_modal(&mut self, modal: ActiveModal) {
        if self.active_modal.is_none() {
            self.active_modal = Some(modal);
        } else {
            self.pending_modals.push_back(modal);
        }
    }

    fn advance_modal_queue(&mut self) {
        if self.active_modal.is_none() {
            self.active_modal = self.pending_modals.pop_front();
        }
    }

    /// Auto-deny/cancel any pending approval or user-question modals belonging to a previous
    /// session before switching sessions (`/new`, `/resume`), preventing cross-session contamination.
    fn clear_session_modals(&mut self) {
        let mut all_modals = Vec::new();
        if let Some(m) = self.active_modal.take() {
            all_modals.push(m);
        }
        all_modals.extend(self.pending_modals.drain(..));
        for modal in all_modals {
            match modal {
                ActiveModal::Approval { reply, .. } => {
                    let _ = reply.send(ApprovalChoice::Deny);
                }
                ActiveModal::AskUser { reply, .. } => {
                    let _ = reply.send(None);
                }
                ActiveModal::Picker(_) => {}
            }
        }
    }

    /// Adjacent successful calls share a summary line in compact view. Failed calls
    /// and intervening messages always keep their own place in the timeline.
    fn visible_transcript_groups(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut index = 0;
        std::iter::from_fn(move || {
            let entry = self.transcript.get(index)?;
            let start = index;
            index += 1;
            let can_group = |item: &TranscriptEntry| {
                matches!(item.kind, TranscriptKind::Tool { is_error: false, .. })
                    && !(item.title == "computer" && item.body.contains('⚠'))
            };
            if !self.verbose_tools && can_group(entry) {
                while self.transcript.get(index).is_some_and(can_group) {
                    index += 1;
                }
            }
            Some((start, index - start))
        })
    }

    /// Jump viewport scroll to the previous (`older == true`) or next (`older == false`) user turn.
    fn jump_to_adjacent_turn(&mut self, older: bool) {
        if self.transcript.is_empty() {
            return;
        }
        let mut total_lines = 1usize; // leading blank spacer line in render_transcript_lines
        let mut user_line_starts: Vec<usize> = Vec::new();
        for (idx, count) in self.visible_transcript_groups() {
            if count > 1 {
                total_lines += 1;
                continue;
            }
            let entry = &self.transcript[idx];
            if matches!(entry.kind, TranscriptKind::User) {
                user_line_starts.push(total_lines);
            }
            let entry_lines = self
                .entry_render_cache
                .get(idx)
                .and_then(|c| c.as_ref().map(|(_, _, lines)| lines.len()))
                .unwrap_or_else(|| entry.body.lines().count().max(1).saturating_add(2));
            total_lines = total_lines.saturating_add(entry_lines);
        }
        if user_line_starts.is_empty() {
            return;
        }
        let mut target_offsets: Vec<usize> = user_line_starts
            .into_iter()
            .map(|start| total_lines.saturating_sub(start))
            .collect();
        target_offsets.sort_unstable();
        target_offsets.dedup();
        if older {
            if let Some(&next) = target_offsets.iter().find(|&&off| off > self.scroll_offset) {
                self.scroll_offset = next;
                self.auto_follow = false;
            }
        } else if let Some(&prev) = target_offsets
            .iter()
            .rev()
            .find(|&&off| off < self.scroll_offset)
        {
            self.scroll_offset = prev;
            if self.scroll_offset == 0 {
                self.auto_follow = true;
            }
        } else {
            self.scroll_offset = 0;
            self.auto_follow = true;
        }
    }

    fn handle_paste(&mut self, raw: &str) {
        const MAX_PASTE_BYTES: usize = 64 * 1024;
        let sanitize_paste = |input: &str, single_line: bool| -> String {
            let mut out = String::with_capacity(input.len().min(MAX_PASTE_BYTES));
            let mut chars = input.chars().peekable();
            while let Some(raw_ch) = chars.next() {
                let ch = if raw_ch == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    '\n'
                } else {
                    raw_ch
                };
                if single_line {
                    let mapped = if ch == '\n' { ' ' } else { ch };
                    if !mapped.is_control() {
                        if out.len() + mapped.len_utf8() > MAX_PASTE_BYTES {
                            break;
                        }
                        out.push(mapped);
                    }
                } else if ch == '\t' {
                    if out.len() + 4 > MAX_PASTE_BYTES {
                        break;
                    }
                    out.push_str("    ");
                } else if ch == '\n' || !ch.is_control() {
                    if out.len() + ch.len_utf8() > MAX_PASTE_BYTES {
                        break;
                    }
                    out.push(ch);
                }
            }
            out
        };
        match self.active_modal.as_mut() {
            Some(ActiveModal::Picker(picker)) => {
                let sanitized = sanitize_paste(raw, true);
                picker.filter.insert_str(&sanitized);
                picker.selected = 0;
                picker.clamp_selection(10);
            }
            Some(ActiveModal::AskUser { input, .. }) => {
                let sanitized = sanitize_paste(raw, true);
                input.insert_str(&sanitized);
            }
            Some(ActiveModal::Approval { .. }) => {}
            None => {
                let sanitized = sanitize_paste(raw, false);
                self.composer.insert_str(&sanitized);
                self.slash_menu_dismissed = false;
                self.slash_menu_selected = 0;
            }
        }
    }

    fn load_composer_draft(&mut self, id: &str) {
        let control = crate::runtime_state::load_conversation_control_state(&self.store, id);
        self.composer.clear();
        self.composer.insert_str(&control.draft_text);
    }

    fn save_composer_draft(&mut self, id: &str, text: &str) {
        if let Err((_, error)) = crate::runtime_state::patch_conversation_control_state(
            &self.store,
            &crate::shared_conversation_runtime(),
            id,
            &json!({"draft_text": text}),
        ) {
            self.push_error(error);
        }
    }

    fn switch_session_draft(&mut self, next: &str) {
        if next != self.session_id {
            self.cancel_message_edit();
            let next_draft = self.session_drafts.remove(next).unwrap_or_default();
            let previous = SessionDraft {
                attachments: std::mem::replace(&mut self.pending_attachments, next_draft.attachments),
                inbox: std::mem::replace(&mut self.session_inbox, next_draft.inbox),
            };
            self.session_drafts
                .insert(self.session_id.clone(), previous);
            self.subagents
                .set_parent_inbox_for(next, self.session_inbox.clone());
            self.session_grants = Arc::new(Mutex::new(BTreeSet::new()));
            self.active_expert = None;
        }
    }

    fn resume_session(&mut self, sess: &Session, keep_model: bool, keep_permission: bool) {
        let target = match session_workspace(sess, self.locale) {
            Ok(path) => path,
            Err(message) => {
                self.push_error(message);
                return;
            }
        };
        if target != self.ctx.workspace_root {
            self.ctx.pty.close_all();
            self.workspace = target.clone();
            self.suite = Arc::new(ModulesSuite::new(
                self.store.clone(),
                target.clone(),
                self.suite.user_home.clone(),
            ));
            self.registry =
                workspace_registry(&self.suite, &self.db_path, &self.subagents, &self.planning);
            self.engine = Arc::new(AgentEngine::new(
                self.store.clone(),
                self.registry.clone(),
                self.caller.clone(),
            ).with_source_delivery_check(crate::check_source_delivery));
            self.git_root = detect_git_root(&target);
            self.git_branch = detect_git_branch(&target);
            self.ctx = ToolContext::new(target);
            self.ctx.interactive_user_input = true;
            self.ctx.network_allowed = self.network_allowed;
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
        self.session_grants.lock().unwrap().clear();
        self.last_usage = None;
        self.last_reply_usage = None;
        self.session_usage = load_session_usage(&self.store, &self.session_id);
        self.focused_task_id = None;

        // Restore saved permission profile from session_state unless caller asked to keep current profile.
        if !keep_permission {
            self.permission_profile = stored_permission_profile(&self.store, &sess.id).unwrap_or(Some(PermissionProfile::Cautious)).unwrap_or_else(|| self
                .store
                .get_kv(&format!("session_state:{}", sess.id))
                .ok()
                .flatten()
                .and_then(|v| {
                    PermissionProfile::parse_strict(v.pointer("/policy/profile")?.as_str()?).ok()
                })
                .unwrap_or(self.default_permission));
        }
        self.ctx.permission_profile = self.permission_profile;
        self.base_policy = EffectivePolicy::load(
            &self.workspace,
            self.suite.user_home.as_deref(),
            self.workspace_trusted,
            Some(self.permission_profile),
            self.network_allowed,
        );
        crate::web_api::apply_store_user_permission_rules(&self.store, &mut self.base_policy);
        if !keep_model {
            // Restore the session's model route when available in active config.
            if let Some(mid) = sess.model_id.as_deref().filter(|s| !s.trim().is_empty()) {
                let target = match sess
                    .model_connection
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    Some(conn) => format!("{conn}:{mid}"),
                    None => mid.to_string(),
                };
                let mut route = self.route_snapshot();
                apply_tui_model_override(&self.cfg, &mut route, &target);
                self.update_route(route);
            }
        }
        // Always sync plan_mode from persisted session state onto base_policy & subagents!
        self.base_policy.plan_mode = is_plan_mode(&self.store, &self.session_id);
        self.subagents
            .configure_parent(self.route_snapshot(), self.base_policy.clone());
        self.subagents
            .set_approval_callback(Some(self.build_approval_callback()));

        self.refresh_cached_runtime_state();
        let short_id: String = self.session_id.chars().take(8).collect();
        self.push_system(format!(
            "{} {} ({})",
            self.locale.t("Resumed session", "已恢复会话"),
            short_id,
            sess.title
        ));
        self.load_session_preview(&sess.id);
    }

    fn cmd_resume(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() {
            match self.store.list_root_sessions(30) {
                Ok(list) if !list.is_empty() => {
                    if self.interactive {
                        let with_counts: Vec<(Session, usize)> = list
                            .into_iter()
                            .map(|s| {
                                let count = session_message_count(&self.store, &s.id);
                                (s, count)
                            })
                            .collect();
                        let has_non_empty = with_counts.iter().any(|(_, c)| *c > 0);
                        let items: Vec<PickerItem> = with_counts
                            .into_iter()
                            .filter(|(s, c)| !has_non_empty || *c > 0 || s.id == self.session_id)
                            .map(|(s, count)| {
                                let is_current = s.id == self.session_id;
                                let short_id: String = s.id.chars().take(8).collect();
                                let model = s.model_id.as_deref().unwrap_or("-");
                                let ws_name = Path::new(&s.workspace_root)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or(&s.workspace_root);
                                let title = truncate_to_width(&s.title.replace('\n', " "), 44);
                                let msgs_unit = self.locale.pick([
                                    "msgs", "条消息", "則訊息", "件", "개", "Nachr.", "msjs", "msgs", "сообщ.",
                                ]);
                                PickerItem {
                                    value: s.id,
                                    label: format!("{short_id}  {title}"),
                                    detail: format!("{count} {msgs_unit} · {model} · {ws_name}"),
                                    is_current,
                                }
                            })
                            .collect();
                        let mut picker = PickerState::new(
                            PickerKind::Session,
                            self.locale.t("Resume Session", "恢复历史会话").to_string(),
                            items,
                        );
                        picker.clamp_selection(10);
                        self.active_modal = Some(ActiveModal::Picker(picker));
                    } else if let Some(latest) = pick_best_resume_session(
                        &self.store,
                        &self.workspace,
                        self.git_root.as_deref(),
                    ) {
                        self.resume_session(&latest, false, false);
                    }
                }
                Ok(_) => self.push_system(
                    self.locale
                        .t("No saved sessions to resume.", "暂无可恢复的历史会话。"),
                ),
                Err(e) => self.push_error(format!("resume error: {e}")),
            }
            return;
        }
        if arg.eq_ignore_ascii_case("latest") {
            match pick_best_resume_session(&self.store, &self.workspace, self.git_root.as_deref()) {
                Some(sess) => self.resume_session(&sess, false, false),
                None => self.push_error(
                    self.locale
                        .t("No saved sessions to resume.", "暂无可恢复的历史会话。"),
                ),
            }
            return;
        }
        match self.store.get_session(arg) {
            Ok(Some(sess)) => self.resume_session(&sess, false, false),
            Ok(None) => {
                // Support unique session ID prefix matching (e.g. first 8 chars from /sessions).
                match self.store.list_sessions(200) {
                    Ok(list) => {
                        let matches: Vec<Session> =
                            list.into_iter().filter(|s| s.id.starts_with(arg)).collect();
                        match matches.len() {
                            1 => self.resume_session(&matches[0], false, false),
                            0 => self.push_error(self.locale.format_session_not_found(arg)),
                            n => {
                                self.push_error(self.locale.format_session_prefix_ambiguous(arg, n))
                            }
                        }
                    }
                    Err(e) => self.push_error(format!("resume error: {e}")),
                }
            }
            Err(e) => self.push_error(format!("resume error: {e}")),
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
                self.base_policy = EffectivePolicy::load(
                    &self.workspace,
                    self.suite.user_home.as_deref(),
                    self.workspace_trusted,
                    Some(self.permission_profile),
                    self.network_allowed,
                );
                crate::web_api::apply_store_user_permission_rules(&self.store, &mut self.base_policy);
                self.base_policy.plan_mode = self.cached_plan_mode;
                self.subagents
                    .configure_parent(self.route_snapshot(), self.base_policy.clone());
                self.subagents
                    .set_approval_callback(Some(self.build_approval_callback()));
            }
        }
    }

    fn start_turn(&mut self, raw_prompt: String) { self.submit_turn(raw_prompt, None); }

    fn submit_turn(&mut self, raw_prompt: String, edit: Option<(i64,i64)>) {
        self.sync_workspace_from_store();
        match crate::runtime_state::permission_profile_for_turn(&self.store, &self.session_id, self.permission_profile) {
            Ok(profile) if profile != self.permission_profile => self.sync_permission_profile(profile, false),
            Err(error) => { self.push_error(error.to_string()); return; }
            _ => {}
        }
        let turn_policy = crate::turn_context::resolve_turn_policy(
            &self.store,
            &self.cfg,
            Some(&self.session_id),
            None,
            None,
        );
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
        if let Some((from, latest)) = edit {
            match self.store.replace_user_turn(&self.session_id, from, latest, json!({"content": raw_prompt})) {
                Ok(true) => {
                    self.cancel_message_edit();
                    self.clear_transcript();
                    let mut history = self.read_tail_events(&self.session_id, 400).unwrap_or_default();
                    history.retain(|event| event.seq < from);
                    let restored = reconstruct_session_transcript(&self.store, &self.session_id, &self.route_snapshot().model, &history);
                    for entry in restored { self.push_entry(entry.kind, entry.title, entry.body); }
                }
                Ok(false) => {
                    self.cancel_message_edit();
                    self.push_error(self.locale.pick(["Conversation changed. Reopen the message.", "会话已更新，请重新打开要编辑的消息。", "對話已更新，請重新開啟訊息。", "会話が更新されました。メッセージを開き直してください。", "대화가 변경되었습니다. 메시지를 다시 여세요.", "Unterhaltung geändert. Nachricht erneut öffnen.", "La conversación cambió. Vuelve a abrir el mensaje.", "La conversation a changé. Rouvrez le message.", "Диалог изменился. Откройте сообщение снова."])); return;
                }
                Err(error) => { self.push_error(error.to_string()); return; }
            }
        } else if let Err(err) = self.store.append_event(
            &self.session_id,
            "chat_user",
            json!({"content": raw_prompt}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        ) {
            self.push_error(err.to_string());
            return;
        }

        let expert_names = self.known_expert_names();
        let (inline_atts, warnings) =
            extract_inline_path_attachments(&self.workspace, &raw_prompt, &expert_names);
        for w in warnings {
            self.push_error(w);
        }

        let mut all_attachments = std::mem::take(&mut self.pending_attachments);
        all_attachments.extend(inline_atts);

        let mut final_prompt = raw_prompt.clone();
        let mut media_attachments = Vec::new();
        let mut attached_labels = Vec::new();

        for att in all_attachments {
            attached_labels.push(att.display_name.clone());
            match att.kind {
                AttachmentKind::Image(m) => media_attachments.push(m),
                AttachmentKind::Document { filename, text } => {
                    final_prompt.push_str(&format!(
                        "\n\n<attached_file name=\"{filename}\">\n{text}\n</attached_file>"
                    ));
                }
            }
        }

        let user_header = if attached_labels.is_empty() {
            "you".to_string()
        } else {
            format!("you [{}]", attached_labels.join(", "))
        };
        self.push_entry(TranscriptKind::User, user_header, raw_prompt.clone());
        if self
            .session_title
            .as_deref()
            .map(|t| t.trim().is_empty() || t == "New Conversation" || t == "新对话")
            .unwrap_or(true)
        {
            let first_line = raw_prompt.lines().next().unwrap_or("").trim();
            if !first_line.is_empty() {
                self.session_title = Some(truncate_with_ellipsis(first_line, 48));
            }
        }

        self.cancel.store(false, Ordering::SeqCst);
        if let Ok(mut sid) = self.active_turn_session_id.lock() {
            *sid = self.session_id.clone();
        }
        if let Ok(mut guard) = self.last_step_usage.lock() {
            *guard = None;
        }
        self.streaming_text.clear();
        self.streaming_reasoning.clear();
        self.running = true;
        self.last_ctrl_c_while_running = None;
        self.turn_started_at = Some(Instant::now());
        self.active_tools.clear();

        let inbox = Arc::clone(&self.session_inbox);
        self.subagents.set_parent_inbox_for(&self.session_id, Arc::clone(&inbox));

        let hooks = HookRunner::load(
            &self.workspace,
            self.suite.user_home.as_deref(),
            self.workspace_trusted,
        );
        self.subagents
            .configure_runtime(hooks.clone(), Some(Arc::clone(&self.cancel)));

        let mut frozen_blocks =
            crate::config::frozen_system_blocks_with_options(&self.workspace, &self.cfg, true, false);
        if let Ok(peers) = self.callable_experts() {
            if !peers.is_empty() {
                let mut dir_lines = vec![
                    "Saved Experts Directory (invoke via `delegate_expert` or `spawn_agent(expert=...)` when specialized work helps):".to_string(),
                ];
                for p in &peers {
                    let tools = if p.allowed_tools.is_empty() {
                        "all tools".to_string()
                    } else {
                        p.allowed_tools.join(", ")
                    };
                    dir_lines.push(format!(
                        "- @{} (id={}, role={}): tools=[{}]",
                        p.name, p.id, p.role, tools
                    ));
                }
                frozen_blocks.push(FrozenSystemBlock {
                    id: "saved_experts_directory".into(),
                    text: dir_lines.join("\n"),
                });
            }
        }
        if !selected.is_empty() {
            frozen_blocks.push(FrozenSystemBlock {
                id: "active_expert_mentions".into(),
                text: format!("The user selected these expert IDs: {}. Delegate the requested work to each via delegate_expert and use their results to answer the user.", json!(selected)),
            });
        }

        let route = self.route_snapshot();
        frozen_blocks.extend(nola_modules::source_access::conversation_source_blocks(
            &self.store, &self.session_id, self.caller.discloses_externally(&route),
        ));
        let approval_cb = self.build_approval_callback();
        self.subagents
            .set_approval_callback(Some(Arc::clone(&approval_cb)));

        let mut effective_turn_policy = self.base_policy.clone();
        effective_turn_policy.network_allowed = turn_policy.network_allowed;
        crate::turn_context::apply_local_dev_tools_policy(
            &mut effective_turn_policy,
            turn_policy.enable_local_dev_tools,
        );

        let run_cfg = AgentRunConfig {
            session_id: Some(self.session_id.clone()),
            resume: !self.first_turn,
            route,
            frozen_system_blocks: frozen_blocks,
            host_capabilities: HostCapabilities {
                interactive_user_input: true,
                network_allowed: turn_policy.network_allowed,
            },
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
        if self.interactive {
            let engine = Arc::clone(&self.engine);
            let ctx = self.ctx.clone();
            let tx = self.worker_tx.clone();
            let prompt_copy = raw_prompt;
            let rt = crate::shared_conversation_runtime();
            let rt_conv_id = self.session_id.clone();
            let rt_model = run_cfg.route.model.clone();
            let rt_cancel = Arc::clone(&self.cancel);
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    rt.begin_turn(&rt_conv_id, nola_types::new_id(), rt_model, rt_cancel);
                    let tx_ev = tx.clone();
                    let rt_ev = Arc::clone(&rt);
                    let conv_ev = rt_conv_id.clone();
                    let res = engine.run_with_media(
                        &ctx,
                        &final_prompt,
                        media_attachments,
                        run_cfg,
                        move |ev| {
                            rt_ev.apply_event(&conv_ev, &ev);
                            let _ = tx_ev.send(WorkerMsg::AgentEvent(ev));
                        },
                    );
                    match res {
                        Ok(ok) => {
                            let _ = rt.finish_turn_ok(
                                &rt_conv_id,
                                &ok.final_text,
                                ok.usage.clone(),
                                ok.cancelled,
                            );
                            Ok(ok)
                        }
                        Err(e) => {
                            let msg = e.user_friendly_message();
                            let _ = rt.finish_turn_error(&rt_conv_id, msg.clone());
                            Err(msg)
                        }
                    }
                }));
                let mapped = match outcome {
                    Ok(res) => res,
                    Err(panic_payload) => {
                        let panic_msg = if let Some(s) = panic_payload.downcast_ref::<&str>() {
                            format!("Turn worker panicked: {s}")
                        } else if let Some(s) = panic_payload.downcast_ref::<String>() {
                            format!("Turn worker panicked: {s}")
                        } else {
                            "Turn worker panicked unexpectedly".to_string()
                        };
                        let _ = rt.finish_turn_error(&rt_conv_id, panic_msg.clone());
                        Err(panic_msg)
                    }
                };
                let _ = tx.send(WorkerMsg::TurnFinished {
                    prompt: prompt_copy,
                    result: mapped,
                });
            });
        } else {
            // Non-TTY synchronous line mode
            let verbose = self.verbose_tools;
            let rt = crate::shared_conversation_runtime();
            let rt_conv_id = self.session_id.clone();
            rt.begin_turn(
                &rt_conv_id,
                nola_types::new_id(),
                run_cfg.route.model.clone(),
                Arc::clone(&self.cancel),
            );
            let res = self.engine.run_with_media(
                &self.ctx,
                &final_prompt,
                media_attachments,
                run_cfg,
                |ev| {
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
                            let mut out = io::stdout().lock();
                            let _ = write!(out, "{delta}");
                            let _ = out.flush();
                        }
                        AgentEvent::StreamReset => {
                            let label = self.locale.t(
                                "[retrying response stream]",
                                "[正在重试响应流]",
                            );
                            eprintln!("\n{label}");
                        }
                        AgentEvent::ToolStarted {
                            name, arguments, ..
                        } if verbose => {
                            let safe_args = PrivacyRedactor::redact_text(
                                &serde_json::to_string(&arguments).unwrap_or_default(),
                            );
                            eprintln!("\n[RUN {name}] {safe_args}");
                        }
                        AgentEvent::ToolFinished {
                            name,
                            is_error,
                            summary,
                            ..
                        } => {
                            let tag = if is_error { "ERR" } else { "OK" };
                            eprintln!("\n[{tag} {name}] {summary}");
                        }
                        _ => {}
                    }
                },
            );
            let mapped = match res {
                Ok(ok) => {
                    let _ = rt.finish_turn_ok(
                        &rt_conv_id,
                        &ok.final_text,
                        ok.usage.clone(),
                        ok.cancelled,
                    );
                    Ok(ok)
                }
                Err(e) => {
                    let msg = e.user_friendly_message();
                    let _ = rt.finish_turn_error(&rt_conv_id, msg.clone());
                    Err(msg)
                }
            };
            self.finish_turn(raw_prompt, mapped);
        }
    }

    fn finish_turn(&mut self, _prompt: String, result: Result<AgentRunResult, String>) {
        self.running = false;
        self.turn_started_at = None;
        self.active_tools.clear();
        // Intentionally preserve `self.session_inbox` and `subagents.parent_inbox` across
        // turns and Esc interrupts so queued/in-flight background subagent replies are NEVER
        // dropped and are automatically delivered on the next turn.

        if !self.streaming_reasoning.is_empty() {
            let reasoning = std::mem::take(&mut self.streaming_reasoning);
            self.transcript.push(TranscriptEntry {
                kind: TranscriptKind::Reasoning,
                title: "reasoning".to_string(),
                body: reasoning,
            });
        }
        let streamed_text = std::mem::take(&mut self.streaming_text);

        match result {
            Ok(res) => {
                self.first_turn = false;
                let final_body = if !streamed_text.is_empty() {
                    streamed_text
                } else {
                    res.final_text.clone()
                };
                if !final_body.is_empty() {
                    let route = self.route_snapshot();
                    self.transcript.push(TranscriptEntry {
                        kind: TranscriptKind::Assistant,
                        title: route.model.clone(),
                        body: final_body,
                    });
                } else if !res.cancelled && res.stop_reason.is_none() {
                    self.push_system(self.locale.t(
                        "Turn ended without a final reply (a tool call was blocked or declined).",
                        "本轮未生成最终回复（工具调用被拦截或已取消）。",
                    ));
                }
                let step_usage = self
                    .last_step_usage
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| res.usage.clone());
                let turn_usage = if res.usage.input_tokens > 0 || res.usage.cache_read_tokens > 0 {
                    res.usage.clone()
                } else {
                    step_usage.clone()
                };
                self.last_usage = Some(step_usage.clone());
                if turn_usage.input_tokens > 0 || turn_usage.cache_read_tokens > 0 {
                    self.last_reply_usage = Some(turn_usage.clone());
                    accumulate_token_usage(&mut self.session_usage, &turn_usage);
                }
                if res.cancelled {
                    self.push_system(self.locale.t("Turn cancelled.", "当前轮次已中断。"));
                }
                if let Some(reason) = res.stop_reason.as_deref().filter(|_| !res.cancelled) {
                    self.push_system(incomplete_turn_notice(reason, Some(self.locale.code())));
                }
                if !self.interactive {
                    let route = self.route_snapshot();
                    println!();
                    print_context_usage_footer(&route, &step_usage, self.locale);
                    println!();
                }
            }
            Err(e) => {
                if !streamed_text.trim().is_empty() {
                    let route = self.route_snapshot();
                    self.transcript.push(TranscriptEntry {
                        kind: TranscriptKind::Assistant,
                        title: route.model.clone(),
                        body: streamed_text,
                    });
                }
                let _ = self.store.append_event(
                    &self.session_id,
                    "turn_failed",
                    json!({
                        "type": "turn_failed",
                        "session_id": self.session_id,
                        "error": e,
                    }),
                    nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
                );
                if self
                    .store
                    .get_session(&self.session_id)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    self.first_turn = false;
                }
                self.push_error(e);
            }
        }
        if self.auto_follow {
            self.scroll_offset = 0;
        }
    }

    fn drain_worker_messages(&mut self) -> bool {
        let mut dirty = false;
        while let Ok(msg) = self.worker_rx.try_recv() {
            dirty = true;
            match msg {
                WorkerMsg::AgentEvent(ev) => match ev {
                    AgentEvent::ReasoningDelta { delta } => {
                        self.streaming_reasoning.push_str(&delta);
                    }
                    AgentEvent::TextDelta { delta } => {
                        self.streaming_text.push_str(&delta);
                    }
                    AgentEvent::StreamReset => {
                        self.streaming_text.clear();
                        self.streaming_reasoning.clear();
                    }
                    AgentEvent::ToolStarted {
                        call_id,
                        name,
                        arguments,
                        ..
                    } => {
                        if !self.streaming_reasoning.is_empty() {
                            let r = std::mem::take(&mut self.streaming_reasoning);
                            self.transcript.push(TranscriptEntry {
                                kind: TranscriptKind::Reasoning,
                                title: "reasoning".to_string(),
                                body: r,
                            });
                        }
                        if !self.streaming_text.is_empty() {
                            let t = std::mem::take(&mut self.streaming_text);
                            let model = self.route_snapshot().model;
                            self.transcript.push(TranscriptEntry {
                                kind: TranscriptKind::Assistant,
                                title: model,
                                body: t,
                            });
                        }
                        let preview = summarize_tool_args(&name, &arguments);
                        self.active_tools.push(ActiveToolCall {
                            call_id,
                            name,
                            preview,
                            started: Instant::now(),
                            arguments: clip_restore_body(&PrivacyRedactor::redact_text(&arguments.to_string())),
                        });
                    }
                    AgentEvent::ToolFinished {
                        call_id,
                        name,
                        is_error,
                        summary,
                        ..
                    } => {
                        let active = self.active_tools.iter()
                            .position(|call| call.call_id == call_id)
                            .map(|index| self.active_tools.remove(index));
                        let arg_preview = active.as_ref().map(|call| call.preview.as_str()).unwrap_or_default();
                        let body = if arg_preview.is_empty() {
                            summary
                        } else if is_error {
                            format!("{arg_preview} — {summary}")
                        } else {
                            format!("{arg_preview} · {summary}")
                        };
                        let tool_name = name.clone();
                        self.transcript.push(TranscriptEntry {
                            kind: TranscriptKind::Tool { is_error, arguments: active.map(|call| call.arguments) },
                            title: name,
                            body,
                        });
                        if matches!(
                            tool_name.as_str(),
                            "todo_write" | "plan_write" | "plan_enter" | "plan_exit"
                        ) {
                            self.cached_todos = Self::parse_session_todos(load_session_todos(
                                &self.store,
                                &self.session_id,
                            ));
                            self.cached_plan_mode = is_plan_mode(&self.store, &self.session_id);
                        }
                    }
                    AgentEvent::Compacted {
                        tokens_before,
                        tokens_after,
                        ..
                    } => {
                        self.push_system(
                            self.locale
                                .format_compacted_context(tokens_before, tokens_after),
                        );
                    }
                    _ => {}
                },
                WorkerMsg::ApprovalRequest {
                    session_id,
                    tool_name,
                    target_key,
                    summary,
                    reason,
                    reply,
                } => {
                    if session_id != self.session_id {
                        let _ = reply.send(ApprovalChoice::Deny);
                    } else {
                        self.open_or_queue_modal(ActiveModal::Approval {
                            tool_name,
                            target_key,
                            summary,
                            reason,
                            selected: 0,
                            reply,
                        });
                    }
                }
                WorkerMsg::UserQuestion {
                    session_id,
                    id,
                    question,
                    options,
                    reply,
                } => {
                    if session_id != self.session_id {
                        let _ = reply.send(None);
                    } else {
                        self.open_or_queue_modal(ActiveModal::AskUser {
                            id,
                            question,
                            options,
                            input: ComposerState::default(),
                            reply,
                        });
                    }
                }
                WorkerMsg::TurnFinished { prompt, result } => {
                    self.finish_turn(prompt, result);
                }
                WorkerMsg::Notice { is_error, text } => {
                    if is_error {
                        self.push_error(text);
                    } else {
                        self.push_system(text);
                    }
                }
                WorkerMsg::AssistantEntry { title, body } => {
                    self.push_entry(TranscriptKind::Assistant, title, body);
                }
                WorkerMsg::SubagentUpdate(snap) => {
                    self.upsert_subagent_snapshot(snap);
                }
            }
            if self.auto_follow {
                self.scroll_offset = 0;
            }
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
        // Commands allowed live while a turn is actively running
        if self.running {
            let allowed_mid_run = matches!(
                cmd,
                "/help"
                    | "/model"
                    | "/thinking"
                    | "/lang"
                    | "/guide"
                    | "/stop"
                    | "/tasks"
                    | "/sidebar"
                    | "/focus"
                    | "/delegate"
                    | "/experts"
                    | "/jobs"
                    | "/status"
                    | "/questions"
                    | "/verbose"
                    | "/mouse"
                    | "/copy"
                    | "/clear"
                    | "/plan"
                    | "/exit"
                    | "/quit"
            );
            if !allowed_mid_run {
                self.push_error(self.locale.t(
                    "Command unavailable while a turn is running. Live mid-run commands: /model, /thinking, /guide, /stop, /tasks, /sidebar, /focus, /delegate, /experts, /jobs, /status, /questions, /verbose, /mouse, /copy, /plan show, /clear.",
                    "当前轮次运行中不可执行该命令。运行中可用命令：/model、/thinking、/guide、/stop、/tasks、/sidebar、/focus、/delegate、/experts、/jobs、/status、/questions、/verbose、/mouse、/copy、/plan show、/clear。",
                ));
                return;
            }
        }

        match cmd {
            "/exit" | "/quit" => {
                if self.running {
                    self.cancel.store(true, Ordering::SeqCst);
                }
                self.should_exit = true;
            }
            "/help" => {
                self.push_system(self.locale.format_tui_help());
            }
            "/clear" => {
                self.clear_transcript();
            }
            "/verbose" => {
                match rest.trim().to_ascii_lowercase().as_str() {
                    "" => self.verbose_tools = !self.verbose_tools,
                    "on" => self.verbose_tools = true,
                    "off" => self.verbose_tools = false,
                    other => {
                        self.push_error(format!(
                            "Unknown /verbose option '{other}'. Usage: /verbose [on|off]"
                        ));
                        return;
                    }
                }
                let state = if self.verbose_tools {
                    self.locale.t("expanded", "已展开")
                } else {
                    self.locale.t("compact", "已折叠")
                };
                self.push_system(format!(
                    "{}: {state}",
                    self.locale
                        .t("Reasoning & tool detail display", "思考过程与工具详情显示")
                ));
            }
            "/mouse" => self.cmd_mouse(rest),
            "/copy" => self.cmd_copy(),
            "/cancel-edit" => self.cancel_message_edit(),
            "/edit" => {
                if let Some(message) = self.turn_blocker() { self.push_error(message); return; }
                let seq = if rest.is_empty() { None } else if let Ok(value) = rest.parse::<i64>() { Some(value) } else {
                    self.push_error("/edit [seq]"); return;
                };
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
                self.session_grants.lock().unwrap().clear();
                self.base_policy = EffectivePolicy::load(
                    &self.workspace, self.suite.user_home.as_deref(), self.workspace_trusted,
                    Some(self.default_permission), self.network_allowed,
                );
                crate::web_api::apply_store_user_permission_rules(&self.store, &mut self.base_policy);
                self.base_policy.plan_mode = false;
                self.subagents
                    .configure_parent(self.route_snapshot(), self.base_policy.clone());
                self.subagents
                    .set_approval_callback(Some(self.build_approval_callback()));
                self.last_usage = None;
                self.last_reply_usage = None;
                self.session_usage = TokenUsage::default();
                self.focused_task_id = None;
                self.clear_transcript();
                self.refresh_cached_runtime_state();
                self.push_system(format!(
                    "{} {}",
                    self.locale.t(
                        "Started new session (cleared session grants):",
                        "已开启新会话（已清空会话授权）："
                    ),
                    self.session_id
                ));
            }
            "/resume" => self.cmd_resume(rest),
            "/sessions" => {
                let limit = rest.parse::<usize>().unwrap_or(15).clamp(1, 50);
                match self.store.list_root_sessions(limit) {
                    Ok(list) if !list.is_empty() => {
                        let lines: Vec<String> = list
                            .into_iter()
                            .map(|s| {
                                let active = if s.id == self.session_id { "*" } else { " " };
                                let m = s.model_id.as_deref().unwrap_or("-");
                                format!("{active} {}  [{m}]  {}", s.id, s.title)
                            })
                            .collect();
                        self.push_system(lines.join("\n"));
                    }
                    Ok(_) => self.push_system(
                        self.locale
                            .t("No sessions recorded yet.", "暂无历史会话记录。"),
                    ),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("sessions error", "会话列表错误")
                    )),
                }
            }
            "/compact" => self.cmd_compact(),
            "/model" => self.cmd_model(rest),
            "/thinking" => self.cmd_thinking(rest),
            "/lang" => self.cmd_lang(rest),
            "/allow" => self.cmd_allow(rest),
            "/config" => {
                let route = self.route_snapshot();
                self.push_system(format_redacted_tui_config(
                    &self.cfg,
                    &route,
                    self.permission_profile,
                    &self.workspace,
                    &self.db_path,
                ));
            }
            "/plan" => self.cmd_plan(rest),
            "/checkpoint" => {
                let label = if rest.is_empty() { "tui" } else { rest };
                match self.ctx.checkpoints.create(&self.workspace, label) {
                    Ok((id, files)) => {
                        let fs = files.to_string();
                        self.push_system(self.locale.fmt(
                            [
                                "Created checkpoint {0} ({1} files)",
                                "已创建检查点 {0}（{1} 个文件）",
                                "已建立檢查點 {0}（{1} 個檔案）",
                                "チェックポイント {0} を作成しました（{1} ファイル）",
                                "체크포인트 {0} 생성됨 ({1}개 파일)",
                                "Prüfpunkt {0} erstellt ({1} Dateien)",
                                "Punto de control {0} creado ({1} archivos)",
                                "Point de contrôle {0} créé ({1} fichiers)",
                                "Создана точка восстановления {0} ({1} файлов)",
                            ],
                            &[("{0}", &id), ("{1}", &fs)],
                        ));
                    }
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("checkpoint error", "创建检查点失败")
                    )),
                }
            }
            "/checkpoints" => {
                let list = self.ctx.checkpoints.list_in(&self.workspace);
                let (undo_d, redo_d) = self.ctx.checkpoints.stack_depths(&self.workspace);
                let (ud, rd) = (undo_d.to_string(), redo_d.to_string());
                if list.is_empty() {
                    self.push_system(self.locale.fmt(
                        [
                            "No checkpoints found. (undo_depth={0}, redo_depth={1})",
                            "暂无检查点（可撤销={0}，可重做={1}）",
                            "暫無檢查點（可復原={0}，可重做={1}）",
                            "チェックポイントがありません（元に戻す={0}、やり直す={1}）",
                            "체크포인트가 없습니다 (실행 취소={0}, 다시 실행={1})",
                            "Keine Prüfpunkte gefunden (Rückgängig={0}, Wiederholen={1})",
                            "No hay puntos de control (deshacer={0}, rehacer={1})",
                            "Aucun point de contrôle (annuler={0}, rétablir={1})",
                            "Точки восстановления не найдены (отмена={0}, повтор={1})",
                        ],
                        &[("{0}", &ud), ("{1}", &rd)],
                    ));
                } else {
                    let mut lines = vec![self.locale.fmt(
                        [
                            "Checkpoints (undo_depth={0}, redo_depth={1}):",
                            "检查点列表（可撤销={0}，可重做={1}）：",
                            "檢查點列表（可復原={0}，可重做={1}）：",
                            "チェックポイント一覧（元に戻す={0}、やり直す={1}）：",
                            "체크포인트 목록 (실행 취소={0}, 다시 실행={1}):",
                            "Prüfpunkte (Rückgängig={0}, Wiederholen={1}):",
                            "Puntos de control (deshacer={0}, rehacer={1}):",
                            "Points de contrôle (annuler={0}, rétablir={1}) :",
                            "Точки восстановления (отмена={0}, повтор={1}):",
                        ],
                        &[("{0}", &ud), ("{1}", &rd)],
                    )];
                    for cp in list {
                        let id = cp["id"].as_str().unwrap_or("");
                        let label = cp["label"].as_str().unwrap_or("");
                        let files = cp["files"].as_u64().unwrap_or(0);
                        let unit = self.locale.t("files", "个文件");
                        lines.push(format!("  {id}  [{label}]  ({files} {unit})"));
                    }
                    self.push_system(lines.join("\n"));
                }
            }
            "/undo" => match self.ctx.checkpoints.undo(&self.ctx) {
                Ok((id, effects)) => {
                    let ns = effects.len().to_string();
                    self.push_system(self.locale.fmt(
                        [
                            "Undo applied from {0} ({1} file change(s)).",
                            "已从检查点 {0} 撤销（{1} 处文件变更）。",
                            "已從檢查點 {0} 復原（{1} 處檔案變更）。",
                            "チェックポイント {0} から元に戻しました（{1} 件の変更）。",
                            "체크포인트 {0}에서 실행 취소됨 ({1}개 파일 변경).",
                            "Änderungen von {0} rückgängig gemacht ({1} Dateiänderung(en)).",
                            "Deshecho desde {0} ({1} cambio(s) de archivo).",
                            "Annulation appliquée depuis {0} ({1} modification(s)).",
                            "Отменено из {0} ({1} изм. файлов).",
                        ],
                        &[("{0}", &id), ("{1}", &ns)],
                    ));
                }
                Err(e) => {
                    self.push_error(format!("{}: {e}", self.locale.t("undo error", "撤销失败")))
                }
            },
            "/redo" => match self.ctx.checkpoints.redo(&self.ctx) {
                Ok((id, effects)) => {
                    let ns = effects.len().to_string();
                    self.push_system(self.locale.fmt(
                        [
                            "Redo applied from {0} ({1} file change(s)).",
                            "已从检查点 {0} 重做（{1} 处文件变更）。",
                            "已從檢查點 {0} 重做（{1} 處檔案變更）。",
                            "チェックポイント {0} からやり直しました（{1} 件の変更）。",
                            "체크포인트 {0}에서 다시 실행됨 ({1}개 파일 변경).",
                            "Änderungen von {0} wiederhergestellt ({1} Dateiänderung(en)).",
                            "Rehecho desde {0} ({1} cambio(s) de archivo).",
                            "Rétablissement appliqué depuis {0} ({1} modification(s)).",
                            "Повторено из {0} ({1} изм. файлов).",
                        ],
                        &[("{0}", &id), ("{1}", &ns)],
                    ));
                }
                Err(e) => {
                    self.push_error(format!("{}: {e}", self.locale.t("redo error", "重做失败")))
                }
            },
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
            "/history" => self.cmd_history(rest),
            "/status" => self.cmd_status(),
            "/continue" => {
                let msg = if rest.is_empty() {
                    "Continue from where you left off.".to_string()
                } else {
                    format!("Continue: {rest}")
                };
                self.start_turn(msg);
            }
            "/export" => self.cmd_export(rest),
            "/attach" => self.cmd_attach(rest),
            "/paste" => self.cmd_paste(),
            "/skills" => {
                let skills = nola_modules::skills::discover_skills_detailed(
                    Some(&self.store),
                    &self.workspace,
                    self.suite.user_home.as_deref(),
                );
                if skills.is_empty() {
                    self.push_system(self.locale.t("No skills discovered.", "暂未发现可用技能。"));
                } else {
                    let lines: Vec<String> = skills
                        .into_iter()
                        .map(|s| {
                            let name = s["name"].as_str().unwrap_or("");
                            let desc = s["description"].as_str().unwrap_or("");
                            let enabled = s["enabled"].as_bool().unwrap_or(true);
                            let state = if enabled {
                                self.locale.t("on", "启用")
                            } else {
                                self.locale.t("off", "停用")
                            };
                            format!("  [{state}] {name} — {desc}")
                        })
                        .collect();
                    self.push_system(lines.join("\n"));
                }
            }
            "/tools" => {
                let specs = if rest.is_empty() {
                    self.registry.all_specs()
                } else {
                    self.registry.search_specs(rest)
                };
                let lines: Vec<String> = specs
                    .into_iter()
                    .map(|spec| {
                        format!(
                            "  [{:?}] {} — {}",
                            spec.tier, spec.schema.name, spec.schema.description
                        )
                    })
                    .collect();
                self.push_system(if lines.is_empty() {
                    self.locale
                        .t("No matching tools.", "没有匹配的工具。")
                        .to_string()
                } else {
                    lines.join("\n")
                });
            }
            "/rooms" => self.cmd_list_rooms(),
            "/room" => self.cmd_room(rest),
            other => {
                self.push_error(self.locale.format_unknown_slash(other));
            }
        }
    }

    fn collect_model_picker_items(&mut self, route: &ModelRouteConfig) -> Vec<PickerItem> {
        // Refresh active config from SQLite so models added via CLI/Web/Desktop appear immediately.
        let fresh = load_active_config(&self.store);
        if !fresh.llm.connections.is_empty() {
            self.cfg = fresh;
        }

        let mut items: Vec<PickerItem> = Vec::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();

        for conn in &self.cfg.llm.connections {
            for m in &conn.models {
                if seen.insert((conn.id.clone(), m.id.clone())) {
                    let is_current = conn.id == route.connection_id && m.id == route.model;
                    let value = format!("{}:{}", conn.id, m.id);
                    let mut detail_parts = vec![conn.endpoint.clone()];
                    if let Some(ctx) = m.context_window {
                        detail_parts.push(format!("ctx={}k", ctx / 1000));
                    }
                    items.push(PickerItem {
                        value: value.clone(),
                        label: value,
                        detail: detail_parts.join(" · "),
                        is_current,
                    });
                }
            }
        }

        // Also include enabled models from canonical `model_connection` records in SQLite
        // (e.g. configured via macOS/iOS/Android/Web Model Center).
        if let Ok(conns) = self.store.list_module_records::<Value>("model_connection") {
            for c in conns {
                let enabled = c
                    .pointer("/connection/enabled")
                    .or_else(|| c.get("enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if !enabled {
                    continue;
                }
                let conn_id = c
                    .pointer("/connection/id")
                    .or_else(|| c.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let endpoint = c
                    .pointer("/connection/base_url")
                    .or_else(|| c.pointer("/connection/endpoint"))
                    .or_else(|| c.get("base_url"))
                    .or_else(|| c.get("endpoint"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if conn_id.is_empty() {
                    continue;
                }
                if let Some(models) = c.pointer("/catalog/models").and_then(|v| v.as_array()) {
                    for m in models {
                        let mid = m
                            .get("model_id")
                            .or_else(|| m.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if mid.is_empty() || !seen.insert((conn_id.clone(), mid.clone())) {
                            continue;
                        }
                        let is_current = conn_id == route.connection_id && mid == route.model;
                        let value = format!("{conn_id}:{mid}");
                        items.push(PickerItem {
                            value: value.clone(),
                            label: value,
                            detail: endpoint.clone(),
                            is_current,
                        });
                    }
                }
            }
        }

        // Ensure the currently active route is always selectable/visible even if launched with ad-hoc `--model`.
        if !route.model.is_empty()
            && seen.insert((route.connection_id.clone(), route.model.clone()))
        {
            let value = if route.connection_id.is_empty() {
                route.model.clone()
            } else {
                format!("{}:{}", route.connection_id, route.model)
            };
            items.insert(
                0,
                PickerItem {
                    value: value.clone(),
                    label: value,
                    detail: format!("{} · ctx={}k", route.endpoint, route.context_window / 1000),
                    is_current: true,
                },
            );
        }

        items
    }

    fn cmd_model(&mut self, arg: &str) {
        let mut route = self.route_snapshot();
        let trimmed_arg = arg.trim();
        if trimmed_arg.is_empty() {
            let items = self.collect_model_picker_items(&route);
            if self.interactive && !items.is_empty() {
                let mut picker = PickerState::new(
                    PickerKind::Model,
                    self.locale.t("Select Model", "选择模型").to_string(),
                    items,
                );
                picker.clamp_selection(10);
                self.active_modal = Some(ActiveModal::Picker(picker));
                return;
            }
            let mut lines = vec![format!(
                "Active model: {}:{} ({}, ctx={}k, thinking={})",
                route.connection_id,
                route.model,
                route.protocol.as_str(),
                route.context_window / 1000,
                route.reasoning_effort.as_deref().unwrap_or("automatic")
            )];
            for item in &items {
                let marker = if item.is_current { "*" } else { " " };
                lines.push(format!("  {marker} {}  ({})", item.label, item.detail));
            }
            self.push_system(lines.join("\n"));
            return;
        }

        // Allow optional inline thinking intensity: `/model <model_id> <auto|none|low|medium|high>`
        let mut arg_parts = trimmed_arg.split_whitespace();
        let arg = arg_parts.next().unwrap_or(trimmed_arg);
        let inline_effort = arg_parts.next().map(|s| s.to_ascii_lowercase());

        let prev_effort = route.reasoning_effort.clone();
        let mut matched = false;
        for conn in &self.cfg.llm.connections {
            for m in &conn.models {
                let full_id = format!("{}:{}", conn.id, m.id);
                if m.id == arg || full_id == arg {
                    let mut next_cfg = self.cfg.clone();
                    next_cfg.llm.default_model = Some(DefaultModelSelection {
                        connection: conn.id.clone(),
                        model: m.id.clone(),
                    });
                    if let Ok(mut resolved) = resolve_model_route(&next_cfg) {
                        if resolved.reasoning_effort.is_none() {
                            resolved.reasoning_effort = prev_effort.clone();
                        }
                        route = resolved;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                break;
            }
        }
        if !matched {
            if let Some((conn_id, model_id)) = arg.split_once(':') {
                let conn_id = conn_id.trim();
                let model_id = model_id.trim();
                if !conn_id.is_empty()
                    && !model_id.is_empty()
                    && self.cfg.llm.connections.iter().any(|c| c.id == conn_id)
                {
                    let mut next_cfg = self.cfg.clone();
                    if let Some(conn) = next_cfg
                        .llm
                        .connections
                        .iter_mut()
                        .find(|c| c.id == conn_id)
                    {
                        if !conn.models.iter().any(|m| m.id == model_id) {
                            conn.models.push(crate::config::ModelEntry {
                                id: model_id.to_string(),
                                context_window: None,
                                compact_threshold_tokens: None,
                                max_output_tokens: None,
                                temperature: None,
                                top_p: None,
                                top_k: None,
                                reasoning_effort: None,
                                capabilities: None,
                            });
                        }
                    }
                    next_cfg.llm.default_model = Some(DefaultModelSelection {
                        connection: conn_id.to_string(),
                        model: model_id.to_string(),
                    });
                    if let Ok(mut resolved) = resolve_model_route(&next_cfg) {
                        if resolved.reasoning_effort.is_none() {
                            resolved.reasoning_effort = prev_effort.clone();
                        }
                        resolved.model = model_id.to_string();
                        route = resolved;
                        matched = true;
                    }
                }
            }
            if !matched {
                if let Some((conn_id, model_id)) = arg.split_once(':') {
                    let conn_id = conn_id.trim();
                    let model_id = model_id.trim();
                    if let Ok(conns) = self.store.list_module_records::<Value>("model_connection") {
                        if let Some(c) = conns.into_iter().find(|c| {
                            c.pointer("/connection/id")
                                .or_else(|| c.get("id"))
                                .and_then(|v| v.as_str())
                                == Some(conn_id)
                        }) {
                            let endpoint = c
                                .pointer("/connection/base_url")
                                .or_else(|| c.pointer("/connection/endpoint"))
                                .or_else(|| c.get("base_url"))
                                .or_else(|| c.get("endpoint"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let proto_raw = c
                                .pointer("/connection/wire_protocol")
                                .or_else(|| c.pointer("/connection/protocol"))
                                .or_else(|| c.get("wire_protocol"))
                                .or_else(|| c.get("protocol"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("openai_chat");
                            if !endpoint.is_empty() && !model_id.is_empty() {
                                let protocol = match proto_raw {
                                    "responses" | "openai_responses" | "open_ai_responses" => {
                                        ModelProtocol::OpenAiResponses
                                    }
                                    "anthropic" | "anthropic_messages" => {
                                        ModelProtocol::AnthropicMessages
                                    }
                                    "siwc" | "siwc_responses" | "chatgpt" => {
                                        ModelProtocol::SiwcResponses
                                    }
                                    "gemini" | "google_gemini" | "google" => ModelProtocol::Gemini,
                                    _ => ModelProtocol::OpenAiChat,
                                };
                                let vault_key = Vault::open(default_vault_path(&self.db_path))
                                    .ok()
                                    .and_then(|v| {
                                        v.get_secret(&format!("llm.connection.{conn_id}.api_key"))
                                            .ok()
                                            .flatten()
                                            .or_else(|| {
                                                v.get_secret(&format!("model_connection:{conn_id}"))
                                                    .ok()
                                                    .flatten()
                                            })
                                    })
                                    .unwrap_or_default();
                                // Extract per-model metadata (`context_window`, `max_output_tokens`,
                                // `capabilities`) from the Model Center record so stale cloud values
                                // are never carried over onto the new endpoint.
                                let catalog_entry = c
                                    .pointer("/catalog/models")
                                    .or_else(|| c.get("models"))
                                    .and_then(|v| v.as_array())
                                    .and_then(|arr| {
                                        arr.iter().find(|m| {
                                            m.get("id")
                                                .or_else(|| m.get("model_id"))
                                                .and_then(|v| v.as_str())
                                                == Some(model_id)
                                        })
                                    });
                                let context_window = crate::model_catalog::resolve_model_context_window(
                                    catalog_entry
                                        .and_then(|m| {
                                            m.get("context_window")
                                                .or_else(|| m.get("contextWindow"))
                                                .and_then(|v| v.as_u64())
                                        })
                                        .or_else(|| {
                                            c.pointer("/connection/context_window")
                                                .or_else(|| c.get("context_window"))
                                                .and_then(|v| v.as_u64())
                                        })
                                        .map(|v| v as usize),
                                    &endpoint,
                                    model_id,
                                    true,
                                );
                                let max_output_tokens = catalog_entry
                                    .and_then(|m| {
                                        m.get("max_output_tokens")
                                            .or_else(|| m.get("maxOutputTokens"))
                                            .and_then(|v| v.as_u64())
                                    })
                                    .map(|v| v as usize);
                                let parsed_caps = catalog_entry
                                    .and_then(|m| {
                                        m.get("execution_capabilities")
                                            .or_else(|| m.get("capabilities"))
                                    })
                                    .or_else(|| c.get("capabilities"))
                                    .and_then(|v| {
                                        serde_json::from_value::<ModelCapabilities>(v.clone()).ok()
                                    });
                                let capabilities = crate::web_api::infer_model_capabilities(
                                    model_id,
                                    parsed_caps.as_ref(),
                                );

                                route.connection_id = conn_id.to_string();
                                route.model = model_id.to_string();
                                route.endpoint = endpoint;
                                route.protocol = protocol;
                                // Security invariant: ALWAYS overwrite api_key so switching to a
                                // keyless local endpoint (Ollama/vLLM/llama.cpp) clears any prior
                                // cloud bearer token.
                                route.api_key = vault_key;
                                route.context_window = context_window;
                                route.max_output_tokens = max_output_tokens;
                                route.temperature = None;
                                route.top_p = None;
                                route.top_k = None;
                                route.capabilities = capabilities;
                                route.reasoning_effort = prev_effort.clone();
                                matched = true;
                            }
                        }
                    }
                }
            }
            if !matched {
                if arg.contains(':') {
                    self.push_error(self.locale.fmt(
                        [
                            "Unknown model or connection '{0}'. Run `/model` to list configured models.",
                            "未找到模型连接或模型：{0}（请使用 /model 查看可用模型）",
                            "找不到模型連線或模型：{0}（請使用 /model 查看可用模型）",
                            "不明なモデルまたは接続 '{0}'。`/model` で設定済みモデルを確認してください。",
                            "알 수 없는 모델 또는 연결 '{0}'. `/model` 로 구성된 모델을 확인하세요.",
                            "Unbekanntes Modell oder Verbindung '{0}'. `/model` listet konfigurierte Modelle.",
                            "Modelo o conexión desconocidos '{0}'. Usa `/model` para ver los modelos configurados.",
                            "Modèle ou connexion inconnus '{0}'. Utilisez `/model` pour la liste.",
                            "Неизвестная модель или подключение '{0}'. Введите `/model` для списка.",
                        ],
                        &[("{0}", arg)],
                    ));
                    return;
                }
                // Bare model ID not listed in configured connections: apply as a session-only
                // override without silently overwriting saved `default_model` with a potential typo.
                route.model = arg.to_string();
            }
        }
        if let Some(ref eff) = inline_effort {
            match eff.as_str() {
                "none" | "off" => route.reasoning_effort = Some("none".to_string()),
                "low" => route.reasoning_effort = Some("low".to_string()),
                "medium" => route.reasoning_effort = Some("medium".to_string()),
                "high" => route.reasoning_effort = Some("high".to_string()),
                "auto" | "automatic" | "default" => route.reasoning_effort = None,
                _ => {}
            }
        }
        let msg = if matched {
            self.locale.format_switched_model(
                &route.connection_id,
                &route.model,
                route.reasoning_effort.as_deref(),
                self.running,
            )
        } else {
            self.locale.fmt(
                [
                    "Temporarily switched session model to {0}:{1} (unrecognized model ID; default_model was not overwritten)",
                    "已为当前会话临时切换模型为 {0}:{1}（未在已配置列表中，未写入默认配置）",
                    "已為目前工作階段暫時切換模型為 {0}:{1}（未在已設定列表中，未寫入預設設定）",
                    "現在のセッションのモデルを一時的に {0}:{1} に切り替えました（未登録のため既定設定は未変更）",
                    "현재 세션 모델을 {0}:{1}(으)로 임시 전환했습니다 (미등록 모델 ID; 기본 설정 유지)",
                    "Sitzungsmodell vorübergehend auf {0}:{1} umgestellt (unbekannte Modell-ID; Standard unverändert)",
                    "Modelo de sesión cambiado temporalmente a {0}:{1} (ID no reconocido; no se sobrescribió el predeterminado)",
                    "Modèle de session temporairement changé vers {0}:{1} (ID non reconnu ; modèle par défaut conservé)",
                    "Модель сессии временно переключена на {0}:{1} (неизвестный ID; модель по умолчанию не изменена)",
                ],
                &[("{0}", &route.connection_id), ("{1}", &route.model)],
            )
        };
        if matched
            && !route.connection_id.is_empty()
            && !route.model.is_empty()
            && self
                .cfg
                .llm
                .connections
                .iter()
                .any(|c| c.id == route.connection_id)
        {
            self.cfg.llm.default_model = Some(DefaultModelSelection {
                connection: route.connection_id.clone(),
                model: route.model.clone(),
            });
            let _ = crate::config::save_applied_config(&self.store, &self.cfg);
        }
        self.update_route(route);
        self.push_system(msg);
    }

    fn cmd_mouse(&mut self, rest: &str) {
        let trimmed = rest.trim().to_ascii_lowercase();
        let next = match trimmed.as_str() {
            "" => !self.mouse_capture_enabled,
            "on" | "1" | "true" | "enable" | "enabled" => true,
            "off" | "0" | "false" | "disable" | "disabled" => false,
            _ => {
                self.push_error(
                    self.locale
                        .t("Usage: /mouse [on|off]", "用法：/mouse [on|off]"),
                );
                return;
            }
        };
        self.mouse_capture_enabled = next;
        self.pending_mouse_capture = Some(next);
        if next {
            self.push_system(self.locale.t(
                "Mouse capture enabled (wheel scrolling active; run `/mouse off` for native terminal text selection).",
                "已开启鼠标捕获（支持滚轮滚动；需要终端原生选中复制时可执行 `/mouse off`）。",
            ));
        } else {
            self.push_system(self.locale.t(
                "Mouse capture disabled — native terminal text selection & copy is now active. Run `/mouse on` to re-enable wheel scrolling.",
                "已关闭鼠标捕获 — 现在可直接使用终端原生拖拽选中并复制文本。执行 `/mouse on` 可恢复滚轮滚动。",
            ));
        }
    }

    fn cmd_copy(&mut self) {
        let latest_reply = self
            .transcript
            .iter()
            .rev()
            .find(|e| matches!(e.kind, TranscriptKind::Assistant) && !e.body.trim().is_empty())
            .map(|e| e.body.clone())
            .or_else(|| {
                (!self.streaming_text.trim().is_empty()).then(|| self.streaming_text.clone())
            });
        let Some(text) = latest_reply else {
            self.push_system(self.locale.t(
                "No assistant reply available to copy yet.",
                "当前暂无可复制的助手回复。",
            ));
            return;
        };
        let osc52 = encode_osc52_clipboard(&text);
        if self.interactive {
            let mut out = io::stdout();
            if let Err(e) = out.write_all(osc52.as_bytes()).and_then(|_| out.flush()) {
                self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("clipboard copy failed", "复制到剪贴板失败")
                ));
                return;
            }
        }
        let chars = text.chars().count().to_string();
        self.push_system(self.locale.fmt(
            [
                "Copied latest assistant reply to clipboard via OSC 52 ({0} chars).",
                "已通过 OSC 52 将最新助手回复复制到剪贴板（{0} 字符）。",
                "已透過 OSC 52 將最新助手回覆複製到剪貼簿（{0} 字元）。",
                "最新の回答を OSC 52 でクリップボードにコピーしました（{0} 文字）。",
                "OSC 52로 최신 어시스턴트 응답을 클립보드에 복사했습니다 ({0}자).",
                "Letzte Antwort per OSC 52 in die Zwischenablage kopiert ({0} Zeichen).",
                "Última respuesta copiada al portapapeles vía OSC 52 ({0} car.).",
                "Dernière réponse copiée dans le presse-papiers via OSC 52 ({0} car.).",
                "Последний ответ скопирован в буфер через OSC 52 ({0} симв.).",
            ],
            &[("{0}", &chars)],
        ));
    }

    fn cycle_reasoning_effort(&mut self, forward: bool) {
        const LEVELS: [Option<&str>; 5] = [
            None,
            Some("none"),
            Some("low"),
            Some("medium"),
            Some("high"),
        ];
        let mut route = self.route_snapshot();
        let cur_idx = LEVELS
            .iter()
            .position(|lvl| *lvl == route.reasoning_effort.as_deref())
            .unwrap_or(0);
        let next_idx = if forward {
            (cur_idx + 1) % LEVELS.len()
        } else if cur_idx == 0 {
            LEVELS.len() - 1
        } else {
            cur_idx - 1
        };
        route.reasoning_effort = LEVELS[next_idx].map(ToOwned::to_owned);
        self.update_route(route);
    }

    fn open_thinking_picker(&mut self, for_model: Option<&str>) {
        let route = self.route_snapshot();
        let cur = route.reasoning_effort.as_deref().unwrap_or("automatic");
        let options = [
            (
                "automatic",
                self.locale.t("automatic", "自动 (auto)"),
                self.locale
                    .t("Follow model default", "跟随模型默认推理策略"),
            ),
            (
                "none",
                self.locale.t("none", "关闭 (none)"),
                self.locale.t("Disable extended reasoning", "关闭深度思考"),
            ),
            (
                "low",
                self.locale.t("low", "轻度 (low)"),
                self.locale.t("Fast brief reasoning", "快速轻量思考"),
            ),
            (
                "medium",
                self.locale.t("medium", "中等 (medium)"),
                self.locale
                    .t("Balanced depth and speed", "兼顾速度与思考深度"),
            ),
            (
                "high",
                self.locale.t("high", "深度 (high)"),
                self.locale
                    .t("Maximum reasoning budget", "最大深度推理预算"),
            ),
        ];
        let items = options
            .into_iter()
            .map(|(val, label, detail)| PickerItem {
                value: val.to_string(),
                label: label.to_string(),
                detail: detail.to_string(),
                is_current: cur.eq_ignore_ascii_case(val),
            })
            .collect();
        let title = if let Some(model_name) = for_model {
            format!(
                "{} · {}",
                self.locale.t("Reasoning Effort", "选择思考强度"),
                truncate_with_ellipsis(model_name, 32)
            )
        } else {
            self.locale
                .t("Select Reasoning Effort", "选择思考强度")
                .to_string()
        };
        let mut picker = PickerState::new(PickerKind::Thinking, title, items);
        picker.clamp_selection(10);
        self.active_modal = Some(ActiveModal::Picker(picker));
    }

    fn cmd_thinking(&mut self, arg: &str) {
        let mut route = self.route_snapshot();
        if arg.is_empty() {
            if self.interactive {
                self.open_thinking_picker(None);
                return;
            }
            let cur_label = self.locale.effort_label(route.reasoning_effort.as_deref());
            self.push_system(self.locale.fmt(
                [
                    "Reasoning effort: {0} (options: none | low | medium | high | automatic)",
                    "当前思考强度：{0}（可选：none | low | medium | high | auto）",
                    "目前思考強度：{0}（可選：none | low | medium | high | auto）",
                    "現在の思考強度：{0}（選択：none | low | medium | high | auto）",
                    "현재 사고 강도: {0} (옵션: none | low | medium | high | auto)",
                    "Aktuelle Denktiefe: {0} (Optionen: none | low | medium | high | auto)",
                    "Intensidad de razonamiento: {0} (opciones: none | low | medium | high | auto)",
                    "Intensité de réflexion : {0} (options : none | low | medium | high | auto)",
                    "Глубина мышления: {0} (варианты: none | low | medium | high | auto)",
                ],
                &[("{0}", cur_label)],
            ));
            return;
        }
        let norm = arg.trim().to_ascii_lowercase();
        match norm.as_str() {
            "none" | "off" => route.reasoning_effort = Some("none".to_string()),
            "low" => route.reasoning_effort = Some("low".to_string()),
            "medium" => route.reasoning_effort = Some("medium".to_string()),
            "high" => route.reasoning_effort = Some("high".to_string()),
            "auto" | "automatic" | "default" => route.reasoning_effort = None,
            other => {
                self.push_error(self.locale.fmt(
                    [
                        "Invalid thinking level '{0}'. Expected: none | low | medium | high | automatic",
                        "无效的思考强度 '{0}'，可选：none | low | medium | high | auto",
                        "無效的思考強度 '{0}'，可選：none | low | medium | high | auto",
                        "無効な思考強度 '{0}'。指定可能：none | low | medium | high | auto",
                        "잘못된 사고 강도 '{0}'. 사용 가능: none | low | medium | high | auto",
                        "Ungültige Denktiefe '{0}'. Erwartet: none | low | medium | high | auto",
                        "Nivel de razonamiento inválido '{0}'. Esperado: none | low | medium | high | auto",
                        "Niveau de réflexion invalide '{0}'. Attendu : none | low | medium | high | auto",
                        "Недопустимый уровень мышления '{0}'. Доступно: none | low | medium | high | auto",
                    ],
                    &[("{0}", other)],
                ));
                return;
            }
        }
        let eff_opt = route.reasoning_effort.clone();
        self.update_route(route);
        self.push_system(
            self.locale
                .format_switched_thinking(eff_opt.as_deref(), self.running),
        );
    }

    fn cmd_lang(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() {
            if self.interactive {
                let mut items = vec![PickerItem {
                    value: "system".to_string(),
                    label: self.locale.t("System Default", "跟随系统默认").to_string(),
                    detail: self
                        .locale
                        .t("Follow system environment locale", "自动检测终端环境语言")
                        .to_string(),
                    is_current: false,
                }];
                for loc in TuiLocale::ALL {
                    items.push(PickerItem {
                        value: loc.code().to_string(),
                        label: loc.native_name().to_string(),
                        detail: loc.code().to_string(),
                        is_current: self.locale == loc,
                    });
                }
                let mut picker = PickerState::new(
                    PickerKind::Language,
                    self.locale.t("Select Language", "选择界面语言").to_string(),
                    items,
                );
                picker.clamp_selection(10);
                self.active_modal = Some(ActiveModal::Picker(picker));
                return;
            }
            let codes: Vec<&str> = TuiLocale::ALL.iter().map(|l| l.code()).collect();
            self.push_system(format!(
                "{} ({}) — {}",
                self.locale.native_name(),
                self.locale.code(),
                codes.join(" | ")
            ));
            return;
        }
        if arg.eq_ignore_ascii_case("system") || arg.eq_ignore_ascii_case("auto") {
            let _ = self.store.set_kv("tui_locale", &json!("system"));
            let next = TuiLocale::from_env();
            self.locale = next;
            self.entry_render_cache.clear();
            self.push_system(next.format_switched_lang(next, true));
            return;
        }
        if let Some(next) = TuiLocale::parse_explicit(arg) {
            let _ = self.store.set_kv("tui_locale", &json!(next.code()));
            self.locale = next;
            self.entry_render_cache.clear();
            self.push_system(next.format_switched_lang(next, false));
        } else {
            let codes: Vec<&str> = TuiLocale::ALL.iter().map(|l| l.code()).collect();
            self.push_error(format!(
                "Unsupported language '{arg}'. Available: system | {}",
                codes.join(" | ")
            ));
        }
    }

    /// `/compact`: summarising may take up to ~120s of LLM time, so interactive sessions run it
    /// on a worker thread and report completion/error through `WorkerMsg::Notice`.
    fn scroll_transcript_up(&mut self, lines: usize) {
        self.auto_follow = false;
        self.scroll_offset = self.scroll_offset.saturating_add(lines);
    }

    fn scroll_transcript_down(&mut self, lines: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
        if self.scroll_offset == 0 {
            self.auto_follow = true;
        }
    }

    fn cmd_compact(&mut self) {
        if self.compacting.swap(true, Ordering::SeqCst) {
            self.push_system(self.locale.t(
                "A compaction is already running in the background.",
                "已有压缩任务正在后台运行。",
            ));
            return;
        }
        let route = self.route_snapshot();
        let store = self.store.clone();
        let client = self.llm_client.clone();
        let sid = self.session_id.clone();
        let locale = self.locale;
        if !self.interactive {
            let (is_error, text) = compact_outcome_notice(
                compact_session_now(&store, client.as_ref(), Some(&route), &sid),
                locale,
            );
            self.compacting.store(false, Ordering::SeqCst);
            if is_error {
                self.push_error(text);
            } else {
                self.push_system(text);
            }
            return;
        }
        self.push_system(self.locale.t(
            "⠋ Compacting context in the background… (you can keep working; the result will be reported here)",
            "⠋ 正在后台压缩上下文…（可继续操作，完成后会在此提示）",
        ));
        let tx = self.worker_tx.clone();
        let flag = Arc::clone(&self.compacting);
        thread::spawn(move || {
            let (is_error, text) = compact_outcome_notice(
                compact_session_now(&store, client.as_ref(), Some(&route), &sid),
                locale,
            );
            flag.store(false, Ordering::SeqCst);
            let _ = tx.send(WorkerMsg::Notice { is_error, text });
        });
    }

    fn cmd_allow(&mut self, rest: &str) {
        if rest.is_empty() {
            if self.interactive {
                let cur = self.permission_profile.as_canonical_str();
                let items = vec![
                    PickerItem {
                        value: "workspace_auto".to_string(),
                        label: self
                            .locale
                            .t("workspace_auto", "工作区自主 (workspace_auto)")
                            .to_string(),
                        detail: self
                            .locale
                            .t(
                                "Auto-approve in-workspace edits & sandboxed commands",
                                "自动放行工作区编辑与沙盒命令，高风险操作需确认",
                            )
                            .to_string(),
                        is_current: cur == "workspace_auto",
                    },
                    PickerItem {
                        value: "cautious".to_string(),
                        label: self.locale.t("cautious", "谨慎模式 (cautious)").to_string(),
                        detail: self
                            .locale
                            .t(
                                "Ask before write/exec/network actions",
                                "写文件/执行命令/联网操作前需确认",
                            )
                            .to_string(),
                        is_current: cur == "cautious",
                    },
                    PickerItem {
                        value: "allow_all".to_string(),
                        label: self
                            .locale
                            .t("allow_all", "全部允许 (allow_all)")
                            .to_string(),
                        detail: self
                            .locale
                            .t(
                                "Auto-approve workspace tools without prompts",
                                "自动放行工作区工具调用（免确认）",
                            )
                            .to_string(),
                        is_current: cur == "allow_all",
                    },
                ];
                let mut picker = PickerState::new(
                    PickerKind::Permission,
                    self.locale
                        .t("Select Permission Mode", "选择权限模式")
                        .to_string(),
                    items,
                );
                picker.clamp_selection(10);
                self.active_modal = Some(ActiveModal::Picker(picker));
                return;
            }
            let perm_label = self.locale.permission_label(self.permission_profile);
            self.push_system(self.locale.fmt(
                [
                    "Active permission profile: {0} (use `/allow workspace_auto`, `/allow cautious`, or `/allow allow_all`)",
                    "当前权限模式：{0}（可用 `/allow workspace_auto`、`/allow cautious` 或 `/allow allow_all` 切换）",
                    "目前權限模式：{0}（可用 `/allow workspace_auto`、`/allow cautious` 或 `/allow allow_all` 切換）",
                    "現在の権限モード：{0}（`/allow workspace_auto`、`/allow cautious`、`/allow allow_all` で切替）",
                    "현재 권한 모드: {0} (`/allow workspace_auto`, `/allow cautious`, `/allow allow_all` 로 전환)",
                    "Aktiver Berechtigungsmodus: {0} (`/allow workspace_auto`, `/allow cautious` oder `/allow allow_all`)",
                    "Perfil de permisos activo: {0} (usa `/allow workspace_auto`, `/allow cautious` o `/allow allow_all`)",
                    "Mode de permissions actif : {0} (`/allow workspace_auto`, `/allow cautious` ou `/allow allow_all`)",
                    "Активный режим разрешений: {0} (`/allow workspace_auto`, `/allow cautious` или `/allow allow_all`)",
                ],
                &[("{0}", perm_label)],
            ));
            return;
        }
        match PermissionProfile::parse_strict(rest) {
            Ok(next) => {
                self.apply_permission_profile(next, true);
            }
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
        self.base_policy = EffectivePolicy::load(
            &self.workspace,
            self.suite.user_home.as_deref(),
            self.workspace_trusted,
            Some(self.permission_profile),
            self.network_allowed,
        );
        crate::web_api::apply_store_user_permission_rules(&self.store, &mut self.base_policy);
        // Switching the permission profile must not silently drop Plan Mode.
        self.base_policy.plan_mode = self.cached_plan_mode;
        self.ctx.permission_profile = self.permission_profile;
        self.subagents
            .configure_parent(self.route_snapshot(), self.base_policy.clone());
        if announce {
            self.push_system(
                self.locale
                    .format_switched_permission(self.permission_profile),
            );
        }
    }

    fn cmd_plan(&mut self, rest: &str) {
        self.cmd_plan_inner(rest);
        // Every /plan branch re-syncs the subagent parent policy (plan_mode included).
        self.subagents
            .configure_parent(self.route_snapshot(), self.base_policy.clone());
    }

    fn cmd_plan_inner(&mut self, rest: &str) {
        let sub = rest.trim().to_ascii_lowercase();
        let apply_mode = |enabled| {
            crate::runtime_state::change_plan(
                &self.store, &self.session_id, nola_engine::planning::PlanChange::Mode(enabled),
            ).map(|_| ()).map_err(|(_, message)| message)
        };
        match sub.as_str() {
            "" => {
                let next = !self.current_plan_mode();
                match apply_mode(next) {
                    Ok(()) => {
                        self.base_policy.plan_mode = next;
                        self.cached_plan_mode = next;
                        self.push_system(format!(
                            "{}: {}",
                            self.locale.t("Plan Mode", "计划模式"),
                            if next {
                                self.locale.t("ON [PLAN]", "已开启 [计划]")
                            } else {
                                self.locale.t("OFF", "已关闭")
                            }
                        ));
                    }
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("plan error", "计划模式错误")
                    )),
                }
            }
            "on" | "enable" => match apply_mode(true) {
                Ok(()) => {
                    self.base_policy.plan_mode = true;
                    self.cached_plan_mode = true;
                    self.push_system(self.locale.t(
                        "Plan Mode enabled [PLAN]. Mutating tools are gated until plan approval.",
                        "计划模式已开启。写操作与变更工具将在计划获批前被拦截。",
                    ));
                }
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("plan error", "计划模式错误")
                )),
            },
            "off" | "disable" => match apply_mode(false) {
                Ok(()) => {
                    self.base_policy.plan_mode = false;
                    self.cached_plan_mode = false;
                    self.push_system(self.locale.t("Plan Mode disabled.", "计划模式已关闭。"));
                }
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("plan error", "计划模式错误")
                )),
            },
            "show" => {
                let active = self.current_plan_mode();
                let plan = load_session_plan(&self.store, &self.session_id);
                let todos = load_session_todos(&self.store, &self.session_id);
                let mut out = format!(
                    "{}: {}\n",
                    self.locale.t("Plan Mode", "计划模式"),
                    if active {
                        self.locale.t("ON", "已开启")
                    } else {
                        self.locale.t("OFF", "已关闭")
                    }
                );
                if plan.is_null() {
                    out.push_str(self.locale.t("No proposed plan yet.", "暂无待审批计划。"));
                } else {
                    let rev = plan["revision"].as_u64().unwrap_or(1);
                    let status = plan["status"].as_str().unwrap_or("proposed");
                    let title = plan["title"].as_str().unwrap_or("Plan");
                    let content = plan["content"].as_str().unwrap_or("");
                    out.push_str(&format!(
                        "{} v{rev} [{status}]: {title}\n{content}",
                        self.locale.t("Plan", "计划")
                    ));
                }
                if let Some(arr) = todos.get("todos").and_then(|v| v.as_array()) {
                    if !arr.is_empty() {
                        out.push_str(self.locale.t("\n\nTodos:", "\n\n待办清单："));
                        for t in arr {
                            let st = t["status"].as_str().unwrap_or("pending");
                            let title = t["title"].as_str().unwrap_or("");
                            out.push_str(&format!("\n  [{st}] {title}"));
                        }
                    }
                }
                self.push_system(out);
            }
            "approve" => match crate::runtime_state::change_plan(&self.store, &self.session_id, nola_engine::planning::PlanChange::Approve).map_err(|(_, message)| message) {
                Ok(plan) => {
                    self.base_policy.plan_mode = false;
                    self.cached_plan_mode = false;
                    let rev = plan["revision"].as_u64().unwrap_or(1);
                    let title = plan["title"].as_str().unwrap_or("Plan");
                    let rev_s = rev.to_string();
                    self.push_system(self.locale.fmt(
                        [
                            "Approved plan rev {0} ({1}) and exited Plan Mode.",
                            "已批准计划 v{0}（{1}）并退出计划模式。",
                            "已核准計畫 v{0}（{1}）並退出計畫模式。",
                            "計画 v{0}（{1}）を承認し、プランモードを終了しました。",
                            "계획 v{0} ({1}) 승인됨 — 플랜 모드를 종료합니다.",
                            "Plan v{0} ({1}) freigegeben und Planmodus beendet.",
                            "Plan v{0} ({1}) aprobado y Modo Plan cerrado.",
                            "Plan v{0} ({1}) approuvé et Mode Plan quitté.",
                            "План v{0} ({1}) утверждён, выход из режима плана.",
                        ],
                        &[("{0}", &rev_s), ("{1}", title)],
                    ));
                }
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("plan approve error", "批准计划失败")
                )),
            },
            other => {
                self.push_error(self.locale.fmt(
                    [
                        "Unknown /plan option '{0}'. Usage: /plan [on|off|show|approve]",
                        "未知 /plan 参数 '{0}'。用法：/plan [on|off|show|approve]",
                        "未知 /plan 參數 '{0}'。用法：/plan [on|off|show|approve]",
                        "不明な /plan オプション '{0}'。使用法：/plan [on|off|show|approve]",
                        "알 수 없는 /plan 옵션 '{0}'. 사용법: /plan [on|off|show|approve]",
                        "Unbekannte /plan-Option '{0}'. Verwendung: /plan [on|off|show|approve]",
                        "Opción /plan desconocida '{0}'. Uso: /plan [on|off|show|approve]",
                        "Option /plan inconnue '{0}'. Usage : /plan [on|off|show|approve]",
                        "Неизвестный параметр /plan '{0}'. Использование: /plan [on|off|show|approve]",
                    ],
                    &[("{0}", other)],
                ));
            }
        }
    }

    fn cmd_diff(&mut self, rest: &str) {
        let staged = match rest.trim() {
            "" => false,
            "--staged" | "--cached" => true,
            _ => {
                self.push_error(
                    self.locale
                        .t("Usage: /diff [--staged]", "用法：/diff [--staged]"),
                );
                return;
            }
        };
        let status_res = self
            .registry
            .execute("git", &self.ctx, json!({"action": "status"}));
        if status_res.is_error {
            let hint = self.locale.t(
                "Open a Git working tree to view changes with /diff.",
                "请在 Git 工作目录中打开 Nola，再用 /diff 查看改动。",
            );
            self.push_error(format!("{}\n{hint}", extract_git_stdout(&status_res)));
            return;
        }
        let diff_res = self.registry.execute(
            "git",
            &self.ctx,
            json!({"action": "diff", "staged": staged, "stat_only": true}),
        );
        if diff_res.is_error {
            self.push_error(extract_git_stdout(&diff_res));
            return;
        }
        let status_txt = extract_git_stdout(&status_res);
        let diff_txt = extract_git_stdout(&diff_res);
        let mut out = String::new();
        out.push_str("=== git status ===\n");
        out.push_str(if status_txt.trim().is_empty() {
            self.locale.t("(clean)\n", "（干净）\n")
        } else {
            &status_txt
        });
        out.push_str("\n=== git diff --stat ===\n");
        out.push_str(if diff_txt.trim().is_empty() {
            self.locale.t("(no diff)", "（无差异）")
        } else {
            &diff_txt
        });
        self.push_system(out);
    }

    fn cmd_worktree(&mut self, rest: &str) {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        let sub = parts.first().copied().unwrap_or("list");
        let args = match sub {
            "list" => json!({"action": "worktree_list"}),
            "create" => {
                let Some(target) = parts.get(1) else {
                    self.push_error(self.locale.t(
                        "Usage: /worktree create <path> [branch]",
                        "用法：/worktree create <路径> [分支]",
                    ));
                    return;
                };
                if let Some(branch) = parts.get(2) {
                    json!({"action": "worktree_create", "target": target, "branch": branch})
                } else {
                    json!({"action": "worktree_create", "target": target})
                }
            }
            "remove" => {
                let Some(target) = parts.get(1) else {
                    self.push_error(self.locale.t(
                        "Usage: /worktree remove <path>",
                        "用法：/worktree remove <路径>",
                    ));
                    return;
                };
                json!({"action": "worktree_remove", "target": target})
            }
            "integrate" => {
                let Some(target) = parts.get(1) else {
                    self.push_error(self.locale.t(
                        "Usage: /worktree integrate <path> [merge|cherry_pick]",
                        "用法：/worktree integrate <路径> [merge|cherry_pick]",
                    ));
                    return;
                };
                let strategy = parts.get(2).copied().unwrap_or("merge");
                json!({"action": "worktree_integrate", "target": target, "strategy": strategy})
            }
            other => {
                self.push_error(self.locale.fmt(
                    [
                        "Unknown /worktree action '{0}'. Usage: /worktree [list|create|remove|integrate]",
                        "未知 /worktree 操作 '{0}'。用法：/worktree [list|create|remove|integrate]",
                        "未知 /worktree 操作 '{0}'。用法：/worktree [list|create|remove|integrate]",
                        "不明な /worktree 操作 '{0}'。使用法：/worktree [list|create|remove|integrate]",
                        "알 수 없는 /worktree 작업 '{0}'. 사용법: /worktree [list|create|remove|integrate]",
                        "Unbekannte /worktree-Aktion '{0}'. Verwendung: /worktree [list|create|remove|integrate]",
                        "Acción /worktree desconocida '{0}'. Uso: /worktree [list|create|remove|integrate]",
                        "Action /worktree inconnue '{0}'. Usage : /worktree [list|create|remove|integrate]",
                        "Неизвестное действие /worktree '{0}'. Использование: /worktree [list|create|remove|integrate]",
                    ],
                    &[("{0}", other)],
                ));
                return;
            }
        };
        let res = self.registry.execute("git", &self.ctx, args);
        let body = extract_git_stdout(&res);
        if res.is_error {
            self.push_error(body);
        } else {
            self.push_system(if body.trim().is_empty() {
                res.payload.to_model_string()
            } else {
                body
            });
        }
    }

    fn cmd_sidebar(&mut self, rest: &str) {
        let arg = rest.trim().to_ascii_lowercase();
        match arg.as_str() {
            "on" | "show" | "open" => {
                self.sidebar_visible = true;
                self.sidebar_user_dismissed = false;
            }
            "off" | "hide" | "close" => {
                self.sidebar_visible = false;
                self.sidebar_user_dismissed = true;
            }
            _ => {
                self.sidebar_visible = !self.sidebar_visible;
                self.sidebar_user_dismissed = !self.sidebar_visible;
            }
        }
        self.refresh_cached_runtime_state();
        self.push_system(if self.sidebar_visible {
            self.locale.t(
                "Mission Control sidebar opened (Ctrl+B to toggle, Ctrl+J/P to focus, Ctrl+X to stop).",
                "已展开右侧任务与委派边栏（Ctrl+B 开关 · Ctrl+J/P 切换焦点 · Ctrl+X 停止子任务）。",
            )
        } else {
            self.locale.t(
                "Mission Control sidebar hidden (Ctrl+B to reopen).",
                "已收起右侧任务与委派边栏（Ctrl+B 可随时重新打开）。",
            )
        });
    }

    fn cmd_focus(&mut self, rest: &str) {
        let target = rest.trim();
        if target.is_empty()
            || target.eq_ignore_ascii_case("main")
            || target.eq_ignore_ascii_case("auto")
        {
            self.focused_task_id = None;
            self.push_system(self.locale.t(
                "Focus set to Main Session (auto-follows active subagents).",
                "焦点已切回主会话（自动跟随运行中的子智能体）。",
            ));
            return;
        }
        self.refresh_cached_runtime_state();
        if let Some(found) = self
            .cached_subagents
            .iter()
            .find(|s| {
                s.task_id == target
                    || s.task_id.ends_with(target)
                    || s.role.eq_ignore_ascii_case(target)
            })
            .cloned()
        {
            self.focused_task_id = Some(found.task_id.clone());
            self.sidebar_visible = true;
            self.sidebar_user_dismissed = false;
            self.push_system(format!(
                "{} @{} [{}]",
                self.locale.t("Focused subagent:", "已聚焦子智能体："),
                found.role,
                found.task_id
            ));
        } else {
            self.push_error(self.locale.fmt(
                [
                    "Subagent '{0}' not found. Run `/tasks` to list tasks.",
                    "未找到子智能体 '{0}'，输入 `/tasks` 查看当前列表。",
                    "找不到子智慧體 '{0}'，輸入 `/tasks` 查看目前列表。",
                    "サブエージェント '{0}' が見つかりません。`/tasks` で一覧を確認してください。",
                    "서브에이전트 '{0}'을(를) 찾을 수 없습니다. `/tasks` 로 목록을 확인하세요.",
                    "Subagent '{0}' nicht gefunden. `/tasks` zeigt aktive Aufgaben.",
                    "Subagente '{0}' no encontrado. Usa `/tasks` para ver la lista.",
                    "Sous-agent '{0}' introuvable. Utilisez `/tasks` pour la liste.",
                    "Субагент '{0}' не найден. Введите `/tasks` для списка.",
                ],
                &[("{0}", target)],
            ));
        }
    }

    fn cmd_delegate(&mut self, rest: &str) {
        let trimmed = rest.trim();
        if trimmed.is_empty() {
            self.push_error(self.locale.t(
                "Usage: /delegate <@expert_or_role> <task prompt>",
                "用法：/delegate <@专家或角色名> <委派任务内容>",
            ));
            return;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let raw_role = parts.next().unwrap_or("").trim().trim_start_matches('@');
        let prompt = parts.next().unwrap_or("").trim();
        if raw_role.is_empty() || prompt.is_empty() {
            self.push_error(self.locale.t(
                "Usage: /delegate <@expert_or_role> <task prompt>",
                "用法：/delegate <@专家或角色名> <委派任务内容>",
            ));
            return;
        }

        let mut args = json!({"prompt": prompt, "background": true});
        match self.resolve_expert(raw_role) {
            Ok(Some(peer)) => args["expert"] = json!(peer.id),
            Ok(None) => args["role"] = json!(raw_role),
            Err(error) => {
                self.push_error(error);
                return;
            }
        }
        self.ctx.session_id = self.session_id.clone();
        self.subagents
            .set_approval_callback(Some(self.build_approval_callback()));
        let result = self.registry.execute("spawn_agent", &self.ctx, args);
        if result.is_error {
            self.push_error(result.payload.ui_summary().to_owned());
            return;
        }
        let ToolModelPayload::Structured { model_data, .. } = result.payload else {
            return;
        };
        match serde_json::from_value::<SubagentTaskSnapshot>(model_data) {
            Ok(snap) => {
                self.focused_task_id = Some(snap.task_id.clone());
                self.sidebar_visible = true;
                self.sidebar_user_dismissed = false;
                self.upsert_subagent_snapshot(snap.clone());
                self.push_system(format!(
                    "↳ {} @{} [{}] · {}",
                    self.locale.t("Delegated to", "已委派给"),
                    snap.role,
                    snap.task_id,
                    truncate_to_width(prompt, 72)
                ));
            }
            Err(e) => self.push_error(format!("delegate error: {e}")),
        }
    }

    fn cmd_experts(&mut self, rest: &str) {
        if rest.trim().is_empty() && self.interactive {
            self.open_expert_picker();
        } else {
            self.cmd_agent(rest);
        }
    }

    fn open_expert_picker(&mut self) {
        let mut items = vec![PickerItem {
            value: "clear".into(),
            label: self
                .locale
                .t("Default Assistant (Nola)", "默认主助手（Nola）")
                .into(),
            detail: self
                .locale
                .t("Clear active expert persona", "恢复默认主会话助手")
                .into(),
            is_current: self.active_expert.is_none(),
        }];
        if let Ok(peers) = self.callable_experts() {
            for p in peers {
                let is_curr = self
                    .active_expert
                    .as_ref()
                    .is_some_and(|a| a.id == p.id);
                let tools_note = if p.allowed_tools.is_empty() {
                    self.locale.t("all tools", "全部工具").to_string()
                } else {
                    self.locale.format_tools_count(p.allowed_tools.len())
                };
                items.push(PickerItem {
                    value: p.id.clone(),
                    label: format!("@{}", p.name),
                    detail: format!("{} · {}", p.role, tools_note),
                    is_current: is_curr,
                });
            }
        }
        for tpl in built_in_role_templates() {
            let id = tpl["id"].as_str().unwrap_or("").to_string();
            let name = tpl["name"].as_str().unwrap_or(&id).to_string();
            let desc = tpl["description"].as_str().unwrap_or("").to_string();
            if id.is_empty() || items.iter().any(|item| item.value == format!("builtin-{id}")) {
                continue;
            }
            let is_curr = self
                .active_expert
                .as_ref()
                .is_some_and(|a| a.role.eq_ignore_ascii_case(&id));
            items.push(PickerItem {
                value: id.clone(),
                label: format!("@{id} ({name})"),
                detail: truncate_to_width(&desc, 48),
                is_current: is_curr,
            });
        }
        let title = self
            .locale
            .t(
                "Select Expert Persona (/delegate <@name> <task> to spawn)",
                "选择专家角色（/delegate <@专家> <任务> 可直接委派）",
            )
            .to_string();
        self.active_modal = Some(ActiveModal::Picker(PickerState::new(
            PickerKind::Expert,
            title,
            items,
        )));
    }

    fn find_task_snapshot(&self, target: &str) -> Option<SubagentTaskSnapshot> {
        self.cached_subagents
            .iter()
            .find(|s| s.task_id == target || s.task_id.ends_with(target))
            .cloned()
    }

    /// Render one subagent task. `full` = whole transcript/output (used by `/tasks read`).
    fn format_task_detail(&self, snap: &SubagentTaskSnapshot, full: bool) -> String {
        let status_txt = self.locale.task_status_label(&snap.status);
        let step_unit = self.locale.t("steps", "步");
        let mut lines = vec![format!(
            "@{} [{}] · {status_txt} · {} {step_unit} · {}",
            snap.role,
            snap.task_id,
            snap.steps,
            format_elapsed_ms(snap.started_at_ms, snap.ended_at_ms)
        )];
        if let Some(ref model) = snap.model {
            lines.push(format!("  {}: {model}", self.locale.t("Model", "模型")));
        }
        if let Some(ref br) = snap.branch {
            lines.push(format!(
                "  {}: {br}",
                self.locale.t("Worktree branch", "Worktree 分支")
            ));
        }
        if let Some(ref p) = snap.prompt_summary {
            lines.push(format!("  {}: {p}", self.locale.t("Prompt", "任务")));
        }
        if let Some(ref tool) = snap.active_tool {
            lines.push(format!(
                "  {}: {tool}",
                self.locale.t("Active tool", "当前工具")
            ));
        }
        if let Some(ref err) = snap.error {
            lines.push(format!("  {}: {err}", self.locale.t("Error", "错误")));
        }
        if !snap.output.trim().is_empty() {
            lines.push(format!("  {}:", self.locale.t("Output", "输出")));
            let limit = if full { usize::MAX } else { 24 };
            for l in snap.output.lines().take(limit) {
                lines.push(format!("    {l}"));
            }
        }
        lines.join("\n")
    }

    fn cmd_tasks(&mut self, rest: &str) {
        self.refresh_cached_runtime_state();
        let rest = rest.trim();
        let (sub, arg) = match rest.split_once(char::is_whitespace) {
            Some((a, b)) => (a, b.trim()),
            None => (rest, ""),
        };
        match sub.to_ascii_lowercase().as_str() {
            "" | "list" => {}
            "read" | "wait" | "stop" if arg.is_empty() => {
                self.push_error(format!("Usage: /tasks {sub} <task_id>"));
                return;
            }
            "read" => {
                match self.find_task_snapshot(arg) {
                    Some(snap) => {
                        let text = self.format_task_detail(&snap, true);
                        self.push_system(text);
                    }
                    None => self.push_error(self.locale.fmt(
                        [
                            "Task '{0}' not found. Run `/tasks` to list tasks.",
                            "未找到任务 '{0}'，输入 `/tasks` 查看当前列表。",
                            "找不到任務 '{0}'，輸入 `/tasks` 查看目前列表。",
                            "タスク '{0}' が見つかりません。`/tasks` で一覧を確認してください。",
                            "작업 '{0}'을(를) 찾을 수 없습니다. `/tasks` 로 목록을 확인하세요.",
                            "Aufgabe '{0}' nicht gefunden. `/tasks` zeigt alle Aufgaben.",
                            "Tarea '{0}' no encontrada. Usa `/tasks` para ver la lista.",
                            "Tâche '{0}' introuvable. Utilisez `/tasks` pour la liste.",
                            "Задача '{0}' не найдена. Введите `/tasks` для списка.",
                        ],
                        &[("{0}", arg)],
                    )),
                }
                return;
            }
            "stop" => {
                self.cmd_stop(arg);
                return;
            }
            "wait" => {
                let Some(snap) = self.find_task_snapshot(arg) else {
                    self.push_error(format!(
                        "Task '{arg}' not found. Run `/tasks` to list tasks."
                    ));
                    return;
                };
                if snap.status != TaskStatus::Running {
                    let text = self.format_task_detail(&snap, true);
                    self.push_system(text);
                    return;
                }
                self.push_system(format!(
                    "{} {} …",
                    self.locale.t("Waiting for task", "正在等待任务"),
                    snap.task_id
                ));
                let mgr = Arc::clone(&self.subagents);
                let tx = self.worker_tx.clone();
                let id = snap.task_id.clone();
                thread::spawn(move || {
                    let msg = match mgr.wait(&id, 600_000) {
                        Ok(done) => WorkerMsg::Notice {
                            is_error: false,
                            text: format!(
                                "Task {} finished: {:?} ({} steps)\n{}",
                                done.task_id, done.status, done.steps, done.output
                            ),
                        },
                        Err(e) => WorkerMsg::Notice {
                            is_error: true,
                            text: format!("wait error: {e}"),
                        },
                    };
                    let _ = tx.send(msg);
                });
                return;
            }
            // Backward compatible: `/tasks <id>` reads one task.
            _ => {
                if let Some(snap) = self.find_task_snapshot(rest) {
                    let text = self.format_task_detail(&snap, true);
                    self.push_system(text);
                    return;
                }
            }
        }

        let mut lines = Vec::new();
        let subs = self.cached_subagents.clone();
        let active_n = subs
            .iter()
            .filter(|s| s.status == TaskStatus::Running)
            .count();
        lines.push(self.locale.format_main_session_tasks_header(
            &truncate_to_width(&self.session_id, 16),
            active_n,
            subs.len(),
        ));
        if subs.is_empty() {
            lines.push(
                self.locale
                    .t(
                        "  └─ (no delegated subagents yet — try /delegate @architect <task>)",
                        "  └─（暂无委派子智能体，可尝试 /delegate @architect <任务>）",
                    )
                    .to_string(),
            );
        } else {
            let count = subs.len();
            let step_unit = self.locale.t("steps", "步");
            for (idx, s) in subs.iter().enumerate() {
                let branch_glyph = if idx + 1 == count { "└─" } else { "├─" };
                let icon = match s.status {
                    TaskStatus::Running => "●",
                    TaskStatus::Completed => "✓",
                    TaskStatus::Failed => "✗",
                    TaskStatus::Stopped | TaskStatus::Interrupted => "■",
                };
                let status_txt = self.locale.task_status_label(&s.status);
                let wt = s
                    .branch
                    .as_deref()
                    .map(|b| format!(" [⎇ {b}]"))
                    .unwrap_or_default();
                let step_info = s
                    .active_tool
                    .as_deref()
                    .map(|t| format!(" · ⚙ {t}"))
                    .or_else(|| s.last_event_summary.as_deref().map(|e| format!(" · {e}")))
                    .unwrap_or_default();
                let elapsed = format_elapsed_ms(s.started_at_ms, s.ended_at_ms);
                lines.push(format!(
                    "  {branch_glyph} {icon} @{} [{}]  {status_txt} · {} {step_unit} · {elapsed}{wt}{step_info}",
                    s.role, s.task_id, s.steps
                ));
            }
        }
        let jobs = self.ctx.shell.list_jobs();
        if !jobs.is_empty() {
            lines.push(format!(
                "{} ({}):",
                self.locale.t("Background shell jobs", "后台终端任务"),
                jobs.len()
            ));
            for j in jobs {
                let id = j["job_id"].as_str().unwrap_or("");
                let running = j["running"].as_bool().unwrap_or(false);
                let cmd = j["command"].as_str().unwrap_or("");
                let state = if running {
                    self.locale.t("running", "运行中")
                } else {
                    self.locale.t("exited", "已结束")
                };
                lines.push(format!("  {id}  [{state}]  {cmd}"));
            }
        }
        self.push_system(lines.join("\n"));
    }

    fn cmd_stop(&mut self, rest: &str) {
        let target = rest.trim();
        if target.is_empty() {
            if self.running {
                self.cancel.store(true, Ordering::SeqCst);
                self.push_system(
                    self.locale
                        .t("Cancelling active turn...", "正在中断当前执行轮次..."),
                );
            } else {
                self.push_system(self.locale.t(
                    "No active turn running. Usage: /stop <task_id|job_id>",
                    "当前无运行中任务。用法：/stop <task_id|job_id>",
                ));
            }
            return;
        }

        if target.starts_with("job_") {
            let res = self.registry.execute(
                "bash_control",
                &self.ctx,
                json!({"action": "stop", "job_id": target}),
            );
            if res.is_error {
                self.push_error(res.payload.to_model_string());
            } else {
                self.push_system(self.locale.fmt(
                    [
                        "Stopped shell job {0}.",
                        "已停止后台终端任务 {0}。",
                        "已停止背景終端任務 {0}。",
                        "バックグラウンドジョブ {0} を停止しました。",
                        "백그라운드 셸 작업 {0}을(를) 중지했습니다.",
                        "Shell-Job {0} gestoppt.",
                        "Trabajo shell {0} detenido.",
                        "Tâche shell {0} arrêtée.",
                        "Фоновая задача {0} остановлена.",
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
                        "Stopped subagent {0} (status={1}, steps={2})",
                        "已停止子智能体 {0}（状态={1}，{2} 步）",
                        "已停止子智慧體 {0}（狀態={1}，{2} 步）",
                        "サブエージェント {0} を停止しました（状態={1}、{2} ステップ）",
                        "서브에이전트 {0} 중지됨 (상태={1}, {2}단계)",
                        "Subagent {0} gestoppt (Status={1}, Schritte={2})",
                        "Subagente {0} detenido (estado={1}, pasos={2})",
                        "Sous-agent {0} arrêté (état={1}, étapes={2})",
                        "Субагент {0} остановлен (статус={1}, шагов={2})",
                    ],
                    &[("{0}", &snap.task_id), ("{1}", st), ("{2}", &steps_s)],
                ));
            }
            Err(e) => self.push_error(format!(
                "{}: {e}",
                self.locale.t("stop error", "停止任务失败")
            )),
        }
    }

    fn cmd_goal(&mut self, rest: &str) {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let sub = parts.next().unwrap_or("").trim();
        let body = parts.next().unwrap_or("").trim();

        match sub {
            "" | "list" => match self.suite.list_records::<ExtendedGoalRecord>("goal") {
                Ok(list) if !list.is_empty() => {
                    let lines: Vec<String> = list
                        .into_iter()
                        .map(|g| {
                            let needs = g
                                .needs_user_question
                                .as_deref()
                                .map(|q| format!(" [NEEDS_USER: {q}]"))
                                .unwrap_or_default();
                            format!(
                                "  {} [{:?}] {} — {}{needs}",
                                g.id, g.status, g.title, g.objective
                            )
                        })
                        .collect();
                    self.push_system(lines.join("\n"));
                }
                Ok(_) => self.push_system(self.locale.t(
                    "No goals found. Create one with `/goal create <title> | <objective>`.",
                    "暂无自主目标，可用 `/goal create <标题> | <目标>` 创建。",
                )),
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("goal list error", "获取目标列表失败")
                )),
            },
            "create" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /goal create <title> | <objective>",
                        "用法：/goal create <标题> | <目标>",
                    ));
                    return;
                }
                let (title, objective) = match body.split_once('|') {
                    Some((t, o)) => (t.trim(), o.trim()),
                    None => (body, body),
                };
                if title.is_empty() || objective.is_empty() {
                    self.push_error(self.locale.t(
                        "Goal title and objective must not be empty.",
                        "目标标题和内容不能为空。",
                    ));
                    return;
                }
                let ts = now_ms();
                let rec = ExtendedGoalRecord {
                    id: new_id(),
                    title: title.to_string(),
                    objective: objective.to_string(),
                    workspace_root: self.workspace.display().to_string(),
                    status: GoalStatus::Pending,
                    progress_notes: Vec::new(),
                    created_at_ms: ts,
                    updated_at_ms: ts,
                    lease_until_ms: None,
                    retry_count: 0,
                    next_retry_at_ms: None,
                    needs_user_question: None,
                    acceptance_criteria: Vec::new(),
                    accepted: false,
                };
                match self.suite.upsert_record("goal", &rec.id, &rec) {
                    Ok(()) => self.push_system(self.locale.fmt(
                        [
                            "Created goal {0} — {1}",
                            "已创建目标 {0} — {1}",
                            "已建立目標 {0} — {1}",
                            "目標を作成しました {0} — {1}",
                            "목표 생성됨 {0} — {1}",
                            "Ziel erstellt {0} — {1}",
                            "Objetivo creado {0} — {1}",
                            "Objectif créé {0} — {1}",
                            "Создана цель {0} — {1}",
                        ],
                        &[("{0}", &rec.id), ("{1}", &rec.title)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("goal create error", "创建目标失败")
                    )),
                }
            }
            "status" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /goal status <goal-id>",
                        "用法：/goal status <目标ID>",
                    ));
                    return;
                }
                match self.suite.get_record::<ExtendedGoalRecord>("goal", body) {
                    Ok(Some(g)) => {
                        let notes = if g.progress_notes.is_empty() {
                            self.locale.t("(none)", "（无）").to_string()
                        } else {
                            g.progress_notes.join("\n  - ")
                        };
                        let status_s = format!("{:?}", g.status);
                        let retries_s = g.retry_count.to_string();
                        let accepted_s = g.accepted.to_string();
                        self.push_system(self.locale.fmt(
                            [
                                "Goal {0} [{1}]\nTitle: {2}\nObjective: {3}\nRetries: {4}\nAccepted: {5}\nNotes:\n  - {6}",
                                "目标 {0} [{1}]\n标题：{2}\n目标内容：{3}\n重试次数：{4}\n已验收：{5}\n记录：\n  - {6}",
                                "目標 {0} [{1}]\n標題：{2}\n目標內容：{3}\n重試次數：{4}\n已驗收：{5}\n記錄：\n  - {6}",
                                "目標 {0} [{1}]\nタイトル：{2}\n目的：{3}\nリトライ：{4}\n承認済み：{5}\nメモ：\n  - {6}",
                                "목표 {0} [{1}]\n제목: {2}\n목표 내용: {3}\n재시도: {4}\n승인됨: {5}\n메모:\n  - {6}",
                                "Ziel {0} [{1}]\nTitel: {2}\nZielsetzung: {3}\nWiederholungen: {4}\nAkzeptiert: {5}\nNotizen:\n  - {6}",
                                "Objetivo {0} [{1}]\nTítulo: {2}\nObjetivo: {3}\nReintentos: {4}\nAceptado: {5}\nNotas:\n  - {6}",
                                "Objectif {0} [{1}]\nTitre : {2}\nObjectif : {3}\nEssais : {4}\nAccepté : {5}\nNotes :\n  - {6}",
                                "Цель {0} [{1}]\nНазвание: {2}\nОписание: {3}\nПовторы: {4}\nПринято: {5}\nЗаметки:\n  - {6}",
                            ],
                            &[
                                ("{0}", &g.id),
                                ("{1}", &status_s),
                                ("{2}", &g.title),
                                ("{3}", &g.objective),
                                ("{4}", &retries_s),
                                ("{5}", &accepted_s),
                                ("{6}", &notes),
                            ],
                        ));
                    }
                    Ok(None) => self.push_error(self.locale.fmt(
                        [
                            "Goal '{0}' not found.",
                            "未找到目标 '{0}'。",
                            "找不到目標 '{0}'。",
                            "目標 '{0}' が見つかりません。",
                            "목표 '{0}'을(를) 찾을 수 없습니다.",
                            "Ziel '{0}' nicht gefunden.",
                            "Objetivo '{0}' no encontrado.",
                            "Objectif '{0}' introuvable.",
                            "Цель '{0}' не найдена.",
                        ],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("goal status error", "获取目标状态失败")
                    )),
                }
            }
            "pause" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /goal pause <goal-id>",
                        "用法：/goal pause <目标ID>",
                    ));
                    return;
                }
                match self.suite.get_record::<ExtendedGoalRecord>("goal", body) {
                    Ok(Some(mut g)) => {
                        g.status = GoalStatus::Paused;
                        g.lease_until_ms = None;
                        g.updated_at_ms = now_ms();
                        match self.suite.upsert_record("goal", &g.id, &g) {
                            Ok(()) => self.push_system(self.locale.fmt(
                                [
                                    "Paused goal {0}",
                                    "已暂停目标 {0}",
                                    "已暫停目標 {0}",
                                    "目標 {0} を一時停止しました",
                                    "목표 {0} 일시 중지됨",
                                    "Ziel {0} pausiert",
                                    "Objetivo {0} pausado",
                                    "Objectif {0} mis en pause",
                                    "Цель {0} приостановлена",
                                ],
                                &[("{0}", &g.id)],
                            )),
                            Err(e) => self.push_error(format!(
                                "{}: {e}",
                                self.locale.t("goal pause error", "暂停目标失败")
                            )),
                        }
                    }
                    Ok(None) => self.push_error(self.locale.fmt(
                        [
                            "Goal '{0}' not found.",
                            "未找到目标 '{0}'。",
                            "找不到目標 '{0}'。",
                            "目標 '{0}' が見つかりません。",
                            "목표 '{0}'을(를) 찾을 수 없습니다.",
                            "Ziel '{0}' nicht gefunden.",
                            "Objetivo '{0}' no encontrado.",
                            "Objectif '{0}' introuvable.",
                            "Цель '{0}' не найдена.",
                        ],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("goal pause error", "暂停目标失败")
                    )),
                }
            }
            "cancel" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /goal cancel <goal-id>",
                        "用法：/goal cancel <目标ID>",
                    ));
                    return;
                }
                match self.suite.get_record::<ExtendedGoalRecord>("goal", body) {
                    Ok(Some(mut g)) => {
                        g.status = GoalStatus::Failed;
                        g.lease_until_ms = None;
                        g.progress_notes.push("[cancelled by user in TUI]".into());
                        g.updated_at_ms = now_ms();
                        match self.suite.upsert_record("goal", &g.id, &g) {
                            Ok(()) => self.push_system(self.locale.fmt(
                                [
                                    "Cancelled goal {0}",
                                    "已取消目标 {0}",
                                    "已取消目標 {0}",
                                    "目標 {0} をキャンセルしました",
                                    "목표 {0} 취소됨",
                                    "Ziel {0} abgebrochen",
                                    "Objetivo {0} cancelado",
                                    "Objectif {0} annulé",
                                    "Цель {0} отменена",
                                ],
                                &[("{0}", &g.id)],
                            )),
                            Err(e) => self.push_error(format!(
                                "{}: {e}",
                                self.locale.t("goal cancel error", "取消目标失败")
                            )),
                        }
                    }
                    Ok(None) => self.push_error(self.locale.fmt(
                        [
                            "Goal '{0}' not found.",
                            "未找到目标 '{0}'。",
                            "找不到目標 '{0}'。",
                            "目標 '{0}' が見つかりません。",
                            "목표 '{0}'을(를) 찾을 수 없습니다.",
                            "Ziel '{0}' nicht gefunden.",
                            "Objetivo '{0}' no encontrado.",
                            "Objectif '{0}' introuvable.",
                            "Цель '{0}' не найдена.",
                        ],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("goal cancel error", "取消目标失败")
                    )),
                }
            }
            "run" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /goal run <goal-id>",
                        "用法：/goal run <目标ID>",
                    ));
                    return;
                }
                let suite = Arc::clone(&self.suite);
                let caller = Arc::clone(&self.raw_caller);
                let route = self.route_snapshot();
                let policy = self.base_policy.clone();
                let goal_id = body.to_string();
                let max_steps = self.cfg.max_iterations.unwrap_or(24);
                let cancel = Arc::new(AtomicBool::new(false));
                let locale = self.locale;
                if self.interactive {
                    let tx = self.worker_tx.clone();
                    self.push_system(locale.fmt(
                        [
                            "Started autonomous goal {0} in background...",
                            "已在后台启动自主目标 {0}...",
                            "已在背景啟動自主目標 {0}...",
                            "自律目標 {0} をバックグラウンドで開始しました...",
                            "자율 목표 {0}을(를) 백그라운드에서 시작했습니다...",
                            "Autonomes Ziel {0} im Hintergrund gestartet...",
                            "Objetivo autónomo {0} iniciado en segundo plano...",
                            "Objectif autonome {0} démarré en arrière-plan...",
                            "Автономная цель {0} запущена в фоне...",
                        ],
                        &[("{0}", &goal_id)],
                    ));
                    thread::spawn(move || {
                        let msg = match GoalWorker::execute_goal_ext(
                            &suite, caller, route, policy, &goal_id, max_steps, cancel,
                        ) {
                            Ok(g) => {
                                let st = format!("{:?}", g.status);
                                WorkerMsg::Notice {
                                    is_error: false,
                                    text: locale.fmt(
                                        [
                                            "Goal {0} finished with status {1}",
                                            "目标 {0} 执行结束，状态：{1}",
                                            "目標 {0} 執行結束，狀態：{1}",
                                            "目標 {0} が完了しました（状態：{1}）",
                                            "목표 {0} 완료됨 (상태: {1})",
                                            "Ziel {0} abgeschlossen (Status: {1})",
                                            "Objetivo {0} finalizado con estado {1}",
                                            "Objectif {0} terminé (statut : {1})",
                                            "Цель {0} завершена со статусом {1}",
                                        ],
                                        &[("{0}", &g.id), ("{1}", &st)],
                                    ),
                                }
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                WorkerMsg::Notice {
                                    is_error: true,
                                    text: locale.fmt(
                                        [
                                            "Goal {0} error: {1}",
                                            "目标 {0} 执行出错：{1}",
                                            "目標 {0} 執行出錯：{1}",
                                            "目標 {0} エラー：{1}",
                                            "목표 {0} 오류: {1}",
                                            "Ziel {0} Fehler: {1}",
                                            "Error del objetivo {0}: {1}",
                                            "Erreur de l'objectif {0} : {1}",
                                            "Ошибка цели {0}: {1}",
                                        ],
                                        &[("{0}", &goal_id), ("{1}", &err_s)],
                                    ),
                                }
                            }
                        };
                        let _ = tx.send(msg);
                    });
                } else {
                    match GoalWorker::execute_goal_ext(
                        &suite, caller, route, policy, &goal_id, max_steps, cancel,
                    ) {
                        Ok(g) => {
                            let st = format!("{:?}", g.status);
                            self.push_system(locale.fmt(
                                [
                                    "Goal {0} status: {1}",
                                    "目标 {0} 状态：{1}",
                                    "目標 {0} 狀態：{1}",
                                    "目標 {0} の状態：{1}",
                                    "목표 {0} 상태: {1}",
                                    "Ziel {0} Status: {1}",
                                    "Estado del objetivo {0}: {1}",
                                    "Statut de l'objectif {0} : {1}",
                                    "Статус цели {0}: {1}",
                                ],
                                &[("{0}", &g.id), ("{1}", &st)],
                            ));
                        }
                        Err(e) => self.push_error(format!(
                            "{}: {e}",
                            self.locale.t("goal run error", "执行目标失败")
                        )),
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
        let mut parts = rest.splitn(2, char::is_whitespace);
        let sub = parts.next().unwrap_or("").trim();
        let body = parts.next().unwrap_or("").trim();

        match sub {
            "" | "list" => match self.suite.list_records::<Value>("data_source") {
                Ok(raw_list) => {
                    let list: Vec<Value> = raw_list
                        .into_iter()
                        .filter(|v| v.get("deleted_at_ms").is_none_or(|d| d.is_null()))
                        .collect();
                    if !list.is_empty() {
                        let lines: Vec<String> = list
                            .into_iter()
                            .map(|ds| {
                                let id = ds.get("id").and_then(|v| v.as_str()).unwrap_or("");
                                let kind =
                                    ds.get("kind").and_then(|v| v.as_str()).unwrap_or("unknown");
                                let name = ds.get("name").and_then(|v| v.as_str()).unwrap_or(id);
                                let location = ds
                                    .pointer("/configuration/location")
                                    .or_else(|| ds.get("location"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let chunks = ds
                                    .pointer("/metadata/indexed_chunks")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0);
                                format!("  {id}  [{kind}]  {name}  -> {location} (chunks={chunks})")
                            })
                            .collect();
                        self.push_system(lines.join("\n"));
                    } else {
                        self.push_system(self.locale.t(
                            "No data sources registered. Use `/sources add <name> <dir|file> <path>`.",
                            "暂未注册数据源，可用 `/sources add <名称> <dir|file> <路径>` 添加。",
                        ));
                    }
                }
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("sources list error", "获取数据源列表失败")
                )),
            },
            "enable" | "disable" => {
                if body.is_empty() {
                    self.push_error("/sources enable|disable <source-id>");
                    return;
                }
                match crate::set_conversation_source(&self.store, &self.suite, &self.session_id, body, sub == "enable") {
                    Ok(()) => self.push_system(format!("✓ {sub} {body}")),
                    Err((_, message)) => self.push_error(message),
                }
            }
            "add" => {
                let toks: Vec<&str> = body.splitn(3, char::is_whitespace).collect();
                if toks.len() < 3 {
                    self.push_error(self.locale.t(
                        "Usage: /sources add <name> <dir|file|url> <location>",
                        "用法：/sources add <名称> <dir|file|url> <位置>",
                    ));
                    return;
                }
                let id = new_id();
                let name = toks[0].trim().to_string();
                let kind = toks[1].trim().to_string();
                let location = toks[2].trim().to_string();
                let ts = now_ms();
                let (connector_id, location_kind) = match kind.to_ascii_lowercase().as_str() {
                    "dir" | "folder" | "localfolder" | "local_folder" => {
                        ("local_folder", "local_path")
                    }
                    "file" | "localfile" | "local_file" => ("local_file", "local_path"),
                    _ => ("generic", "http_url"),
                };
                let rec = json!({
                    "id": id,
                    "name": name,
                    "kind": kind,
                    "location": location,
                    "configuration": {
                        "connector_id": connector_id,
                        "location_kind": location_kind,
                        "location": location,
                        "parameters": {},
                        "secret_references": []
                    },
                    "access_policy": "read_only",
                    "default_enabled": true,
                    "lifecycle": "ready",
                    "revision": 1,
                    "metadata": {},
                    "usage_count": 0,
                    "created_at_ms": ts,
                    "updated_at_ms": ts,
                    "deleted_at_ms": Value::Null
                });
                match self.suite.upsert_record("data_source", &id, &rec) {
                    Ok(()) => self.push_system(self.locale.fmt(
                        [
                            "Added data source {0} ({1} -> {2}). Run `/sources index {0}` to index.",
                            "已添加数据源 {0}（{1} -> {2}）。运行 `/sources index {0}` 建立索引。",
                            "已新增資料來源 {0}（{1} -> {2}）。執行 `/sources index {0}` 建立索引。",
                            "データソース {0} を追加しました（{1} -> {2}）。`/sources index {0}` でインデックス化できます。",
                            "데이터 소스 {0} 추가됨 ({1} -> {2}). `/sources index {0}` 로 인덱싱하세요.",
                            "Datenquelle {0} hinzugefügt ({1} -> {2}). `/sources index {0}` zum Indexieren.",
                            "Fuente de datos {0} añadida ({1} -> {2}). Usa `/sources index {0}` para indexar.",
                            "Source de données {0} ajoutée ({1} -> {2}). Lancez `/sources index {0}`.",
                            "Добавлен источник данных {0} ({1} -> {2}). Запустите `/sources index {0}`.",
                        ],
                        &[("{0}", &id), ("{1}", &name), ("{2}", &location)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("sources add error", "添加数据源失败")
                    )),
                }
            }
            "index" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /sources index <source-id>",
                        "用法：/sources index <数据源ID>",
                    ));
                    return;
                }
                match index_data_source(&self.store, body) {
                    Ok(chunks) => {
                        let cs = chunks.to_string();
                        self.push_system(self.locale.fmt(
                            [
                                "Indexed data source {0}: {1} chunk(s).",
                                "已索引数据源 {0}：共 {1} 个片段。",
                                "已索引資料來源 {0}：共 {1} 個片段。",
                                "データソース {0} をインデックス化しました：{1} チャンク。",
                                "데이터 소스 {0} 인덱싱 완료: {1}개 청크.",
                                "Datenquelle {0} indexiert: {1} Abschnitt(e).",
                                "Fuente de datos {0} indexada: {1} fragmento(s).",
                                "Source de données {0} indexée : {1} fragment(s).",
                                "Источник {0} проиндексирован: {1} фрагм.",
                            ],
                            &[("{0}", body), ("{1}", &cs)],
                        ));
                    }
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("sources index error", "索引数据源失败")
                    )),
                }
            }
            "search" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /sources search <query>",
                        "用法：/sources search <关键词>",
                    ));
                    return;
                }
                match self.store.search_doc_chunks(None, body, 8) {
                    Ok(hits) if !hits.is_empty() => {
                        let lines: Vec<String> = hits
                            .into_iter()
                            .map(|h| {
                                let snippet: String =
                                    h.content.replace('\n', " ").chars().take(160).collect();
                                format!(
                                    "  [{}#{}] {}: {snippet}",
                                    h.source_id, h.chunk_index, h.path
                                )
                            })
                            .collect();
                        self.push_system(lines.join("\n"));
                    }
                    Ok(_) => self.push_system(self.locale.fmt(
                        [
                            "No document chunks matched '{0}'.",
                            "未找到匹配 '{0}' 的文档片段。",
                            "找不到符合 '{0}' 的文件片段。",
                            "'{0}' に一致するドキュメントが見つかりません。",
                            "'{0}'와(과) 일치하는 문서 청크가 없습니다.",
                            "Keine Dokumentabschnitte für '{0}' gefunden.",
                            "No se encontraron fragmentos para '{0}'.",
                            "Aucun fragment de document ne correspond à '{0}'.",
                            "Фрагменты документов по запросу '{0}' не найдены.",
                        ],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("sources search error", "检索数据源失败")
                    )),
                }
            }
            _ => self.push_error(self.locale.t(
                "Usage: /sources [list|add <name> <kind> <location>|index <id>|search <query>]",
                "用法：/sources [list|add <名称> <类型> <位置>|index <id>|search <关键词>]",
            )),
        }
    }

    fn cmd_mcp(&mut self, rest: &str) {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let sub = parts.next().unwrap_or("").trim();
        let body = parts.next().unwrap_or("").trim();

        match sub {
            "" | "list" => match effective_mcp_servers(&self.store, &self.workspace) {
                Ok(servers) if !servers.is_empty() => {
                    let lines: Vec<String> = servers
                        .into_iter()
                        .map(|s| {
                            let state = if s.enabled { "on" } else { "off" };
                            let target = s.url.or(s.command).unwrap_or_else(|| "-".to_string());
                            format!(
                                "  [{state}] {} ({:?}) — {} ({target})",
                                s.id, s.transport, s.name
                            )
                        })
                        .collect();
                    self.push_system(lines.join("\n"));
                }
                Ok(_) => self.push_system(
                    self.locale
                        .t("No MCP servers configured.", "暂未配置 MCP 服务。"),
                ),
                Err(e) => self.push_error(format!(
                    "{}: {e}",
                    self.locale.t("mcp list error", "获取 MCP 列表失败")
                )),
            },
            "tools" => {
                let prefix = if body.is_empty() {
                    "mcp__".to_string()
                } else {
                    format!("mcp__{body}__")
                };
                let matched: Vec<String> = self
                    .registry
                    .all_specs()
                    .into_iter()
                    .filter(|s| s.schema.name.starts_with(&prefix))
                    .map(|s| format!("  {} — {}", s.schema.name, s.schema.description))
                    .collect();
                if matched.is_empty() {
                    self.push_system(self.locale.t(
                        "No discovered MCP tools matched.",
                        "未匹配到已发现的 MCP 工具。",
                    ));
                } else {
                    self.push_system(matched.join("\n"));
                }
            }
            "auth" => {
                if body.is_empty() {
                    self.push_error(
                        self.locale
                            .t("Usage: /mcp auth <server-id>", "用法：/mcp auth <服务ID>"),
                    );
                    return;
                }
                let servers = match effective_mcp_servers(&self.store, &self.workspace) {
                    Ok(s) => s,
                    Err(e) => {
                        self.push_error(format!(
                            "{}: {e}",
                            self.locale.t("mcp auth error", "MCP 授权失败")
                        ));
                        return;
                    }
                };
                let Some(srv) = servers.into_iter().find(|s| s.id == body) else {
                    self.push_error(self.locale.fmt(
                        [
                            "MCP server '{0}' not found.",
                            "未找到 MCP 服务 '{0}'。",
                            "找不到 MCP 服務 '{0}'。",
                            "MCP サーバー '{0}' が見つかりません。",
                            "MCP 서버 '{0}'을(를) 찾을 수 없습니다.",
                            "MCP-Server '{0}' nicht gefunden.",
                            "Servidor MCP '{0}' no encontrado.",
                            "Serveur MCP '{0}' introuvable.",
                            "Сервер MCP '{0}' не найден.",
                        ],
                        &[("{0}", body)],
                    ));
                    return;
                };
                let Some(url) = srv.url.clone() else {
                    self.push_error(self.locale.fmt(
                        [
                            "MCP server '{0}' has no HTTP/SSE URL for OAuth.",
                            "MCP 服务 '{0}' 未配置用于 OAuth 的 HTTP/SSE 地址。",
                            "MCP 服務 '{0}' 未設定用於 OAuth 的 HTTP/SSE 位址。",
                            "MCP サーバー '{0}' に OAuth 用の HTTP/SSE URL がありません。",
                            "MCP 서버 '{0}'에 OAuth용 HTTP/SSE URL이 없습니다.",
                            "MCP-Server '{0}' hat keine HTTP/SSE-URL für OAuth.",
                            "El servidor MCP '{0}' no tiene URL HTTP/SSE para OAuth.",
                            "Le serveur MCP '{0}' n'a pas d'URL HTTP/SSE pour OAuth.",
                            "У сервера MCP '{0}' нет HTTP/SSE URL для OAuth.",
                        ],
                        &[("{0}", body)],
                    ));
                    return;
                };
                let vault = match Vault::open(default_vault_path(&self.db_path)) {
                    Ok(v) => Arc::new(v),
                    Err(e) => {
                        self.push_error(format!(
                            "{}: {e}",
                            self.locale.t("failed to open vault", "打开凭据库失败")
                        ));
                        return;
                    }
                };
                let locale = self.locale;
                if self.interactive {
                    let tx = self.worker_tx.clone();
                    let sid = srv.id.clone();
                    let client_id = srv.oauth_client_id.clone();
                    let scopes = srv.oauth_scopes.clone();
                    self.push_system(locale.fmt(
                        [
                            "Starting MCP OAuth 2.1 flow for '{0}'...",
                            "正在为 '{0}' 启动 MCP OAuth 2.1 授权流程...",
                            "正在為 '{0}' 啟動 MCP OAuth 2.1 授權流程...",
                            "'{0}' の MCP OAuth 2.1 フローを開始しています...",
                            "'{0}'의 MCP OAuth 2.1 흐름을 시작하는 중...",
                            "Starte MCP-OAuth-2.1-Flow für '{0}'...",
                            "Iniciando flujo MCP OAuth 2.1 para '{0}'...",
                            "Démarrage du flux MCP OAuth 2.1 pour '{0}'...",
                            "Запуск потока MCP OAuth 2.1 для '{0}'...",
                        ],
                        &[("{0}", &sid)],
                    ));
                    thread::spawn(move || {
                        let tx_url = tx.clone();
                        let sid_for_url = sid.clone();
                        let res = run_interactive_oauth_flow_with_options(
                            &sid,
                            &url,
                            vault,
                            client_id.as_deref(),
                            &scopes,
                            DEFAULT_OAUTH_CALLBACK_TIMEOUT,
                            move |auth_url| {
                                let _ = tx_url.send(WorkerMsg::Notice {
                                    is_error: false,
                                    text: locale.fmt(
                                        [
                                            "Open this URL to authorize MCP '{0}':\n{1}",
                                            "请打开以下链接以授权 MCP '{0}'：\n{1}",
                                            "請開啟以下連結以授權 MCP '{0}'：\n{1}",
                                            "MCP '{0}' を認可するため次の URL を開いてください：\n{1}",
                                            "MCP '{0}' 인증을 위해 다음 URL을 여세요:\n{1}",
                                            "Öffne diese URL zur Autorisierung von MCP '{0}':\n{1}",
                                            "Abre esta URL para autorizar MCP '{0}':\n{1}",
                                            "Ouvrez cette URL pour autoriser MCP '{0}' :\n{1}",
                                            "Откройте эту ссылку для авторизации MCP '{0}':\n{1}",
                                        ],
                                        &[("{0}", &sid_for_url), ("{1}", auth_url)],
                                    ),
                                });
                            },
                        );
                        let notice = match res {
                            Ok(_) => WorkerMsg::Notice {
                                is_error: false,
                                text: locale.fmt(
                                    [
                                        "MCP OAuth succeeded for '{0}' and saved tokens to Vault.",
                                        "MCP '{0}' OAuth 授权成功，令牌已保存至凭据库。",
                                        "MCP '{0}' OAuth 授權成功，權杖已儲存至金庫。",
                                        "MCP '{0}' の OAuth 認証に成功し、トークンを保存しました。",
                                        "MCP '{0}' OAuth 인증 성공, 토큰이 저장되었습니다.",
                                        "MCP-OAuth für '{0}' erfolgreich; Token im Vault gespeichert.",
                                        "MCP OAuth completado para '{0}'; tokens guardados.",
                                        "OAuth MCP réussi pour '{0}' ; jetons enregistrés.",
                                        "MCP OAuth для '{0}' выполнен; токены сохранены.",
                                    ],
                                    &[("{0}", &sid)],
                                ),
                            },
                            Err(e) => {
                                let err_s = e.to_string();
                                WorkerMsg::Notice {
                                    is_error: true,
                                    text: locale.fmt(
                                        [
                                            "MCP OAuth failed for '{0}': {1}",
                                            "MCP '{0}' OAuth 授权失败：{1}",
                                            "MCP '{0}' OAuth 授權失敗：{1}",
                                            "MCP '{0}' の OAuth 認証に失敗：{1}",
                                            "MCP '{0}' OAuth 인증 실패: {1}",
                                            "MCP-OAuth für '{0}' fehlgeschlagen: {1}",
                                            "Error de MCP OAuth para '{0}': {1}",
                                            "Échec OAuth MCP pour '{0}' : {1}",
                                            "Ошибка MCP OAuth для '{0}': {1}",
                                        ],
                                        &[("{0}", &sid), ("{1}", &err_s)],
                                    ),
                                }
                            }
                        };
                        let _ = tx.send(notice);
                    });
                } else {
                    let res = run_interactive_oauth_flow_with_options(
                        &srv.id,
                        &url,
                        vault,
                        srv.oauth_client_id.as_deref(),
                        &srv.oauth_scopes,
                        DEFAULT_OAUTH_CALLBACK_TIMEOUT,
                        |auth_url| {
                            println!(
                                "{}",
                                locale.fmt(
                                    [
                                        "Open this URL to authorize MCP '{0}':\n{1}",
                                        "请打开以下链接以授权 MCP '{0}'：\n{1}",
                                        "請開啟以下連結以授權 MCP '{0}'：\n{1}",
                                        "MCP '{0}' を認可するため次の URL を開いてください：\n{1}",
                                        "MCP '{0}' 인증을 위해 다음 URL을 여세요:\n{1}",
                                        "Öffne diese URL zur Autorisierung von MCP '{0}':\n{1}",
                                        "Abre esta URL para autorizar MCP '{0}':\n{1}",
                                        "Ouvrez cette URL pour autoriser MCP '{0}' :\n{1}",
                                        "Откройте эту ссылку для авторизации MCP '{0}':\n{1}",
                                    ],
                                    &[("{0}", &srv.id), ("{1}", auth_url)],
                                )
                            );
                        },
                    );
                    match res {
                        Ok(_) => self.push_system(locale.fmt(
                            [
                                "MCP OAuth succeeded for '{0}' and saved tokens to Vault.",
                                "MCP '{0}' OAuth 授权成功，令牌已保存至凭据库。",
                                "MCP '{0}' OAuth 授權成功，權杖已儲存至金庫。",
                                "MCP '{0}' の OAuth 認証に成功し、トークンを保存しました。",
                                "MCP '{0}' OAuth 인증 성공, 토큰이 저장되었습니다.",
                                "MCP-OAuth für '{0}' erfolgreich; Token im Vault gespeichert.",
                                "MCP OAuth completado para '{0}'; tokens guardados.",
                                "OAuth MCP réussi pour '{0}' ; jetons enregistrés.",
                                "MCP OAuth для '{0}' выполнен; токены сохранены.",
                            ],
                            &[("{0}", &srv.id)],
                        )),
                        Err(e) => self.push_error(format!(
                            "{}: {e}",
                            self.locale.t("MCP OAuth failed", "MCP OAuth 授权失败")
                        )),
                    }
                }
            }
            _ => self.push_error(self.locale.t(
                "Usage: /mcp [list|tools [server-id]|auth <server-id>]",
                "用法：/mcp [list|tools [服务ID]|auth <服务ID>]",
            )),
        }
    }

    fn cmd_memory(&mut self, rest: &str) {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let sub = parts.next().unwrap_or("").trim();
        let body = parts.next().unwrap_or("").trim();

        match sub {
            "" | "list" => {
                match search_memory_v2(&self.store, "", &MemorySearchFilter::default(), 15) {
                    Ok(items) if !items.is_empty() => {
                        let lines: Vec<String> = items
                            .into_iter()
                            .map(|r| {
                                let preview: String = r.item.content.chars().take(120).collect();
                                format!(
                                    "  [{}|{}|{}] {}: {preview}",
                                    r.kind.as_str(),
                                    r.owner.as_str(),
                                    r.scope.as_string(),
                                    r.item.title
                                )
                            })
                            .collect();
                        self.push_system(lines.join("\n"));
                    }
                    Ok(_) => self.push_system(
                        self.locale
                            .t("No memories saved yet.", "暂无已保存的记忆。"),
                    ),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("memory list error", "读取记忆失败")
                    )),
                }
            }
            "search" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /memory search <query>",
                        "用法：/memory search <关键词>",
                    ));
                    return;
                }
                match search_memory_v2(&self.store, body, &MemorySearchFilter::default(), 10) {
                    Ok(items) if !items.is_empty() => {
                        let lines: Vec<String> = items
                            .into_iter()
                            .map(|r| {
                                let preview: String = r.item.content.chars().take(160).collect();
                                format!("  [{}] {}: {preview}", r.kind.as_str(), r.item.title)
                            })
                            .collect();
                        self.push_system(lines.join("\n"));
                    }
                    Ok(_) => self.push_system(self.locale.fmt(
                        [
                            "No memory records matched '{0}'.",
                            "未找到匹配 '{0}' 的记忆记录。",
                            "找不到符合 '{0}' 的記憶記錄。",
                            "'{0}' に一致するメモリ記録がありません。",
                            "'{0}'와(과) 일치하는 메모리 기록이 없습니다.",
                            "Keine Speichereinträge für '{0}' gefunden.",
                            "No hay registros de memoria para '{0}'.",
                            "Aucun souvenir ne correspond à '{0}'.",
                            "Записи памяти по запросу '{0}' не найдены.",
                        ],
                        &[("{0}", body)],
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("memory search error", "检索记忆失败")
                    )),
                }
            }
            "save" => {
                if body.is_empty() {
                    self.push_error(self.locale.t(
                        "Usage: /memory save <title> | <content>",
                        "用法：/memory save <标题> | <内容>",
                    ));
                    return;
                }
                let (title, content) = match body.split_once('|') {
                    Some((t, c)) => (t.trim().to_string(), c.trim().to_string()),
                    None => (body.chars().take(48).collect::<String>(), body.to_string()),
                };
                let ts = now_ms();
                let item = MemoryItem {
                    id: new_id(),
                    namespace: "tui".to_string(),
                    title,
                    content,
                    tags: vec!["tui".to_string()],
                    created_at_ms: ts,
                    updated_at_ms: ts,
                };
                let meta = MemoryMetadata {
                    owner: MemoryOwner::User,
                    scope: MemoryScope::Workspace(self.workspace.display().to_string()),
                    kind: MemoryKind::Fact,
                    confidence: 0.95,
                    importance: 0.75,
                    sensitivity: MemorySensitivity::Normal,
                    provenance: MemoryProvenance {
                        source: "tui_manual".to_string(),
                        session_id: Some(self.session_id.clone()),
                        turn_id: None,
                        supersedes: Vec::new(),
                    },
                    ..Default::default()
                };
                match save_memory_v2(&self.store, item, meta) {
                    Ok(saved) => self.push_system(format!(
                        "{} {} ({})",
                        self.locale.t("Saved Memory v2 record", "已保存记忆"),
                        saved.item.id,
                        saved.item.title
                    )),
                    Err(e) => self.push_error(format!(
                        "{}: {e}",
                        self.locale.t("memory save error", "保存记忆失败")
                    )),
                }
            }
            _ => self.push_error(self.locale.t(
                "Usage: /memory [list|search <query>|save <title> | <content>]",
                "用法：/memory [list|search <关键词>|save <标题> | <内容>]",
            )),
        }
    }

    fn cmd_agent(&mut self, rest: &str) {
        let arg = rest.trim().trim_start_matches('@');
        if arg.is_empty() {
            if self.interactive {
                self.open_expert_picker();
                return;
            }
            let mut lines = Vec::new();
            if let Some(ref active) = self.active_expert {
                lines.push(format!(
                    "{}: @{} ({})",
                    self.locale.t("Active expert", "当前专家"),
                    active.name,
                    active.role
                ));
            } else {
                lines.push(
                    self.locale
                        .t("Active expert: (default assistant)", "当前专家：（默认主助手）")
                        .to_string(),
                );
            }
            lines.push(self.locale.t("Built-in roles:", "内置角色：").to_string());
            for tpl in built_in_role_templates() {
                let id = tpl["id"].as_str().unwrap_or("");
                let desc = tpl["description"].as_str().unwrap_or("");
                lines.push(format!("  @{id} — {desc}"));
            }
            if let Ok(peers) = self.callable_experts() {
                if !peers.is_empty() {
                    lines.push(
                        self.locale
                            .t("Custom ExpertPeers:", "自定义专家：")
                            .to_string(),
                    );
                    for p in peers {
                        lines.push(format!("  @{} ({})", p.name, p.role));
                    }
                }
            }
            self.push_system(lines.join("\n"));
            return;
        }

        if arg.eq_ignore_ascii_case("clear") || arg.eq_ignore_ascii_case("none") {
            self.active_expert = None;
            self.push_system(self.locale.t(
                "Cleared active expert role (back to default assistant).",
                "已清除专家角色，恢复默认主助手。",
            ));
            return;
        }

        match self.resolve_expert(arg) {
            Ok(Some(p)) => {
                self.push_system(format!("{} @{} ({})", self.locale.t("Selected expert", "已选择专家"), p.name, p.role));
                self.active_expert = Some(ActiveExpert { id: p.id, name: p.name, role: p.role });
                return;
            }
            Err(error) => { self.push_error(error); return; }
            Ok(None) => {}
        }

        self.push_error(self.locale.fmt(
            [
                "Expert '{0}' not found. Run `/experts` to list available experts.",
                "未找到专家 '{0}'，输入 `/experts` 查看可用列表。",
                "找不到專家 '{0}'，輸入 `/experts` 查看可用列表。",
                "エキスパート '{0}' が見つかりません。`/experts` で一覧を確認してください。",
                "전문가 '{0}'을(를) 찾을 수 없습니다. `/experts` 로 목록을 확인하세요.",
                "Experte '{0}' nicht gefunden. `/experts` listet verfügbare Experten.",
                "Experto '{0}' no encontrado. Usa `/experts` para ver los disponibles.",
                "Expert '{0}' introuvable. Utilisez `/experts` pour la liste.",
                "Эксперт '{0}' не найден. Введите `/experts` для списка.",
            ],
            &[("{0}", arg)],
        ));
    }

    fn cmd_guide(&mut self, rest: &str) {
        if rest.is_empty() {
            self.push_error(self.locale.t(
                "Usage: /guide <steering message>",
                "用法：/guide <实时引导内容>",
            ));
            return;
        }
        let pushed = if self.running {
            if let Ok(mut q) = self.session_inbox.lock() {
                q.push(format!("[Live user guidance]: {rest}"));
                true
            } else {
                false
            }
        } else {
            false
        };
        if pushed {
            self.push_system(format!(
                "{}: {rest}",
                self.locale.t(
                    "Queued live guidance into active turn",
                    "已将实时引导注入当前轮次"
                )
            ));
            return;
        }
        self.push_system(self.locale.t(
            "No turn currently running — starting turn with your guidance.",
            "当前无运行中轮次，将直接发送该引导消息。",
        ));
        self.start_turn(rest.to_string());
    }

    fn cmd_questions(&mut self) {
        let mut lines = Vec::new();
        let pending = self.pending_questions.lock().unwrap().clone();
        if !pending.is_empty() {
            lines.push("Pending interactive questions:".to_string());
            for q in pending {
                lines.push(format!("  [{}] {}", q.id, q.question));
                for (i, opt) in q.options.iter().enumerate() {
                    lines.push(format!("    {}. {opt}", i + 1));
                }
            }
        }
        if let Ok(goals) = self.suite.list_records::<ExtendedGoalRecord>("goal") {
            let goal_qs: Vec<_> = goals.into_iter().filter(|g| g.is_needs_user()).collect();
            if !goal_qs.is_empty() {
                lines.push("Goals awaiting user input:".to_string());
                for g in goal_qs {
                    lines.push(format!(
                        "  [goal:{}] {}: {}",
                        g.id,
                        g.title,
                        g.needs_user_question.as_deref().unwrap_or("")
                    ));
                }
            }
        }
        if lines.is_empty() {
            self.push_system(
                self.locale
                    .t("No pending user questions.", "暂无待回答的提问。"),
            );
        } else {
            self.push_system(lines.join("\n"));
        }
    }

    fn cmd_history(&mut self, rest: &str) {
        let limit = rest.parse::<usize>().unwrap_or(20).clamp(1, 100);
        match self.read_tail_events(&self.session_id, limit) {
            Ok(events) if !events.is_empty() => {
                let lines: Vec<String> = events
                    .into_iter()
                    .map(|e| {
                        let snippet: String = e
                            .payload
                            .get("final_text")
                            .or_else(|| e.payload.get("summary"))
                            .or_else(|| e.payload.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .replace('\n', " ")
                            .chars()
                            .take(100)
                            .collect();
                        format!("  #{} [{}] {snippet}", e.seq, e.kind)
                    })
                    .collect();
                self.push_system(lines.join("\n"));
            }
            Ok(_) => self.push_system(self.locale.t(
                "No persisted events in current session yet.",
                "当前会话暂无已持久化事件。",
            )),
            Err(e) => self.push_error(format!(
                "{}: {e}",
                self.locale.t("history error", "读取历史事件失败")
            )),
        }
    }

    fn cmd_status(&mut self) {
        let route = self.route_snapshot();
        let (undo_d, redo_d) = self.ctx.checkpoints.stack_depths(&self.workspace);
        let plan_on = self.current_plan_mode();
        let expert = self
            .active_expert
            .as_ref()
            .map(|e| format!("@{} ({})", e.name, e.role))
            .unwrap_or_else(|| self.locale.t("default", "默认主助手").to_string());
        let bg = self.active_background_count();
        let usage_line = self
            .last_usage
            .as_ref()
            .map(|u| self.locale.format_context_usage_line(&route, u))
            .unwrap_or_else(|| {
                self.locale
                    .t("Context: n/a", "上下文：暂无数据")
                    .to_string()
            });
        self.push_system(self.locale.format_status_overview(
            &self.session_id,
            &route,
            self.permission_profile,
            plan_on,
            &expert,
            self.running,
            bg,
            undo_d,
            redo_d,
            self.pending_attachments.len(),
            &usage_line,
        ));
    }

    fn cmd_export(&mut self, rest: &str) {
        if rest.is_empty() {
            self.push_error(self.locale.t(
                "Usage: /export <output-path.md>",
                "用法：/export <导出路径.md>",
            ));
            return;
        }
        let target = resolve_attachment_path(&self.workspace, rest);
        let mut md = format!(
            "# Nola Session Export ({})\n\n- Workspace: `{}`\n- Model: `{}`\n\n---\n\n",
            self.session_id,
            self.workspace.display(),
            self.route_snapshot().model
        );
        for entry in &self.transcript {
            let role = match entry.kind {
                TranscriptKind::User => "## User",
                TranscriptKind::Assistant => "## Assistant",
                TranscriptKind::Reasoning => "### Reasoning",
                TranscriptKind::Tool { .. } => "### Tool",
                TranscriptKind::System => "> System",
                TranscriptKind::Error => "> Error",
            };
            if entry.title.is_empty() {
                md.push_str(&format!("{role}\n\n{}\n\n", entry.body));
            } else {
                md.push_str(&format!("{role} ({})\n\n{}\n\n", entry.title, entry.body));
            }
        }
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::write(&target, md) {
            Ok(()) => self.push_system(format!(
                "{} {}",
                self.locale.t("Exported transcript to", "已导出对话记录至"),
                target.display()
            )),
            Err(e) => self.push_error(format!(
                "{}: {e}",
                self.locale.t("export error", "导出失败")
            )),
        }
    }

    fn cmd_attach(&mut self, rest: &str) {
        let arg = rest.trim();
        if arg.is_empty() || arg == "list" {
            if self.pending_attachments.is_empty() {
                self.push_system(self.locale.t(
                    "No pending attachments. Use `/attach <path>` or `@<path>` in a prompt.",
                    "暂无待发送附件。可用 `/attach <路径>` 或在消息中输入 `@<路径>` 附加文件。",
                ));
            } else {
                let lines: Vec<String> = self
                    .pending_attachments
                    .iter()
                    .enumerate()
                    .map(|(i, a)| format!("  {}. {}", i + 1, a.display_name))
                    .collect();
                self.push_system(format!(
                    "{}\n{}",
                    self.locale.t("Pending attachments:", "待发送附件："),
                    lines.join("\n")
                ));
            }
            return;
        }
        if arg == "clear" {
            let n = self.pending_attachments.len().to_string();
            self.pending_attachments.clear();
            self.push_system(self.locale.fmt(
                [
                    "Cleared {0} pending attachment(s).",
                    "已清空 {0} 个待发送附件。",
                    "已清空 {0} 個待傳送附件。",
                    "{0} 件の添付ファイルをクリアしました。",
                    "대기 중인 첨부파일 {0}개를 비웠습니다.",
                    "{0} ausstehende Anhänge entfernt.",
                    "Se eliminaron {0} adjunto(s) pendiente(s).",
                    "{0} pièce(s) jointe(s) effacée(s).",
                    "Очищено вложений: {0}.",
                ],
                &[("{0}", &n)],
            ));
            return;
        }
        match load_file_attachment(&self.workspace, arg) {
            Ok(att) => {
                let label = att.display_name.clone();
                self.pending_attachments.push(att);
                self.push_system(format!("{}: {label}", self.locale.t("Attached", "已附加")));
            }
            Err(e) => self.push_error(format!(
                "{}: {e}",
                self.locale.t("attach error", "附加文件失败")
            )),
        }
    }

    fn cmd_paste(&mut self) {
        match read_clipboard_payload() {
            Ok(ClipboardPayload::Image(att)) => {
                let label = att.display_name.clone();
                self.pending_attachments.push(att);
                self.push_system(format!(
                    "{}: {label}",
                    self.locale.t("Pasted clipboard image", "已粘贴剪贴板图片")
                ));
            }
            Ok(ClipboardPayload::Text(text)) => {
                let preview_len = text.chars().count();
                let preview_s = preview_len.to_string();
                if self.interactive && !text.contains('\n') && preview_len <= 400 {
                    self.composer.insert_str(&text);
                    self.push_system(self.locale.fmt(
                        [
                            "Pasted {0} chars into composer.",
                            "已向输入框粘贴 {0} 字。",
                            "已向輸入框貼上 {0} 字。",
                            "入力欄に {0} 文字を貼り付けました。",
                            "입력창에 {0}자를 붙여넣었습니다.",
                            "{0} Zeichen in die Eingabe eingefügt.",
                            "Se pegaron {0} caracteres en el editor.",
                            "{0} caractères collés dans la saisie.",
                            "Вставлено {0} симв. в поле ввода.",
                        ],
                        &[("{0}", &preview_s)],
                    ));
                } else {
                    self.pending_attachments.push(PendingAttachment {
                        display_name: format!("clipboard.txt ({preview_len} chars)"),
                        kind: AttachmentKind::Document {
                            filename: "clipboard.txt".to_string(),
                            text: text.chars().take(MAX_DOC_ATTACHMENT_CHARS).collect(),
                        },
                    });
                    self.push_system(self.locale.fmt(
                        [
                            "Attached pasted clipboard text ({0} chars) to next prompt.",
                            "已将剪贴板文本（{0} 字）作为下条消息附件。",
                            "已將剪貼簿文字（{0} 字）作為下則訊息附件。",
                            "クリップボードのテキスト（{0} 文字）を次の送信に添付しました。",
                            "클립보드 텍스트({0}자)를 다음 메시지에 첨부했습니다.",
                            "Zwischenablage-Text ({0} Zeichen) an nächste Nachricht angehängt.",
                            "Texto del portapapeles ({0} car.) adjuntado al próximo mensaje.",
                            "Texte du presse-papiers ({0} car.) joint au prochain message.",
                            "Текст из буфера ({0} симв.) прикреплён к следующему сообщению.",
                        ],
                        &[("{0}", &preview_s)],
                    ));
                }
            }
            Err(e) => self.push_error(format!("{}: {e}", self.locale.t("paste error", "粘贴失败"))),
        }
    }

    fn cmd_list_rooms(&mut self) {
        match self.suite.list_records::<AgentRoom>("agent_room") {
            Ok(list) if !list.is_empty() => {
                let lines: Vec<String> = list
                    .into_iter()
                    .map(|r| format!("  {} — {}", r.id, r.name))
                    .collect();
                self.push_system(lines.join("\n"));
            }
            Ok(_) => self.push_system(
                self.locale
                    .t("No agent rooms found.", "暂无多智能体协作房间。"),
            ),
            Err(e) => self.push_error(format!(
                "{}: {e}",
                self.locale.t("room list error", "获取协作房间失败")
            )),
        }
    }

    fn cmd_room(&mut self, rest: &str) {
        if rest.is_empty() || rest == "list" {
            self.cmd_list_rooms();
            return;
        }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let room_id = parts.next().unwrap_or("").trim();
        let tail = parts.next().unwrap_or("").trim();
        if room_id.is_empty() || tail.is_empty() {
            self.push_error(self.locale.t(
                "Usage: /room <room-id> [@recipient] <message>",
                "用法：/room <房间ID> [@接收者] <消息>",
            ));
            return;
        }
        let (recipient, message) = if let Some(after_at) = tail.strip_prefix('@') {
            let mut rparts = after_at.splitn(2, char::is_whitespace);
            let rec = rparts.next().unwrap_or("").trim();
            let msg = rparts.next().unwrap_or("").trim();
            if rec.is_empty() || msg.is_empty() {
                self.push_error(self.locale.t(
                    "Usage: /room <room-id> [@recipient] <message>",
                    "用法：/room <房间ID> [@接收者] <消息>",
                ));
                return;
            }
            (Some(rec), msg)
        } else {
            (None, tail)
        };
        let route = self.route_snapshot();
        if self.interactive {
            let suite = Arc::clone(&self.suite);
            let caller = Arc::clone(&self.raw_caller);
            let policy = self.base_policy.clone();
            let room_id_owned = room_id.to_string();
            let message_owned = message.to_string();
            let recipient_owned = recipient.map(ToString::to_string);
            let tx = self.worker_tx.clone();
            self.push_system(format!(
                "Sending message to room {room_id} in background..."
            ));
            thread::spawn(move || {
                match RoomRuntime::send_message_to(
                    &suite,
                    caller,
                    route,
                    policy,
                    &room_id_owned,
                    &message_owned,
                    recipient_owned.as_deref(),
                ) {
                    Ok(replies) => {
                        for r in replies {
                            let name = r["expert_name"].as_str().unwrap_or("Expert").to_string();
                            let content = r["content"].as_str().unwrap_or("").to_string();
                            let _ = tx.send(WorkerMsg::AssistantEntry {
                                title: format!("room:{name}"),
                                body: content,
                            });
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerMsg::Notice {
                            is_error: true,
                            text: format!("room error: {e}"),
                        });
                    }
                }
            });
        } else {
            match RoomRuntime::send_message_to(
                &self.suite,
                Arc::clone(&self.raw_caller),
                route,
                self.base_policy.clone(),
                room_id,
                message,
                recipient,
            ) {
                Ok(replies) => {
                    for r in replies {
                        let name = r["expert_name"].as_str().unwrap_or("Expert");
                        let content = r["content"].as_str().unwrap_or("");
                        self.push_entry(TranscriptKind::Assistant, format!("room:{name}"), content);
                    }
                }
                Err(e) => self.push_error(format!("room error: {e}")),
            }
        }
    }

    // ========================================================================
    // Fullscreen Viewport Rendering & Input Handling
    // ========================================================================

    fn slash_menu_candidates(&self) -> Vec<&'static str> {
        if self.active_modal.is_some() || self.slash_menu_dismissed {
            return Vec::new();
        }
        let buf = self.composer.buffer.as_str();
        if !buf.starts_with('/') || buf.starts_with("//") || buf.contains(char::is_whitespace) {
            return Vec::new();
        }
        let lower = buf.to_ascii_lowercase();
        SLASH_COMMANDS
            .iter()
            .copied()
            .filter(|cmd| cmd.starts_with(&lower))
            .collect()
    }

    fn build_slash_menu_lines(&self, cols: usize, max_rows: usize) -> Vec<String> {
        let candidates = self.slash_menu_candidates();
        if candidates.is_empty() {
            return Vec::new();
        }
        // box chrome = top + bottom border + scroll indicator
        let max_visible = max_rows.saturating_sub(3).clamp(1, 7);
        let total = candidates.len();
        let selected = self.slash_menu_selected.min(total - 1);
        let scroll = if selected >= max_visible {
            selected + 1 - max_visible
        } else {
            0
        };
        let end = (scroll + max_visible).min(total);
        let box_w = cols
            .saturating_sub(2)
            .max(8)
            .min(cols.saturating_sub(1).max(1));
        let inner_w = box_w.saturating_sub(4);
        let mut rows = Vec::with_capacity(end - scroll + 1);
        let cmd_col_w = if inner_w < 54 { 12usize } else { 15usize };
        for (offset, cmd) in candidates[scroll..end].iter().enumerate() {
            let idx = scroll + offset;
            let is_sel = idx == selected;
            let desc = slash_command_description(cmd, self.locale);
            let pad = cmd_col_w.saturating_sub(cmd.len()).max(1);
            let desc_w = inner_w.saturating_sub(2 + cmd.len() + pad);
            let clipped_desc = truncate_with_ellipsis(desc, desc_w);
            if is_sel {
                let used = 2 + cmd.len() + pad + str_display_width(&clipped_desc);
                let fill = inner_w.saturating_sub(used);
                rows.push(format!(
                    "\x1b[48;5;237m\x1b[36m› \x1b[1;38;5;255m{cmd}\x1b[0;48;5;237m{}\x1b[38;5;250m{clipped_desc}{}\x1b[0m",
                    " ".repeat(pad),
                    " ".repeat(fill)
                ));
            } else {
                rows.push(format!(
                    "  \x1b[38;5;250m{cmd}\x1b[0m{}\x1b[2m{clipped_desc}\x1b[0m",
                    " ".repeat(pad)
                ));
            }
        }
        if total > max_visible {
            rows.push(format!("\x1b[2m  … {}-{end} / {total}\x1b[0m", scroll + 1));
        }
        let hint = self.locale.t(
            "↑↓ Select · Tab Complete · Enter Run · Esc Dismiss",
            "↑↓ 选择 · Tab 补全 · Enter 执行 · Esc 收起",
        );
        let title = format!("{} ({total})", self.composer.buffer);
        let raw_box = render_rounded_box("\x1b[38;5;242m", &title, &rows, Some(hint), box_w);
        raw_box.into_iter().map(|l| format!(" {l}")).collect()
    }

    fn render_welcome_lines(&self, width: usize) -> Vec<String> {
        let content_w = width.saturating_sub(6).max(24);
        let route = self.route_snapshot();
        let perm_label = match self.permission_profile {
            PermissionProfile::WorkspaceAuto => self.locale.t("workspace_auto", "工作区自主"),
            PermissionProfile::Cautious => self.locale.t("cautious", "谨慎模式"),
            PermissionProfile::AllowAll => self.locale.t("allow_all", "全部允许"),
        };
        let branch_txt = self
            .git_branch
            .as_deref()
            .map(|b| format!(" · {b}"))
            .unwrap_or_default();
        let saved_experts_count = self
            .suite
            .list_records::<ExpertPeer>("expert_peer")
            .map(|v| v.len())
            .unwrap_or(0);

        let mut lines = Vec::new();
        lines.push(String::new());
        lines.push(String::new());
        lines.push(format!(
            "   \x1b[1mnola\x1b[0m   \x1b[38;5;244m{}{branch_txt}\x1b[0m",
            abbreviate_path_with_ellipsis(&self.workspace, content_w.saturating_sub(14).max(16))
        ));
        let think_label = self.locale.effort_label(route.reasoning_effort.as_deref());
        let think_prefix = self.locale.t("think", "思考");
        let expert_note = if saved_experts_count > 0 {
            self.locale.format_experts_badge(saved_experts_count)
        } else {
            String::new()
        };
        lines.push(format!(
            "   \x1b[38;5;110m{}\x1b[0m \x1b[38;5;242m· {perm_label} · {think_prefix}:{think_label}{expert_note}\x1b[0m",
            truncate_with_ellipsis(&route.model, content_w.saturating_sub(28).max(16))
        ));
        if let Some(ref root) = self.git_root {
            if root != &self.workspace {
                let root_disp =
                    abbreviate_path_with_ellipsis(root, content_w.saturating_sub(20).max(16));
                lines.push(format!(
                    "   \x1b[38;5;215m{}\x1b[0m \x1b[38;5;242m{root_disp}\x1b[0m",
                    self.locale.t("git root", "仓库根")
                ));
            }
        }
        lines.push(String::new());
        lines.extend(self.locale.format_welcome_shortcuts(content_w >= 54));
        lines
    }

    fn render_single_entry(
        entry: &TranscriptEntry,
        width: usize,
        verbose_tools: bool,
        locale: TuiLocale,
    ) -> Vec<String> {
        let mut out = Vec::new();
        match entry.kind {
            TranscriptKind::User => {
                out.extend(render_user_tinted_lines(&entry.body, width));
                out.push(String::new());
            }
            TranscriptKind::Assistant => {
                out.push(format!(
                    "\x1b[1mnola\x1b[0m  \x1b[38;5;242m{}\x1b[0m",
                    entry.title
                ));
                out.extend(render_markdown_ansi(&entry.body, width));
                out.push(String::new());
            }
            TranscriptKind::Reasoning => {
                if verbose_tools {
                    out.push(format!(
                        "\x1b[38;5;242m  {}\x1b[0m",
                        locale.t("Reasoning", "思考过程")
                    ));
                    for l in entry.body.lines() {
                        out.extend(wrap_ansi_line(
                            &format!("\x1b[38;5;240m  │ \x1b[38;5;244m{l}\x1b[0m"),
                            width,
                        ));
                    }
                } else {
                    let chars = entry.body.chars().count();
                    out.push(format!(
                        "\x1b[38;5;242m  ◦ {} · {chars} {}\x1b[0m",
                        locale.t("Thought", "已思考"),
                        locale.t("chars", "字")
                    ));
                }
            }
            TranscriptKind::Tool { is_error, ref arguments } => {
                let is_subagent_tool = matches!(
                    entry.title.as_str(),
                    "spawn_agent" | "delegate_expert" | "task_control" | "list_experts"
                );
                let label = locale.tool_label(&entry.title);
                let line = if is_error {
                    format!(
                        "  \x1b[38;5;203m✗\x1b[0m \x1b[1m{}\x1b[0m  {}",
                        label, entry.body
                    )
                } else if entry.title == "computer" && entry.body.contains('⚠') {
                    format!("  \x1b[1m{label}\x1b[0m  {}", entry.body)
                } else if is_subagent_tool {
                    format!(
                        "  \x1b[38;5;110m↳ {}\x1b[0m  \x1b[38;5;246m{}\x1b[0m",
                        label, entry.body
                    )
                } else {
                    format!(
                        "  \x1b[38;5;78m✓\x1b[0m \x1b[38;5;250m{}\x1b[0m  \x1b[38;5;242m{}\x1b[0m",
                        label, entry.body
                    )
                };
                out.extend(wrap_ansi_line(&line, width));
                if let Some(args) = arguments.as_ref().filter(|_| verbose_tools) {
                    out.extend(wrap_ansi_line(&format!("    {} {args}", entry.title), width));
                }
            }
            TranscriptKind::System => {
                for l in entry.body.lines() {
                    out.extend(wrap_ansi_line(
                        &format!("\x1b[38;5;238m  │\x1b[0m \x1b[38;5;246m{l}\x1b[0m"),
                        width,
                    ));
                }
                out.push(String::new());
            }
            TranscriptKind::Error => {
                for (idx, l) in entry.body.lines().enumerate() {
                    let formatted = if idx == 0 {
                        format!("\x1b[38;5;203m  │ ✗ {l}\x1b[0m")
                    } else {
                        format!("\x1b[38;5;203m  │   {l}\x1b[0m")
                    };
                    out.extend(wrap_ansi_line(&formatted, width));
                }
                out.push(String::new());
            }
        }
        out
    }

    fn render_transcript_lines(&mut self, width: usize, has_header: bool) -> Vec<String> {
        if self.transcript.is_empty()
            && !self.running
            && self.streaming_reasoning.is_empty()
            && self.streaming_text.is_empty()
            && self.active_tools.is_empty()
        {
            return self.render_welcome_lines(width);
        }

        if self.entry_render_cache.len() != self.transcript.len() {
            self.entry_render_cache.resize(self.transcript.len(), None);
        }

        let mut lines = vec![String::new()];
        let verbose_tools = self.verbose_tools;
        let locale = self.locale;
        let groups: Vec<_> = self.visible_transcript_groups().collect();
        for (idx, count) in groups {
            if count > 1 {
                lines.push(format!("  \x1b[38;5;78m✓\x1b[0m \x1b[38;5;246m{}\x1b[0m", locale.completed_tool_calls(count)));
                continue;
            }
            let entry = &self.transcript[idx];
            let needs_rebuild = match self.entry_render_cache[idx] {
                Some((cached_w, cached_v, _)) => cached_w != width || cached_v != verbose_tools,
                None => true,
            };
            if needs_rebuild {
                let rendered = Self::render_single_entry(entry, width, verbose_tools, locale);
                self.entry_render_cache[idx] = Some((width, verbose_tools, rendered));
            }
            if let Some((_, _, ref cached)) = self.entry_render_cache[idx] {
                lines.extend(cached.iter().cloned());
            }
        }

        // The header already owns the live phase. Keep an inline fallback
        // for short terminals where the header has been removed.
        if !has_header
            && self.running
            && self.active_tools.is_empty()
            && self.streaming_text.is_empty()
        {
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let elapsed = self
                .turn_started_at
                .map(|t| format!(" · {:.1}s", t.elapsed().as_secs_f32()))
                .unwrap_or_default();
            lines.push(format!(
                "  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;248m{}{elapsed}\x1b[0m",
                self.locale.pick([
                    "Thinking...",
                    "思考中...",
                    "思考中...",
                    "思考中...",
                    "생각 중...",
                    "Denkt nach...",
                    "Pensando...",
                    "Réflexion...",
                    "Думает...",
                ])
            ));
        }
        if !self.streaming_reasoning.is_empty() {
            let mut wrapped = Vec::new();
            for l in self.streaming_reasoning.lines() {
                wrapped.extend(wrap_ansi_line(
                    &format!("\x1b[38;5;244m  │ {l}\x1b[0m"),
                    width,
                ));
            }
            if self.verbose_tools {
                lines.extend(wrapped);
            } else {
                let tail_start = wrapped.len().saturating_sub(5);
                lines.extend(wrapped.into_iter().skip(tail_start));
            }
        }
        for call in &self.active_tools {
            let name = &call.name;
            let preview = &call.preview;
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let secs = call.started.elapsed().as_secs_f32();
            let detail = if preview.is_empty() {
                format!("{secs:.1}s")
            } else {
                format!("{preview} · {secs:.1}s")
            };
            let is_subagent_tool = matches!(
                name.as_str(),
                "spawn_agent" | "delegate_expert" | "task_control"
            );
            let name = self.locale.tool_label(name);
            let live_line = if is_subagent_tool {
                format!("  \x1b[38;5;110m{spinner} ↳ {name}\x1b[0m  \x1b[38;5;244m{detail}\x1b[0m")
            } else {
                format!(
                    "  \x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;252m{name}\x1b[0m  \x1b[38;5;242m{detail}\x1b[0m"
                )
            };
            lines.extend(wrap_ansi_line(&live_line, width));
        }
        if !self.streaming_text.is_empty() {
            let model = self.route_snapshot().model;
            lines.push(format!(
                "\x1b[1mnola\x1b[0m  \x1b[38;5;242m{model}\x1b[0m"
            ));
            let mut rendered = render_markdown_ansi(&self.streaming_text, width);
            if let Some(last) = rendered.last_mut() {
                if !last.ends_with('╯') && !last.ends_with('┘') {
                    last.push_str("\x1b[38;5;110m▍\x1b[0m");
                }
            }
            lines.extend(rendered);
        }

        lines
    }

    fn build_sidebar_lines(&self, width: usize, height: usize) -> Vec<String> {
        let route = self.route_snapshot();
        let active_tool_label = match self.active_tools.as_slice() {
            [] => None,
            [call] if call.preview.is_empty() => Some(self.locale.tool_label(&call.name).into()),
            [call] => Some(format!("{}: {}", self.locale.tool_label(&call.name), call.preview)),
            calls => Some(self.locale.format_tools_count(calls.len())),
        };
        let session_tasks: Vec<SubagentTaskSnapshot> =
            self.session_subagents().into_iter().cloned().collect();
        let ctx = MissionControlContext {
            locale: self.locale,
            main_model: route.model,
            main_running: self.running,
            main_elapsed_secs: self.turn_started_at.map(|t| t.elapsed().as_secs_f32()),
            main_active_tool: active_tool_label,
            active_expert_role: self.active_expert.as_ref().map(|e| e.role.clone()),
            focused_task_id: self.focused_task_id.clone(),
            spinner: SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()],
            tasks: session_tasks,
            todos: self.cached_todos.clone(),
        };
        render_mission_control_sidebar(&ctx, width, height)
    }

    fn draw_screen(&mut self) -> io::Result<()> {
        let (cols_u16, rows_u16) = terminal::size().unwrap_or((100, 30));
        // Never exceed the real terminal size (no clamping up to a larger virtual screen).
        let cols = (cols_u16 as usize).max(1);
        let rows = (rows_u16 as usize).max(1);

        let route = self.route_snapshot();
        let ws_name = self
            .workspace
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        let branch_badge = self
            .git_branch
            .as_deref()
            .map(|b| format!(" · {b}"))
            .unwrap_or_default();
        let plan_badge = if self.current_plan_mode() {
            " [PLAN]"
        } else {
            ""
        };
        let expert_badge = self
            .active_expert
            .as_ref()
            .map(|e| format!(" · @{}", e.role))
            .unwrap_or_default();
        let active_subagents = self.active_subagent_count();
        let tasks_count = self.active_background_count();

        let show_sidebar = self.sidebar_visible && cols >= 80;
        let sidebar_width = if show_sidebar {
            ((cols * 32) / 100).clamp(28, 42)
        } else {
            0
        };
        let main_pane_cols = if show_sidebar {
            cols.saturating_sub(sidebar_width + 1).max(36)
        } else {
            cols
        };

        let prompt_prefix = match self.active_modal.as_ref() {
            Some(ActiveModal::AskUser { .. }) => self.locale.t("  answer› ", "  回答› "),
            Some(ActiveModal::Picker(_)) => self.locale.t("  filter› ", "  筛选› "),
            _ => "  › ",
        };
        let prompt_w = str_display_width(prompt_prefix);
        let avail = cols.saturating_sub(prompt_w + 2).max(4);
        let mut multiline_composer_layout =
            if self.active_modal.is_none() && !self.composer.buffer.is_empty() {
                Some(layout_multiline_composer(
                    &self.composer.buffer,
                    self.composer.cursor,
                    avail,
                    6,
                ))
            } else {
                None
            };
        let composer_want = multiline_composer_layout
            .as_ref()
            .map(|l| l.lines.len().clamp(1, 6))
            .unwrap_or(1);
        let attach_want = !self.pending_attachments.is_empty() && self.active_modal.is_none();

        // Budget rows so header + viewport + footer never exceed the real terminal height.
        let overlay_budget = fit_screen_rows(
            rows,
            composer_want,
            usize::MAX / 4,
            usize::from(attach_want),
        )
        .overlay;
        let mut overlay_lines = if self.active_modal.is_some() {
            self.build_modal_lines(cols, overlay_budget)
        } else {
            self.build_slash_menu_lines(cols, overlay_budget)
        };
        let fit = fit_screen_rows(
            rows,
            composer_want,
            overlay_lines.len(),
            usize::from(attach_want),
        );
        overlay_lines.truncate(fit.overlay);
        let show_attach_bar = fit.attach > 0;
        let composer_rows = fit.composer;
        if composer_rows < composer_want {
            multiline_composer_layout = Some(layout_multiline_composer(
                &self.composer.buffer,
                self.composer.cursor,
                avail,
                composer_rows,
            ));
        }
        let header_height = fit.header;
        let viewport_height = fit.viewport;

        let all_lines =
            self.render_transcript_lines(main_pane_cols.saturating_sub(3), header_height > 0);
        let max_scroll = all_lines.len().saturating_sub(viewport_height);
        self.reconcile_scroll_anchor(all_lines.len(), viewport_height);
        let end_idx = all_lines.len().saturating_sub(self.scroll_offset);
        let start_idx = end_idx.saturating_sub(viewport_height);
        let sidebar_lines = if show_sidebar {
            self.build_sidebar_lines(sidebar_width, viewport_height)
        } else {
            Vec::new()
        };

        let mut out = io::stdout().lock();
        // Synchronized update reduces flicker in modern terminals (ignored safely by older terminals)
        let _ = write!(out, "\x1b[?2026h");
        out.queue(Hide)?;

        // Row 0: Rich, adaptive header bar (brand + workspace/branch + session + model/mode + live phase)
        if header_height >= 1 {
            out.queue(MoveTo(0, 0))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            let short_sid: String = self.session_id.chars().take(8).collect();
            let session_badge = if let Some(ref title) = self.session_title {
                let clean = truncate_to_width(&title.replace('\n', " "), 24);
                format!(" · #{short_sid} {clean}")
            } else {
                format!(" · #{short_sid}")
            };
            let left_header = format!(
                "  \x1b[1mnola\x1b[0m  \x1b[38;5;246m{ws_name}{branch_badge}\x1b[0m\x1b[38;5;242m{session_badge}{plan_badge}{expert_badge}\x1b[0m"
            );
            let spinner = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let phase_label = if !self.active_tools.is_empty() {
                self.locale.pick([
                    "Running tools",
                    "工具执行中",
                    "工具執行中",
                    "ツール実行中",
                    "도구 실행 중",
                    "Tools laufen",
                    "Ejecutando",
                    "Outils actifs",
                    "Инструменты",
                ])
            } else if !self.streaming_text.is_empty() {
                self.locale.pick([
                    "Responding",
                    "输出中",
                    "輸出中",
                    "応答中",
                    "응답 중",
                    "Antwortet",
                    "Respondiendo",
                    "Réponse",
                    "Отвечает",
                ])
            } else {
                self.locale.pick([
                    "Thinking",
                    "思考中",
                    "思考中",
                    "思考中",
                    "생각 중",
                    "Denkt nach",
                    "Pensando",
                    "Réflexion",
                    "Думает",
                ])
            };
            let ready_label = self.locale.pick([
                "Ready", "就绪", "就緒", "準備完了", "준비됨", "Bereit", "Listo", "Prêt", "Готово",
            ]);
            let meta_prefix = if cols >= 96 {
                let perm_label = self.locale.permission_label(self.permission_profile);
                let model_short = truncate_to_width(&route.model, 24);
                format!("\x1b[38;5;244m{model_short} · {perm_label}\x1b[0m \x1b[38;5;238m│\x1b[0m ")
            } else {
                String::new()
            };
            let right_header = if self.running && active_subagents > 0 {
                let elapsed = self
                    .turn_started_at
                    .map(|t| format!("{:.1}s", t.elapsed().as_secs_f32()))
                    .unwrap_or_default();
                format!(
                    "{meta_prefix}\x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;250m{phase_label}\x1b[0m \x1b[38;5;244m{elapsed} · {active_subagents} {}\x1b[0m  ",
                    self.locale.t("agents", "子任务")
                )
            } else if self.running {
                let elapsed = self
                    .turn_started_at
                    .map(|t| format!("{:.1}s", t.elapsed().as_secs_f32()))
                    .unwrap_or_default();
                format!("{meta_prefix}\x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;250m{phase_label}\x1b[0m \x1b[38;5;244m{elapsed}\x1b[0m  ")
            } else if active_subagents > 0 {
                format!(
                    "{meta_prefix}\x1b[38;5;110m{spinner}\x1b[0m \x1b[38;5;246m{active_subagents} {} · ^B\x1b[0m  ",
                    self.locale.t("agents", "子任务")
                )
            } else {
                format!("{meta_prefix}\x1b[38;5;78m●\x1b[0m \x1b[38;5;244m{ready_label}\x1b[0m  ")
            };
            let rw = str_display_width(&right_header);
            let clipped_left = truncate_to_width(&left_header, cols.saturating_sub(rw + 1));
            let lw = str_display_width(&clipped_left);
            let hpad = cols.saturating_sub(lw + rw);
            write!(out, "{clipped_left}{}{right_header}", " ".repeat(hpad))?;
        }

        // Row 1: Subtle divider (with T-junction when Mission Control sidebar is open)
        if header_height >= 2 {
            out.queue(MoveTo(0, 1))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            if show_sidebar {
                write!(
                    out,
                    "\x1b[38;5;238m{}┬{}\x1b[0m",
                    "─".repeat(main_pane_cols),
                    "─".repeat(sidebar_width)
                )?;
            } else {
                write!(out, "\x1b[38;5;238m{}\x1b[0m", "─".repeat(cols))?;
            }
        }

        // Viewport rows: Left Main Transcript + subtle scrollbar + optional Right Mission Control Sidebar
        let needs_scrollbar = all_lines.len() > viewport_height && viewport_height >= 3;
        let thumb_len = if needs_scrollbar {
            ((viewport_height * viewport_height) / all_lines.len().max(1)).clamp(1, viewport_height)
        } else {
            0
        };
        let thumb_top = if needs_scrollbar && max_scroll > 0 {
            let progress = max_scroll.saturating_sub(self.scroll_offset);
            (progress * viewport_height.saturating_sub(thumb_len)) / max_scroll
        } else {
            0
        };

        let left_text_budget = main_pane_cols.saturating_sub(if needs_scrollbar { 2 } else { 1 });
        for row_idx in 0..viewport_height {
            let y = (header_height + row_idx) as u16;
            out.queue(MoveTo(0, y))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            let raw_left = all_lines
                .get(start_idx + row_idx)
                .map(String::as_str)
                .unwrap_or("");
            if show_sidebar {
                let padded_left = pad_ansi_to_width(raw_left, left_text_budget);
                let sb_char = if needs_scrollbar {
                    if row_idx >= thumb_top && row_idx < thumb_top + thumb_len {
                        "\x1b[38;5;244m┃\x1b[0m"
                    } else {
                        "\x1b[38;5;236m│\x1b[0m"
                    }
                } else {
                    ""
                };
                let right_row = sidebar_lines.get(row_idx).map(String::as_str).unwrap_or("");
                let padded_right = pad_ansi_to_width(right_row, sidebar_width);
                write!(
                    out,
                    " {padded_left}{sb_char}\x1b[38;5;238m│\x1b[0m{padded_right}\x1b[0m"
                )?;
            } else {
                if !raw_left.is_empty() {
                    write!(out, " {raw_left}\x1b[0m")?;
                }
                if needs_scrollbar {
                    let in_thumb = row_idx >= thumb_top && row_idx < thumb_top + thumb_len;
                    out.queue(MoveTo((cols - 1) as u16, y))?;
                    if in_thumb {
                        write!(out, "\x1b[38;5;244m┃\x1b[0m")?;
                    } else {
                        write!(out, "\x1b[38;5;236m│\x1b[0m")?;
                    }
                }
            }
        }

        // Optional full-enclosed modal or live slash menu overlay above composer
        let mut cursor_y = (header_height + viewport_height) as u16;
        for oline in &overlay_lines {
            out.queue(MoveTo(0, cursor_y))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            write!(out, "{oline}\x1b[0m")?;
            cursor_y += 1;
        }

        // Visible pending-attachments pill bar above composer
        if show_attach_bar {
            out.queue(MoveTo(0, cursor_y))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            let names: Vec<&str> = self
                .pending_attachments
                .iter()
                .map(|a| a.display_name.as_str())
                .collect();
            let prefix = self.locale.t("Attached:", "已附加:");
            let clear_hint = "/attach clear";
            let bar_text = format!(
                "  \x1b[36m+\x1b[0m \x1b[2m{prefix}\x1b[0m {}  \x1b[2m({clear_hint})\x1b[0m",
                names.join(" · ")
            );
            write!(
                out,
                "{}\x1b[0m",
                truncate_with_ellipsis(&bar_text, cols.saturating_sub(1))
            )?;
            cursor_y += 1;
        }

        // Top composer divider (with scrollback jump pill when scrolled up)
        out.queue(MoveTo(0, cursor_y))?;
        out.queue(Clear(ClearType::CurrentLine))?;
        if self.scroll_offset > 0 {
            let pill = self.locale.format_scrollback_pill(self.scroll_offset);
            let pill_clipped = truncate_to_width(&pill, cols.saturating_sub(6));
            let pw = str_display_width(&pill_clipped);
            let left_d = cols.saturating_sub(pw) / 2;
            let right_d = cols.saturating_sub(pw + left_d);
            write!(
                out,
                "\x1b[38;5;238m{}\x1b[33m{pill_clipped}\x1b[38;5;238m{}\x1b[0m",
                "─".repeat(left_d),
                "─".repeat(right_d)
            )?;
        } else if show_sidebar && overlay_lines.is_empty() && !show_attach_bar {
            write!(
                out,
                "\x1b[38;5;238m{}┴{}\x1b[0m",
                "─".repeat(main_pane_cols),
                "─".repeat(sidebar_width)
            )?;
        } else {
            write!(out, "\x1b[38;5;238m{}\x1b[0m", "─".repeat(cols))?;
        }
        cursor_y += 1;

        // Composer viewport (single-line for modals/empty, growing up to 6 rows for multiline input)
        let composer_y = cursor_y;
        let mut cursor_pos_xy: Option<(u16, u16)> = None;
        if let Some(ref ml) = multiline_composer_layout {
            let cont_prefix = "  · ";
            for (row_idx, line) in ml.lines.iter().enumerate() {
                out.queue(MoveTo(0, cursor_y))?;
                out.queue(Clear(ClearType::CurrentLine))?;
                if row_idx == 0 {
                    write!(out, "\x1b[1;38;5;110m{prompt_prefix}\x1b[0m{line}")?;
                } else {
                    write!(out, "\x1b[38;5;240m{cont_prefix}\x1b[0m{line}")?;
                }
                cursor_y += 1;
            }
            let cx = (prompt_w + ml.cursor_col.min(avail)) as u16;
            let cy = composer_y + ml.cursor_row as u16;
            cursor_pos_xy = Some((cx, cy));
        } else {
            let active_composer = match self.active_modal.as_ref() {
                Some(ActiveModal::AskUser { input, .. }) => input,
                Some(ActiveModal::Picker(picker)) => &picker.filter,
                _ => &self.composer,
            };
            out.queue(MoveTo(0, composer_y))?;
            out.queue(Clear(ClearType::CurrentLine))?;
            write!(out, "\x1b[1;38;5;110m{prompt_prefix}\x1b[0m")?;

            let mut slice_start = 0usize;
            if active_composer.buffer.is_empty() {
                match self.active_modal.as_ref() {
                    None => {
                        let placeholder = if self.running {
                            self.locale.t(
                                "Running… /guide <msg> or Esc to stop",
                                "执行中… 输入 /guide 引导或按 Esc 停止",
                            )
                        } else {
                            self.locale.t("Ask anything…", "输入消息…")
                        };
                        write!(
                            out,
                            "\x1b[38;5;242m{}\x1b[0m",
                            truncate_to_width(placeholder, avail)
                        )?;
                    }
                    Some(ActiveModal::Picker(_)) => {
                        let ph = self.locale.t("Type to filter...", "输入关键字过滤...");
                        write!(out, "\x1b[2m{}\x1b[0m", truncate_to_width(ph, avail))?;
                    }
                    Some(ActiveModal::AskUser { .. }) => {
                        let ph = self
                            .locale
                            .t("Type option number or answer...", "输入选项编号或回答...");
                        write!(out, "\x1b[2m{}\x1b[0m", truncate_to_width(ph, avail))?;
                    }
                    Some(ActiveModal::Approval { .. }) => {
                        let ph = self.locale.t(
                            "↑↓ Select · Enter Confirm · PgUp/PgDn Scroll · 1/2/3/n shortcuts",
                            "↑↓ 选择 · Enter 确认 · PgUp/PgDn 滚动 · 1/2/3/n 快捷响应",
                        );
                        write!(out, "\x1b[2m{}\x1b[0m", truncate_to_width(ph, avail))?;
                    }
                }
            } else {
                let total_buf_w = str_display_width(&active_composer.buffer);
                let visible_buf = if total_buf_w <= avail {
                    sanitize_display_text(&active_composer.buffer).into_owned()
                } else {
                    let inner_avail = avail.saturating_sub(2).max(6);
                    while slice_start < active_composer.cursor
                        && str_display_width(
                            &active_composer.buffer[slice_start..active_composer.cursor],
                        ) > inner_avail.saturating_sub(1)
                    {
                        if let Some(ch) = active_composer.buffer[slice_start..].chars().next() {
                            slice_start += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let sliced =
                        truncate_to_width(&active_composer.buffer[slice_start..], inner_avail);
                    let has_left = slice_start > 0;
                    let has_right = slice_start + sliced.len() < active_composer.buffer.len();
                    format!(
                        "{}{sliced}{}",
                        if has_left { "\x1b[2m‹\x1b[0m" } else { "" },
                        if has_right { "\x1b[2m›\x1b[0m" } else { "" }
                    )
                };
                write!(out, "{visible_buf}")?;
            }
            if !matches!(self.active_modal, Some(ActiveModal::Approval { .. })) {
                let left_marker_col = usize::from(slice_start > 0);
                let cursor_col_in_view = left_marker_col
                    + str_display_width(
                        &active_composer.buffer[slice_start..active_composer.cursor],
                    );
                let cx = (prompt_w + cursor_col_in_view.min(avail)) as u16;
                cursor_pos_xy = Some((cx, composer_y));
            }
            cursor_y += 1;
        }

        // Quiet single-line status bar directly beneath composer (clean, no double-bar box)
        out.queue(MoveTo(0, cursor_y))?;
        out.queue(Clear(ClearType::CurrentLine))?;
        let perm_label = self.locale.permission_label(self.permission_profile);
        let think_label = self.locale.effort_label(route.reasoning_effort.as_deref());
        let mut left_parts = vec![
            route.model.clone(),
            perm_label.to_string(),
            format!("{}:{think_label}", self.locale.t("think", "思考")),
        ];
        if tasks_count > 0 {
            left_parts.push(format!(
                "{}:{tasks_count}",
                self.locale.t("agents", "子代理")
            ));
        }
        if !self.pending_attachments.is_empty() {
            left_parts.push(format!(
                "{}:{}",
                self.locale.t("files", "附件"),
                self.pending_attachments.len()
            ));
        }
        if self.scroll_offset > 0 {
            left_parts.push(format!("↑{}", self.scroll_offset));
        }
        let left_status = if self.editing_turn.is_some() {
            format!("  {}", self.locale.pick(["Enter to resend · Esc to cancel", "回车重发 · Esc 取消", "按 Enter 重送 · Esc 取消", "Enter で再送 · Esc で取消", "Enter 재전송 · Esc 취소", "Enter zum Senden · Esc zum Abbrechen", "Enter para reenviar · Esc para cancelar", "Entrée pour renvoyer · Échap pour annuler", "Enter — отправить · Esc — отменить"]))
        } else if let Some(ref hint) = self.completion_hint {
            format!("  {hint}")
        } else {
            format!("  {}", left_parts.join(" · "))
        };
        let (ctx_pct, ctx_has_tokens) = self
            .last_usage
            .as_ref()
            .map(|u| {
                let excl_cache = route.protocol == ModelProtocol::AnthropicMessages
                    || u.cache_read_tokens > u.input_tokens;
                let used = if excl_cache {
                    u.input_tokens
                        .saturating_add(u.cache_read_tokens)
                        .saturating_add(u.cache_write_tokens)
                } else {
                    u.input_tokens
                };
                let win = route.context_window.max(1);
                (((used as f64 / win as f64) * 100.0).min(100.0), used > 0)
            })
            .unwrap_or((0.0, false));
        let ctx_sgr = if ctx_pct >= 85.0 {
            "\x1b[38;5;203m"
        } else if ctx_pct >= 65.0 {
            "\x1b[38;5;215m"
        } else {
            "\x1b[38;5;242m"
        };
        let (cache_plain, cache_styled) = format_footer_cache_rate(
            self.last_reply_usage.as_ref(),
            &self.session_usage,
            route.protocol,
            self.locale,
        );
        let ctx_pct_label = if ctx_has_tokens && ctx_pct < 1.0 {
            "<1%".to_string()
        } else {
            format!("{ctx_pct:.0}%")
        };
        let ctx_plain = format!("{ctx_pct_label} {}  ", self.locale.t("ctx", "上下文"));
        let right_status_plain = format!("{cache_plain} · {ctx_plain}");
        let rsw = str_display_width(&right_status_plain);
        if rsw >= cols {
            let clipped_right = truncate_with_ellipsis(&right_status_plain, cols);
            write!(out, "\x1b[38;5;242m{clipped_right}\x1b[0m")?;
        } else {
            let clipped_ls = truncate_with_ellipsis(&left_status, cols.saturating_sub(rsw + 1));
            let lsw = str_display_width(&clipped_ls);
            let spad = cols.saturating_sub(lsw + rsw);
            write!(
                out,
                "\x1b[38;5;242m{clipped_ls}\x1b[0m{}{cache_styled}\x1b[38;5;240m · \x1b[0m{ctx_sgr}{ctx_plain}\x1b[0m",
                " ".repeat(spad)
            )?;
        }

        // Clear any leftover rows below status bar after terminal shrink or modal close
        if (cursor_y as usize + 1) < rows {
            out.queue(MoveTo(0, cursor_y + 1))?;
            out.queue(Clear(ClearType::FromCursorDown))?;
        }

        if let Some((cursor_x, cursor_row_y)) = cursor_pos_xy {
            out.queue(MoveTo(cursor_x, cursor_row_y))?;
            out.queue(Show)?;
        }

        let _ = write!(out, "\x1b[?2026l");
        out.flush()
    }

    fn build_modal_lines(&self, cols: usize, max_rows: usize) -> Vec<String> {
        let Some(modal) = self.active_modal.as_ref() else {
            return Vec::new();
        };
        let box_w = cols
            .saturating_sub(2)
            .max(8)
            .min(cols.saturating_sub(1).max(1));
        let inner_w = box_w.saturating_sub(4);
        let raw_box = match modal {
            ActiveModal::Approval {
                tool_name,
                target_key,
                summary,
                reason,
                selected,
                ..
            } => {
                let queued = self.pending_modals.len();
                let title = if queued > 0 {
                    format!(
                        "{} (1/{})",
                        self.locale.t("Permission Approval", "权限审批"),
                        queued + 1
                    )
                } else {
                    self.locale.t("Permission Approval", "权限审批").to_string()
                };
                let prompt = self.locale.t(
                    "↑↓ Select · Enter Confirm · PgUp/PgDn Scroll · 1/y 2/a 3/r/Esc 4/n 5/s",
                    "↑↓ 选择 · Enter 确认 · PgUp/PgDn 滚动 · 快捷键 1/y 2/a 3/r/Esc 4/n 5/s",
                );
                let mut body = Vec::new();
                body.extend(wrap_modal_labeled_field(
                    self.locale.t("Tool", "工具"),
                    tool_name,
                    inner_w,
                    1,
                    true,
                ));
                body.extend(wrap_modal_labeled_field(
                    self.locale.t("Target", "目标"),
                    target_key,
                    inner_w,
                    3,
                    false,
                ));
                body.extend(wrap_modal_labeled_field(
                    self.locale.t("Detail", "详情"),
                    summary,
                    inner_w,
                    4,
                    false,
                ));
                body.extend(wrap_modal_labeled_field(
                    self.locale.t("Reason", "原因"),
                    reason,
                    inner_w,
                    3,
                    false,
                ));
                body.push(String::new());
                let options = [
                    (
                        "1",
                        self.locale.t("Allow once", "允许一次"),
                        self.locale
                            .t("Run this tool call once", "仅放行本次工具调用"),
                    ),
                    (
                        "2",
                        self.locale.t("Allow in session", "本会话始终允许"),
                        self.locale
                            .t("Grant for this target in session", "本会话对该目标自动放行"),
                    ),
                    (
                        "3",
                        self.locale.t("Pause & return", "暂停并返回输入"),
                        self.locale
                            .t("Cancel turn and return to prompt", "暂停当前轮次回到输入框"),
                    ),
                    (
                        "4",
                        self.locale.t("Deny", "拒绝"),
                        self.locale.t("Reject this tool call", "拒绝本次工具执行"),
                    ),
                    (
                        "5",
                        self.locale.t("Allow all in session", "本会话全部自动放行"),
                        self.locale.t(
                            "Switch this session to allow_all (no more prompts)",
                            "将本会话切至全部允许模式（不再重复弹窗）",
                        ),
                    ),
                ];
                let sel_idx = (*selected).min(options.len() - 1);
                for (idx, (num, label, desc)) in options.iter().enumerate() {
                    let row_text = format!("{num}. {label}");
                    let detail_budget = inner_w.saturating_sub(6 + str_display_width(&row_text));
                    let detail_part = if detail_budget >= 8 {
                        format!(
                            "  {}",
                            truncate_with_ellipsis(desc, detail_budget.saturating_sub(2))
                        )
                    } else {
                        String::new()
                    };
                    if idx == sel_idx {
                        let used =
                            2 + str_display_width(&row_text) + str_display_width(&detail_part);
                        let pad = inner_w.saturating_sub(used);
                        body.push(format!(
                            "\x1b[48;5;238m\x1b[1;38;5;110m› \x1b[1;38;5;255m{row_text}\x1b[0;48;5;238;38;5;248m{detail_part}{}\x1b[0m",
                            " ".repeat(pad)
                        ));
                    } else {
                        body.push(format!(
                            "  \x1b[38;5;250m{row_text}\x1b[38;5;242m{detail_part}\x1b[0m"
                        ));
                    }
                }
                render_rounded_box("\x1b[38;5;215m", &title, &body, Some(prompt), box_w)
            }
            ActiveModal::AskUser {
                question, options, ..
            } => {
                let title = self.locale.t("Agent Question", "助手提问");
                let mut body = wrap_modal_paragraph(question, inner_w, 6);
                for (i, opt) in options.iter().enumerate() {
                    let prefix = format!("  \x1b[1;35m{}.\x1b[0m ", i + 1);
                    let prefix_w = str_display_width(&prefix);
                    let opt_w = inner_w.saturating_sub(prefix_w).max(10);
                    let opt_lines = wrap_modal_paragraph(opt, opt_w, 2);
                    for (line_idx, l) in opt_lines.into_iter().enumerate() {
                        if line_idx == 0 {
                            body.push(format!("{prefix}{l}"));
                        } else {
                            body.push(format!("{}{l}", " ".repeat(prefix_w)));
                        }
                    }
                }
                let hint = self.locale.t(
                    "Type option number or answer · Enter Submit · PgUp/PgDn Scroll · Esc Cancel",
                    "输入选项编号或内容 · Enter 提交 · PgUp/PgDn 滚动 · Esc 取消",
                );
                render_rounded_box("\x1b[35m", title, &body, Some(hint), box_w)
            }
            ActiveModal::Picker(picker) => {
                let filtered = picker.filtered_indices();
                let total = filtered.len();
                // box chrome = top + bottom border + scroll indicator
                let max_visible = max_rows.saturating_sub(3).clamp(1, 10);
                let mut scroll = picker
                    .scroll
                    .min(total.saturating_sub(max_visible.min(total)));
                if total > 0 {
                    let sel = picker.selected.min(total - 1);
                    if sel < scroll {
                        scroll = sel;
                    } else if sel >= scroll + max_visible {
                        scroll = sel + 1 - max_visible;
                    }
                }
                let end = (scroll + max_visible).min(total);
                let count_badge = if total == 0 {
                    format!("0/{}", picker.items.len())
                } else {
                    format!("{}/{total}", picker.selected.min(total - 1) + 1)
                };
                let title = if picker.kind == PickerKind::Model {
                    let think_cur = self
                        .locale
                        .effort_label(self.route_snapshot().reasoning_effort.as_deref());
                    format!(
                        "{} · {}: {think_cur} ({count_badge})",
                        picker.title,
                        self.locale.t("think", "思考强度")
                    )
                } else {
                    format!("{} ({count_badge})", picker.title)
                };
                let mut body = Vec::new();
                if total == 0 {
                    body.push(format!(
                        "  \x1b[2m{}\x1b[0m",
                        self.locale.t("No matching items", "没有匹配项")
                    ));
                } else {
                    for (pos, &item_idx) in filtered[scroll..end].iter().enumerate() {
                        let abs_pos = scroll + pos;
                        let item = &picker.items[item_idx];
                        let is_sel = abs_pos == picker.selected;
                        let label_part =
                            truncate_with_ellipsis(&item.label, inner_w.saturating_sub(6));
                        let detail_budget =
                            inner_w.saturating_sub(6 + str_display_width(&label_part));
                        let detail_part = if !item.detail.is_empty() && detail_budget >= 6 {
                            format!(
                                "  ({})",
                                truncate_with_ellipsis(
                                    &item.detail,
                                    detail_budget.saturating_sub(4)
                                )
                            )
                        } else {
                            String::new()
                        };
                        let total_text_w =
                            4 + str_display_width(&label_part) + str_display_width(&detail_part);
                        if is_sel {
                            let pad = inner_w.saturating_sub(total_text_w);
                            let mark_sgr = if item.is_current {
                                "\x1b[32m●\x1b[38;5;255m"
                            } else {
                                " "
                            };
                            body.push(format!(
                                "\x1b[48;5;238m\x1b[1;36m› {mark_sgr} \x1b[1;38;5;255m{label_part}\x1b[0;48;5;238;38;5;250m{detail_part}{}\x1b[0m",
                                " ".repeat(pad)
                            ));
                        } else {
                            let mark_sgr = if item.is_current {
                                "\x1b[32m●\x1b[0m"
                            } else {
                                " "
                            };
                            body.push(format!(
                                "  {mark_sgr} {label_part}\x1b[2m{detail_part}\x1b[0m"
                            ));
                        }
                    }
                    if scroll > 0 || end < total {
                        body.push(format!("\x1b[2m  … {}-{end} / {total}\x1b[0m", scroll + 1));
                    }
                }
                let hint = if picker.kind == PickerKind::Model {
                    self.locale.t(
                        "↑↓ Model · ←→ Thinking · Type to filter · Enter Next · Esc Cancel",
                        "↑↓ 选择模型 · ←→ 切换思考强度 · 输入过滤 · Enter 下一步 · Esc 取消",
                    )
                } else {
                    self.locale.t(
                        "↑↓ Select · Type to filter · Enter Confirm · Esc Cancel",
                        "↑↓ 选择 · 输入关键字过滤 · Enter 确认切换 · Esc 取消",
                    )
                };
                render_rounded_box("\x1b[38;5;110m", &title, &body, Some(hint), box_w)
            }
        };
        raw_box.into_iter().map(|l| format!(" {l}")).collect()
    }

    fn handle_key_event(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        self.completion_hint = None;

        // 1. Route keys to active modal first
        if let Some(modal) = self.active_modal.take() {
            match modal {
                ActiveModal::Approval {
                    tool_name,
                    target_key,
                    summary,
                    reason,
                    mut selected,
                    reply,
                } => {
                    let choice = if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                    {
                        Some(ApprovalChoice::ReturnToInput)
                    } else if key.modifiers.contains(KeyModifiers::ALT)
                        && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
                    {
                        self.auto_follow = false;
                        self.scroll_offset = self.scroll_offset.saturating_add(10);
                        None
                    } else if key.modifiers.contains(KeyModifiers::ALT)
                        && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D'))
                    {
                        self.scroll_offset = self.scroll_offset.saturating_sub(10);
                        if self.scroll_offset == 0 {
                            self.auto_follow = true;
                        }
                        None
                    } else if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P'))
                    {
                        selected = if selected == 0 { 4 } else { selected - 1 };
                        None
                    } else if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('n') | KeyCode::Char('N'))
                    {
                        selected = (selected + 1) % 5;
                        None
                    } else if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT {
                        match key.code {
                            KeyCode::PageUp => {
                                self.auto_follow = false;
                                self.scroll_offset = self.scroll_offset.saturating_add(12);
                                None
                            }
                            KeyCode::PageDown => {
                                self.scroll_offset = self.scroll_offset.saturating_sub(12);
                                if self.scroll_offset == 0 {
                                    self.auto_follow = true;
                                }
                                None
                            }
                            KeyCode::Up
                            | KeyCode::BackTab
                            | KeyCode::Char('k')
                            | KeyCode::Char('K') => {
                                selected = if selected == 0 { 4 } else { selected - 1 };
                                None
                            }
                            KeyCode::Down
                            | KeyCode::Tab
                            | KeyCode::Char('j')
                            | KeyCode::Char('J') => {
                                selected = (selected + 1) % 5;
                                None
                            }
                            KeyCode::Home => {
                                selected = 0;
                                None
                            }
                            KeyCode::End => {
                                selected = 4;
                                None
                            }
                            KeyCode::Enter => Some(approval_choice_at(selected)),
                            KeyCode::Char('1') | KeyCode::Char('y') | KeyCode::Char('Y') => {
                                Some(ApprovalChoice::AllowOnce)
                            }
                            KeyCode::Char('2') | KeyCode::Char('a') | KeyCode::Char('A') => {
                                Some(ApprovalChoice::AllowForTargetInSession)
                            }
                            KeyCode::Char('3')
                            | KeyCode::Char('r')
                            | KeyCode::Char('R')
                            | KeyCode::Esc => Some(ApprovalChoice::ReturnToInput),
                            KeyCode::Char('4') | KeyCode::Char('n') | KeyCode::Char('N') => {
                                Some(ApprovalChoice::Deny)
                            }
                            KeyCode::Char('5') | KeyCode::Char('s') | KeyCode::Char('S') => {
                                Some(ApprovalChoice::AllowAllInSession)
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(c) = choice {
                        if c == ApprovalChoice::AllowAllInSession {
                            if let Err(error) = persist_session_profile(&self.store, &self.session_id, PermissionProfile::AllowAll) {
                                self.push_error(error);
                                let _ = reply.send(ApprovalChoice::Deny);
                                self.advance_modal_queue();
                                return;
                            }
                            self.sync_permission_profile(PermissionProfile::AllowAll, true);
                            // Immediately approve all currently queued approval modals so a parallel
                            // subagent approval burst clears in one keypress.
                            let mut remaining = VecDeque::new();
                            while let Some(queued) = self.pending_modals.pop_front() {
                                match queued {
                                    ActiveModal::Approval { reply: qreply, .. } => {
                                        let _ = qreply.send(ApprovalChoice::AllowOnce);
                                    }
                                    other => remaining.push_back(other),
                                }
                            }
                            self.pending_modals = remaining;
                        }
                        let _ = reply.send(if c == ApprovalChoice::AllowAllInSession { ApprovalChoice::AllowOnce } else { c });
                        self.advance_modal_queue();
                    } else {
                        self.active_modal = Some(ActiveModal::Approval {
                            tool_name,
                            target_key,
                            summary,
                            reason,
                            selected,
                            reply,
                        });
                    }
                    return;
                }
                ActiveModal::AskUser {
                    id,
                    question,
                    options,
                    mut input,
                    reply,
                } => {
                    if key.code == KeyCode::Esc
                        || (key.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')))
                    {
                        self.pending_questions
                            .lock()
                            .unwrap()
                            .retain(|q| q.id != id);
                        let _ = reply.send(None);
                        self.advance_modal_queue();
                        return;
                    }
                    if key.modifiers.contains(KeyModifiers::ALT)
                        && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
                    {
                        self.auto_follow = false;
                        self.scroll_offset = self.scroll_offset.saturating_add(10);
                    } else if key.modifiers.contains(KeyModifiers::ALT)
                        && matches!(key.code, KeyCode::Char('d') | KeyCode::Char('D'))
                    {
                        self.scroll_offset = self.scroll_offset.saturating_sub(10);
                        if self.scroll_offset == 0 {
                            self.auto_follow = true;
                        }
                    } else {
                        match key.code {
                            KeyCode::PageUp => {
                                self.auto_follow = false;
                                self.scroll_offset = self.scroll_offset.saturating_add(12);
                            }
                            KeyCode::PageDown => {
                                self.scroll_offset = self.scroll_offset.saturating_sub(12);
                                if self.scroll_offset == 0 {
                                    self.auto_follow = true;
                                }
                            }
                            KeyCode::Enter => {
                                let raw = input.submit();
                                let trimmed = raw.trim();
                                let answer = if trimmed.is_empty() {
                                    None
                                } else if let Ok(num) = trimmed.parse::<usize>() {
                                    if num >= 1 && num <= options.len() {
                                        Some(options[num - 1].clone())
                                    } else {
                                        Some(trimmed.to_string())
                                    }
                                } else {
                                    Some(trimmed.to_string())
                                };
                                self.pending_questions
                                    .lock()
                                    .unwrap()
                                    .retain(|q| q.id != id);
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
                            KeyCode::Char(c)
                                if !key.modifiers.contains(KeyModifiers::CONTROL)
                                    && !key.modifiers.contains(KeyModifiers::ALT) =>
                            {
                                input.insert_char(c);
                            }
                            _ => {}
                        }
                    }
                    self.active_modal = Some(ActiveModal::AskUser {
                        id,
                        question,
                        options,
                        input,
                        reply,
                    });
                    return;
                }
                ActiveModal::Picker(mut picker) => {
                    if key.code == KeyCode::Esc
                        || (key.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')))
                    {
                        self.advance_modal_queue();
                        return;
                    }
                    match key.code {
                        KeyCode::Enter => {
                            if let Some(chosen) = picker.selected_item().cloned() {
                                match picker.kind {
                                    PickerKind::Model => {
                                        self.cmd_model(&chosen.value);
                                        if self.interactive {
                                            self.open_thinking_picker(Some(&chosen.label));
                                        }
                                    }
                                    PickerKind::Thinking => self.cmd_thinking(&chosen.value),
                                    PickerKind::Permission => self.cmd_allow(&chosen.value),
                                    PickerKind::Expert => self.cmd_agent(&chosen.value),
                                    PickerKind::Session => self.cmd_resume(&chosen.value),
                                    PickerKind::Language => self.cmd_lang(&chosen.value),
                                }
                                self.advance_modal_queue();
                                return;
                            }
                        }
                        KeyCode::Up | KeyCode::BackTab => picker.move_up(1),
                        KeyCode::Down | KeyCode::Tab => picker.move_down(1),
                        KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            picker.move_up(1);
                        }
                        KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            picker.move_down(1);
                        }
                        KeyCode::PageUp => picker.move_up(5),
                        KeyCode::PageDown => picker.move_down(5),
                        KeyCode::Left => {
                            if picker.kind == PickerKind::Model && picker.filter.buffer.is_empty() {
                                self.cycle_reasoning_effort(false);
                            } else {
                                picker.filter.move_left();
                            }
                        }
                        KeyCode::Right => {
                            if picker.kind == PickerKind::Model && picker.filter.buffer.is_empty() {
                                self.cycle_reasoning_effort(true);
                            } else {
                                picker.filter.move_right();
                            }
                        }
                        KeyCode::Home => {
                            if picker.filter.buffer.is_empty() {
                                picker.selected = 0;
                                picker.clamp_selection(10);
                            } else {
                                picker.filter.move_home();
                            }
                        }
                        KeyCode::End => {
                            if picker.filter.buffer.is_empty() {
                                let count = picker.filtered_indices().len();
                                if count > 0 {
                                    picker.selected = count - 1;
                                    picker.clamp_selection(10);
                                }
                            } else {
                                picker.filter.move_end();
                            }
                        }
                        KeyCode::Backspace => {
                            picker.filter.backspace();
                            picker.selected = 0;
                            picker.clamp_selection(10);
                        }
                        KeyCode::Delete => {
                            picker.filter.delete();
                            picker.selected = 0;
                            picker.clamp_selection(10);
                        }
                        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            picker.filter.clear();
                            picker.selected = 0;
                            picker.clamp_selection(10);
                        }
                        KeyCode::Char(c)
                            if !key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT) =>
                        {
                            picker.filter.insert_char(c);
                            picker.selected = 0;
                            picker.clamp_selection(10);
                        }
                        _ => {}
                    }
                    self.active_modal = Some(ActiveModal::Picker(picker));
                    return;
                }
            }
        }

        // 2. Global shortcuts & scrolling
        if key.modifiers.contains(KeyModifiers::ALT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
        {
            match key.code {
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    self.scroll_transcript_up(10);
                    return;
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    self.scroll_transcript_down(10);
                    return;
                }
                _ => {}
            }
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    if self.running {
                        let now = Instant::now();
                        let force_exit = self
                            .last_ctrl_c_while_running
                            .is_some_and(|prev| now.duration_since(prev) <= Duration::from_secs(2));
                        self.cancel.store(true, Ordering::SeqCst);
                        if force_exit {
                            self.should_exit = true;
                        } else {
                            self.last_ctrl_c_while_running = Some(now);
                            self.push_system(self.locale.t(
                                "Cancelling active turn... (press Ctrl+C again within 2s to force exit)",
                                "正在中断当前执行轮次...（2 秒内再次按 Ctrl+C 强制退出）",
                            ));
                        }
                    } else {
                        self.last_ctrl_c_while_running = None;
                        if !self.composer.buffer.is_empty() {
                            self.composer.clear();
                        } else {
                            self.should_exit = true;
                        }
                    }
                    return;
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    // Readline: Ctrl+U clears the composer line (scroll = PgUp/PgDn, Alt+U/Alt+D).
                    self.composer.kill_to_line_start();
                    self.slash_menu_dismissed = false;
                    self.slash_menu_selected = 0;
                    return;
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.composer.move_line_home();
                    return;
                }
                KeyCode::Char('e') | KeyCode::Char('E') => {
                    self.composer.move_line_end();
                    return;
                }
                KeyCode::Char('w') | KeyCode::Char('W') => {
                    self.composer.delete_word_backward();
                    self.slash_menu_dismissed = false;
                    self.slash_menu_selected = 0;
                    return;
                }
                KeyCode::Char('k') | KeyCode::Char('K') => {
                    self.composer.kill_to_end();
                    self.slash_menu_dismissed = false;
                    self.slash_menu_selected = 0;
                    return;
                }
                KeyCode::Char('b') | KeyCode::Char('B') => {
                    self.sidebar_visible = !self.sidebar_visible;
                    self.sidebar_user_dismissed = !self.sidebar_visible;
                    if self.sidebar_visible {
                        self.refresh_cached_runtime_state();
                    }
                    return;
                }
                KeyCode::Char('j') | KeyCode::Char('J') => {
                    if !self.sidebar_visible {
                        self.sidebar_visible = true;
                        self.sidebar_user_dismissed = false;
                        self.refresh_cached_runtime_state();
                    }
                    self.cycle_focus_target(true);
                    return;
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    if !self.sidebar_visible {
                        self.sidebar_visible = true;
                        self.sidebar_user_dismissed = false;
                        self.refresh_cached_runtime_state();
                    }
                    self.cycle_focus_target(false);
                    return;
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    self.stop_focused_subagent();
                    return;
                }
                KeyCode::Char('l') | KeyCode::Char('L') => {
                    self.clear_transcript();
                    return;
                }
                KeyCode::End => {
                    self.scroll_offset = 0;
                    self.auto_follow = true;
                    return;
                }
                _ => {}
            }
        }

        let slash_candidates = self.slash_menu_candidates();
        let slash_menu_open = self.editing_turn.is_none() && !slash_candidates.is_empty();

        match key.code {
            KeyCode::Esc => {
                if self.editing_turn.is_some() { self.cancel_message_edit(); return; }
                if slash_menu_open {
                    self.slash_menu_dismissed = true;
                    self.slash_menu_selected = 0;
                } else if self.running {
                    self.cancel.store(true, Ordering::SeqCst);
                    self.push_system(
                        self.locale
                            .t("Cancelling active turn...", "正在中断当前执行轮次..."),
                    );
                } else {
                    self.composer.clear();
                }
            }
            KeyCode::PageUp => {
                self.auto_follow = false;
                self.scroll_offset = self.scroll_offset.saturating_add(12);
            }
            KeyCode::PageDown => {
                self.scroll_offset = self.scroll_offset.saturating_sub(12);
                if self.scroll_offset == 0 {
                    self.auto_follow = true;
                }
            }
            KeyCode::Left => self.composer.move_left(),
            KeyCode::Right => self.composer.move_right(),
            KeyCode::Home => self.composer.move_line_home(),
            KeyCode::End => {
                if self.composer.buffer.is_empty() && self.scroll_offset > 0 {
                    self.scroll_offset = 0;
                    self.auto_follow = true;
                } else {
                    self.composer.move_line_end();
                }
            }
            KeyCode::Up if key.modifiers.contains(KeyModifiers::SHIFT) && !slash_menu_open => {
                self.jump_to_adjacent_turn(true);
            }
            KeyCode::Down if key.modifiers.contains(KeyModifiers::SHIFT) && !slash_menu_open => {
                self.jump_to_adjacent_turn(false);
            }
            KeyCode::Up => {
                if slash_menu_open {
                    let count = slash_candidates.len();
                    if self.slash_menu_selected == 0 {
                        self.slash_menu_selected = count - 1;
                    } else {
                        self.slash_menu_selected -= 1;
                    }
                } else if !self.composer.move_up() {
                    self.composer.history_up();
                }
            }
            KeyCode::Down => {
                if slash_menu_open {
                    let count = slash_candidates.len();
                    self.slash_menu_selected = (self.slash_menu_selected + 1) % count;
                } else if !self.composer.move_down() {
                    self.composer.history_down();
                }
            }
            KeyCode::Backspace => {
                self.composer.backspace();
                self.slash_menu_dismissed = false;
                self.slash_menu_selected = 0;
            }
            KeyCode::Delete => {
                self.composer.delete();
                self.slash_menu_dismissed = false;
                self.slash_menu_selected = 0;
            }
            KeyCode::Tab => {
                if slash_menu_open {
                    let sel = self.slash_menu_selected.min(slash_candidates.len() - 1);
                    let chosen = slash_candidates[sel];
                    self.composer.buffer = format!("{chosen} ");
                    self.composer.cursor = self.composer.buffer.len();
                    self.slash_menu_selected = 0;
                } else {
                    let experts = self.known_expert_names();
                    let candidates = self.composer.apply_tab_completion(&experts);
                    if candidates.len() > 1 {
                        self.completion_hint = Some(format!("Tab: {}", candidates.join("  ")));
                    }
                }
            }
            KeyCode::Enter
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.composer.insert_char('\n');
                self.slash_menu_dismissed = false;
                self.slash_menu_selected = 0;
            }
            KeyCode::Enter => {
                if let Some((from, latest, _)) = self.editing_turn.as_ref() {
                    if self.composer.buffer.trim() == "/cancel-edit" { self.cancel_message_edit(); return; }
                    if !self.composer.buffer.trim().is_empty() {
                        self.submit_turn(self.composer.buffer.clone(),Some((*from,*latest)));
                    }
                    return;
                }
                if slash_menu_open {
                    let sel = self.slash_menu_selected.min(slash_candidates.len() - 1);
                    let chosen = slash_candidates[sel].to_string();
                    self.composer.clear();
                    self.slash_menu_selected = 0;
                    self.slash_menu_dismissed = false;
                    self.execute_input(&chosen);
                } else if self.composer.buffer[..self.composer.cursor].ends_with('\\') {
                    self.composer.backspace();
                    self.composer.insert_char('\n');
                    self.slash_menu_dismissed = false;
                    self.slash_menu_selected = 0;
                } else {
                    if matches!(
                        parse_user_input(&self.composer.buffer),
                        ParsedInput::LiteralPrompt(_)
                    ) {
                        if let Some(message) = self.turn_blocker() {
                            self.push_error(message);
                            return;
                        }
                    }
                    let line = self.composer.submit();
                    self.slash_menu_selected = 0;
                    self.slash_menu_dismissed = false;
                    self.execute_input(&line);
                }
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.composer.insert_char(c);
                self.slash_menu_dismissed = false;
                self.slash_menu_selected = 0;
            }
            _ => {}
        }
    }
}

// ============================================================================
// Public Entrypoint
// ============================================================================

fn session_workspace(sess: &Session, locale: TuiLocale) -> Result<PathBuf, String> {
    let path = Path::new(&sess.workspace_root);
    path.canonicalize()
        .ok()
        .filter(|target| path.is_absolute() && target.is_dir())
        .ok_or_else(|| {
            format!(
                "{}: {}",
                locale.pick([
                    "Workspace unavailable",
                    "工作区不可用",
                    "工作區無法使用",
                    "ワークスペースを開けません",
                    "작업 공간을 열 수 없습니다",
                    "Arbeitsbereich nicht verfügbar",
                    "Espacio de trabajo no disponible",
                    "Espace de travail indisponible",
                    "Рабочая папка недоступна",
                ]),
                path.display()
            )
        })
}

fn workspace_registry(
    suite: &Arc<ModulesSuite>,
    db_path: &Path,
    subagents: &Arc<SubagentManager>,
    planning: &Arc<PlanningState>,
) -> Arc<ToolRegistry> {
    let mut registry = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut registry);
    // Terminal TUI cannot render graphical A2UI cards; use `request_user_input` instead.
    registry.unregister("render_ui_surface");
    registry.unregister("delete_ui_surface");

    // Wire enabled MCP servers into TUI tool registry using the active db's isolated vault.
    let mut discovered_mcp_tools: Vec<Arc<dyn ToolHandler>> = Vec::new();
    if let Ok(servers) = effective_mcp_servers(&suite.store, &suite.workspace_root) {
        let vault = Vault::open(default_vault_path(db_path)).ok().map(Arc::new);
        let mcp = Arc::new(McpManager::new(vault));
        for srv in servers.into_iter().filter(|s| s.enabled) {
            if let Ok(tools) = mcp.discover_tools(&srv) {
                for t in tools {
                    discovered_mcp_tools.push(Arc::clone(&t));
                    registry.register(t);
                }
            }
        }
    }

    subagents.set_tool_factory(Some(crate::build_subagent_tool_factory(
        suite,
        discovered_mcp_tools,
        Vec::new(),
    )));
    register_subagent_tools(subagents, &mut registry);

    register_planning_tools(suite.store.clone(), planning, &mut registry);
    Arc::new(registry)
}

pub fn run_tui(
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace: &Path,
    launch: TuiLaunchOptions,
) -> Result<u8, String> {
    let saved_locale = store
        .get_kv("tui_locale")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(ToOwned::to_owned));
    let locale = TuiLocale::from_env_or_override(launch.lang.as_deref(), saved_locale.as_deref());

    let git_root = detect_git_root(workspace);

    let (session_id, first_turn, resumed_session) = if let Some(sid) = launch.session_id.clone() {
        let sess = store.get_session(&sid).map_err(|e| e.to_string())?;
        let exists = sess.is_some();
        (sid, !exists, sess)
    } else if launch.resume {
        if let Some(latest) = pick_best_resume_session(&store, workspace, git_root.as_deref()) {
            let sid = latest.id.clone();
            (sid, false, Some(latest))
        } else {
            (new_id(), true, None)
        }
    } else {
        (new_id(), true, None)
    };

    let resumed_workspace = resumed_session.as_ref().map(|s| session_workspace(s, locale)).transpose()?;
    let workspace = resumed_workspace.as_deref().unwrap_or(workspace);
    let suite = if suite.workspace_root != workspace {
        Arc::new(ModulesSuite::new(store.clone(), workspace.to_owned(), suite.user_home.clone()))
    } else { suite };
    let git_root = detect_git_root(workspace);
    let git_branch = detect_git_branch(workspace);
    let cfg = load_active_config(&store);
    let mut route = resolve_model_route(&cfg)?;
    if let Some(ref model_override) = launch.model {
        apply_tui_model_override(&cfg, &mut route, model_override);
    }
    if let Some(ref ep_override) = launch.endpoint {
        route.endpoint = ep_override.clone();
    }

    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();

    let fallbacks = resolve_fallback_routes(&cfg);
    let live_route = Arc::new(Mutex::new(route.clone()));
    let last_step_usage = Arc::new(Mutex::new(None::<TokenUsage>));
    let retry_tx = Mutex::new(worker_tx.clone());
    let caller: Arc<dyn ModelCaller> = Arc::new(TuiModelCaller {
        inner: crate::config::http_model_caller(300)
            .map_err(|e| e.user_friendly_message())?
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
            .with_fallbacks(fallbacks.clone())
            .with_retry_notice(move |notice| {
                let msg = notice.display_message();
                if interactive {
                    if let Ok(guard) = retry_tx.lock() {
                        let _ = guard.send(WorkerMsg::Notice {
                            is_error: false,
                            text: msg,
                        });
                    }
                } else {
                    eprintln!("[retry] {msg}");
                }
            }),
        last_step_usage: Arc::clone(&last_step_usage),
    });
    let raw_caller: Arc<dyn ModelCaller> = Arc::new(
        crate::config::http_model_caller(300)
            .map_err(|e| e.user_friendly_message())?
            .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
            .with_fallbacks(fallbacks),
    );
    let llm_client = LlmClient::new(120).ok();

    // Never implicitly trust repository `.nola/settings.json` or `.nola/hooks.json` in TUI!
    let workspace_trusted = false;
    let explicit_cli_profile = launch
        .permission_profile
        .or_else(|| {
            std::env::var("NOLA_PERMISSION_PROFILE")
                .ok()
                .and_then(|s| PermissionProfile::parse(&s))
        })
        .or_else(|| launch.yes.then_some(PermissionProfile::AllowAll));
    let startup_turn_policy = crate::turn_context::resolve_turn_policy(
        &store,
        &cfg,
        None,
        None,
        explicit_cli_profile,
    );
    let network_allowed = startup_turn_policy.network_allowed;
    let mut base_policy = EffectivePolicy::load(
        workspace,
        suite.user_home.as_deref(),
        workspace_trusted,
        explicit_cli_profile,
        network_allowed,
    );
    crate::web_api::apply_store_user_permission_rules(&store, &mut base_policy);
    crate::turn_context::apply_local_dev_tools_policy(
        &mut base_policy,
        startup_turn_policy.enable_local_dev_tools,
    );
    if explicit_cli_profile.is_none() && base_policy.profile == PermissionProfile::default() {
        let global_default = startup_turn_policy.effective_permission_profile;
        if global_default != PermissionProfile::default() {
            base_policy.profile = global_default;
        }
    }
    let permission_profile = base_policy.profile;

    let subagents = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&raw_caller))
        .with_source_delivery_check(crate::check_source_delivery));
    let _ = subagents.reconcile_orphaned_tasks();
    subagents.configure_parent(route.clone(), base_policy.clone());
    {
        let tx_sub = worker_tx.clone();
        subagents.set_observer(Some(Arc::new(move |snap| {
            let _ = tx_sub.send(WorkerMsg::SubagentUpdate(snap));
        })));
    }
    let pending_questions: Arc<Mutex<Vec<PendingQuestionRecord>>> =
        Arc::new(Mutex::new(Vec::new()));

    let active_turn_session_id = Arc::new(Mutex::new(String::new()));
    let planning = Arc::new(PlanningState::default());
    {
        let tx_q = worker_tx.clone();
        let pq = Arc::clone(&pending_questions);
        let turn_sid = Arc::clone(&active_turn_session_id);
        planning.set_user_input_callback(Some(Arc::new(move |question, options| {
            let qid = new_id();
            pq.lock().unwrap().push(PendingQuestionRecord {
                id: qid.clone(),
                question: question.to_string(),
                options: options.to_vec(),
            });
            let ans = if interactive {
                let (reply_tx, reply_rx) = mpsc::channel();
                let current_sid = turn_sid
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if tx_q
                    .send(WorkerMsg::UserQuestion {
                        session_id: current_sid,
                        id: qid.clone(),
                        question: question.to_string(),
                        options: options.to_vec(),
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    None
                } else {
                    reply_rx.recv().ok().flatten()
                }
            } else {
                prompt_question_line_mode(question, options)
            };
            pq.lock().unwrap().retain(|q| q.id != qid);
            ans
        })));
    }
    let registry = workspace_registry(&suite, &launch.db_path, &subagents, &planning);
    let engine = Arc::new(AgentEngine::new(
        store.clone(),
        Arc::clone(&registry),
        Arc::clone(&caller),
    ).with_source_delivery_check(crate::check_source_delivery));

    let mut ctx = ToolContext::new(workspace);
    ctx.interactive_user_input = true;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = permission_profile;
    ctx.sandbox_mode = SandboxMode::from_env();

    let cancel = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&cancel));
    let terminate_signal = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        let _ = signal_hook::flag::register(
            signal_hook::consts::SIGTERM,
            Arc::clone(&terminate_signal),
        );
        let _ =
            signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&terminate_signal));
    }
    let session_grants = Arc::new(Mutex::new(BTreeSet::<(String, String)>::new()));
    let initial_plan_mode = is_plan_mode(&store, &session_id);
    let mut base_policy = base_policy;
    base_policy.plan_mode = initial_plan_mode;
    let session_inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    subagents.set_parent_inbox_for(&session_id, Arc::clone(&session_inbox));
    subagents.configure_parent(live_route.lock().unwrap().clone(), base_policy.clone());
    let initial_subagents = subagents.list_for_parent(&session_id);
    let initial_todos = TuiApp::parse_session_todos(load_session_todos(&store, &session_id));
    let initial_session_usage = if first_turn {
        TokenUsage::default()
    } else {
        load_session_usage(&store, &session_id)
    };
    let default_sidebar_visible = initial_subagents
        .iter()
        .any(|s| s.status == TaskStatus::Running);
    let mut ctx = ctx;
    ctx.session_id = session_id.clone();
    if let Ok(mut sid) = active_turn_session_id.lock() {
        *sid = session_id.clone();
    }
    let mut app = TuiApp {
        store,
        suite,
        workspace: workspace.to_path_buf(),
        git_root,
        git_branch,
        db_path: launch.db_path,
        cfg,
        live_route,
        last_step_usage,
        caller,
        planning,
        default_permission: permission_profile,
        raw_caller,
        llm_client,
        registry,
        engine,
        subagents,
        ctx,
        permission_profile,
        base_policy,
        network_allowed,
        workspace_trusted,
        session_id: session_id.clone(),
        session_title: resumed_session
            .as_ref()
            .map(|s| s.title.clone())
            .filter(|t| !t.trim().is_empty()),
        active_turn_session_id,
        first_turn,
        cancel,
        session_grants,
        pending_questions,
        session_inbox,
        active_expert: None,
        pending_attachments: Vec::new(),
        session_drafts: HashMap::new(),
        verbose_tools: false,
        locale,
        running: false,
        turn_started_at: None,
        active_tools: Vec::new(),
        spinner_idx: 0,
        transcript: Vec::new(),
        entry_render_cache: Vec::new(),
        streaming_text: String::new(),
        streaming_reasoning: String::new(),
        scroll_offset: 0,
        auto_follow: true,
        last_rendered_line_count: 0,
        composer: ComposerState::default(),
        slash_menu_selected: 0,
        slash_menu_dismissed: false,
        completion_hint: None,
        active_modal: None,
        pending_modals: VecDeque::new(),
        worker_tx,
        worker_rx,
        last_usage: None,
        last_reply_usage: None,
        session_usage: initial_session_usage,
        cached_plan_mode: initial_plan_mode,
        compacting: Arc::new(AtomicBool::new(false)),
        cached_subagents: initial_subagents,
        cached_todos: initial_todos,
        last_runtime_sync: Instant::now(),
        sidebar_visible: default_sidebar_visible,
        sidebar_user_dismissed: false,
        focused_task_id: None,
        should_exit: false,
        last_ctrl_c_while_running: None,
        editing_turn: None,
        interactive,
        mouse_capture_enabled: true,
        pending_mouse_capture: None,
        terminate_signal,
    };
    app.subagents
        .set_approval_callback(Some(app.build_approval_callback()));

    if !first_turn {
        if let Some(sess) = resumed_session {
            app.resume_session(&sess, launch.model.is_some(), explicit_cli_profile.is_some());
            if explicit_cli_profile.is_some() {
                let _ = persist_session_profile(&app.store, &sess.id, app.permission_profile);
            }
            if let Some(endpoint) = launch.endpoint {
                let mut resumed = app.route_snapshot();
                resumed.endpoint = endpoint;
                app.update_route(resumed);
            }
        } else {
            if explicit_cli_profile.is_some() {
                let _ = persist_session_profile(&app.store, &session_id, app.permission_profile);
            }
            app.push_system(format!(
                "{} {session_id}",
                app.locale.t("Resuming session", "正在恢复会话")
            ));
            app.load_session_preview(&session_id);
        }
    } else if launch.resume {
        app.push_system(app.locale.t(
            "No previous session found for this workspace; started a new session.",
            "当前工作区暂无可恢复的历史会话，已开启新会话。",
        ));
    } else if !interactive {
        let welcome = format!(
            "{} | model={} | permission={} | workspace={}",
            locale.t("Nola v2 Interactive TUI", "Nola v2 交互式终端"),
            route.model,
            permission_profile.as_canonical_str(),
            workspace.display()
        );
        app.push_system(welcome);
    }

    if interactive {
        run_interactive_loop(&mut app)?;
    } else {
        run_line_fallback_loop(&mut app)?;
    }

    app.ctx.pty.close_all();
    Ok(0)
}

fn run_interactive_loop(app: &mut TuiApp) -> Result<(), String> {
    let mut guard = InteractiveTerminalGuard::enter_with_mouse(app.mouse_capture_enabled)
        .map_err(|e| e.to_string())?;
    let mut last_tick = Instant::now();
    let mut dirty = true;
    let mut draft_text = app.composer.buffer.clone();
    let mut draft_owner = app.session_id.clone();
    let mut draft_changed_at = None;

    while !app.should_exit {
        if app.terminate_signal.load(Ordering::Acquire) {
            app.cancel.store(true, Ordering::SeqCst);
            app.should_exit = true;
            break;
        }
        if let Some(enabled) = app.pending_mouse_capture.take() {
            guard
                .set_mouse_capture(enabled)
                .map_err(|e| e.to_string())?;
        }
        if app.drain_worker_messages() {
            dirty = true;
        }

        // Slash commands may contain credentials and are never saved as a draft.
        let visible_draft = if let Some((_, _, draft)) = &app.editing_turn { draft.as_str() } else if app.composer.buffer.starts_with('/') {
            ""
        } else {
            &app.composer.buffer
        };
        if draft_owner != app.session_id {
            let restored_text = visible_draft.to_owned();
            if draft_changed_at.take().is_some() {
                app.save_composer_draft(&draft_owner, &draft_text);
            }
            draft_owner.clone_from(&app.session_id);
            draft_text = restored_text;
        } else if draft_text != visible_draft {
            draft_text = visible_draft.to_owned();
            draft_changed_at = Some(Instant::now());
        }
        if draft_changed_at
            .is_some_and(|at| draft_text.is_empty() || at.elapsed() >= Duration::from_millis(200))
        {
            if !app.first_turn || app.running {
                app.save_composer_draft(&draft_owner, &draft_text);
            }
            draft_changed_at = None;
        }
        let any_active = app.running || app.has_running_subagents();
        if any_active && last_tick.elapsed() >= Duration::from_millis(100) {
            app.spinner_idx = app.spinner_idx.wrapping_add(1);
            last_tick = Instant::now();
            dirty = true;
        }
        if any_active && app.last_runtime_sync.elapsed() >= Duration::from_millis(600) {
            app.refresh_cached_runtime_state();
            dirty = true;
        }

        if dirty {
            app.draw_screen().map_err(|e| e.to_string())?;
            dirty = false;
        }

        let poll_timeout = if any_active {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(50)
        };
        if event::poll(poll_timeout).unwrap_or(false) {
            match event::read() {
                Ok(Event::Key(key)) => {
                    app.handle_key_event(key);
                    dirty = true;
                }
                Ok(Event::Mouse(mouse)) => match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        match app.active_modal {
                            Some(ActiveModal::Picker(ref mut picker)) => picker.move_up(1),
                            _ => {
                                app.auto_follow = false;
                                app.scroll_offset = app.scroll_offset.saturating_add(3);
                            }
                        }
                        dirty = true;
                    }
                    MouseEventKind::ScrollDown => {
                        match app.active_modal {
                            Some(ActiveModal::Picker(ref mut picker)) => picker.move_down(1),
                            _ => {
                                app.scroll_offset = app.scroll_offset.saturating_sub(3);
                                if app.scroll_offset == 0 {
                                    app.auto_follow = true;
                                }
                            }
                        }
                        dirty = true;
                    }
                    _ => {}
                },
                Ok(Event::Paste(text)) => {
                    app.handle_paste(&text);
                    dirty = true;
                }
                Ok(Event::Resize(_, _)) => {
                    dirty = true;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    if draft_changed_at.is_some() && (!app.first_turn || app.running) {
        app.save_composer_draft(&draft_owner, &draft_text);
    }
    drop(guard);
    Ok(())
}

fn run_line_fallback_loop(app: &mut TuiApp) -> Result<(), String> {
    let stdin = io::stdin();
    let mut input = String::new();
    while !app.should_exit {
        if app.terminate_signal.load(Ordering::Acquire) {
            app.cancel.store(true, Ordering::SeqCst);
            app.should_exit = true;
            break;
        }
        print!("nola> ");
        let _ = io::stdout().flush();
        input.clear();
        let n = match stdin.read_line(&mut input) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                app.cancel.store(false, Ordering::Relaxed);
                println!();
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if n == 0 {
            break;
        }
        app.execute_input(&input);
    }
    Ok(())
}

// ============================================================================
// Helper Functions
// ============================================================================

fn print_entry_line_mode(entry: &TranscriptEntry, locale: TuiLocale) {
    match entry.kind {
        TranscriptKind::User => {}
        TranscriptKind::Assistant => {
            if !entry.title.is_empty() {
                println!("\n[{}] {}", entry.title, entry.body);
            } else {
                println!("{}", entry.body);
            }
        }
        TranscriptKind::Reasoning => {
            println!("{} {}", locale.t("[reasoning]", "[思考过程]"), entry.body);
        }
        TranscriptKind::Tool { .. } => {
            eprintln!("[{}] {}", entry.title, entry.body);
        }
        TranscriptKind::System => {
            println!("{}", entry.body);
        }
        TranscriptKind::Error => {
            eprintln!("error: {}", entry.body);
        }
    }
}

fn extract_git_stdout(res: &nola_types::ToolExecutionResult) -> String {
    let val = res.payload.to_model_value();
    if let Some(output) = val.get("output").and_then(|v| v.as_str()) {
        return output.to_owned();
    }
    if let Some(s) = val.get("stdout").and_then(|v| v.as_str()) {
        if !s.is_empty() {
            return s.to_string();
        }
    }
    if let Some(s) = val.get("stderr").and_then(|v| v.as_str()) {
        if !s.is_empty() {
            return s.to_string();
        }
    }
    if let Some(s) = val.get("message").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    res.payload.to_model_string()
}

fn apply_tui_model_override(cfg: &AppliedConfig, route: &mut ModelRouteConfig, arg: &str) {
    for conn in &cfg.llm.connections {
        for m in &conn.models {
            let full_id = format!("{}:{}", conn.id, m.id);
            if m.id == arg || full_id == arg {
                let mut next_cfg = cfg.clone();
                next_cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: conn.id.clone(),
                    model: m.id.clone(),
                });
                if let Ok(resolved) = resolve_model_route(&next_cfg) {
                    *route = resolved;
                    return;
                }
            }
        }
    }
    route.model = arg.to_string();
}

struct TempFileCleanupGuard(PathBuf);

impl Drop for TempFileCleanupGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn compose_prompt_in_editor(original: &str) -> Result<Option<String>, String> {
    let editor_cmd = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            ["vi", "nano"]
                .iter()
                .find(|bin| find_binary_on_path(bin).is_some())
                .map(|s| s.to_string())
        })
        .ok_or_else(|| {
            "no editor found: set $VISUAL or $EDITOR (or install vi/nano)".to_string()
        })?;

    let mut parts = editor_cmd.split_whitespace();
    let program = parts
        .next()
        .ok_or_else(|| "empty $VISUAL/$EDITOR command".to_string())?;
    let extra_args: Vec<&str> = parts.collect();

    let tmp_path = std::env::temp_dir().join(format!("nola-prompt-{}.txt", new_id()));
    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts.open(&tmp_path).map_err(|e| {
        format!(
            "failed to create temp prompt file '{}': {e}",
            tmp_path.display()
        )
    })?;
    let _cleanup_guard = TempFileCleanupGuard(tmp_path.clone());
    file.write_all(original.as_bytes()).map_err(|e| e.to_string())?;
    drop(file);

    let status = Command::new(program)
        .args(&extra_args)
        .arg(&tmp_path)
        .status()
        .map_err(|e| format!("failed to launch editor '{program}': {e}"))?;

    let content = fs::read_to_string(&tmp_path).map_err(|e| e.to_string())?;

    if !status.success() {
        return Err(format!("editor '{program}' exited with status {status}"));
    }

    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed == original.trim() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

pub(crate) fn prompt_question_line_mode(question: &str, options: &[String]) -> Option<String> {
    eprintln!("\n[Question] {question}");
    for (i, opt) in options.iter().enumerate() {
        eprintln!("  {}. {opt}", i + 1);
    }
    eprint!("Answer> ");
    let _ = io::stderr().flush();
    let mut ans = String::new();
    io::stdin().read_line(&mut ans).ok()?;
    let t = ans.trim();
    if t.is_empty() {
        None
    } else if let Ok(num) = t.parse::<usize>() {
        if num >= 1 && num <= options.len() {
            Some(options[num - 1].clone())
        } else {
            Some(t.to_string())
        }
    } else {
        Some(t.to_string())
    }
}

fn prompt_approval_line_mode(
    tool_name: &str,
    target_key: &str,
    summary: &str,
    reason: &str,
    locale: TuiLocale,
) -> ApprovalChoice {
    eprintln!(
        "\n┌─ {} ─────────────────────────",
        locale.t("Permission Approval", "权限审批")
    );
    eprintln!("│ {}:    {tool_name}", locale.t("Tool", "工具"));
    eprintln!("│ {}:  {target_key}", locale.t("Target", "目标"));
    eprintln!("│ {}: {summary}", locale.t("Summary", "摘要"));
    eprintln!("│ {}:  {reason}", locale.t("Reason", "原因"));
    eprint!(
        "└─ [1] {} / [2] {} / [3] {} / [n] {} / [5/s] {} > ",
        locale.t("Allow once", "允许一次"),
        locale.t("Allow in session", "本会话始终允许"),
        locale.t("Return", "返回"),
        locale.t("Deny", "拒绝"),
        locale.t("Allow all in session", "本会话全部自动放行"),
    );
    let _ = io::stderr().flush();

    if let Some(_raw_guard) = RawModeGuard::enter() {
        let choice = loop {
            match event::read() {
                Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => {
                    if k.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(
                            k.code,
                            KeyCode::Char('c')
                                | KeyCode::Char('C')
                                | KeyCode::Char('d')
                                | KeyCode::Char('D')
                        )
                    {
                        break ApprovalChoice::ReturnToInput;
                    }
                    if k.modifiers.is_empty() || k.modifiers == KeyModifiers::SHIFT {
                        match k.code {
                            KeyCode::Char('1') | KeyCode::Char('y') | KeyCode::Char('Y') => {
                                break ApprovalChoice::AllowOnce;
                            }
                            KeyCode::Char('2') | KeyCode::Char('a') | KeyCode::Char('A') => {
                                break ApprovalChoice::AllowForTargetInSession;
                            }
                            KeyCode::Char('3')
                            | KeyCode::Char('r')
                            | KeyCode::Char('R')
                            | KeyCode::Esc => {
                                break ApprovalChoice::ReturnToInput;
                            }
                            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Enter => {
                                break ApprovalChoice::Deny;
                            }
                            KeyCode::Char('5') | KeyCode::Char('s') | KeyCode::Char('S') => {
                                break ApprovalChoice::AllowAllInSession;
                            }
                            _ => {}
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => break ApprovalChoice::Deny,
            }
        };
        drop(_raw_guard);
        eprintln!();
        return choice;
    }

    let mut ans = String::new();
    if io::stdin().read_line(&mut ans).is_err() {
        return ApprovalChoice::Deny;
    }
    match ans.trim().to_ascii_lowercase().as_str() {
        "1" | "y" | "yes" => ApprovalChoice::AllowOnce,
        "2" | "a" | "session" => ApprovalChoice::AllowForTargetInSession,
        "always" | "allow_always" => ApprovalChoice::AllowAlways,
        "3" | "r" | "return" => ApprovalChoice::ReturnToInput,
        "5" | "s" | "all" => ApprovalChoice::AllowAllInSession,
        _ => ApprovalChoice::Deny,
    }
}

/// Build an interactive TTY line-mode `ApprovalCallback` for one-shot CLI invocations
/// (`nola "<prompt>"`) supporting Allow Once, Allow In Session (durable), Return/Cancel, and Deny.
pub(crate) fn build_line_mode_approval_callback(
    store: Store,
    session_id: String,
    workspace: PathBuf,
    cancel: Arc<AtomicBool>,
) -> ApprovalCallback {
    let grants: Arc<Mutex<BTreeSet<(String, String)>>> = Arc::new(Mutex::new(BTreeSet::new()));
    let prompt_lock: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    Arc::new(
        move |spec: &nola_types::ToolSpec, args: &Value, reason: &str| {
            if cancel.load(Ordering::SeqCst) {
                return false;
            }
            let approval_meta =
                nola_engine::classify_approval_metadata(&spec.schema.name, args, reason);
            let target_key = extract_target_key(&spec.schema.name, args);
            let grant_prefix = extract_session_grant_key(&spec.schema.name, args);
            let exact_key = (spec.schema.name.clone(), target_key.clone());
            let prefix_key = (spec.schema.name.clone(), grant_prefix.clone());
            if approval_meta.allow_session_grant {
                let guard = grants.lock().unwrap();
                if guard.contains(&exact_key) || guard.contains(&prefix_key) {
                    return true;
                }
            }
            // Serialize concurrent line-mode TTY prompts so parallel tool calls do not interleave
            // stdin/stderr, and re-check grants + session_meta after acquiring the lock!
            let _prompt_guard = prompt_lock.lock().unwrap();
            if cancel.load(Ordering::SeqCst) {
                return false;
            }
            if stored_permission_profile(&store, &session_id).ok().flatten()
                == Some(PermissionProfile::AllowAll)
            {
                return true;
            }
            if approval_meta.allow_session_grant {
                let guard = grants.lock().unwrap();
                if guard.contains(&exact_key) || guard.contains(&prefix_key) {
                    return true;
                }
            }
            let live_workspace = store
                .get_session(&session_id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(&s.workspace_root))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| workspace.clone());
            let display_target = format_approval_target(&spec.schema.name, args);
            let summary = format_permission_summary(&spec.schema.name, &display_target, args);
            match prompt_approval_line_mode(
                &spec.schema.name,
                &display_target,
                &summary,
                reason,
                TuiLocale::detect(),
            ) {
                ApprovalChoice::AllowOnce => true,
                ApprovalChoice::AllowForTargetInSession => {
                    if approval_meta.allow_session_grant {
                        {
                            let mut guard = grants.lock().unwrap();
                            guard.insert(exact_key);
                            guard.insert(prefix_key);
                        }
                        let _ = nola_engine::policy::persist_session_target_approval(
                            &store,
                            &session_id,
                            &live_workspace,
                            &spec.schema.name,
                            args,
                        );
                    }
                    true
                }
                ApprovalChoice::AllowAlways => {
                    if approval_meta.allow_session_grant {
                        {
                            let mut guard = grants.lock().unwrap();
                            guard.insert(exact_key);
                            guard.insert(prefix_key);
                        }
                        let active_profile =
                            crate::web_api::effective_conversation_permission_profile(
                                &store,
                                &session_id,
                            );
                        crate::web_api::persist_always_allow_rule_with_context(
                            &store,
                            &live_workspace,
                            &spec.schema.name,
                            args,
                            reason,
                            active_profile,
                        );
                        let _ = nola_engine::policy::persist_session_target_approval(
                            &store,
                            &session_id,
                            &live_workspace,
                            &spec.schema.name,
                            args,
                        );
                    }
                    true
                }
                ApprovalChoice::AllowAllInSession => {
                    persist_session_profile(&store, &session_id, PermissionProfile::AllowAll).is_ok()
                }
                ApprovalChoice::ReturnToInput => {
                    cancel.store(true, Ordering::SeqCst);
                    false
                }
                ApprovalChoice::Deny => false,
            }
        },
    )
}

/// Fast pure-Rust `.git` ancestor discovery (no blocking `git` subprocess on TUI cold start!).
/// Returns `(worktree_root, git_dir)` supporting both normal `.git/` dirs and worktree `.git` files.
fn find_git_metadata_dirs(workspace: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut dir = workspace.to_path_buf();
    loop {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some((dir, dot_git));
        }
        if dot_git.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&dot_git) {
                if let Some(rest) = raw
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("gitdir:"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let git_dir = Path::new(rest);
                    let resolved = if git_dir.is_absolute() {
                        git_dir.to_path_buf()
                    } else {
                        dir.join(git_dir)
                    };
                    return Some((dir, resolved));
                }
            }
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn detect_git_root(workspace: &Path) -> Option<PathBuf> {
    find_git_metadata_dirs(workspace).map(|(root, _)| root)
}

fn detect_git_branch(workspace: &Path) -> Option<String> {
    let (_, git_dir) = find_git_metadata_dirs(workspace)?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(ref_path) = trimmed.strip_prefix("ref:") {
        let r = ref_path.trim();
        let branch = r.strip_prefix("refs/heads/").unwrap_or(r);
        if branch.is_empty() || branch == "HEAD" {
            None
        } else {
            Some(branch.to_string())
        }
    } else {
        None
    }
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

fn accumulate_token_usage(dst: &mut TokenUsage, src: &TokenUsage) {
    dst.input_tokens = dst.input_tokens.saturating_add(src.input_tokens);
    dst.output_tokens = dst.output_tokens.saturating_add(src.output_tokens);
    dst.cache_read_tokens = dst.cache_read_tokens.saturating_add(src.cache_read_tokens);
    dst.cache_write_tokens = dst
        .cache_write_tokens
        .saturating_add(src.cache_write_tokens);
    dst.reasoning_tokens = dst.reasoning_tokens.saturating_add(src.reasoning_tokens);
    dst.usage_reported |= src.usage_reported
        || src.input_tokens > 0
        || src.output_tokens > 0
        || src.cache_read_tokens > 0;
}

fn compute_cache_hit_pct(usage: &TokenUsage, protocol: ModelProtocol) -> Option<f64> {
    if usage.input_tokens == 0 && usage.cache_read_tokens == 0 {
        return None;
    }
    let excludes_cache = matches!(protocol, ModelProtocol::AnthropicMessages)
        || usage.cache_read_tokens > usage.input_tokens;
    let denom = if excludes_cache {
        usage
            .input_tokens
            .saturating_add(usage.cache_read_tokens)
            .saturating_add(usage.cache_write_tokens)
    } else {
        usage.input_tokens
    };
    if denom == 0 {
        return None;
    }
    Some(((usage.cache_read_tokens as f64 / denom as f64) * 100.0).clamp(0.0, 100.0))
}

fn to_superscript_digits(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '-' => '⁻',
            '(' => '⁽',
            ')' => '⁾',
            other => other,
        })
        .collect()
}

fn format_footer_cache_rate(
    last_reply: Option<&TokenUsage>,
    session: &TokenUsage,
    protocol: ModelProtocol,
    locale: TuiLocale,
) -> (String, String) {
    let last_pct = last_reply.and_then(|u| compute_cache_hit_pct(u, protocol));
    let total_pct = compute_cache_hit_pct(session, protocol);
    let total_str = total_pct
        .map(|p| format!("{p:.0}%"))
        .unwrap_or_else(|| "--".to_string());
    let last_sup = last_pct
        .map(|p| to_superscript_digits(&format!("({p:.0})")))
        .unwrap_or_else(|| to_superscript_digits("(--)"));
    let label = locale.t("cache", "缓存");
    let plain = format!("{label} {total_str} {last_sup}");
    let tint = match total_pct {
        Some(p) if p >= 60.0 => "\x1b[38;5;78m",
        Some(p) if p >= 20.0 => "\x1b[38;5;110m",
        Some(_) => "\x1b[38;5;248m",
        None => "\x1b[38;5;242m",
    };
    let styled = format!(
        "\x1b[38;5;242m{label} \x1b[0m{tint}{total_str}\x1b[0m \x1b[2;38;5;244m{last_sup}\x1b[0m"
    );
    (plain, styled)
}

fn format_elapsed_ms(started_at_ms: i64, ended_at_ms: Option<i64>) -> String {
    let end = ended_at_ms.unwrap_or_else(now_ms);
    let secs = (end.saturating_sub(started_at_ms).max(0) as f64) / 1000.0;
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        let total = secs as u64;
        format!("{}m{:02}s", total / 60, total % 60)
    }
}

fn pad_ansi_to_width(s: &str, width: usize) -> String {
    let clipped = truncate_to_width(s, width);
    let w = str_display_width(&clipped);
    if w >= width {
        clipped
    } else {
        format!("{clipped}{}", " ".repeat(width - w))
    }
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

fn render_mission_control_sidebar(
    ctx: &MissionControlContext,
    width: usize,
    height: usize,
) -> Vec<String> {
    let inner_w = width.saturating_sub(3).max(18);
    let mut lines: Vec<String> = Vec::with_capacity(height);

    let active_subs: Vec<&SubagentTaskSnapshot> = ctx
        .tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Running)
        .collect();
    let focused_task = ctx
        .focused_task_id
        .as_deref()
        .and_then(|id| ctx.tasks.iter().find(|t| t.task_id == id))
        .or_else(|| active_subs.first().copied());
    let active_todo = ctx
        .todos
        .iter()
        .find(|t| {
            t.status.eq_ignore_ascii_case("in_progress") || t.status.eq_ignore_ascii_case("running")
        })
        .or_else(|| {
            ctx.todos
                .iter()
                .find(|t| t.status.eq_ignore_ascii_case("pending"))
        });

    lines.push(String::new());

    // 1. Current Focus (clean typographic section — zero inner box clutter)
    lines.push(format!(
        "  \x1b[38;5;242m{}\x1b[0m",
        ctx.locale.t("Focus", "当前专注")
    ));
    if let Some(task) = focused_task {
        let (dot, status_lbl) = match task.status {
            TaskStatus::Running => (
                format!("\x1b[38;5;110m{}\x1b[0m", ctx.spinner),
                ctx.locale.t("running", "运行中"),
            ),
            TaskStatus::Completed => (
                "\x1b[38;5;78m✓\x1b[0m".to_string(),
                ctx.locale.t("done", "完成"),
            ),
            TaskStatus::Failed => (
                "\x1b[38;5;203m✗\x1b[0m".to_string(),
                ctx.locale.t("failed", "失败"),
            ),
            TaskStatus::Stopped | TaskStatus::Interrupted => (
                "\x1b[38;5;215m■\x1b[0m".to_string(),
                ctx.locale.t("stopped", "已停止"),
            ),
        };
        let elapsed = format_elapsed_ms(task.started_at_ms, task.ended_at_ms);
        lines.push(format!(
            "  {dot} \x1b[1;38;5;255m@{}\x1b[0m \x1b[38;5;244m· {status_lbl} · {elapsed}\x1b[0m",
            truncate_to_width(&task.role, inner_w.saturating_sub(18).max(8))
        ));
        if let Some(ref tool) = task.active_tool {
            lines.push(format!(
                "    \x1b[38;5;110m{}\x1b[0m \x1b[38;5;242m· step {}\x1b[0m",
                truncate_to_width(tool, inner_w.saturating_sub(12).max(8)),
                task.steps
            ));
        } else if let Some(ref summary) = task.last_event_summary {
            lines.push(format!(
                "    \x1b[38;5;244m{}\x1b[0m",
                truncate_to_width(summary, inner_w.saturating_sub(4).max(10))
            ));
        }
        if let Some(ref br) = task.branch {
            lines.push(format!(
                "    \x1b[38;5;242m{}\x1b[0m",
                truncate_to_width(br, inner_w.saturating_sub(4).max(10))
            ));
        }
        let preview_src = task
            .error
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                task.output
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map(str::trim)
            })
            .or(task.prompt_summary.as_deref())
            .unwrap_or("");
        if !preview_src.is_empty() {
            let wrapped = wrap_ansi_line(
                &format!("\x1b[38;5;246m{preview_src}\x1b[0m"),
                inner_w.saturating_sub(4).max(12),
            );
            for l in wrapped.into_iter().take(2) {
                lines.push(format!("    {l}"));
            }
        }
    } else if let Some(todo) = active_todo {
        lines.push(format!(
            "  \x1b[38;5;110m▶\x1b[0m \x1b[1;38;5;255m{}\x1b[0m",
            ctx.locale.t("Plan step", "当前计划")
        ));
        let wrapped = wrap_ansi_line(
            &format!("\x1b[38;5;250m{}\x1b[0m", todo.title),
            inner_w.saturating_sub(4).max(12),
        );
        for l in wrapped.into_iter().take(2) {
            lines.push(format!("    {l}"));
        }
    } else {
        let dot = if ctx.main_running {
            let elapsed = ctx
                .main_elapsed_secs
                .map(|s| format!(" · {s:.1}s"))
                .unwrap_or_default();
            format!(
                "\x1b[38;5;110m{}\x1b[0m \x1b[1;38;5;255m{}\x1b[0m\x1b[38;5;244m{elapsed}\x1b[0m",
                ctx.spinner,
                ctx.locale.t("Main Session", "主会话执行中")
            )
        } else {
            format!(
                "\x1b[38;5;78m●\x1b[0m \x1b[1;38;5;255m{}\x1b[0m \x1b[38;5;244m· {}\x1b[0m",
                ctx.locale.t("Main Session", "主会话"),
                ctx.locale.t("ready", "就绪")
            )
        };
        lines.push(format!("  {dot}"));
        if let Some(ref tool) = ctx.main_active_tool {
            lines.push(format!(
                "    \x1b[38;5;110m{}\x1b[0m",
                truncate_to_width(tool, inner_w.saturating_sub(4).max(10))
            ));
        } else {
            let persona = ctx
                .active_expert_role
                .as_deref()
                .map(|r| format!("@{r} · "))
                .unwrap_or_default();
            lines.push(format!(
                "    \x1b[38;5;242m{persona}{}\x1b[0m",
                truncate_to_width(&ctx.main_model, inner_w.saturating_sub(4).max(10))
            ));
        }
    }

    // 2. Main Session ↔ Subagent Delegation Tree
    lines.push(String::new());
    let agents_header = if !active_subs.is_empty() {
        format!(
            "  \x1b[38;5;242m{}\x1b[0m  \x1b[38;5;110m{} {}\x1b[0m",
            ctx.locale.t("Agents", "委派关系"),
            active_subs.len(),
            ctx.locale.t("active", "运行中")
        )
    } else {
        format!(
            "  \x1b[38;5;242m{}\x1b[0m",
            ctx.locale.t("Agents", "委派关系")
        )
    };
    lines.push(agents_header);

    let main_focused = ctx.focused_task_id.is_none();
    let main_state = if !active_subs.is_empty() {
        format!(
            "\x1b[38;5;110m{}\x1b[0m",
            ctx.locale.t("coordinating", "协调中")
        )
    } else if ctx.main_running {
        format!("\x1b[38;5;110m{}\x1b[0m", ctx.locale.t("running", "运行中"))
    } else {
        format!("\x1b[38;5;242m{}\x1b[0m", ctx.locale.t("ready", "就绪"))
    };
    let main_dot = if main_focused {
        "\x1b[38;5;110m●\x1b[0m"
    } else {
        "\x1b[38;5;244m●\x1b[0m"
    };
    let main_name_style = if main_focused {
        "\x1b[1;38;5;255m"
    } else {
        "\x1b[38;5;250m"
    };
    lines.push(format!(
        "  {main_dot} {main_name_style}{}\x1b[0m \x1b[38;5;240m·\x1b[0m {main_state}",
        ctx.locale.t("Main · Nola", "主会话 · Nola")
    ));

    if ctx.tasks.is_empty() {
        lines.push(format!(
            "    \x1b[38;5;238m└─\x1b[0m \x1b[38;5;242m{}\x1b[0m",
            ctx.locale.t("None yet", "暂无委派")
        ));
    } else {
        let task_ids: BTreeSet<&str> = ctx.tasks.iter().map(|t| t.task_id.as_str()).collect();
        let roots: Vec<&SubagentTaskSnapshot> = ctx
            .tasks
            .iter()
            .filter(|t| {
                t.parent_task_id
                    .as_deref()
                    .map(|pid| !task_ids.contains(pid))
                    .unwrap_or(true)
            })
            .collect();

        fn append_branch(
            lines: &mut Vec<String>,
            ctx: &MissionControlContext,
            task: &SubagentTaskSnapshot,
            prefix: &str,
            is_last: bool,
            inner_w: usize,
            depth: usize,
        ) {
            let connector = if is_last { "└─" } else { "├─" };
            let child_prefix = format!("{prefix}{}", if is_last { "   " } else { "│  " });
            let is_focused = ctx.focused_task_id.as_deref() == Some(task.task_id.as_str());
            let (glyph, color) = match task.status {
                TaskStatus::Running => (ctx.spinner, "\x1b[38;5;110m"),
                TaskStatus::Completed => ("✓", "\x1b[38;5;78m"),
                TaskStatus::Failed => ("✗", "\x1b[38;5;203m"),
                TaskStatus::Stopped | TaskStatus::Interrupted => ("■", "\x1b[38;5;215m"),
            };
            let elapsed = format_elapsed_ms(task.started_at_ms, task.ended_at_ms);
            let meta = format!("{elapsed}");
            let role_budget = inner_w
                .saturating_sub(str_display_width(prefix) + str_display_width(&meta) + 8)
                .max(6);
            let role_txt = truncate_to_width(&task.role, role_budget);
            let name_style = if is_focused {
                "\x1b[1;38;5;255m"
            } else {
                "\x1b[38;5;250m"
            };
            lines.push(format!(
                "  {prefix}\x1b[38;5;238m{connector}\x1b[0m {color}{glyph}\x1b[0m {name_style}@{role_txt}\x1b[0m \x1b[38;5;242m{meta}\x1b[0m"
            ));

            if let Some(sub_info) = task
                .active_tool
                .as_deref()
                .map(|t| format!("{t} · step {}", task.steps))
                .or_else(|| task.last_event_summary.clone())
                .or_else(|| task.prompt_summary.clone())
            {
                let sub_budget = inner_w
                    .saturating_sub(str_display_width(&child_prefix) + 4)
                    .max(8);
                lines.push(format!(
                    "  \x1b[38;5;238m{child_prefix}\x1b[0m\x1b[38;5;242m{}\x1b[0m",
                    truncate_to_width(&sub_info, sub_budget)
                ));
            }

            if depth < 3 {
                let children: Vec<&SubagentTaskSnapshot> = ctx
                    .tasks
                    .iter()
                    .filter(|c| c.parent_task_id.as_deref() == Some(task.task_id.as_str()))
                    .collect();
                let child_count = children.len();
                for (cidx, child) in children.into_iter().enumerate() {
                    append_branch(
                        lines,
                        ctx,
                        child,
                        &child_prefix,
                        cidx + 1 == child_count,
                        inner_w,
                        depth + 1,
                    );
                }
            }
        }

        let root_count = roots.len();
        for (idx, root) in roots.into_iter().enumerate() {
            append_branch(
                &mut lines,
                ctx,
                root,
                " ",
                idx + 1 == root_count,
                inner_w,
                0,
            );
        }
    }

    // 3. Compact Plan / Todo progress (only when todos exist)
    if !ctx.todos.is_empty() && lines.len() + 4 < height {
        lines.push(String::new());
        let done = ctx
            .todos
            .iter()
            .filter(|t| {
                t.status.eq_ignore_ascii_case("completed") || t.status.eq_ignore_ascii_case("done")
            })
            .count();
        let total = ctx.todos.len();
        lines.push(format!(
            "  \x1b[38;5;242m{}  {done}/{total}\x1b[0m",
            ctx.locale.t("Plan", "计划")
        ));
        let remaining_rows = height.saturating_sub(lines.len() + 2);
        for todo in ctx.todos.iter().take(remaining_rows.min(4)) {
            let glyph = match todo.status.to_ascii_lowercase().as_str() {
                "completed" | "done" => "\x1b[38;5;78m✓\x1b[0m",
                "in_progress" | "running" => "\x1b[38;5;110m▶\x1b[0m",
                _ => "\x1b[38;5;242m○\x1b[0m",
            };
            lines.push(format!(
                "  {glyph} \x1b[38;5;248m{}\x1b[0m",
                truncate_to_width(&todo.title, inner_w.saturating_sub(4).max(8))
            ));
        }
    }

    // Pin understated key legend at the bottom row of the sidebar
    if height >= 4 {
        let legend = if inner_w >= 30 {
            ctx.locale.t(
                "^J/^P focus · ^X stop · ^B close",
                "^J/^P 切换 · ^X 停止 · ^B 收起",
            )
        } else {
            ctx.locale
                .t("^J/^P · ^X stop · ^B", "^J/^P · ^X 停 · ^B 关")
        };
        let footer = format!(
            "  \x1b[38;5;240m{}\x1b[0m",
            truncate_to_width(legend, inner_w)
        );
        lines.truncate(height.saturating_sub(1));
        while lines.len() + 1 < height {
            lines.push(String::new());
        }
        lines.push(footer);
    } else {
        while lines.len() < height {
            lines.push(String::new());
        }
        lines.truncate(height);
    }
    lines
}

/// Word-aware wrap for plain modal text: breaks at spaces when possible and only hard-splits
/// tokens that are wider than the available width.
fn wrap_modal_words(line: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut cur_w = 0usize;
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        let ww = str_display_width(word);
        if ww > width {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
                cur_w = 0;
            }
            let mut pieces = wrap_ansi_line(word, width);
            if let Some(last) = pieces.pop() {
                out.extend(pieces);
                cur_w = str_display_width(&last);
                current = last;
            }
            continue;
        }
        let needed = if current.is_empty() {
            ww
        } else {
            cur_w + 1 + ww
        };
        if needed > width {
            out.push(std::mem::take(&mut current));
            current.push_str(word);
            cur_w = ww;
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
            cur_w = needed;
        }
    }
    if !current.is_empty() || out.is_empty() {
        out.push(current);
    }
    out
}

/// Wrap a paragraph for modal display with a bounded maximum number of lines (ellipsis if clipped).
fn wrap_modal_paragraph(text: &str, max_width: usize, max_lines: usize) -> Vec<String> {
    let width = max_width.max(12);
    let cap = max_lines.max(1);
    let normalized =
        sanitize_display_text(&text.replace("\r\n", "\n").replace('\r', "\n")).into_owned();
    let mut wrapped = Vec::new();
    for raw_line in normalized.split('\n') {
        if raw_line.is_empty() {
            wrapped.push(String::new());
        } else {
            wrapped.extend(wrap_modal_words(raw_line, width));
        }
    }
    if wrapped.is_empty() {
        wrapped.push(String::new());
    }
    if wrapped.len() > cap {
        wrapped.truncate(cap);
        if let Some(last) = wrapped.last_mut() {
            let trimmed = truncate_to_width(last, width.saturating_sub(1));
            *last = format!("{trimmed}…");
        }
    }
    wrapped
}

/// Format a `Label:  <value>` modal field with multi-line wrapping and hanging indentation.
fn wrap_modal_labeled_field(
    label: &str,
    value: &str,
    inner_w: usize,
    max_lines: usize,
    bold_value: bool,
) -> Vec<String> {
    let prefix_plain = format!("{label}:  ");
    let label_w = str_display_width(&prefix_plain);
    let val_w = inner_w.saturating_sub(label_w).max(12);
    let wrapped = wrap_modal_paragraph(value, val_w, max_lines);
    let indent = " ".repeat(label_w);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            let styled_val = if bold_value {
                format!("\x1b[1m{line}\x1b[0m")
            } else {
                line
            };
            if idx == 0 {
                format!("\x1b[2m{label}:\x1b[0m  {styled_val}")
            } else {
                format!("{indent}{styled_val}")
            }
        })
        .collect()
}

fn clip_restore_body(text: &str) -> String {
    const MAX_RESTORE_CHARS: usize = 12_000;
    if text.chars().count() > MAX_RESTORE_CHARS {
        let clipped: String = text.chars().take(MAX_RESTORE_CHARS).collect();
        format!("{clipped}\n…")
    } else {
        text.to_string()
    }
}

fn summarize_restored_tool_payload(payload: &ToolModelPayload) -> String {
    let raw = match payload {
        ToolModelPayload::Structured { ui_summary, .. } if !ui_summary.trim().is_empty() => {
            ui_summary.as_str()
        }
        ToolModelPayload::Structured { model_data, .. } => {
            return truncate_with_ellipsis(&model_data.to_string().replace('\n', " "), 160);
        }
        ToolModelPayload::Text(s) => s.as_str(),
    };
    let first_non_empty = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    truncate_with_ellipsis(first_non_empty, 160)
}

/// Reconstruct a resumed session's TUI transcript from `session_state:{sid}` (`history`),
/// preserving User, Reasoning, Tool, and Assistant entries (plus any trailing `turn_failed`
/// event). Falls back to event-log reconstruction (including `tool_finished` & `turn_failed`)
/// only when `session_state:{sid}` is absent or has empty history.
fn reconstruct_session_transcript(
    store: &Store,
    sid: &str,
    model_label: &str,
    tail_events: &[nola_types::SessionEvent],
) -> Vec<TranscriptEntry> {
    const MAX_RESTORED_ENTRIES: usize = 120;

    let mut entries: Vec<TranscriptEntry> = Vec::new();
    let state_history = store
        .get_kv(&format!("session_state:{sid}"))
        .ok()
        .flatten()
        .and_then(|val| val.get("history").cloned())
        .and_then(|h| serde_json::from_value::<Vec<HistoryMessage>>(h).ok())
        .unwrap_or_default();

    if !state_history.is_empty() {
        let mut arg_previews = HashMap::new();
        for msg in &state_history {
            match msg {
                HistoryMessage::User { content, media } => {
                    let body = if !content.trim().is_empty() {
                        clip_restore_body(content)
                    } else if !media.is_empty() {
                        format!("[{} attachment(s)]", media.len())
                    } else {
                        continue;
                    };
                    entries.push(TranscriptEntry {
                        kind: TranscriptKind::User,
                        title: "you".to_string(),
                        body,
                    });
                }
                HistoryMessage::Assistant {
                    content,
                    reasoning,
                    tool_calls,
                    ..
                } => {
                    if let Some(r) = reasoning.as_deref().filter(|s| !s.trim().is_empty()) {
                        entries.push(TranscriptEntry {
                            kind: TranscriptKind::Reasoning,
                            title: "reasoning".to_string(),
                            body: clip_restore_body(r),
                        });
                    }
                    for tc in tool_calls {
                        let preview = summarize_tool_args(&tc.name, &tc.arguments);
                        let arguments = clip_restore_body(&PrivacyRedactor::redact_text(&tc.arguments.to_string()));
                        arg_previews.insert(tc.call_id.clone(), (preview, Some(arguments)));
                    }
                    if !content.trim().is_empty() {
                        entries.push(TranscriptEntry {
                            kind: TranscriptKind::Assistant,
                            title: model_label.to_string(),
                            body: clip_restore_body(content),
                        });
                    }
                }
                HistoryMessage::Tool {
                    call_id,
                    tool_name,
                    payload,
                    is_error,
                    ..
                } => {
                    let (arg_preview, arguments) = arg_previews.remove(call_id).unwrap_or_default();
                    let summary = if tool_name == "computer" && (*is_error || payload.ui_summary().starts_with('⚠')) {
                        truncate_with_ellipsis(payload.ui_summary(), 800)
                    } else {
                        summarize_restored_tool_payload(payload)
                    };
                    let body = if arg_preview.is_empty() {
                        summary
                    } else if summary.is_empty() {
                        arg_preview
                    } else if *is_error {
                        format!("{arg_preview} — {summary}")
                    } else {
                        format!("{arg_preview} · {summary}")
                    };
                    entries.push(TranscriptEntry {
                        kind: TranscriptKind::Tool {
                            is_error: *is_error,
                            arguments,
                        },
                        title: tool_name.clone(),
                        body,
                    });
                }
            }
        }

        // Preserve any trailing `turn_failed` that occurred after the last completed turn.
        if let Some(last_err_ev) = tail_events.iter().rev().find(|ev| {
            matches!(
                ev.kind.as_str(),
                "turn_failed" | "turn_completed" | "chat_assistant"
            )
        }) {
            if last_err_ev.kind == "turn_failed" {
                let err_text = last_err_ev.payload["error"]
                    .as_str()
                    .or_else(|| last_err_ev.payload["message"].as_str())
                    .unwrap_or("")
                    .trim();
                if !err_text.is_empty() {
                    entries.push(TranscriptEntry {
                        kind: TranscriptKind::Error,
                        title: "ERR".to_string(),
                        body: clip_restore_body(err_text),
                    });
                }
            }
        }
    } else {
        // Fallback when `session_state:{sid}` is absent: reconstruct from event log,
        // including user messages, assistant replies, reasoning, tool_finished, and turn_failed.
        let mut last_assistant_text: Option<String> = None;
        for ev in tail_events {
            match ev.kind.as_str() {
                "chat_user" | "user_message" => {
                    last_assistant_text = None;
                    if let Some(text) = ev.payload["content"]
                        .as_str()
                        .or_else(|| ev.payload["text"].as_str())
                        .filter(|t| !t.trim().is_empty())
                    {
                        entries.push(TranscriptEntry {
                            kind: TranscriptKind::User,
                            title: "you".to_string(),
                            body: clip_restore_body(text),
                        });
                    }
                }
                "tool_finished" => {
                    let name = ev.payload["name"].as_str().unwrap_or("tool");
                    let is_error = ev.payload["is_error"].as_bool().unwrap_or(false);
                    let summary = ev.payload["summary"].as_str().unwrap_or("");
                    entries.push(TranscriptEntry {
                        kind: TranscriptKind::Tool { is_error, arguments: None },
                        title: name.to_string(),
                        body: clip_restore_body(summary),
                    });
                }
                "chat_assistant" => {
                    if let Some(r) = ev.payload["reasoning"]
                        .as_str()
                        .filter(|t| !t.trim().is_empty())
                    {
                        entries.push(TranscriptEntry {
                            kind: TranscriptKind::Reasoning,
                            title: "reasoning".to_string(),
                            body: clip_restore_body(r),
                        });
                    }
                    if let Some(text) = ev.payload["content"]
                        .as_str()
                        .filter(|t| !t.trim().is_empty())
                    {
                        if last_assistant_text.as_deref() != Some(text) {
                            entries.push(TranscriptEntry {
                                kind: TranscriptKind::Assistant,
                                title: model_label.to_string(),
                                body: clip_restore_body(text),
                            });
                            last_assistant_text = Some(text.to_string());
                        }
                    }
                }
                "turn_completed" => {
                    if let Some(text) = ev.payload["final_text"]
                        .as_str()
                        .filter(|t| !t.trim().is_empty())
                    {
                        if last_assistant_text.as_deref() != Some(text) {
                            entries.push(TranscriptEntry {
                                kind: TranscriptKind::Assistant,
                                title: model_label.to_string(),
                                body: clip_restore_body(text),
                            });
                            last_assistant_text = Some(text.to_string());
                        }
                    }
                }
                "turn_failed" => {
                    if let Some(err_text) = ev.payload["error"]
                        .as_str()
                        .or_else(|| ev.payload["message"].as_str())
                        .filter(|t| !t.trim().is_empty())
                    {
                        entries.push(TranscriptEntry {
                            kind: TranscriptKind::Error,
                            title: "ERR".to_string(),
                            body: clip_restore_body(err_text),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    if entries.len() > MAX_RESTORED_ENTRIES {
        let drop_n = entries.len() - MAX_RESTORED_ENTRIES;
        entries.drain(0..drop_n);
    }
    entries
}

pub(crate) fn detect_git_root_for_resume(workspace: &Path) -> Option<PathBuf> {
    detect_git_root(workspace)
}

/// Count persisted user/assistant/tool messages in a session so `--resume` and `/resume`
/// can prefer real non-empty conversations over 0-message "New Conversation" shells.
pub(crate) fn session_message_count(store: &Store, sid: &str) -> usize {
    if let Ok(Some(val)) = store.get_kv(&format!("session_state:{sid}")) {
        if let Some(arr) = val.get("history").and_then(Value::as_array) {
            if !arr.is_empty() {
                return arr.len();
            }
        }
    }
    store
        .read_event_range(sid, 1, 200)
        .map(|events| {
            events
                .iter()
                .filter(|ev| {
                    matches!(
                        ev.kind.as_str(),
                        "chat_user" | "user_message" | "chat_assistant" | "turn_completed"
                    )
                })
                .count()
        })
        .unwrap_or(0)
}

/// Strictly select the most recent session belonging to `workspace` (exact canonical match)
/// or strictly inside the current `git_root` (`sp_canon.starts_with(rc)`), strongly preferring
/// sessions that actually contain conversation history over empty 0-message shells.
/// Never matches ancestor directories (such as `$HOME`) and never silently falls back
/// to an unrelated project's session.
pub(crate) fn pick_best_resume_session(
    store: &Store,
    workspace: &Path,
    git_root: Option<&Path>,
) -> Option<Session> {
    let list = store.list_root_sessions(200).ok()?;
    if list.is_empty() {
        return None;
    }
    let ws_canon = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let root_canon = git_root.map(|r| fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf()));

    let matches_exact = |s: &&Session| -> bool {
        if s.workspace_root.trim().is_empty() {
            return false;
        }
        let sp = PathBuf::from(&s.workspace_root);
        let sp_canon = fs::canonicalize(&sp).unwrap_or(sp);
        sp_canon == ws_canon
    };

    let matches_repo = |s: &&Session| -> bool {
        let Some(rc) = root_canon.as_ref() else {
            return false;
        };
        if s.workspace_root.trim().is_empty() {
            return false;
        }
        let sp = PathBuf::from(&s.workspace_root);
        let sp_canon = fs::canonicalize(&sp).unwrap_or(sp);
        sp_canon.starts_with(rc)
    };

    // 1. Prefer the latest NON-EMPTY session matching the exact canonical workspace.
    if let Some(exact_non_empty) = list
        .iter()
        .find(|s| matches_exact(s) && session_message_count(store, &s.id) > 0)
    {
        return Some(exact_non_empty.clone());
    }

    // 2. Next prefer the latest NON-EMPTY session strictly within the current git repository root.
    if let Some(repo_non_empty) = list
        .iter()
        .find(|s| matches_repo(s) && session_message_count(store, &s.id) > 0)
    {
        return Some(repo_non_empty.clone());
    }

    // 3. Fallback: latest session matching exact workspace (even if empty).
    if let Some(exact) = list.iter().find(matches_exact) {
        return Some(exact.clone());
    }

    // 4. Fallback: latest session strictly within current git repo root (even if empty).
    if let Some(in_repo) = list.iter().find(matches_repo) {
        return Some(in_repo.clone());
    }

    None
}

/// Strip a harmless leading `cd <dir> && ` prefix for inspection/grant-key normalization.
fn strip_leading_cd_prefix(cmd: &str) -> &str {
    let trimmed = cmd.trim();
    if let Some(after_cd) = trimmed.strip_prefix("cd ") {
        if let Some(idx) = after_cd.find("&&") {
            let dir_part = after_cd[..idx].trim();
            if !dir_part.is_empty()
                && !dir_part.starts_with('-')
                && !dir_part.contains(|c: char| {
                    matches!(
                        c,
                        ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`' | '$' | '\n' | '\r' | '\0'
                    )
                })
            {
                return after_cd[idx + 2..].trim();
            }
        }
    }
    trimmed
}

fn summarize_tool_args(tool_name: &str, args: &Value) -> String {
    let raw = match tool_name {
        "bash" | "pty_exec" => args
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        "git" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let path = args
                .get("path")
                .or_else(|| args.get("target"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if path.is_empty() {
                action.to_string()
            } else {
                format!("{action} {path}")
            }
        }
        "read_file" | "write_file" | "edit_file" | "delete_file" | "list_dir" => args
            .get("path")
            .or_else(|| args.get("file_path"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "grep" | "glob" | "web_search" => args
            .get("pattern")
            .or_else(|| args.get("query"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "web_fetch" => args
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "spawn_agent" | "delegate_expert" => {
            let role = args
                .get("expert")
                .or_else(|| args.get("role"))
                .and_then(|v| v.as_str())
                .unwrap_or("subagent");
            let task = args
                .get("prompt")
                .or_else(|| args.get("task"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if task.is_empty() {
                format!("@{role}")
            } else {
                format!("@{role}: {task}")
            }
        }
        "task_control" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let tid = args.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
            if tid.is_empty() {
                action.to_string()
            } else {
                format!("{action} {tid}")
            }
        }
        "list_experts" => "saved experts".to_string(),
        "todo_write" => {
            let count = args
                .get("todos")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            format!("{count} todo(s)")
        }
        _ => String::new(),
    };
    let redacted = PrivacyRedactor::redact_text(&raw);
    let single_line: String = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_to_width(&single_line, 64)
}

fn format_approval_target(tool_name: &str, args: &Value) -> String {
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let normalized: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
            let redacted = PrivacyRedactor::redact_text(&normalized);
            return truncate_to_width(&redacted, 120);
        }
    }
    extract_target_key(tool_name, args)
}

fn extract_session_grant_key(tool_name: &str, args: &Value) -> String {
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args
            .get("command")
            .and_then(|v| v.as_str())
            .map(strip_leading_cd_prefix)
            .filter(|s| !s.is_empty())
        {
            // Never widen commands containing chaining, redirections, substitutions, or newlines
            // into a prefix grant (e.g. `cargo test && rm -rf /` or `git status | sh`).
            let has_shell_metachars = cmd.contains("&&")
                || cmd.contains("||")
                || cmd.contains("$(")
                || cmd.contains("${")
                || cmd.contains(|c: char| {
                    matches!(
                        c,
                        ';' | '|' | '>' | '<' | '`' | '&' | '\n' | '\r' | '\0'
                    )
                });
            if !has_shell_metachars {
                let tokens: Vec<&str> = cmd.split_whitespace().collect();
                // Only widen structured, non-interpreter dev subcommands (never rm/sh/bash/python/node/etc.).
                if tokens.len() >= 2
                    && matches!(tokens[0], "git" | "cargo" | "npm" | "npx" | "pytest")
                    && !tokens[1].starts_with('-')
                {
                    return format!("prefix:{} {}", tokens[0], tokens[1]);
                }
            }
        }
    }
    extract_target_key(tool_name, args)
}

fn extract_target_key(tool_name: &str, args: &Value) -> String {
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let normalized: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
            let hash = sha256_hex(normalized.as_bytes());
            let short_hash = &hash[..16];
            let redacted = PrivacyRedactor::redact_text(&normalized);
            let preview: String = redacted.chars().take(80).collect();
            return format!("{preview} [sha256:{short_hash}]");
        }
    }
    for key in [
        "path",
        "file_path",
        "target_path",
        "destination",
        "url",
        "endpoint",
        "server_id",
        "repo",
    ] {
        if let Some(val) = args
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return PrivacyRedactor::redact_text(val)
                .chars()
                .take(120)
                .collect();
        }
    }
    if let Some(cmd) = args
        .get("command")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let normalized: String = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
        let hash = sha256_hex(normalized.as_bytes());
        let short_hash = &hash[..16];
        let redacted = PrivacyRedactor::redact_text(&normalized);
        let preview: String = redacted.chars().take(80).collect();
        return format!("{preview} [sha256:{short_hash}]");
    }
    tool_name.to_string()
}

fn format_permission_summary(tool_name: &str, target_key: &str, args: &Value) -> String {
    let raw = match tool_name {
        "bash" | "pty_exec" => format!("Run shell command: {target_key}"),
        "write_file" | "edit_file" | "apply_patch" | "delete_file" | "move_file" => {
            format!("Modify workspace file: {target_key}")
        }
        "web_fetch" | "web_search" => format!("Network request to: {target_key}"),
        _ => {
            let preview: String = serde_json::to_string(args)
                .unwrap_or_default()
                .chars()
                .take(140)
                .collect();
            format!("{tool_name} on {target_key} ({preview})")
        }
    };
    PrivacyRedactor::redact_text(&raw)
}

fn print_context_usage_footer(
    route: &ModelRouteConfig,
    latest_usage: &TokenUsage,
    locale: TuiLocale,
) {
    let line = locale.format_context_usage_line(route, latest_usage);
    let mut out = io::stdout().lock();
    let _ = out.queue(SetAttribute(Attribute::Dim));
    let _ = write!(out, "{line}");
    let _ = out.queue(SetAttribute(Attribute::NormalIntensity));
    let _ = out.flush();
}

fn format_redacted_tui_config(
    cfg: &AppliedConfig,
    route: &ModelRouteConfig,
    profile: PermissionProfile,
    workspace: &Path,
    db_path: &Path,
) -> String {
    let connections: Vec<Value> = cfg
        .llm
        .connections
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "endpoint": c.endpoint,
                "protocol": c.protocol,
                "has_api_key": connection_has_api_key(c),
                "models": c.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>()
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "workspace": workspace.display().to_string(),
        "db_path": db_path.display().to_string(),
        "permission_profile": profile.as_canonical_str(),
        "active_route": {
            "connection_id": route.connection_id,
            "model": route.model,
            "protocol": route.protocol.as_str(),
            "endpoint": route.endpoint,
            "context_window": route.context_window,
            "reasoning_effort": route.reasoning_effort,
            "has_api_key": !route.api_key.is_empty()
        },
        "network_policy": cfg.network_policy,
        "max_iterations": cfg.max_iterations,
        "connections": connections
    }))
    .unwrap_or_else(|_| "{}".into())
}

/// Convert a `compact_session_now` result into a `(is_error, text)` transcript notice.
fn compact_outcome_notice(res: Result<Value, String>, locale: TuiLocale) -> (bool, String) {
    match res {
        Ok(val) => {
            let before = val["before_messages"].as_u64().unwrap_or(0);
            let after = val["after_messages"].as_u64().unwrap_or(0);
            let summary = val["summary"].as_str().unwrap_or("");
            (
                false,
                locale.format_compacted_session(before, after, summary),
            )
        }
        Err(e) => (
            true,
            format!("{}: {e}", locale.t("compact error", "压缩上下文失败")),
        ),
    }
}

fn stored_permission_profile(store: &Store, sid: &str) -> Result<Option<PermissionProfile>, String> {
    let meta = store.get_kv(&crate::web_api::session_meta_key(sid)).map_err(|e| e.to_string())?;
    meta.as_ref().and_then(|v| v.get("permissionProfile").or_else(|| v.get("permission_profile")))
        .map(|value| PermissionProfile::parse_strict(value.as_str().unwrap_or_default()).map_err(|e| e.to_string())).transpose()
}

fn persist_session_profile(store: &Store, session_id: &str, profile: PermissionProfile) -> Result<(), String> {
    crate::runtime_state::patch_conversation_control_state(store, &crate::shared_conversation_runtime(),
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
