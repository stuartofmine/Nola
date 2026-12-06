// SPDX-License-Identifier: Apache-2.0
//! Three-Tier Context Compaction Engine:
//! - Tier 1 (Zero-Cost Micro-Compaction):
//!   1A) Prunes stale `Assistant.reasoning` beyond the last 2 assistant turns + deduplicates
//!   superseded `read_file` observations (files re-read or mutated later).
//!   1B) Shrinks older oversized tool payloads while preserving `output_id` & key scalars
//!   (`exit_code`, `path`, `error`) so spilled files stay inspectable via `tool_output`.
//! - Tier 2 (Structured Working-State Summary Compaction):
//!   Preserves Initial User Goal, deduplicated Files Read/Modified, Commands & Exit Codes,
//!   Active Errors, and Prior Summary Highlights.
//! - Tier 3 (Emergency Hard-Limit Guard):
//!   Ensures history NEVER knowingly exceeds `prompt_token_limit()`, even when recent tool
//!   results are huge or `history.len() <= 6`, plus `compact_history_force` for reactive 400 recovery.

use std::collections::{BTreeMap, BTreeSet};

use nola_types::{
    estimate_history_message_tokens, sha256_hex, ContextBudget, HistoryMessage, ToolModelPayload,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const RECENT_TOOL_KEEP_COUNT: usize = 6;
const RECENT_REASONING_KEEP_COUNT: usize = 2;
const MICRO_COMPACT_CHAR_THRESHOLD: usize = 1_200;
const COMPACTION_LOOP_MAX_CONSECUTIVE_LOW_YIELD: usize = 3;
const COMPACTION_LOOP_MIN_REDUCTION_PCT: usize = 15;

/// Source-message lineage recorded whenever history messages are folded into a summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionSummaryMetadata {
    pub start_index: usize,
    pub end_index: usize,
    pub message_count: usize,
    pub source_sha256: String,
}

impl CompactionSummaryMetadata {
    pub fn from_slice(start_index: usize, slice: &[HistoryMessage]) -> Self {
        let serialized = serde_json::to_vec(slice).unwrap_or_default();
        Self {
            start_index,
            end_index: start_index.saturating_add(slice.len()),
            message_count: slice.len(),
            source_sha256: sha256_hex(&serialized),
        }
    }
}

/// Prevents infinite automatic compaction loops when repeated compactions fail to reclaim
/// at least 15% of the estimated token count (`consecutive_compactions >= 3`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CompactionLoopBreaker {
    pub consecutive_compactions: usize,
    pub automatic_compaction_blocked: bool,
}

impl CompactionLoopBreaker {
    pub fn is_blocked(&self) -> bool {
        self.automatic_compaction_blocked
    }

    /// Record an automatic compaction attempt. Returns `true` if automatic compaction is now blocked.
    pub fn record_attempt(&mut self, tokens_before: usize, tokens_after: usize) -> bool {
        if tokens_before == 0 {
            return self.automatic_compaction_blocked;
        }
        let saved = tokens_before.saturating_sub(tokens_after);
        let reduced_enough =
            saved.saturating_mul(100) >= tokens_before.saturating_mul(COMPACTION_LOOP_MIN_REDUCTION_PCT);
        if reduced_enough {
            self.consecutive_compactions = 0;
        } else {
            self.consecutive_compactions = self.consecutive_compactions.saturating_add(1);
            if self.consecutive_compactions >= COMPACTION_LOOP_MAX_CONSECUTIVE_LOW_YIELD {
                self.automatic_compaction_blocked = true;
            }
        }
        self.automatic_compaction_blocked
    }

