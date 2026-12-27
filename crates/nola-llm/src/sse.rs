// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded streaming Server-Sent Events (SSE) parser and `ReasoningProgressGuard`.

use std::io::{BufRead, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use nola_types::ModelStreamDelta;

use crate::LlmError;

/// Maximum permitted length of a single SSE line (16 MiB).
pub const MAX_SSE_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Canonical error code identifying a degenerate repetitive reasoning abort.
pub const REPETITIVE_REASONING_CODE: &str = "model_repetitive_reasoning";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Pull-based SSE reader over any `BufRead` with bounded line reads (`MAX_SSE_LINE_BYTES`)
/// and optional cooperative cancellation checks between line reads.
pub struct SseReader<'a> {
    inner: &'a mut dyn BufRead,
    raw_buf: Vec<u8>,
    saw_first_line: bool,
    max_line_bytes: usize,
    cancel: Option<Arc<AtomicBool>>,
    host_fields: bool,
    event_id: Option<String>,
    retry_ms: Option<u64>,
}

impl<'a> SseReader<'a> {
    pub fn new(inner: &'a mut dyn BufRead) -> Self {
        Self {
            inner,
            raw_buf: Vec::new(),
            saw_first_line: false,
            max_line_bytes: MAX_SSE_LINE_BYTES,
            cancel: None,
            host_fields: false,
            event_id: None,
            retry_ms: None,
        }
    }

    pub fn with_cancel(mut self, cancel: Option<Arc<AtomicBool>>) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn with_max_line_bytes(mut self, max_line_bytes: usize) -> Self {
        self.max_line_bytes = max_line_bytes.max(1);
        self
    }

    fn check_cancelled(&self) -> Result<(), LlmError> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(LlmError::Cancelled);
        }
        Ok(())
    }

    /// Paired Hosts also carry resumable event ids, retry hints, and
    /// occasional named control events without a data line.
    pub fn with_host_fields(mut self) -> Self {
        self.host_fields = true;
        self
    }

    pub fn take_event_id(&mut self) -> Option<String> {
        self.event_id.take()
    }

    pub fn retry_ms(&self) -> Option<u64> {
        self.retry_ms
    }

    pub fn next_event(&mut self) -> Result<Option<SseEvent>, LlmError> {
        let mut event_name: Option<String> = None;
        let mut data = String::new();
        let mut has_data = false;
        loop {
            self.check_cancelled()?;
            self.raw_buf.clear();
            let limit = (self.max_line_bytes as u64).saturating_add(2);
            let n = (&mut *self.inner)
                .take(limit)
                .read_until(b'\n', &mut self.raw_buf)?;
            self.check_cancelled()?;
            let raw = self.raw_buf.strip_suffix(b"\n").unwrap_or(&self.raw_buf);
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            if raw.len() > self.max_line_bytes {
                return Err(LlmError::Wire(format!(
                    "SSE line exceeded maximum allowed size of {} bytes", self.max_line_bytes
                )));
            }
            let mut line = std::str::from_utf8(raw).map_err(|e| {
                LlmError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            })?;
            if !self.saw_first_line {
                self.saw_first_line = true;
                line = line.strip_prefix('\u{feff}').unwrap_or(line);
            }
            if line.is_empty() {
                if has_data || (self.host_fields && event_name.is_some()) {
                    return Ok(Some(SseEvent { event: event_name, data }));
                }
                if n == 0 { return Ok(None); }
                event_name = None;
                continue;
            }
            if line.starts_with(':') { continue; }
            let (field, rest) = line.split_once(':').unwrap_or((line, ""));
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            match field {
                "event" => event_name = Some(if self.host_fields { value } else { value.trim() }.to_owned()),
                "data" => {
                    // Bound a complete multi-line frame as well as each line.
                    // A single buffer also avoids an allocation per data line.
                    let available = MAX_SSE_LINE_BYTES.saturating_sub(data.len());
                    if value.len().saturating_add(usize::from(has_data)) > available {
                        return Err(LlmError::Wire(format!(
                            "SSE data exceeded maximum allowed size of {MAX_SSE_LINE_BYTES} bytes"
                        )));
                    }
                    if has_data { data.push('\n'); }
                    data.push_str(value);
                    has_data = true;
                }
                "id" if self.host_fields && !value.contains('\0') => {
                    self.event_id = Some(value.to_owned());
                }
                "retry" if self.host_fields => {
                    if let Ok(ms) = value.trim().parse::<u64>() {
                        self.retry_ms = Some(ms.clamp(250, 30_000));
                    }
                }
                _ => {}
            }
        }
    }
}

