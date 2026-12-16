// SPDX-License-Identifier: Apache-2.0
//! Single unified UTF-8/CJK token estimator and context budget calculator.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{HistoryMessage, StructuredModelRequest};

/// Estimate tokens accurately for both ASCII code/JSON and non-ASCII CJK text.
/// ASCII averages ~4 bytes/token; CJK/non-ASCII averages ~1 token per scalar.
pub fn estimate_text_tokens(text: &str) -> usize {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    ascii.div_ceil(4).saturating_add(non_ascii)
}

fn count_json_str_chars(text: &str, ascii: &mut usize, non_ascii: &mut usize) {
    *ascii = ascii.saturating_add(2); // opening and closing quotes
    for ch in text.chars() {
        if ch.is_ascii() {
            let width = match ch {
                '"' | '\\' | '\n' | '\r' | '\t' | '\x08' | '\x0c' => 2,
                '\x00'..='\x1f' => 6,
                _ => 1,
            };
            *ascii = ascii.saturating_add(width);
        } else {
            *non_ascii = non_ascii.saturating_add(1);
        }
    }
}

fn count_json_chars(value: &Value, ascii: &mut usize, non_ascii: &mut usize) {
    use std::fmt::Write as _;

    struct AsciiLen(usize);
    impl std::fmt::Write for AsciiLen {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0 = self.0.saturating_add(s.len());
            Ok(())
        }
    }

    match value {
        Value::Null => *ascii = ascii.saturating_add(4),
        Value::Bool(true) => *ascii = ascii.saturating_add(4),
        Value::Bool(false) => *ascii = ascii.saturating_add(5),
        Value::Number(n) => {
            let mut counter = AsciiLen(0);
            let _ = write!(&mut counter, "{n}");
            *ascii = ascii.saturating_add(counter.0);
        }
        Value::String(s) => count_json_str_chars(s, ascii, non_ascii),
        Value::Array(arr) => {
            *ascii = ascii.saturating_add(2); // []
            if arr.len() > 1 {
                *ascii = ascii.saturating_add(arr.len() - 1); // commas
            }
            for item in arr {
                count_json_chars(item, ascii, non_ascii);
            }
        }
        Value::Object(map) => {
            *ascii = ascii.saturating_add(2); // {}
            if map.len() > 1 {
                *ascii = ascii.saturating_add(map.len() - 1); // commas
            }
            for (k, v) in map {
                count_json_str_chars(k, ascii, non_ascii);
                *ascii = ascii.saturating_add(1); // colon
                count_json_chars(v, ascii, non_ascii);
            }
        }
    }
}

/// Keys inside provider continuation items that hold opaque base64 ciphertext
/// or cryptographic verification signatures rather than tokenized prompt text.
fn is_opaque_continuation_blob_key(key: &str) -> bool {
    matches!(
        key,
        "encrypted_content" | "signature" | "thoughtSignature" | "thought_signature"
    )
}

fn count_continuation_json_chars(
    value: &Value,
    ascii: &mut usize,
    non_ascii: &mut usize,
    opaque_blobs: &mut usize,
) {
    use std::fmt::Write as _;

    struct AsciiLen(usize);
    impl std::fmt::Write for AsciiLen {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0 = self.0.saturating_add(s.len());
            Ok(())
        }
    }

    match value {
        Value::Null => *ascii = ascii.saturating_add(4),
        Value::Bool(true) => *ascii = ascii.saturating_add(4),
        Value::Bool(false) => *ascii = ascii.saturating_add(5),
        Value::Number(n) => {
            let mut counter = AsciiLen(0);
            let _ = write!(&mut counter, "{n}");
            *ascii = ascii.saturating_add(counter.0);
        }
        Value::String(s) => count_json_str_chars(s, ascii, non_ascii),
        Value::Array(arr) => {
            *ascii = ascii.saturating_add(2);
            if arr.len() > 1 {
                *ascii = ascii.saturating_add(arr.len() - 1);
            }
            for item in arr {
                count_continuation_json_chars(item, ascii, non_ascii, opaque_blobs);
            }
        }
        Value::Object(map) => {
            *ascii = ascii.saturating_add(2);
            if map.len() > 1 {
                *ascii = ascii.saturating_add(map.len() - 1);
            }
            for (k, v) in map {
                if is_opaque_continuation_blob_key(k)
                    && v.as_str().is_some_and(|s| !s.is_empty())
                {
                    *opaque_blobs = opaque_blobs.saturating_add(1);
                    continue;
                }
                count_json_str_chars(k, ascii, non_ascii);
                *ascii = ascii.saturating_add(1);
                count_continuation_json_chars(v, ascii, non_ascii, opaque_blobs);
            }
        }
    }
}

