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
                let cont_tokens: usize = cont.items.iter().map(estimate_json_tokens).sum();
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

/// Single authoritative context budget policy (no competing hardcoded ceilings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    pub context_window_tokens: usize,
    pub reserved_output_tokens: usize,
    /// Percentage of `prompt_token_limit` at which auto-compaction triggers (default 75%).
    pub auto_compact_percent: u8,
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

    /// Auto-compaction threshold scaling cleanly with window size (no arbitrary 96K cap).
    pub fn auto_compact_threshold(&self) -> usize {
        let pct = self.auto_compact_percent.clamp(50, 92) as usize;
        self.prompt_token_limit().saturating_mul(pct) / 100
    }

    /// Post-compaction target tokens.
    pub fn compact_target_tokens(&self) -> usize {
        let clamped_auto = self.auto_compact_percent.clamp(50, 92);
        let pct = self
            .compact_target_percent
            .clamp(20, clamped_auto.saturating_sub(5).max(20)) as usize;
        (self.prompt_token_limit().saturating_mul(pct) / 100)
            .min(self.auto_compact_threshold().saturating_sub(1).max(1))
    }

    /// History budget after subtracting fixed prefix + tool schemas overhead.
    pub fn history_budget(&self, fixed_overhead_tokens: usize, limit_tokens: usize) -> usize {
        limit_tokens.saturating_sub(fixed_overhead_tokens).max(512)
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
