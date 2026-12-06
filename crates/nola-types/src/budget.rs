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

/// Estimate total input tokens of a complete structured model request.
pub fn estimate_request_tokens(req: &StructuredModelRequest) -> usize {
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
    let tail: usize = req
        .ephemeral_tail_reminders
        .iter()
        .map(|r| estimate_text_tokens(&r.text).saturating_add(8))
        .sum();
    prefix
        .saturating_add(tools)
        .saturating_add(history)
        .saturating_add(tail)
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
    /// Percentage of `prompt_token_limit` at which auto-compaction triggers (default 75%).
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
            auto_compact_percent: 75,
            explicit_compact_threshold_tokens: None,
            compact_target_percent: 45,
        }
    }

    pub fn with_explicit_output_limit(mut self, max_output_tokens: Option<usize>) -> Self {
        if let Some(limit) = max_output_tokens.filter(|&v| v > 0) {
            let max_reserved = self
                .context_window_tokens
                .saturating_sub(self.safety_margin())
                .saturating_sub(1_024)
                .max(256)
                .min(self.context_window_tokens.saturating_sub(256).max(1));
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

    /// Maximum input prompt tokens available before hitting the provider window.
    pub fn prompt_token_limit(&self) -> usize {
        let hard_cap = self
            .context_window_tokens
            .saturating_sub(self.reserved_output_tokens)
            .max(1);
        self.context_window_tokens
            .saturating_sub(self.reserved_output_tokens)
            .saturating_sub(self.safety_margin())
            .max(1_024.min(hard_cap))
    }

    /// Auto-compaction threshold: uses per-model explicit token threshold when configured
    /// (safely clamped to `<= 92%` of `prompt_token_limit`), otherwise scales cleanly at
    /// `auto_compact_percent` (default 75%) of `prompt_token_limit`.
    pub fn auto_compact_threshold(&self) -> usize {
        let limit = self.prompt_token_limit();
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
        let auto_thresh = self.auto_compact_threshold();
        let clamped_auto = self.auto_compact_percent.clamp(50, 92);
        let pct = self
            .compact_target_percent
            .clamp(20, clamped_auto.saturating_sub(5).max(20)) as usize;
        let pct_target = self.prompt_token_limit().saturating_mul(pct) / 100;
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
    fn budget_scales_across_128k_262k_and_1m_windows() {
        let b128 = ContextBudget::for_window(128_000, false);
        assert_eq!(b128.reserved_output_tokens, 16_384);
        assert!(b128.auto_compact_threshold() > 75_000 && b128.auto_compact_threshold() < 85_000);

        let b262 = ContextBudget::for_window(262_144, true);
        assert_eq!(b262.reserved_output_tokens, 32_768);
        // 262K window triggers compaction around ~168K, NOT prematurely at 96K
        assert!(b262.auto_compact_threshold() > 160_000);

        let b1m = ContextBudget::for_window(1_000_000, true);
        assert!(b1m.auto_compact_threshold() > 700_000);

        // Authoritative 256K default & dynamic /2 overflow halving
        assert_eq!(resolve_context_window(None), 262_144);
        assert_eq!(resolve_context_window(Some(0)), 262_144);
        assert_eq!(resolve_context_window(Some(65_536)), 65_536);
        assert_eq!(halve_context_window_on_overflow(262_144), 131_072);
        assert_eq!(halve_context_window_on_overflow(131_072), 65_536);
        assert_eq!(halve_context_window_on_overflow(6_000), 4_096);
        assert_eq!(
            extract_context_limit_from_overflow_error(
                "This model's maximum context length is 131072 tokens. However, your messages resulted in 140000 tokens."
            ),
            Some(131_072)
        );
        assert_eq!(
            extract_context_limit_from_overflow_error(
                "prompt is too long: 215000 tokens > 200000 maximum"
            ),
            Some(200_000)
        );
        assert_eq!(
            extract_context_limit_from_overflow_error(
                "input token count (150000) exceeds the maximum number of tokens allowed (128,000)"
            ),
            Some(128_000)
        );
        assert_eq!(
            extract_context_limit_from_overflow_error(
                "request exceeds the available context size (32768)"
            ),
            Some(32_768)
        );
        // Exact limit beats blind halving when smaller than current window; falls back to /2 otherwise
        assert_eq!(
            next_context_window_on_overflow(
                262_144,
                Some("This model's maximum context length is 65536 tokens.")
            ),
            65_536
        );
        assert_eq!(
            next_context_window_on_overflow(
                65_536,
                Some("This model's maximum context length is 65536 tokens.")
            ),
            32_768
        );
        assert_eq!(
            next_context_window_on_overflow(262_144, Some("context_length_exceeded")),
            131_072
        );
        let halved = b262.halve_on_overflow(true, None);
        assert_eq!(halved.context_window_tokens, 131_072);
        assert!(halved.prompt_token_limit() < b262.prompt_token_limit());

        // Per-model explicit compaction threshold works independently of context window
        // (e.g. 1M context window with 128K compaction threshold) and clamps safely on /2 halving!
        let b1m_custom = b1m.with_explicit_compact_threshold(Some(128_000));
        assert_eq!(b1m_custom.context_window_tokens, 1_000_000);
        assert_eq!(b1m_custom.auto_compact_threshold(), 128_000);
        assert!(b1m_custom.compact_target_tokens() <= 76_800 && b1m_custom.compact_target_tokens() >= 60_000);

        let b262_high = b262.with_explicit_compact_threshold(Some(150_000));
        assert_eq!(b262_high.auto_compact_threshold(), 150_000);
        let b64_after_halves = b262_high
            .halve_on_overflow(true, None)
            .halve_on_overflow(true, None);
        assert_eq!(b64_after_halves.context_window_tokens, 65_536);
        assert!(
            b64_after_halves.auto_compact_threshold() < b64_after_halves.prompt_token_limit(),
            "explicit threshold must clamp safely below halved prompt limit"
        );
    }

    #[test]
    fn token_estimator_handles_cjk_and_ascii_accurately() {
        assert_eq!(estimate_text_tokens("abcdefgh"), 2);
        // 6 CJK chars should estimate >= 6 tokens (not 2 like chars/4!)
        assert_eq!(estimate_text_tokens("你好世界测试"), 6);
    }

    #[test]
    fn estimate_json_tokens_matches_serialized_walk_without_allocation() {
        let samples = vec![
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(false),
            serde_json::json!(0),
            serde_json::json!(-42),
            serde_json::json!(1234567890123456789i64),
            serde_json::json!(3.14159265),
            serde_json::json!(""),
            serde_json::json!("hello \"world\"\n\t\\path\u{0007}"),
            serde_json::json!("你好，世界！🚀"),
            serde_json::json!([]),
            serde_json::json!([1, "two", {"three": [true, false, null]}]),
            serde_json::json!({
                "tool": "edit_file",
                "args": {
                    "path": "src/main.rs",
                    "old_text": "fn a() {\n    println!(\"hi\");\n}",
                    "new_text": "fn a() {\n    println!(\"你好\");\n}",
                    "expected_replacements": 1
                }
            }),
        ];
        for sample in samples {
            let expected =
                estimate_text_tokens(&serde_json::to_string(&sample).unwrap()).saturating_add(4);
            assert_eq!(
                estimate_json_tokens(&sample),
                expected,
                "mismatch for sample {sample}"
            );
        }
    }

    #[test]
    fn assistant_token_estimate_never_double_counts_reasoning_with_continuation() {
        let reasoning_text = "x".repeat(4_000); // ~1,000 tokens
        let without_cont = HistoryMessage::Assistant {
            content: "ok".into(),
            reasoning: Some(reasoning_text.clone()),
            tool_calls: vec![],
            continuation: None,
        };
        let with_cont = HistoryMessage::Assistant {
            content: "ok".into(),
            reasoning: Some(reasoning_text.clone()),
            tool_calls: vec![],
            continuation: Some(crate::ProviderContinuation {
                protocol: crate::ModelProtocol::AnthropicMessages,
                model: "claude".into(),
                response_id: None,
                items: vec![
                    serde_json::json!({"type": "thinking", "thinking": reasoning_text, "signature": "sig"}),
                    serde_json::json!({"type": "text", "text": "ok"}),
                ],
            }),
        };
        let t_without = estimate_history_message_tokens(&without_cont);
        let t_with = estimate_history_message_tokens(&with_cont);
        // Must count continuation ONCE, never continuation + reasoning (which would be ~2x!)
        assert!(
            t_with < t_without.saturating_mul(3) / 2,
            "reasoning double-counted: without_cont={t_without}, with_cont={t_with}"
        );
    }

    #[test]
    fn continuation_estimator_ignores_opaque_encrypted_reasoning_blobs() {
        let huge_encrypted_blob = "gAAAAAB".to_string() + &"A".repeat(400_000);
        let msg = HistoryMessage::Assistant {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![],
            continuation: Some(crate::ProviderContinuation {
                protocol: crate::ModelProtocol::OpenAiResponses,
                model: "gpt-6-luna".into(),
                response_id: Some("resp_1".into()),
                items: vec![
                    serde_json::json!({
                        "type": "reasoning",
                        "id": "rs_1",
                        "summary": [],
                        "content": [],
                        "encrypted_content": huge_encrypted_blob,
                    }),
                    serde_json::json!({
                        "type": "function_call",
                        "call_id": "call_1",
                        "name": "read_file",
                        "arguments": "{\"path\":\"/app/main.py\"}",
                    }),
                ],
            }),
        };
        let tokens = estimate_history_message_tokens(&msg);
        assert!(
            tokens < 250,
            "400KB opaque encrypted_content must not inflate token estimate (got {tokens})"
        );
        assert!(
            tokens >= 40,
            "function_call and reasoning framing overhead must still be counted (got {tokens})"
        );
    }

    #[test]
    fn serde_roundtrip_all_payload_stream_and_protocol_variants() {
        let t = crate::ToolModelPayload::text("plain text");
        let t2: crate::ToolModelPayload =
            serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(t, t2);

        let d = crate::ModelStreamDelta::Text("hi".into());
        let d2: crate::ModelStreamDelta =
            serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(d, d2);

        for p in [
            crate::ModelProtocol::OpenAiChat,
            crate::ModelProtocol::OpenAiResponses,
            crate::ModelProtocol::AnthropicMessages,
            crate::ModelProtocol::SiwcResponses,
        ] {
            let s = serde_json::to_string(&p).unwrap();
            let back: crate::ModelProtocol = serde_json::from_str(&s).unwrap();
            assert_eq!(back, p);
            assert_eq!(crate::ModelProtocol::parse(p.as_str()), Some(p));
        }
    }
}