    pub fn reset(&mut self) {
        self.consecutive_compactions = 0;
        self.automatic_compaction_blocked = false;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionReport {
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub micro_compacted_tools: usize,
    pub summary_compacted_messages: usize,
    pub lineage: Option<CompactionSummaryMetadata>,
}

impl CompactionReport {
    pub fn saved_tokens(&self) -> usize {
        self.tokens_before.saturating_sub(self.tokens_after)
    }
}

pub fn estimate_history_tokens(history: &[HistoryMessage]) -> usize {
    history.iter().map(estimate_history_message_tokens).sum()
}

pub type HistorySummarizer<'a> = &'a dyn Fn(&[HistoryMessage]) -> Option<String>;

/// Run Tier-1 -> Tier-2 -> Tier-3 compaction when estimated tokens exceed auto-compact trigger.
pub fn compact_history(
    history: &mut Vec<HistoryMessage>,
    budget: ContextBudget,
    fixed_overhead_tokens: usize,
    summarizer: Option<HistorySummarizer<'_>>,
) -> CompactionReport {
    compact_history_budgeted(history, budget, fixed_overhead_tokens, &|slice, _| summarizer.and_then(|f| f(slice)), false)
}

/// Force immediate compaction regardless of local token estimate (used for reactive HTTP 400
/// context-length-exceeded recovery when provider tokenizer counts higher than local heuristic).
pub fn compact_history_force(
    history: &mut Vec<HistoryMessage>,
    budget: ContextBudget,
    fixed_overhead_tokens: usize,
    summarizer: Option<HistorySummarizer<'_>>,
) -> CompactionReport {
    compact_history_budgeted(history, budget, fixed_overhead_tokens, &|slice, _| summarizer.and_then(|f| f(slice)), true)
}

pub(crate) fn compact_history_budgeted(
    history: &mut Vec<HistoryMessage>,
    budget: ContextBudget,
    fixed_overhead_tokens: usize,
    summarizer: &dyn Fn(&[HistoryMessage], usize) -> Option<String>,
    force: bool,
) -> CompactionReport {
    compact_history_with_flush(history, budget, fixed_overhead_tokens, summarizer, None, force)
}

pub(crate) fn compact_history_with_flush(
    history: &mut Vec<HistoryMessage>,
    budget: ContextBudget,
    fixed_overhead_tokens: usize,
    summarizer: &dyn Fn(&[HistoryMessage], usize) -> Option<String>,
    on_before_fold: Option<&dyn Fn(&[HistoryMessage])>,
    force: bool,
) -> CompactionReport {
    let tokens_before = estimate_history_tokens(history);
    let trigger = budget.history_budget(fixed_overhead_tokens, budget.auto_compact_threshold());
    let target = budget.history_budget(fixed_overhead_tokens, budget.compact_target_tokens());
    let hard_limit = budget.history_budget(fixed_overhead_tokens, budget.prompt_token_limit());

    if !force && tokens_before <= trigger {
        return CompactionReport {
            tokens_before,
            tokens_after: tokens_before,
            ..Default::default()
        };
    }

    let mut micro_compacted_tools = 0usize;

    // --- Tier 1A-1: Prune stale `Assistant.reasoning` beyond the last 2 assistant turns ---
    let assistant_indices: Vec<usize> = history
        .iter()
        .enumerate()
        .filter_map(|(i, m)| matches!(m, HistoryMessage::Assistant { .. }).then_some(i))
        .collect();
    let prune_asst_count = assistant_indices
        .len()
        .saturating_sub(RECENT_REASONING_KEEP_COUNT);
    for &idx in assistant_indices.iter().take(prune_asst_count) {
        if let HistoryMessage::Assistant {
            reasoning,
            continuation,
            ..
        } = &mut history[idx]
        {
            if reasoning.as_ref().is_some_and(|r| r.len() > 200) {
                *reasoning = None;
                strip_continuation_reasoning(continuation);
            } else if continuation.as_ref().is_some_and(has_continuation_reasoning) {
                strip_continuation_reasoning(continuation);
            }
        }
    }

    // --- Tier 1A-2: Deduplicate superseded `read_file` observations ---
    // Only collapse an earlier `read_file` if a later mutating tool (`write_file`, `edit_file`,
    // `multi_edit_file`, `delete_file`) modified that path OR a later `read_file` covered a
    // superset `(start_line, end_line)` / full-file read — never wipe earlier disjoint paginated ranges.
    #[derive(Default)]
    struct LaterFileCoverage {
        full_or_mutated: bool,
        line_ranges: Vec<(u64, u64)>,
    }
    let mut later_coverage: BTreeMap<String, LaterFileCoverage> = BTreeMap::new();
    for msg in history.iter_mut().rev() {
        if let HistoryMessage::Tool {
            tool_name,
            payload,
            media,
            ..
        } = msg
        {
            let val = payload.to_model_value();
            let path = val
                .get("path")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            if matches!(
                tool_name.as_str(),
                "write_file" | "edit_file" | "multi_edit_file" | "delete_file"
            ) {
                if let Some(p) = path {
                    later_coverage.entry(p).or_default().full_or_mutated = true;
                }
            } else if tool_name == "read_file" {
                if let Some(p) = path {
                    let start_line = val.get("start_line").and_then(Value::as_u64);
                    let end_line = val.get("end_line").and_then(Value::as_u64);
                    let has_byte_range =
                        val.get("start_byte").is_some() || val.get("end_byte").is_some();
                    let is_full_line_read = start_line == Some(1)
                        && val.get("truncated").and_then(Value::as_bool) == Some(false);
                    let entry = later_coverage.entry(p.clone()).or_default();
                    let superseded = match (start_line, end_line) {
                        (Some(s), Some(e)) => {
                            entry.full_or_mutated
                                || entry
                                    .line_ranges
                                    .iter()
                                    .any(|&(later_s, later_e)| later_s <= s && later_e >= e)
                        }
                        _ => entry.full_or_mutated,
                    };
                    if superseded {
                        let serialized_len = payload.to_model_string().len();
                        if serialized_len > 300 {
                            *payload = ToolModelPayload::structured(
                                json!({
                                    "compacted": true,
                                    "reason": "superseded_by_newer_read_or_edit",
                                    "tool": "read_file",
                                    "path": p,
                                    "original_bytes": serialized_len,
                                }),
                                format!("Superseded earlier read of {p}"),
                            );
                            media.clear();
                            micro_compacted_tools += 1;
                        }
                    } else {
                        match (start_line, end_line) {
                            (Some(s), Some(e)) => {
                                if is_full_line_read {
                                    entry.full_or_mutated = true;
                                } else {
                                    entry.line_ranges.push((s, e));
                                }
                            }
                            _ if has_byte_range => {}
                            _ => {
                                entry.full_or_mutated = true;
                            }
                        }
                    }
                }
            }
        }
    }

    // --- Tier 1B: Zero-cost Micro-Compaction on older oversized tool payloads ---
    let tool_indices: Vec<usize> = history
        .iter()
        .enumerate()
        .filter_map(|(i, m)| matches!(m, HistoryMessage::Tool { .. }).then_some(i))
        .collect();
    let keep_recent_tools = if force { 2 } else { RECENT_TOOL_KEEP_COUNT };
    let eligible_count = tool_indices.len().saturating_sub(keep_recent_tools);

    for &idx in tool_indices.iter().take(eligible_count) {
        if shrink_tool_message(&mut history[idx], MICRO_COMPACT_CHAR_THRESHOLD, 240) {
            micro_compacted_tools += 1;
        }
    }

    let after_tier1 = estimate_history_tokens(history);
    if !force && after_tier1 <= target {
        return CompactionReport {
            tokens_before,
            tokens_after: after_tier1,
            micro_compacted_tools,
            summary_compacted_messages: 0,
            lineage: None,
        };
    }

    // --- Tier 2: Structured Working-State Summary Compaction ---
    // Dynamically select the split point by tail token budget (~28% of target history budget,
    // or ~12% under force compaction) while strictly preserving atomic Assistant+Tool pairs.
    let mut summary_compacted_messages = 0usize;
    let mut lineage: Option<CompactionSummaryMetadata> = None;
    let tail_budget_tokens = if force {
        (target / 10).max(128)
    } else {
        ((target * 25) / 100).min(hard_limit / 2).max(256)
    };
    let min_keep = if force { 2 } else { 4 };
    let max_keep = if force {
        2
    } else {
        (history.len() / 2).clamp(min_keep, 10)
    };
    let split_idx = choose_tail_split_index(history, tail_budget_tokens, min_keep, max_keep);
    if split_idx >= 2 && !matches!(history.get(split_idx), Some(HistoryMessage::Tool { .. })) {
        let old_slice = &history[..split_idx];
        if let Some(flush) = on_before_fold {
            flush(old_slice);
        }
        let meta = CompactionSummaryMetadata::from_slice(0, old_slice);
        let ledger = extract_working_state_ledger(old_slice);
        let total_target = tokens_before.saturating_add(fixed_overhead_tokens) / 2;
        let retained = summarized_history(history, split_idx, &meta, "");
        let summary_budget = total_target
            .saturating_sub(fixed_overhead_tokens)
            .saturating_sub(estimate_history_tokens(&retained))
            .clamp(1, 2048);
        let summary_text = match summarizer(old_slice, summary_budget)
            .filter(|s| !s.trim().is_empty())
        {
            Some(llm_text) => format_merged_working_state_summary(&ledger, Some(&llm_text)),
            None => format_merged_working_state_summary(&ledger, None),
        };

        let candidate = summarized_history(history, split_idx, &meta, &summary_text);

        let after_tier2 = estimate_history_tokens(&candidate);
        if after_tier2 < after_tier1 {
            *history = candidate;
            summary_compacted_messages = split_idx;
            lineage = Some(meta);
        }
    }

    // --- Tier 3: Emergency Hard-Limit Guard (NEVER knowingly exceed prompt_token_limit!) ---
    let mut current_tokens = estimate_history_tokens(history);
    if force || current_tokens > hard_limit {
        // 3A: Strip all remaining reasoning in history (and continuation reasoning items!)
        for msg in history.iter_mut() {
            if let HistoryMessage::Assistant {
                reasoning,
                continuation,
                ..
            } = msg
            {
                *reasoning = None;
                strip_continuation_reasoning(continuation);
            }
        }
        // 3B: Shrink even recent oversized tool payloads (preserving output_id, exit_code, path, head+tail)
        for msg in history.iter_mut() {
            if shrink_tool_message(msg, 800, 400) {
                micro_compacted_tools += 1;
            }
        }
        current_tokens = estimate_history_tokens(history);
    }

    // 3C: If STILL over hard_limit (e.g. massive user message or huge assistant turn), keep only
    // compacted summary + latest turn boundary!
    if current_tokens > hard_limit && history.len() > 2 {
        let mut cut = history.len().saturating_sub(2);
        while cut > 0 && matches!(history.get(cut), Some(HistoryMessage::Tool { .. })) {
            cut -= 1;
        }
        if cut >= 1 && !matches!(history.get(cut), Some(HistoryMessage::Tool { .. })) {
            if let Some(flush) = on_before_fold {
                flush(&history[..cut]);
            }
            let meta = CompactionSummaryMetadata::from_slice(0, &history[..cut]);
            let ledger = extract_working_state_ledger(&history[..cut]);
            let summary_text = format_merged_working_state_summary(&ledger, None);
            let trimmed = summarized_history(history, cut, &meta, &summary_text);
            if estimate_history_tokens(&trimmed) < current_tokens {
                *history = trimmed;
                summary_compacted_messages = summary_compacted_messages.saturating_add(cut);
                lineage = Some(meta);
            }
        }
    }

    // 3D: Head+tail truncation fallback for single massive messages when STILL over hard_limit
    // or when force-compacting made no progress on an oversized message.
    current_tokens = estimate_history_tokens(history);
    if current_tokens > hard_limit || (force && current_tokens >= tokens_before && current_tokens > 256) {
        let target_tokens = if current_tokens > hard_limit {
            hard_limit.max(256)
        } else {
            (current_tokens / 2).max(256)
        };
        truncate_massive_messages(history, target_tokens);
    }

    let tokens_after = estimate_history_tokens(history);
    CompactionReport {
        tokens_before,
        tokens_after,
        micro_compacted_tools,
        summary_compacted_messages,
        lineage,
    }
}

fn summarized_history(
    history: &[HistoryMessage],
    cut: usize,
    meta: &CompactionSummaryMetadata,
    summary: &str,
) -> Vec<HistoryMessage> {
    let mut result = Vec::with_capacity(history.len() - cut + 2);
    result.push(HistoryMessage::User {
        content: format!(
            "<compacted_history_summary>\n[lineage: messages={} range={}..{} sha256={}]\n{summary}\n</compacted_history_summary>",
            meta.message_count, meta.start_index, meta.end_index, &meta.source_sha256[..16]
        ),
        media: Vec::new(),
    });
    // A long sequence of tool calls can move its originating request outside the retained tail.
    // Keep that request verbatim so a lossy summary cannot change the current operation or target.
    let last_user = history.iter().rposition(|message| matches!(message, HistoryMessage::User { .. }));
    if let Some(index) = last_user.filter(|index| *index < cut) {
        let is_previous_summary = index == 0 && matches!(
            &history[index], HistoryMessage::User { content, .. }
                if content.starts_with("<compacted_history_summary>\n[lineage:")
                    && content.ends_with("</compacted_history_summary>")
        );
        if !is_previous_summary {
            result.push(history[index].clone());
        }
    }
    result.extend_from_slice(&history[cut..]);
    result
}

fn has_continuation_reasoning(cont: &nola_types::ProviderContinuation) -> bool {
    cont.items.iter().any(|item| {
        let t = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let is_thought = item
            .get("thought")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        matches!(t, "thinking" | "redacted_thinking" | "reasoning") || is_thought
    })
}

fn strip_continuation_reasoning(continuation: &mut Option<nola_types::ProviderContinuation>) {
    if let Some(cont) = continuation {
        // Responses item IDs refer to a specific provider-side reasoning chain.
        // Prune that replay as a unit. Normalized tool calls and call_ids remain in history.
        if matches!(cont.protocol, nola_types::ModelProtocol::OpenAiResponses | nola_types::ModelProtocol::SiwcResponses)
            && has_continuation_reasoning(cont)
        {
            *continuation = None;
            return;
        }
        cont.items.retain(|item| {
            let t = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let is_thought = item
                .get("thought")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            !matches!(t, "thinking" | "redacted_thinking" | "reasoning") && !is_thought
        });
        if cont.items.is_empty() {
            *continuation = None;
        }
    }
}

fn head_tail_truncate(text: &str, max_chars: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 64 {
        return None;
    }
    let keep_head = (max_chars * 2) / 3;
    let keep_tail = max_chars.saturating_sub(keep_head).max(16);
    let dropped = chars.len().saturating_sub(keep_head + keep_tail);
    let head: String = chars[..keep_head].iter().collect();
    let tail: String = chars[chars.len().saturating_sub(keep_tail)..].iter().collect();
    Some(format!(
        "{head}\n... [truncated {dropped} chars for context budget] ...\n{tail}"
    ))
}

fn truncate_massive_messages(history: &mut [HistoryMessage], target_tokens: usize) {
    if history.is_empty() {
        return;
    }
    let per_msg_token_budget = (target_tokens / history.len().max(1)).max(128);
    // Conservative char budget (assuming worst-case ~2 chars/token for mixed CJK/ASCII)
    let max_chars = per_msg_token_budget.saturating_mul(2).max(256);
    for msg in history.iter_mut() {
        if estimate_history_message_tokens(msg) <= per_msg_token_budget {
            continue;
        }
        match msg {
            HistoryMessage::User { content, media } => {
                if let Some(truncated) = head_tail_truncate(content, max_chars) {
                    *content = truncated;
                }
                if estimate_history_message_tokens(&HistoryMessage::User {
                    content: content.clone(),
                    media: media.clone(),
                }) > per_msg_token_budget
                {
                    media.clear();
                }
            }
            HistoryMessage::Assistant {
                content,
                reasoning,
                continuation,
                ..
            } => {
                *reasoning = None;
                *continuation = None;
                if let Some(truncated) = head_tail_truncate(content, max_chars) {
                    *content = truncated;
                }
            }
            HistoryMessage::Tool {
                tool_name,
                payload,
                media,
                ..
            } => {
                media.clear();
                let serialized = payload.to_model_string();
                if let Some(truncated) = head_tail_truncate(&serialized, max_chars) {
                    let summary: String = payload.ui_summary().chars().take(160).collect();
                    *payload = ToolModelPayload::structured(
                        json!({
                            "compacted": true,
                            "tool": tool_name,
                            "original_bytes": serialized.len(),
                            "preview": truncated
                        }),
                        summary,
                    );
                }
            }
        }
    }
}

/// Shrink an oversized `HistoryMessage::Tool` while preserving `output_id` and key scalars!
fn shrink_tool_message(
    msg: &mut HistoryMessage,
    char_threshold: usize,
    preview_chars: usize,
) -> bool {
    let HistoryMessage::Tool {
        tool_name,
        payload,
        media,
        ..
    } = msg
    else {
        return false;
    };
    let serialized = payload.to_model_string();
    if serialized.len() <= char_threshold && media.is_empty() {
        return false;
    }
    let val = payload.to_model_value();
    let summary: String = payload.ui_summary().chars().take(160).collect();
    let preview: String = serialized.chars().take(preview_chars).collect();
    let mut compact = serde_json::Map::new();
    compact.insert("compacted".into(), Value::Bool(true));
    compact.insert("tool".into(), Value::String(tool_name.clone()));
    compact.insert("original_bytes".into(), json!(serialized.len()));
    // Preserve critical references & scalar outcomes across micro-compaction!
    if let Some(obj) = val.as_object() {
        for key in ["output_id", "path", "exit_code", "error", "count", "status"] {
            if let Some(v) = obj.get(key) {
                if !v.is_object() && !v.is_array() {
                    compact.insert(key.to_string(), v.clone());
                }
            }
        }
    }
    compact.insert("summary".into(), Value::String(summary.clone()));
    compact.insert("preview".into(), Value::String(preview));
    *payload = ToolModelPayload::structured(Value::Object(compact), summary);
    media.clear();
    true
}

/// Choose a Tier-2 compaction split index by retaining a recent tail up to `tail_token_budget`
/// (and at least `min_keep_messages` when history allows), without ever splitting an
/// `Assistant(tool_calls)` from its matching `Tool` result messages.
fn choose_tail_split_index(
    history: &[HistoryMessage],
    tail_token_budget: usize,
    min_keep_messages: usize,
    max_keep_messages: usize,
) -> usize {
    if history.len() <= min_keep_messages {
        return 0;
    }
    let max_keep = max_keep_messages.max(min_keep_messages).min(history.len().saturating_sub(2));
    if max_keep == 0 {
        return 0;
    }
    let mut kept_tokens = 0usize;
    let mut kept_msgs = 0usize;
    let mut split_idx = history.len();
    for idx in (0..history.len()).rev() {
        if kept_msgs >= max_keep {
            break;
        }
        let tok = estimate_history_message_tokens(&history[idx]);
        if kept_msgs >= min_keep_messages && kept_tokens.saturating_add(tok) > tail_token_budget {
            break;
        }
        kept_tokens = kept_tokens.saturating_add(tok);
        kept_msgs += 1;
        split_idx = idx;
        if kept_msgs >= min_keep_messages
            && kept_tokens >= tail_token_budget / 2
            && matches!(history[idx], HistoryMessage::User { .. })
            && idx >= 2
        {
            break;
        }
    }
    // Never leave fewer than 2 messages to fold, and never orphan a Tool message.
    while split_idx > 0 && matches!(history.get(split_idx), Some(HistoryMessage::Tool { .. })) {
        split_idx -= 1;
    }
    split_idx
}

const WORKING_STATE_OPEN: &str = "<working_state_json>";
const WORKING_STATE_CLOSE: &str = "</working_state_json>";

/// Structured rolling working-state ledger carried forward losslessly across N compactions,
/// eliminating "photocopy of a photocopy" drift on long multi-step sessions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkingStateLedger {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    narrative: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    files_modified: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    files_read: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    output_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
    #[serde(default)]
    compacted_message_total: usize,
}

impl WorkingStateLedger {
    fn merge_prior(&mut self, prior: WorkingStateLedger) {
        if self.goal.is_none() {
            self.goal = prior.goal;
        }
        if self.narrative.is_none() {
            self.narrative = prior.narrative;
        }
        for c in prior.constraints {
            push_unique_bounded(&mut self.constraints, c, 10);
        }
        self.files_modified.extend(prior.files_modified);
        self.files_read.extend(prior.files_read);
        self.output_ids.extend(prior.output_ids);
        for cmd in prior.commands {
            push_unique_bounded(&mut self.commands, cmd, 10);
        }
        for err in prior.errors {
            push_unique_bounded(&mut self.errors, err, 6);
        }
        self.compacted_message_total = self
            .compacted_message_total
            .saturating_add(prior.compacted_message_total);
    }
}

fn push_unique_bounded(vec: &mut Vec<String>, val: String, max_len: usize) {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return;
    }
    if vec.iter().any(|existing| existing == trimmed) {
        return;
    }
    vec.push(trimmed.to_string());
    if vec.len() > max_len {
        let drop_n = vec.len() - max_len;
        vec.drain(..drop_n);
    }
}