/// Estimate tokens for a single provider continuation item without miscounting
/// opaque base64 `encrypted_content` / cryptographic reasoning signatures as
/// raw plaintext prompt tokens (which otherwise overestimates by ~10x and
/// triggers premature Tier-2 compaction + KV-cache invalidation).
pub fn estimate_continuation_item_tokens(value: &Value) -> usize {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    let mut opaque_blobs = 0usize;
    count_continuation_json_chars(value, &mut ascii, &mut non_ascii, &mut opaque_blobs);
    ascii
        .div_ceil(4)
        .saturating_add(non_ascii)
        .saturating_add(opaque_blobs.saturating_mul(32))
        .saturating_add(4)
}

/// Estimate tokens for a JSON value (including structural framing overhead)
/// by walking `&Value` directly without allocating a serialized JSON string.
pub fn estimate_json_tokens(value: &Value) -> usize {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    count_json_chars(value, &mut ascii, &mut non_ascii);
    ascii.div_ceil(4).saturating_add(non_ascii).saturating_add(4)
}

/// Estimate tokens for a single history message.
pub fn estimate_history_message_tokens(msg: &HistoryMessage) -> usize {
    match msg {
        HistoryMessage::User { content, media } => estimate_text_tokens(content)
            .saturating_add(media.len().saturating_mul(1_024))
            .saturating_add(6),
        HistoryMessage::Assistant {
            content,
            reasoning,
            tool_calls,
            continuation,
        } => {
            if let Some(cont) = continuation.as_ref().filter(|c| !c.items.is_empty()) {
                let cont_tokens: usize = cont
                    .items
                    .iter()
                    .map(estimate_continuation_item_tokens)
                    .sum();
                cont_tokens.saturating_add(6)
            } else {
                let calls: usize = tool_calls
                    .iter()
                    .map(|c| {
                        estimate_text_tokens(&c.name)
                            .saturating_add(estimate_json_tokens(&c.arguments))
                            .saturating_add(8)
                    })
                    .sum();
                estimate_text_tokens(content)
                    .saturating_add(reasoning.as_deref().map(estimate_text_tokens).unwrap_or(0))
                    .saturating_add(calls)
                    .saturating_add(6)
            }
        }
        HistoryMessage::Tool {
            tool_name,
            payload,
            media,
            ..
        } => estimate_text_tokens(tool_name)
            .saturating_add(estimate_json_tokens(&payload.to_model_value()))
            .saturating_add(media.len().saturating_mul(1_024))
            .saturating_add(6),
    }
}

/// Estimate the same request once for admission and the inspector. Only counts
/// are checkpointed, never reminder text or private tool content.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct RequestTokens {
    pub system: usize,
    pub tools: usize,
    pub memory: usize,
    pub history: usize,
}

impl RequestTokens {
    pub fn total(self) -> usize {
        self.system.saturating_add(self.tools).saturating_add(self.history).saturating_add(self.memory)
    }
}

pub fn estimate_request_tokens(req: &StructuredModelRequest) -> usize {
    request_tokens(req).total()
}

pub fn request_tokens(req: &StructuredModelRequest) -> RequestTokens {
    let prefix: usize = req
        .frozen_system_prefix
        .iter()
        .map(|b| estimate_text_tokens(&b.text).saturating_add(4))
        .sum();
    let tools: usize = req
        .prefix_stable_tools
        .iter()
        .map(|t| {
            estimate_text_tokens(&t.name)
                .saturating_add(estimate_text_tokens(&t.description))
                .saturating_add(estimate_json_tokens(&t.parameters))
        })
        .sum();
    let history: usize = req
        .history
        .iter()
        .map(estimate_history_message_tokens)
        .sum();
    let mut counts = RequestTokens { system: prefix, tools, history, memory: 0 };
    for reminder in &req.ephemeral_tail_reminders {
        let bucket = if reminder.tag == "recalled_memory" { &mut counts.memory } else { &mut counts.system };
        *bucket = bucket.saturating_add(estimate_text_tokens(&reminder.text).saturating_add(8));
    }
    counts
}

