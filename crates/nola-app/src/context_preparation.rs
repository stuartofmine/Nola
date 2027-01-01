// SPDX-License-Identifier: AGPL-3.0-only
//! One provider payload and archive decision for native clients and the application service.
use crate::json_args::JsonValueExt;
use nola_types::{
    estimate_continuation_item_tokens, estimate_json_tokens, estimate_text_tokens,
    resolve_context_window, sha256_hex, ContextBudget,
};
use serde_json::{json, Value};

pub(crate) struct Limits {
    pub limit: usize,
    pub trigger: usize,
    pub target: usize,
    pub keep: usize,
    minimum: usize,
    reserved: usize,
}

impl Limits {
    pub fn new(b: &Value) -> Self {
        let window =
            resolve_context_window(b.u64_any(&["context_window_tokens"]).map(|v| v as usize));
        let budget = ContextBudget::for_window(window, false)
            .with_explicit_compact_threshold(
                b.u64_any(&["compact_threshold_tokens", "token_threshold"])
                    .map(|v| v as usize),
            )
            .with_auto_compact_percent(b.u64_any(&["threshold_percent"]).map(|v| v.min(100) as u8));
        let reserved = b
            .u64_any(&["reserved_output_tokens"])
            .map_or(budget.reserved_output_tokens, |v| v as usize);
        let available = window.saturating_sub(reserved);
        let limit = b
            .u64_any(&["prompt_token_limit"])
            .map_or(available, |v| available.min(v as usize));
        Self {
            limit,
            reserved,
            trigger: budget.auto_compact_threshold_for_limit(limit),
            target: budget.compact_target_for_limit(limit),
            keep: b.u64_any(&["keep_recent_messages"]).unwrap_or(8).max(1) as usize,
            minimum: b.u64_any(&["min_messages_before_compaction"]).unwrap_or(1) as usize,
        }
    }

    // A new user turn or a different keep budget requires a new decision.
    pub fn has_archive_candidates(&self, count: usize) -> bool {
        count > self.keep
    }

    pub fn needs_summary(&self, total: usize, count: usize, force: bool) -> bool {
        self.has_archive_candidates(count)
            && (force || total > self.limit || (count >= self.minimum && total >= self.trigger))
    }
}

pub(crate) fn ephemeral(m: &Value) -> bool {
    m["ephemeral"] == true || m["_nola_ephemeral"] == true
}

// A summary boundary must precede a user turn. Never separate a tool response
// (including Anthropic tool_result blocks) from the assistant that called it.
fn archive_indices(messages: &[Value], keep: usize) -> Vec<usize> {
    let mut eligible: Vec<_> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.str_or(&["role"], "").eq_ignore_ascii_case("system") && !ephemeral(m))
        .map(|(idx, _)| idx)
        .collect();
    let split = eligible.len().saturating_sub(keep);
    let boundary = eligible
        .iter()
        .take(split + 1)
        .rposition(|&i| {
            let m = &messages[i];
            m["role"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case("user"))
                && m.str_non_empty(&["tool_call_id", "toolCallId", "tool_use_id"])
                    .is_none()
                && !m["content"]
                    .as_array()
                    .is_some_and(|blocks| blocks.iter().any(|v| v["type"] == "tool_result"))
        })
        .unwrap_or(0);
    eligible.truncate(boundary);
    eligible
}

fn compact_tools(messages: &mut [Value]) -> usize {
    let mut count = 0;
    for m in messages
        .iter_mut()
        .rev()
        .filter(|m| m["role"] == "tool")
        .skip(4)
    {
        let Some(text) = m["content"].as_str().filter(|s| s.len() > 1200) else {
            continue;
        };
        let mut compact = json!({"compacted":true,"original_bytes":text.len(),"preview": text.chars().take(240).collect::<String>()});
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            for key in ["output_id", "path", "exit_code", "error", "count", "status"] {
                if let Some(v) = parsed.get(key).filter(|v| !v.is_object() && !v.is_array()) {
                    compact[key] = v.clone();
                }
            }
        }
        let replacement = compact.to_string();
        if replacement.len() < text.len() {
            m["content"] = Value::String(replacement);
            count += 1;
        }
    }
    count
}