fn is_constraint_directive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("must ")
        || lower.contains("never ")
        || lower.contains("do not ")
        || lower.contains("don't ")
        || lower.contains("prefer ")
        || lower.contains("always ")
        || text.contains("必须")
        || text.contains("不要")
        || text.contains("不能")
        || text.contains("记住")
        || text.contains("偏好")
        || text.contains("统一")
}

fn parse_prior_working_state(content: &str) -> Option<WorkingStateLedger> {
    let start = content.find(WORKING_STATE_OPEN)? + WORKING_STATE_OPEN.len();
    let end = content[start..].find(WORKING_STATE_CLOSE)? + start;
    serde_json::from_str::<WorkingStateLedger>(content[start..end].trim()).ok()
}

fn extract_working_state_ledger(slice: &[HistoryMessage]) -> WorkingStateLedger {
    let mut ledger = WorkingStateLedger::default();
    let mut prior_highlights: Vec<String> = Vec::new();
    let mut folded_fresh = 0usize;

    for (idx, msg) in slice.iter().enumerate() {
        match msg {
            HistoryMessage::User { content, .. } => {
                if let Some(inner) = content
                    .trim()
                    .strip_prefix("<compacted_history_summary>")
                    .and_then(|s| s.strip_suffix("</compacted_history_summary>"))
                {
                    if let Some(prior) = parse_prior_working_state(inner) {
                        ledger.merge_prior(prior);
                    } else {
                        for l in inner.lines().map(str::trim).filter(|l| !l.is_empty()).take(10) {
                            if !l.starts_with("[lineage:") {
                                prior_highlights.push(l.chars().take(180).collect());
                            }
                        }
                    }
                } else {
                    folded_fresh += 1;
                    let flat: String = content
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if idx == 0 && ledger.goal.is_none() && !flat.is_empty() {
                        ledger.goal = Some(flat.chars().take(500).collect());
                    } else if !flat.is_empty() {
                        if is_constraint_directive(&flat) {
                            push_unique_bounded(
                                &mut ledger.constraints,
                                flat.chars().take(200).collect(),
                                10,
                            );
                        } else {
                            push_unique_bounded(
                                &mut ledger.notes,
                                format!("User: {}", flat.chars().take(180).collect::<String>()),
                                8,
                            );
                        }
                    }
                }
            }
            HistoryMessage::Assistant {
                content,
                tool_calls,
                ..
            } => {
                folded_fresh += 1;
                for tc in tool_calls {
                    if tc.name == "bash" {
                        if let Some(cmd) = tc.arguments.get("command").and_then(|v| v.as_str()) {
                            let short: String =
                                cmd.lines().next().unwrap_or("").chars().take(100).collect();
                            push_unique_bounded(&mut ledger.commands, short, 10);
                        }
                    } else if matches!(
                        tc.name.as_str(),
                        "write_file" | "edit_file" | "multi_edit_file" | "delete_file"
                    ) {
                        if let Some(p) = tc.arguments.get("path").and_then(|v| v.as_str()) {
                            ledger.files_modified.insert(p.to_string());
                        }
                    } else if tc.name == "read_file" {
                        if let Some(p) = tc.arguments.get("path").and_then(|v| v.as_str()) {
                            ledger.files_read.insert(p.to_string());
                        }
                    }
                }
                if tool_calls.is_empty() && !content.trim().is_empty() {
                    let first: String = content
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(160)
                        .collect();
                    push_unique_bounded(&mut ledger.notes, format!("Assistant: {first}"), 8);
                }
            }
            HistoryMessage::Tool {
                tool_name,
                payload,
                is_error,
                ..
            } => {
                folded_fresh += 1;
                let val = payload.to_model_value();
                if let Some(oid) = val.get("output_id").and_then(|v| v.as_str()) {
                    ledger.output_ids.insert(format!("{tool_name}:{oid}"));
                }
                if *is_error {
                    let summary: String = payload.ui_summary().chars().take(140).collect();
                    push_unique_bounded(&mut ledger.errors, format!("{tool_name}: {summary}"), 6);
                }
            }
        }
    }

    ledger.compacted_message_total = ledger.compacted_message_total.saturating_add(folded_fresh);
    for h in prior_highlights {
        push_unique_bounded(&mut ledger.notes, h, 8);
    }
    ledger
}