/// Authoritative default context window when a model does not declare one (256K tokens).
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: usize = 262_144;

/// Lower floor when dynamically halving context window on provider context-overflow errors.
pub const MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS: usize = 4_096;

/// Resolve effective context window: use the model's explicit configured context window when
/// present and valid (`>= 512`), otherwise default to 256K (`262_144`).
pub fn resolve_context_window(configured: Option<usize>) -> usize {
    match configured {
        Some(w) if w >= 512 => w.min(4_000_000),
        _ => DEFAULT_CONTEXT_WINDOW_TOKENS,
    }
}

/// Dynamically halve the effective context window after a provider context-length-exceeded error,
/// floored at `MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS` (4,096).
pub fn halve_context_window_on_overflow(current_window: usize) -> usize {
    let base = if current_window >= 512 {
        current_window
    } else {
        DEFAULT_CONTEXT_WINDOW_TOKENS
    };
    (base / 2).max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS)
}

fn parse_first_token_limit_after(haystack: &str, needle: &str) -> Option<usize> {
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let after = &haystack[start + rel + needle.len()..];
        let mut digits = String::new();
        let mut started = false;
        let mut skipped = 0usize;
        for ch in after.chars() {
            if ch.is_ascii_digit() {
                started = true;
                digits.push(ch);
            } else if started && (ch == ',' || ch == '_') {
                continue;
            } else if started {
                break;
            } else {
                skipped += 1;
                if skipped > 28 {
                    break;
                }
            }
        }
        if let Ok(val) = digits.parse::<usize>() {
            if (MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS..=4_000_000).contains(&val) {
                return Some(val);
            }
        }
        start += rel + needle.len();
    }
    None
}

/// Extract an explicit provider-reported maximum context window (in tokens) from an upstream
/// context-length-exceeded error message when present (OpenAI, Anthropic, Gemini, llama.cpp, vLLM, etc.).
pub fn extract_context_limit_from_overflow_error(msg: &str) -> Option<usize> {
    let lower = msg.to_ascii_lowercase();
    // Patterns where the reported limit immediately follows the phrase:
    // - OpenAI: "This model's maximum context length is 131072 tokens"
    // - Gemini: "exceeds the maximum number of tokens allowed (128000)"
    // - llama.cpp: "exceeds the available context size (32768)"
    // - vLLM / gateways: "max_context_length: 65536", "context window of 200000"
    for phrase in [
        "maximum context length is",
        "maximum context length of",
        "maximum context length:",
        "maximum context length",
        "max_context_length",
        "max context length",
        "maximum number of tokens allowed",
        "maximum number of tokens",
        "exceeds the available context size",
        "available context size",
        "exceeds the context (",
        "exceeds the context",
        "context window is",
        "context window of",
        "context window limit",
        "maximum input length of",
        "maximum input length is",
        "maximum input length",
        "token limit is",
        "token limit of",
        "token limit:",
    ] {
        if let Some(val) = parse_first_token_limit_after(&lower, phrase) {
            return Some(val);
        }
    }
    // Anthropic pattern: "prompt is too long: 210000 tokens > 200000 maximum"
    if let Some(idx) = lower.find(" maximum") {
        let prefix = lower[..idx].trim_end();
        let token_str: String = prefix
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .filter(|c| c.is_ascii_digit())
            .collect();
        if let Ok(val) = token_str.parse::<usize>() {
            if (MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS..=4_000_000).contains(&val) {
                return Some(val);
            }
        }
    }
    None
}

