// SPDX-License-Identifier: Apache-2.0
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
}

impl<'a> SseReader<'a> {
    pub fn new(inner: &'a mut dyn BufRead) -> Self {
        Self {
            inner,
            raw_buf: Vec::new(),
            saw_first_line: false,
            max_line_bytes: MAX_SSE_LINE_BYTES,
            cancel: None,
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

    pub fn next_event(&mut self) -> Result<Option<SseEvent>, LlmError> {
        let mut event_name: Option<String> = None;
        let mut data_lines: Vec<String> = Vec::new();
        loop {
            self.check_cancelled()?;
            self.raw_buf.clear();
            let limit = (self.max_line_bytes as u64).saturating_add(2);
            let n = (&mut *self.inner)
                .take(limit)
                .read_until(b'\n', &mut self.raw_buf)?;
            self.check_cancelled()?;
            if n == 0 {
                if data_lines.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(SseEvent {
                    event: event_name,
                    data: data_lines.join("\n"),
                }));
            }
            let effective_len = if self.raw_buf.ends_with(b"\r\n") {
                self.raw_buf.len().saturating_sub(2)
            } else if self.raw_buf.ends_with(b"\n") {
                self.raw_buf.len().saturating_sub(1)
            } else {
                self.raw_buf.len()
            };
            if effective_len > self.max_line_bytes {
                return Err(LlmError::Wire(format!(
                    "SSE line exceeded maximum allowed size of {} bytes",
                    self.max_line_bytes
                )));
            }
            let raw_str = std::str::from_utf8(&self.raw_buf).map_err(|e| {
                LlmError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            })?;
            let mut line = raw_str.trim_end_matches(&['\r', '\n'][..]);
            if !self.saw_first_line {
                self.saw_first_line = true;
                line = line.strip_prefix('\u{feff}').unwrap_or(line);
            }
            if line.is_empty() {
                if !data_lines.is_empty() {
                    return Ok(Some(SseEvent {
                        event: event_name,
                        data: data_lines.join("\n"),
                    }));
                }
                event_name = None;
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                event_name = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                let value = rest.strip_prefix(' ').unwrap_or(rest);
                data_lines.push(value.to_string());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repetitive_output_anchor_detector_catches_exact_blocks_and_ignores_normal_text() {
        // Non-repetitive text >= 1800 chars must not trigger.
        let mut non_repetitive = String::new();
        for i in 0..300 {
            non_repetitive.push_str(&format!("reasoning-step-{i:04}-analysis; "));
        }
        assert!(non_repetitive.len() >= 1800);
        assert!(!should_stop_repetitive_output(&non_repetitive));

        // 2 contiguous repetitions of a 200-char block must NOT trigger (requires 3).
        let block_200: String = (0..200)
            .map(|i| char::from_u32(('a' as u32) + (i % 26) as u32).unwrap())
            .collect();
        let prefix = "p".repeat(1600);
        let two_repeats = format!("{prefix}{block_200}{block_200}");
        assert!(!should_stop_repetitive_output(&two_repeats));

        // 3 contiguous repetitions of a 128-char (min) and 512-char block MUST trigger.
        let block_128: String = (0..128)
            .map(|i| char::from_u32(('a' as u32) + (i % 26) as u32).unwrap())
            .collect();
        let three_min = format!("{prefix}{block_128}{block_128}{block_128}");
        assert!(should_stop_repetitive_output(&three_min));

        let block_512: String = (0..512)
            .map(|i| if i % 5 == 0 { '中' } else { 'x' })
            .collect();
        let three_cjk = format!("{prefix}{block_512}{block_512}{block_512}");
        assert!(should_stop_repetitive_output(&three_cjk));
    }

    #[test]
    fn sse_reader_allows_exact_max_line_bytes_with_crlf_and_rejects_oversize() {
        use std::io::Cursor;

        // "data: " (6 bytes) + 10 'a's = 16 bytes exact payload, followed by \r\n.
        let exact_crlf = b"data: aaaaaaaaaa\r\n\r\n";
        let mut cursor = Cursor::new(&exact_crlf[..]);
        let mut reader = SseReader::new(&mut cursor).with_max_line_bytes(16);
        let ev = reader.next_event().unwrap().unwrap();
        assert_eq!(ev.data, "aaaaaaaaaa");

        // 17 bytes payload + \r\n exceeds max_line_bytes=16 and must error.
        let over_crlf = b"data: aaaaaaaaaaa\r\n\r\n";
        let mut cursor = Cursor::new(&over_crlf[..]);
        let mut reader = SseReader::new(&mut cursor).with_max_line_bytes(16);
        assert!(reader.next_event().is_err());

        // 17 bytes payload + \n exceeds max_line_bytes=16 and must error.
        let over_lf = b"data: aaaaaaaaaaa\n\n";
        let mut cursor = Cursor::new(&over_lf[..]);
        let mut reader = SseReader::new(&mut cursor).with_max_line_bytes(16);
        assert!(reader.next_event().is_err());
    }
}