fn format_merged_working_state_summary(
    ledger: &WorkingStateLedger,
    llm_narrative: Option<&str>,
) -> String {
    let mut sections = Vec::new();
    let effective_narrative = llm_narrative
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ledger.narrative.as_deref().map(str::trim).filter(|s| !s.is_empty()));
    let has_llm = effective_narrative.is_some();
    if let Some(narrative) = effective_narrative {
        sections.push(narrative.to_string());
    } else {
        sections.push(format!(
            "Compacted {} earlier messages:",
            ledger.compacted_message_total
        ));
    }
    if let Some(ref goal) = ledger.goal {
        let clipped_goal: String = if has_llm {
            goal.chars().take(240).collect()
        } else {
            goal.clone()
        };
        sections.push(format!("Goal: {clipped_goal}"));
    }
    if !ledger.constraints.is_empty() {
        sections.push(format!("Constraints: {}", ledger.constraints.join(" | ")));
    }
    if !ledger.files_modified.is_empty() {
        let list: Vec<&str> = ledger
            .files_modified
            .iter()
            .take(24)
            .map(String::as_str)
            .collect();
        sections.push(format!("Files Modified: {}", list.join(", ")));
    }
    if !has_llm && !ledger.files_read.is_empty() {
        let list: Vec<&str> = ledger
            .files_read
            .iter()
            .take(20)
            .map(String::as_str)
            .collect();
        sections.push(format!("Files Read: {}", list.join(", ")));
    }
    if !ledger.output_ids.is_empty() {
        let list: Vec<&str> = ledger
            .output_ids
            .iter()
            .take(12)
            .map(String::as_str)
            .collect();
        sections.push(format!("Spilled Output IDs: {}", list.join(", ")));
    }
    if !has_llm {
        if !ledger.commands.is_empty() {
            sections.push(format!("Recent Commands: {}", ledger.commands.join(" ; ")));
        }
        if !ledger.errors.is_empty() {
            sections.push(format!("Errors Seen: {}", ledger.errors.join(" | ")));
        }
        for n in &ledger.notes {
            sections.push(format!("- {n}"));
        }
    }
    // Embed a lean machine-readable hard-fact anchor (excluding verbose prose notes/commands)
    // so repeated compactions merge Goal/Constraints/Modified Files/Output IDs losslessly.
    let anchor = WorkingStateLedger {
        goal: ledger.goal.as_ref().map(|g| g.chars().take(240).collect()),
        narrative: effective_narrative.map(|n| n.chars().take(600).collect()),
        constraints: ledger.constraints.clone(),
        files_modified: ledger.files_modified.clone(),
        files_read: if has_llm {
            BTreeSet::new()
        } else {
            ledger.files_read.iter().take(12).cloned().collect()
        },
        output_ids: ledger.output_ids.clone(),
        commands: Vec::new(),
        errors: ledger.errors.iter().rev().take(3).rev().cloned().collect(),
        notes: Vec::new(),
        compacted_message_total: ledger.compacted_message_total,
    };
    if let Ok(state_json) = serde_json::to_string(&anchor) {
        sections.push(format!(
            "{WORKING_STATE_OPEN}{state_json}{WORKING_STATE_CLOSE}"
        ));
    }
    sections.join("\n")
}