const REPETITIVE_MIN_CHARS: usize = 1800;
const REPETITIVE_RECENT_CHAR_WINDOW: usize = 4096;
const REPETITIVE_MIN_BLOCK_CHARS: usize = 128;
const REPETITIVE_MAX_BLOCK_CHARS: usize = 1024;
const REPETITIVE_REPEAT_LIMIT: usize = 3;
const REPETITIVE_ANCHOR_CHARS: usize = 8;

fn should_stop_repetitive_chars(recent: &[char]) -> bool {
    let n = recent.len();
    if n < REPETITIVE_MIN_CHARS {
        return false;
    }

    let max_block = REPETITIVE_MAX_BLOCK_CHARS.min(n / REPETITIVE_REPEAT_LIMIT);
    if max_block < REPETITIVE_MIN_BLOCK_CHARS {
        return false;
    }

    let anchor = &recent[n - REPETITIVE_ANCHOR_CHARS..n];
    let anchor_last = anchor[REPETITIVE_ANCHOR_CHARS - 1];

    // A block of length `block_len` repeating `REPETITIVE_REPEAT_LIMIT` contiguous times at the tail
    // must repeat the trailing `REPETITIVE_ANCHOR_CHARS` slice at every period offset. Checking the
    // trailing anchor first skips non-candidate periods in O(1) without scanning blocks.
    for block_len in REPETITIVE_MIN_BLOCK_CHARS..=max_block {
        let prev_end = n - block_len;
        if recent[prev_end - 1] != anchor_last {
            continue;
        }
        if &recent[prev_end - REPETITIVE_ANCHOR_CHARS..prev_end] != anchor {
            continue;
        }
        let prev2_end = prev_end - block_len;
        if &recent[prev2_end - REPETITIVE_ANCHOR_CHARS..prev2_end] != anchor {
            continue;
        }
        let suffix = &recent[prev_end..];
        let repeated = (1..REPETITIVE_REPEAT_LIMIT).all(|repeat_index| {
            let start = n - block_len * (repeat_index + 1);
            &recent[start..start + block_len] == suffix
        });
        if repeated {
            return true;
        }
    }

    false
}

/// Conservative tail repeated-block detector shared across all protocols.
/// Detects a degenerate loop repeating a substantial block (>= 128 chars, <= 1024 chars)
/// 3 contiguous times at the output tail once at least 1800 characters have accumulated.
pub fn should_stop_repetitive_output(text: &str) -> bool {
    if text.len() < REPETITIVE_MIN_CHARS {
        return false;
    }

    let mut recent = text
        .chars()
        .rev()
        .take(REPETITIVE_RECENT_CHAR_WINDOW)
        .collect::<Vec<_>>();
    if recent.len() < REPETITIVE_MIN_CHARS {
        return false;
    }
    recent.reverse();

    should_stop_repetitive_chars(&recent)
}

/// Per-physical-attempt streaming reasoning guard, independent of SSE chunk
/// boundaries and provider protocol.
///
/// Only observes reasoning deltas — intentional repetition in final answer text
/// is never rejected by this guard.
#[derive(Debug, Default, Clone)]
pub struct ReasoningProgressGuard {
    recent_chars: Vec<char>,
    unchecked_bytes: usize,
}

impl ReasoningProgressGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe_delta(&mut self, delta: &ModelStreamDelta) -> Result<(), LlmError> {
        let ModelStreamDelta::Reasoning(text) = delta else {
            return Ok(());
        };
        self.observe_reasoning(text)
    }

    pub fn observe_reasoning(&mut self, delta: &str) -> Result<(), LlmError> {
        self.recent_chars.extend(delta.chars());
        self.unchecked_bytes = self.unchecked_bytes.saturating_add(delta.len());
        if self.unchecked_bytes < 128 {
            return Ok(());
        }
        self.unchecked_bytes = 0;
        if self.recent_chars.len() > REPETITIVE_RECENT_CHAR_WINDOW {
            let excess = self.recent_chars.len() - REPETITIVE_RECENT_CHAR_WINDOW;
            self.recent_chars.drain(..excess);
        }
        if should_stop_repetitive_chars(&self.recent_chars) {
            return Err(LlmError::RepetitiveReasoning);
        }
        Ok(())
    }
}
