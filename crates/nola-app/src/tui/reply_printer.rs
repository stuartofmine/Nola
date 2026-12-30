// SPDX-License-Identifier: AGPL-3.0-only
//! Prints a reply below the shell prompt while it arrives.
//!
//! A terminal gets formatted text. The block that is still being written is
//! drawn again in place and finished blocks scroll away as usual. The steps
//! between the texts are rows on the error stream. A pipe or file gets the
//! finished reply from the caller, so it never holds text of a failed attempt.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::i18n::TuiLocale;
use super::markdown::LiveMarkdown;
use super::{finished_tool_body, finished_tool_row, strip_untrusted_terminal_escapes, summarize_file_change_badge, summarize_tool_args, theme, truncate_to_width, wrap_tool_row};
use nola_engine::ToolCallStatus;

const FRAME: Duration = Duration::from_millis(33);

fn plain_terminal() -> bool {
    std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) || std::env::var("TERM").is_ok_and(|t| t == "dumb")
}

pub(super) fn terminal_size() -> (usize, usize) {
    let (columns, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    (usize::from(columns).clamp(24, 120), usize::from(rows).max(6))
}

/// Takes the unfinished line of a running step away.
pub(super) fn clear_line() {
    if !plain_terminal() { eprint!("\r\x1b[K"); }
}

/// A styled line as the terminal behind the error stream can show it.
pub(crate) fn for_stderr(line: &str) -> String {
    if plain_terminal() || !io::stderr().is_terminal() {
        regex::Regex::new("\x1b\\[[0-9;]*m").expect("valid pattern").replace_all(line, "").into_owned()
    } else if theme::has_light_background() { theme::for_light_background(line).into_owned() } else { line.to_owned() }
}

pub(crate) struct ReplyPrinter {
    /// Columns and rows of a terminal that shows formatted text.
    size: Option<(usize, usize)>,
    /// A terminal without colors shows the text of the model as it is.
    plain: bool,
    light: bool,
    text: String,
    live: LiveMarkdown,
    /// Finished lines that are printed.
    printed: usize,
    /// Lines on screen that are drawn again.
    open: usize,
    drawn: Instant,
}

impl ReplyPrinter {
    pub(crate) fn new() -> Self {
        let (terminal, plain) = (io::stdout().is_terminal(), plain_terminal());
        let size = (terminal && !plain).then(terminal_size);
        Self {
            size, plain: terminal && plain, light: size.is_some() && theme::has_light_background(), text: String::new(), live: LiveMarkdown::default(),
            printed: 0, open: 0, drawn: Instant::now(),
        }
    }

    pub(crate) fn is_formatted(&self) -> bool { self.size.is_some() }

    /// The reply is shown while it arrives. A pipe or file needs the finished text.
    pub(crate) fn shows_reply(&self) -> bool { self.plain || self.size.is_some() }

    pub(crate) fn push(&mut self, delta: &str) {
        if self.plain {
            let mut out = io::stdout().lock();
            let _ = out.write_all(delta.as_bytes()).and_then(|()| out.flush());
        }
        if self.size.is_none() { return; }
        self.text.push_str(delta);
        if self.drawn.elapsed() >= FRAME { self.draw(true); }
    }

    /// Prints what is left. The next text starts on a new line.
    pub(crate) fn finish(&mut self) {
        if self.size.is_none() || self.text.is_empty() { return; }
        self.draw(false);
        self.text.clear();
        self.live = LiveMarkdown::default();
        (self.printed, self.open) = (0, 0);
    }

    /// Forgets a reply that starts again from its beginning.
    pub(crate) fn reset(&mut self) {
        if self.size.is_none() { return; }
        self.finish();
    }

    fn draw(&mut self, live: bool) {
        if self.size.is_some() {
            self.size = Some(terminal_size());
        }
        let Some((columns, rows)) = self.size else { return };
        self.drawn = Instant::now();
        let text = strip_untrusted_terminal_escapes(&self.text);
        let parts: Vec<_> = self.live.update(&text, columns - 1, live).collect();
        let finished: usize = parts.iter().take(parts.len().saturating_sub(1)).map(|part| part.len()).sum();
        let lines: Vec<&String> = parts.iter().flat_map(|part| part.iter()).skip(self.printed).collect();
        // Lines above the window cannot be drawn again.
        let settled = if live { finished.saturating_sub(self.printed).max(lines.len().saturating_sub(rows - 2)) } else { lines.len() };
        let mut out = String::from("\x1b[?2026h");
        if self.open > 0 { out.push_str(&format!("\x1b[{}A", self.open)); }
        out.push_str("\r\x1b[J");
        for line in &lines {
            if self.light { out.push_str(&theme::for_light_background(line)); } else { out.push_str(line); }
            out.push_str("\x1b[0m\r\n");
        }
        out.push_str("\x1b[?2026l");
        self.printed += settled.min(lines.len());
        self.open = lines.len() - settled.min(lines.len());
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(out.as_bytes()).and_then(|()| stdout.flush());
    }
}

impl Drop for ReplyPrinter {
    fn drop(&mut self) { self.finish(); }
}

struct RunningTool { call_id: String, name: String, target: String, badge: Option<String> }

/// Prints the steps of a turn on the error stream, in the words of the full
/// screen interface. The running step is one line that its result replaces.
pub(crate) struct ToolRows {
    locale: TuiLocale,
    workspace: PathBuf,
    running: Vec<RunningTool>,
    /// The line of the running step is on screen.
    status: bool,
    /// A step was printed after the last text.
    after_step: bool,
}

impl ToolRows {
    /// `None` when nobody watches the error stream.
    pub(crate) fn new(locale: TuiLocale, workspace: &Path) -> Option<Self> {
        io::stderr().is_terminal().then(|| Self {
            locale, workspace: workspace.to_path_buf(), running: Vec::new(), status: false, after_step: false,
        })
    }

    pub(crate) fn started(&mut self, call_id: String, name: String, arguments: &Value) {
        if self.running.iter().any(|tool| tool.call_id == call_id) { return; }
        let (target, badge) = (summarize_tool_args(&name, arguments), summarize_file_change_badge(&name, arguments));
        self.running.push(RunningTool { call_id, name, target, badge });
        self.show_running();
    }

    pub(crate) fn finished(&mut self, call_id: &str, name: &str, is_error: bool, cancelled: bool, summary: &str) {
        let tool = self.running.iter().position(|tool| tool.call_id == call_id).map(|i| self.running.remove(i));
        let status = Some(if is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed });
        let (target, badge) = tool.as_ref().map_or(("", None), |tool| (tool.target.as_str(), tool.badge.as_deref()));
        let body = finished_tool_body(self.locale, &self.workspace, name, target, summary, status, badge.filter(|_| !cancelled));
        let row = finished_tool_row(self.locale, &strip_untrusted_terminal_escapes(name), &strip_untrusted_terminal_escapes(&body), status, cancelled);
        self.clear();
        for line in wrap_tool_row(&row, terminal_size().0 - 1) { eprintln!("{}", for_stderr(&line)); }
        self.after_step = true;
        self.show_running();
    }

    /// Call before the reply continues.
    pub(crate) fn before_text(&mut self, text: &str) {
        if text.trim().is_empty() { return; }
        self.clear();
        if std::mem::take(&mut self.after_step) { eprintln!(); }
    }

    /// Takes the line of the running step away.
    pub(crate) fn clear(&mut self) {
        if std::mem::take(&mut self.status) { clear_line(); }
    }

    fn show_running(&mut self) {
        if plain_terminal() { return; }
        let line = match self.running.as_slice() {
            [] => return,
            [tool] => format!("  \x1b[38;5;110m·\x1b[0m \x1b[38;5;252m{}\x1b[0m  \x1b[38;5;245m{}", self.locale.tool_label(&strip_untrusted_terminal_escapes(&tool.name)), strip_untrusted_terminal_escapes(&tool.target)),
            tools => format!("  \x1b[38;5;110m·\x1b[0m \x1b[38;5;252m{}", self.locale.format_tools_count(tools.len())),
        };
        eprint!("\r\x1b[K{}\x1b[0m", for_stderr(&truncate_to_width(&line, terminal_size().0 - 1)));
        let _ = io::stderr().flush();
        self.status = true;
    }
}

impl Drop for ToolRows {
    fn drop(&mut self) { self.clear(); }
}