/// Extract the provider-reported prompt/input token count from an overflow error when present
/// (e.g. Basalt: `"prompt (142912 tokens) + max tokens (131072) exceeds the context (262144)"`,
/// SGLang/vLLM: `"input tokens (142912) ..."`).
pub fn extract_prompt_tokens_from_overflow_error(msg: &str) -> Option<usize> {
    let lower = msg.to_ascii_lowercase();
    for phrase in [
        "prompt (",
        "prompt tokens (",
        "input (",
        "input tokens (",
        "your messages resulted in ",
        "prompt is too long: ",
    ] {
        if let Some(val) = parse_first_token_limit_after(&lower, phrase) {
            return Some(val);
        }
    }
    None
}

/// Compute the next effective context window after an upstream context-overflow error:
/// 1. If the provider error explicitly states a smaller maximum context limit, converge directly
///    to that reported limit (floored at `MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS`).
/// 2. Otherwise dynamically halve (`current / 2`, floored at `MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS`).
pub fn next_context_window_on_overflow(current_window: usize, error_msg: Option<&str>) -> usize {
    let base = if current_window >= 512 {
        current_window
    } else {
        DEFAULT_CONTEXT_WINDOW_TOKENS
    };
    if let Some(reported) = error_msg.and_then(extract_context_limit_from_overflow_error) {
        if reported < base {
            return reported.max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS);
        }
    }
    halve_context_window_on_overflow(base)
}

/// Single authoritative matcher for provider context-window / prompt-length overflow errors.
pub fn is_context_overflow_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("context length")
        || lower.contains("maximum context")
        || lower.contains("context window")
        || lower.contains("context_window")
        || lower.contains("too many tokens")
        || lower.contains("prompt is too long")
        || lower.contains("input is too long")
        || lower.contains("context_length_exceeded")
        || lower.contains("exceeds the available context")
        || lower.contains("exceeds the maximum number of tokens")
        || lower.contains("exceeds the model's maximum")
        || lower.contains("maximum input length")
        || lower.contains("token count")
        || lower.contains("max_tokens_exceeded")
        || lower.contains("request payload size exceeds")
}

/// Single authoritative context budget policy (no competing hardcoded ceilings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    pub context_window_tokens: usize,
    pub reserved_output_tokens: usize,
    /// Percentage of `prompt_token_limit` at which auto-compaction triggers (default 85%).
    pub auto_compact_percent: u8,
    /// Optional per-model explicit token threshold for auto-compaction.
    /// Always clamped safely below `92%` of `prompt_token_limit` (including after dynamic `/2` halving).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_compact_threshold_tokens: Option<usize>,
    /// Target percentage of `prompt_token_limit` after compaction (default 45%).
    pub compact_target_percent: u8,
}

impl ContextBudget {
    pub fn for_window(context_window_tokens: usize, reasoning_enabled: bool) -> Self {
        let window = context_window_tokens.clamp(4_096, 4_000_000);
        // Large-window reasoning models get 32,768 default output tokens so thinking
        // chains + structured tool-call JSON do not truncate mid-argument at 16,384.
        let default_output = if reasoning_enabled && window >= 128_000 {
            32_768
        } else {
            16_384
        };
        let reserved_output_tokens = default_output.min(window / 3).max(512);
        Self {
            context_window_tokens: window,
            reserved_output_tokens,
            auto_compact_percent: 85,
            explicit_compact_threshold_tokens: None,
            compact_target_percent: 45,
        }
    }

    pub fn with_explicit_output_limit(mut self, max_output_tokens: Option<usize>) -> Self {
        if let Some(limit) = max_output_tokens.filter(|&v| v > 0) {
            let max_reserved = self.context_window_tokens.max(1);
            let min_reserved = 256.min(max_reserved);
            self.reserved_output_tokens = limit.clamp(min_reserved, max_reserved);
        }
        self
    }

    /// Apply an optional per-model explicit compaction threshold in tokens (`>= 1,024`).
    pub fn with_explicit_compact_threshold(mut self, threshold_tokens: Option<usize>) -> Self {
        self.explicit_compact_threshold_tokens = threshold_tokens.filter(|&v| v >= 1_024);
        self
    }

    /// Apply an optional auto-compaction trigger percentage (`50..=92`).
    pub fn with_auto_compact_percent(mut self, percent: Option<u8>) -> Self {
        if let Some(p) = percent {
            self.auto_compact_percent = p.clamp(50, 92);
        }
        self
    }