pub(crate) fn prepare(input: &Value, mut messages: Vec<Value>, committed: bool) -> Value {
    let budget = &input["budget"];
    let limits = Limits::new(budget);
    let tools = input
        .arr_any(&["tools"])
        .map(Vec::as_slice)
        .unwrap_or_default();
    let tool_tokens: usize = tools.iter().map(estimate_json_tokens).sum();
    let count = messages.len();
    let (injected, component_metrics) = bounded_components(input.get("components"));
    let fixed = tool_tokens
        + injected
            .iter()
            .map(estimate_continuation_item_tokens)
            .sum::<usize>();
    let tokens = |ms: &[Value]| {
        ms.iter()
            .map(estimate_continuation_item_tokens)
            .sum::<usize>()
            + fixed
    };
    let before = tokens(&messages);
    let micro = if before > limits.limit {
        compact_tools(&mut messages)
    } else {
        0
    };
    let total = if micro > 0 { tokens(&messages) } else { before };
    let force = matches!(
        input["mode"].as_str(),
        Some("force_summary" | "context_limit_recovery")
    );
    let mut archive = Value::Null;
    if !committed && limits.limit > 0 && limits.needs_summary(total, count, force) {
        let indices = archive_indices(&messages, limits.keep);
        if !indices.is_empty() {
            let selected: Vec<_> = indices.iter().map(|&i| &messages[i]).collect();
            let ids: Vec<_> = indices
                .iter()
                .map(|&i| {
                    messages[i]
                        .str_non_empty(&["id"])
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("msg-{i}"))
                })
                .collect();
            let digest = sha256_hex(
                json!({"ids":ids,"messages":selected})
                    .to_string()
                    .as_bytes(),
            );
            archive = json!({"archive_id":digest,"archive_digest":digest,"message_indices":indices,"message_ids":ids,
                "messages":selected,"existing_summary":input.str_non_empty(&["existing_summary"]),
                "target_summary_tokens":budget.u64_any(&["target_summary_tokens"]).unwrap_or(1024).min(limits.target as u64)});
        }
    }
    let (action, reason) = if !archive.is_null() {
        (
            "summary_required",
            if force {
                "force_summary"
            } else {
                "exceeded_budget_threshold"
            },
        )
    } else if total > limits.limit || limits.limit == 0 {
        ("cannot_fit", "insufficient_budget")
    } else if committed {
        ("ready", "maintenance_committed")
    } else if micro > 0 {
        ("ready", "micro_compacted_to_budget")
    } else {
        ("ready", "within_budget")
    };
    let pos = messages
        .iter()
        .take_while(|m| m["role"] == "system")
        .count();
    messages.splice(pos..pos, injected);
    let mut result = json!({"tools":tools});
    result["messages"] = Value::Array(messages);
    let digest = sha256_hex(result.to_string().as_bytes());
    let archived = archive["message_ids"].as_array().map_or(0, Vec::len);
    let meta = json!({
        "schema_version":1,"action":action,"payload_digest":digest,"reason":reason,
        "changed":committed || micro>0 || archived>0,
        "metrics":{
            "message_tokens":total-tool_tokens,"tool_schema_tokens":tool_tokens,
            "total_prompt_tokens":total,"prompt_token_limit":limits.limit,"reserved_output_tokens":limits.reserved,
            "usage_percent":100.0*total as f64/limits.limit.max(1) as f64,
            "before_tokens":before,"after_tokens":total,"trigger_tokens":limits.trigger,"target_tokens":limits.target,
            "archive_message_count":archived,"micro_compacted_tools":micro,"transaction_count":usize::from(committed || archived>0)
        },
        "component_metrics":component_metrics,"archive_request":archive
    });
    if let (Value::Object(fields), Value::Object(meta)) = (&mut result, meta) {
        fields.extend(meta);
    }
    result
}

/// Apply the same per-component bounds to both native preparation entry points.
fn bounded_components(components: Option<&Value>) -> (Vec<Value>, Vec<Value>) {
    let mut component_metrics: Vec<Value> = Vec::new();
    let mut injected_system_messages: Vec<Value> = Vec::new();
    if let Some(components) = components.and_then(|v| v.as_array()) {
        for comp in components {
            // Never turn an invalid source reference into unscoped system text.
            if ["context_source_id", "context_system_source"]
                .iter()
                .any(|key| {
                    comp.get(*key).is_some_and(|origin| {
                        !origin.is_null() && origin.as_str().is_none_or(|id| id.trim().is_empty())
                    })
                })
            {
                continue;
            }
            let id = comp.str_or(&["id", "kind"], "component");
            let kind = comp.str_or(&["kind"], "context");
            let raw_text = comp
                .str_any(&["content"])
                .map(ToString::to_string)
                .unwrap_or_else(|| comp.to_string());
            let raw_chars = raw_text.chars().count();
            let raw_tokens = estimate_text_tokens(&raw_text);
            let max_comp_chars = if kind == "platform_data" {
                3_500
            } else {
                16_000
            };
            let (bounded_text, was_truncated) = if raw_chars > max_comp_chars {
                let prefix: String = raw_text.chars().take(max_comp_chars).collect();
                (format!("{prefix}\n...[truncated]"), true)
            } else {
                (raw_text, false)
            };
            let used_tok = estimate_text_tokens(&bounded_text);
            let truncated_tok = if was_truncated {
                raw_tokens.saturating_sub(used_tok)
            } else {
                0
            };
            if !bounded_text.trim().is_empty() {
                let mut message = json!({
                    "id": id, "role": "system", "content": bounded_text, "context_kind": kind
                });
                for key in ["context_source_id", "context_system_source"] {
                    if let Some(origin) = comp.get(key).and_then(Value::as_str) {
                        message[key] = json!(origin);
                    }
                }
                injected_system_messages.push(message);
            }
            component_metrics.push(json!({
                "id": id,
                "component": id,
                "kind": kind,
                "tokens": used_tok,
                "used_tokens": used_tok,
                "dropped_tokens": 0,
                "truncated_tokens": truncated_tok,
                "used_ids": if was_truncated { json!([]) } else { json!([id]) },
                "dropped_ids": [],
                "truncated_ids": if was_truncated { json!([id]) } else { json!([]) },
                "chars": bounded_text.chars().count(),
                "included": true
            }));
        }
    }
    (injected_system_messages, component_metrics)
}