#[cfg(test)]
mod compaction_pairing_tests {
    use super::*;
    use nola_types::ModelToolCall;

    fn make_tool_call(call_id: &str, name: &str, path: &str) -> ModelToolCall {
        ModelToolCall {
            call_id: call_id.into(),
            name: name.into(),
            arguments: json!({ "path": path }),
        }
    }

    fn make_tool_result(call_id: &str, name: &str, body: String) -> HistoryMessage {
        HistoryMessage::Tool {
            call_id: call_id.into(),
            tool_name: name.into(),
            payload: ToolModelPayload::text(body),
            is_error: false,
            media: vec![],
        }
    }

    /// Strict invariant check: every `Assistant` with `tool_calls` must be immediately
    /// followed by matching `Tool` messages covering all declared `call_id`s, and NO
    /// orphaned `Tool` message may exist anywhere in the compacted history.
    fn assert_valid_tool_call_pairing(history: &[HistoryMessage]) {
        let mut expected_call_ids: BTreeSet<String> = BTreeSet::new();
        for (idx, msg) in history.iter().enumerate() {
            match msg {
                HistoryMessage::User { .. } => {
                    assert!(
                        expected_call_ids.is_empty(),
                        "unmatched assistant tool_calls {:?} before User at index {idx}",
                        expected_call_ids
                    );
                }
                HistoryMessage::Assistant { tool_calls, .. } => {
                    assert!(
                        expected_call_ids.is_empty(),
                        "unmatched assistant tool_calls {:?} before next Assistant at index {idx}",
                        expected_call_ids
                    );
                    for tc in tool_calls {
                        expected_call_ids.insert(tc.call_id.clone());
                    }
                }
                HistoryMessage::Tool { call_id, .. } => {
                    assert!(
                        expected_call_ids.remove(call_id),
                        "orphaned or duplicate Tool result call_id='{call_id}' at index {idx}"
                    );
                }
            }
        }
        assert!(
            expected_call_ids.is_empty(),
            "trailing assistant tool_calls without matching Tool results: {:?}",
            expected_call_ids
        );
    }