    /// Safety margin reserved for tokenizer variance (5% bounded to [512, 4096]).
    pub fn safety_margin(&self) -> usize {
        (self.context_window_tokens / 20).clamp(512, 4_096)
    }

    /// Minimum output headroom reserved from `context_window_tokens` when computing
    /// `prompt_token_limit()` for compaction budgeting.
    ///
    /// Models whose `max_output_tokens` approaches or equals `context_window_tokens`
    /// (for example 262K/262K or 1M/943K routes) keep their full wire reply ceiling in
    /// `reserved_output_tokens`, while compaction reserves at most `min(32_768, window / 4)`
    /// so input history uses the full context window instead of compacting prematurely.
    pub fn compaction_output_headroom(&self) -> usize {
        let max_headroom = (self.context_window_tokens / 4).min(32_768).max(512);
        self.reserved_output_tokens.min(max_headroom)
    }

    /// Clamp outbound `max_output_tokens` to the remaining room in `context_window_tokens`
    /// given an estimated input token count so strict servers (`prompt + max_tokens <= ctx`)
    /// never reject valid mid-window turns with HTTP 400.
    pub fn clamp_output_limit_for_input(&self, estimated_input_tokens: usize) -> usize {
        let room = self
            .context_window_tokens
            .saturating_sub(estimated_input_tokens)
            .saturating_sub(self.safety_margin());
        if room >= 1_024 {
            self.reserved_output_tokens.min(room)
        } else {
            let hard_room = self
                .context_window_tokens
                .saturating_sub(estimated_input_tokens);
            self.reserved_output_tokens.min(hard_room.max(256))
        }
    }

    /// Maximum input prompt tokens available before hitting the provider window.
    pub fn prompt_token_limit(&self) -> usize {
        let headroom = self.compaction_output_headroom();
        let hard_cap = self
            .context_window_tokens
            .saturating_sub(headroom)
            .max(1);
        self.context_window_tokens
            .saturating_sub(headroom)
            .saturating_sub(self.safety_margin())
            .max(1_024.min(hard_cap))
    }

    /// Early trigger for lossless Tier-1 micro-compaction (pruning stale reasoning,
    /// superseded `read_file` observations, and older oversized tool outputs without
    /// folding conversation history into a lossy summary).
    ///
    /// Capped at `75%` of `prompt_token_limit()` (and never above `auto_compact_threshold()`)
    /// so long-horizon sessions stay out of the high-context degradation zone while
    /// reserving lossy Tier-2 summary compaction for the configured `auto_compact_percent`
    /// (default `85%`).
    pub fn micro_compact_threshold(&self) -> usize {
        let summary_thresh = self.auto_compact_threshold();
        let micro_cap = self.prompt_token_limit().saturating_mul(75) / 100;
        summary_thresh.min(micro_cap.max(1_024.min(summary_thresh)))
    }

    /// Auto-compaction threshold: uses per-model explicit token threshold when configured
    /// (safely clamped to `<= 92%` of `prompt_token_limit`), otherwise scales cleanly at
    /// `auto_compact_percent` (default 85%) of `prompt_token_limit`.
    pub fn auto_compact_threshold(&self) -> usize {
        self.auto_compact_threshold_for_limit(self.prompt_token_limit())
    }

    pub fn auto_compact_threshold_for_limit(&self, limit: usize) -> usize {
        if let Some(explicit) = self.explicit_compact_threshold_tokens.filter(|&v| v >= 1_024) {
            let max_safe = limit.saturating_mul(92) / 100;
            let min_safe = 1_024.min(max_safe.max(1));
            explicit.clamp(min_safe, max_safe.max(min_safe))
        } else {
            let pct = self.auto_compact_percent.clamp(50, 92) as usize;
            limit.saturating_mul(pct) / 100
        }
    }

    /// Post-compaction target tokens (always strictly below `auto_compact_threshold`,
    /// scaling down to <= 60% of an explicit per-model threshold to avoid compaction loops).
    pub fn compact_target_tokens(&self) -> usize {
        self.compact_target_for_limit(self.prompt_token_limit())
    }