    #[test]
    fn tier3_mid_tool_batch_compaction_preserves_assistant_tool_pairing() {
        // Construct a history of length 8 where:
        // - Tier 2 (keep_recent=6) lands at split_idx=2 (Tool c1) -> walks back to split_idx=1 (< 2, skipped!)
        // - Tier 3C (cut = len - 2 = 6) lands right in the middle of the 3-call tool batch [c3, c4, c5]!
        // Heavy assistant content ensures `current_tokens > hard_limit` even after Tier 3A/3B shrink tool payloads.
        let mut history = vec![
            HistoryMessage::User {
                content: "Inspect all modules and summarize issues".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "Batch 1 analysis: ".to_string() + &"alpha ".repeat(1_500),
                reasoning: Some("old reasoning ".repeat(200)),
                tool_calls: vec![
                    make_tool_call("c1", "read_file", "src/a.rs"),
                    make_tool_call("c2", "read_file", "src/b.rs"),
                ],
                continuation: None,
            },
            make_tool_result("c1", "read_file", "a_content ".repeat(400)),
            make_tool_result("c2", "read_file", "b_content ".repeat(400)),
            HistoryMessage::Assistant {
                content: "Batch 2 analysis: ".to_string() + &"beta ".repeat(1_500),
                reasoning: Some("recent reasoning ".repeat(200)),
                tool_calls: vec![
                    make_tool_call("c3", "read_file", "src/c.rs"),
                    make_tool_call("c4", "read_file", "src/d.rs"),
                    make_tool_call("c5", "read_file", "src/e.rs"),
                ],
                continuation: None,
            },
            make_tool_result("c3", "read_file", "c_content ".repeat(400)),
            make_tool_result("c4", "read_file", "d_content ".repeat(400)),
            make_tool_result("c5", "read_file", "e_content ".repeat(400)),
        ];

        assert_valid_tool_call_pairing(&history);

        // Tight budget forces Tier 3C hard-limit truncation (hard_limit ~ 1_500 tokens).
        let budget = ContextBudget::for_window(4_096, false);
        let report = compact_history(&mut history, budget, 1_500, None);
        assert!(
            report.summary_compacted_messages >= 4,
            "expected Tier 3C to compact earlier batch (got {})",
            report.summary_compacted_messages
        );

        assert_valid_tool_call_pairing(&history);

        // The retained multi-tool batch [c3, c4, c5] must be completely intact.
        let retained_tool_ids: Vec<&str> = history
            .iter()
            .filter_map(|m| match m {
                HistoryMessage::Tool { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(retained_tool_ids, vec!["c3", "c4", "c5"]);

        // Now force-compact again when the cut boundary lands inside the retained [c3, c4, c5] batch.
        let _forced = compact_history_force(&mut history, budget, 1_500, None);
        assert_valid_tool_call_pairing(&history);
    }

    #[test]
    fn tier3_mid_tool_batch_with_trailing_assistant_preserves_pairing() {
        // History of length 9 where Tier 3C cut = 7 lands on Tool(c5) right before a trailing Assistant message.
        let mut history = vec![
            HistoryMessage::User {
                content: "Audit repository".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "Step 1 ".to_string() + &"lorem ".repeat(1_200),
                reasoning: None,
                tool_calls: vec![
                    make_tool_call("c1", "read_file", "src/1.rs"),
                    make_tool_call("c2", "read_file", "src/2.rs"),
                ],
                continuation: None,
            },
            make_tool_result("c1", "read_file", "res1 ".repeat(300)),
            make_tool_result("c2", "read_file", "res2 ".repeat(300)),
            HistoryMessage::Assistant {
                content: "Step 2 ".to_string() + &"ipsum ".repeat(1_200),
                reasoning: None,
                tool_calls: vec![
                    make_tool_call("c3", "read_file", "src/3.rs"),
                    make_tool_call("c4", "read_file", "src/4.rs"),
                    make_tool_call("c5", "read_file", "src/5.rs"),
                ],
                continuation: None,
            },
            make_tool_result("c3", "read_file", "res3 ".repeat(300)),
            make_tool_result("c4", "read_file", "res4 ".repeat(300)),
            make_tool_result("c5", "read_file", "res5 ".repeat(300)),
            HistoryMessage::Assistant {
                content: "Final summary after reading all files.".into(),
                reasoning: None,
                tool_calls: vec![],
                continuation: None,
            },
        ];

        assert_valid_tool_call_pairing(&history);
        let budget = ContextBudget::for_window(4_096, false);
        let _ = compact_history(&mut history, budget, 1_500, None);
        assert_valid_tool_call_pairing(&history);
    }

    #[test]
    fn p1_13_tier1a2_preserves_disjoint_paginated_reads_and_dedups_supersets_or_mutations() {
        let big_chunk = "line content ".repeat(100); // > 300 bytes
        let mut history = vec![
            HistoryMessage::User {
                content: "Inspect paginated file".into(),
                media: vec![],
            },
            // Read 1: lines 1-100 of paginated.rs (disjoint from later 101-200 -> MUST survive)
            HistoryMessage::Tool {
                call_id: "r1".into(),
                tool_name: "read_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({
                        "path": "paginated.rs",
                        "start_line": 1,
                        "end_line": 100,
                        "total_lines": 200,
                        "truncated": true,
                        "content": format!("PAGE_1 {big_chunk}"),
                    }),
                    "Read paginated.rs 1-100",
                ),
                media: vec![],
            },
            // Read 2: lines 101-200 of paginated.rs
            HistoryMessage::Tool {
                call_id: "r2".into(),
                tool_name: "read_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({
                        "path": "paginated.rs",
                        "start_line": 101,
                        "end_line": 200,
                        "total_lines": 200,
                        "truncated": false,
                        "content": format!("PAGE_2 {big_chunk}"),
                    }),
                    "Read paginated.rs 101-200",
                ),
                media: vec![],
            },
            // Read 3: lines 10-50 of superset.rs (covered by later 1-100 -> MUST collapse)
            HistoryMessage::Tool {
                call_id: "r3".into(),
                tool_name: "read_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({
                        "path": "superset.rs",
                        "start_line": 10,
                        "end_line": 50,
                        "total_lines": 200,
                        "truncated": true,
                        "content": format!("SUB_RANGE {big_chunk}"),
                    }),
                    "Read superset.rs 10-50",
                ),
                media: vec![],
            },
            // Read 4: lines 1-100 of superset.rs
            HistoryMessage::Tool {
                call_id: "r4".into(),
                tool_name: "read_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({
                        "path": "superset.rs",
                        "start_line": 1,
                        "end_line": 100,
                        "total_lines": 200,
                        "truncated": true,
                        "content": format!("SUPER_RANGE {big_chunk}"),
                    }),
                    "Read superset.rs 1-100",
                ),
                media: vec![],
            },
            // Read 5: lines 1-50 of mutated.rs (followed by edit_file -> MUST collapse)
            HistoryMessage::Tool {
                call_id: "r5".into(),
                tool_name: "read_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({
                        "path": "mutated.rs",
                        "start_line": 1,
                        "end_line": 50,
                        "total_lines": 50,
                        "truncated": false,
                        "content": format!("BEFORE_EDIT {big_chunk}"),
                    }),
                    "Read mutated.rs 1-50",
                ),
                media: vec![],
            },
            // Mutate mutated.rs
            HistoryMessage::Tool {
                call_id: "e1".into(),
                tool_name: "edit_file".into(),
                is_error: false,
                payload: ToolModelPayload::structured(
                    json!({"path": "mutated.rs", "edited": true}),
                    "Edited mutated.rs",
                ),
                media: vec![],
            },
        ];

        // Trigger Tier 1 cleanly so it returns right after Tier 1 without hitting Tier 2/3.
        let tokens_before = estimate_history_tokens(&history);
        let budget = ContextBudget::for_window(4_096, false);
        let overhead = budget.auto_compact_threshold().saturating_sub(tokens_before) + 20;
        let report = compact_history(&mut history, budget, overhead, None);
        assert_eq!(report.micro_compacted_tools, 2);

        let by_id = |id: &str| {
            history
                .iter()
                .find_map(|m| match m {
                    HistoryMessage::Tool { call_id, payload, .. } if call_id == id => {
                        Some(payload.to_model_value())
                    }
                    _ => None,
                })
                .expect("tool message should exist")
        };

        assert!(
            by_id("r1").get("compacted").is_none(),
            "disjoint earlier paginated read (1-100) must NOT be wiped by later (101-200): {:?}",
            by_id("r1")
        );
        assert!(by_id("r2").get("compacted").is_none());
        assert_eq!(
            by_id("r3").get("reason").and_then(Value::as_str),
            Some("superseded_by_newer_read_or_edit"),
            "sub-range read (10-50) must be superseded by later superset read (1-100)"
        );
        assert!(by_id("r4").get("compacted").is_none());
        assert_eq!(
            by_id("r5").get("reason").and_then(Value::as_str),
            Some("superseded_by_newer_read_or_edit"),
            "earlier read must be superseded by later edit_file"
        );
    }

    #[test]
    fn multi_round_compaction_preserves_working_state_goal_constraints_files_and_fires_flush() {
        let mut history = vec![
            HistoryMessage::User {
                content: "Refactor payment gateway with zero downtime".into(),
                media: vec![],
            },
            HistoryMessage::User {
                content: "记住：必须保持向后兼容，不要破坏 v1 API 契约。".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "Editing core module ".to_string() + &"details ".repeat(900),
                reasoning: None,
                tool_calls: vec![make_tool_call("c1", "edit_file", "src/payments/gateway.rs")],
                continuation: None,
            },
            HistoryMessage::Tool {
                call_id: "c1".into(),
                tool_name: "edit_file".into(),
                payload: ToolModelPayload::structured(
                    json!({"path": "src/payments/gateway.rs", "output_id": "out-pay-01"}),
                    "Edited gateway.rs",
                ),
                is_error: false,
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "Adding tests ".to_string() + &"analysis ".repeat(900),
                reasoning: None,
                tool_calls: vec![make_tool_call("c2", "write_file", "src/payments/tests.rs")],
                continuation: None,
            },
            HistoryMessage::Tool {
                call_id: "c2".into(),
                tool_name: "write_file".into(),
                payload: ToolModelPayload::text("ok"),
                is_error: false,
                media: vec![],
            },
            HistoryMessage::User {
                content: "Now verify latency benchmarks".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "Running benchmarks now.".into(),
                reasoning: None,
                tool_calls: vec![],
                continuation: None,
            },
        ];

        let flushed_count = std::sync::atomic::AtomicUsize::new(0);
        let on_flush = |slice: &[HistoryMessage]| {
            flushed_count.fetch_add(slice.len(), std::sync::atomic::Ordering::SeqCst);
        };
        let budget = ContextBudget::for_window(4_096, false);
        let r1 = compact_history_with_flush(
            &mut history,
            budget,
            1_200,
            &|_, _| Some("Phase 1 refactored payment gateway.".into()),
            Some(&on_flush),
            false,
        );
        assert!(r1.summary_compacted_messages > 0);
        assert!(flushed_count.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert_valid_tool_call_pairing(&history);

        // Append more turns and trigger a SECOND compaction (simulating long multi-compaction session)
        for i in 0..4 {
            history.push(HistoryMessage::User {
                content: format!("Follow-up step {i}: {}", "benchmark log ".repeat(350)),
                media: vec![],
            });
            history.push(HistoryMessage::Assistant {
                content: format!("Completed step {i}."),
                reasoning: None,
                tool_calls: vec![],
                continuation: None,
            });
        }
        let r2 = compact_history_with_flush(
            &mut history,
            budget,
            1_200,
            &|_, _| Some("Phase 2 completed benchmark sweep.".into()),
            Some(&on_flush),
            false,
        );
        assert!(r2.summary_compacted_messages > 0);
        assert_valid_tool_call_pairing(&history);

        let HistoryMessage::User { content: summary_text, .. } = &history[0] else {
            panic!("first message after compaction must be summary");
        };
        assert!(
            summary_text.contains("Refactor payment gateway with zero downtime"),
            "original goal MUST survive 2nd compaction: {summary_text}"
        );
        assert!(
            summary_text.contains("向后兼容"),
            "explicit Chinese constraint MUST survive 2nd compaction: {summary_text}"
        );
        assert!(
            summary_text.contains("src/payments/gateway.rs"),
            "modified file path MUST survive 2nd compaction: {summary_text}"
        );
        assert!(
            summary_text.contains("out-pay-01"),
            "spilled output_id MUST survive 2nd compaction: {summary_text}"
        );
    }
}