    pub fn compact_target_for_limit(&self, limit: usize) -> usize {
        let auto_thresh = self.auto_compact_threshold_for_limit(limit);
        let clamped_auto = self.auto_compact_percent.clamp(50, 92);
        let pct = self
            .compact_target_percent
            .clamp(20, clamped_auto.saturating_sub(5).max(20)) as usize;
        let pct_target = limit.saturating_mul(pct) / 100;
        let ratio_cap = auto_thresh.saturating_mul(60) / 100;
        pct_target
            .min(ratio_cap.max(512.min(auto_thresh)))
            .min(auto_thresh.saturating_sub(1).max(1))
    }

    /// History budget after subtracting fixed prefix + tool schemas overhead.
    pub fn history_budget(&self, fixed_overhead_tokens: usize, limit_tokens: usize) -> usize {
        limit_tokens.saturating_sub(fixed_overhead_tokens).max(512)
    }

    /// Recompute a halved `ContextBudget` after an upstream context-length-exceeded error.
    pub fn halve_on_overflow(
        &self,
        reasoning_enabled: bool,
        explicit_output: Option<usize>,
    ) -> Self {
        let next_window = halve_context_window_on_overflow(self.context_window_tokens);
        Self::for_window(next_window, reasoning_enabled)
            .with_explicit_output_limit(explicit_output)
            .with_auto_compact_percent(Some(self.auto_compact_percent))
            .with_explicit_compact_threshold(self.explicit_compact_threshold_tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_window_output_limit_preserves_prompt_budget_for_compaction() {
        // Flint-like route: 262,144 context window and 262,144 max_output_tokens.
        let flint = ContextBudget::for_window(262_144, true).with_explicit_output_limit(Some(262_144));
        assert_eq!(flint.reserved_output_tokens, 262_144);
        assert_eq!(flint.compaction_output_headroom(), 32_768);
        assert_eq!(flint.prompt_token_limit(), 262_144 - 32_768 - 4_096);
        assert!(flint.auto_compact_threshold() > 160_000);

        // Inkling-like route: 1,048,576 context window and 943,718 max_output_tokens.
        let inkling = ContextBudget::for_window(1_048_576, true)
            .with_explicit_output_limit(Some(943_718));
        assert_eq!(inkling.reserved_output_tokens, 943_718);
        assert_eq!(inkling.prompt_token_limit(), 1_048_576 - 32_768 - 4_096);
        assert!(inkling.auto_compact_threshold() > 750_000);
    }

    #[test]
    fn clamp_output_limit_and_parse_basalt_overflow_message() {
        let qwen = ContextBudget::for_window(262_144, true)
            .with_explicit_output_limit(Some(131_072));
        assert_eq!(qwen.clamp_output_limit_for_input(10_000), 131_072);
        let mid = qwen.clamp_output_limit_for_input(140_000);
        assert_eq!(mid, 262_144 - 140_000 - 4_096);
        assert!(140_000 + mid <= 262_144);

        let err = "engine reported request exceeds the context window: prompt (142912 tokens) + max tokens (131072) exceeds the context (262144); requests are never truncated";
        assert_eq!(extract_context_limit_from_overflow_error(err), Some(262_144));
        assert_eq!(extract_prompt_tokens_from_overflow_error(err), Some(142_912));
    }

    #[test]
    fn micro_compact_threshold_triggers_earlier_than_default_85pct_summary() {
        let default_qwen = ContextBudget::for_window(262_144, true)
            .with_explicit_output_limit(Some(131_072));
        let limit = default_qwen.prompt_token_limit();
        assert_eq!(default_qwen.micro_compact_threshold(), limit * 75 / 100);
        assert_eq!(default_qwen.auto_compact_threshold(), limit * 85 / 100);
        assert!(default_qwen.micro_compact_threshold() < default_qwen.auto_compact_threshold());

        // When user explicitly configures a threshold below 75%, micro threshold matches it.
        let lower = default_qwen.with_auto_compact_percent(Some(65));
        assert_eq!(lower.micro_compact_threshold(), lower.auto_compact_threshold());
        assert_eq!(lower.micro_compact_threshold(), limit * 65 / 100);
    }
}
