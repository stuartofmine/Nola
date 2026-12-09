// SPDX-License-Identifier: Apache-2.0
//! Conversation context, permission state, projection building, and remote model profile resolution.

use crate::json_args::{JsonValueExt, StorageErrExt, pick_i64, pick_str, pick_u64};
use nola_engine::load_session_usage;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex, Session};
use serde_json::{json, Value};
use std::collections::HashSet;

use super::projection::{latest_projection_sequence, projection_event_scope_key};
use super::extract_sub_command;

pub(super) fn dispatch_context_command(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let (op, payload) = extract_sub_command(args);
    let input = payload.get("input").unwrap_or(payload);
    let conv_id = input
        .get("conversation_id")
        .or_else(|| input.get("id"))
        .or_else(|| input.get("source").and_then(|s| s.get("conversation_id")))
        .or_else(|| payload.get("conversation_id"))
        .or_else(|| payload.get("source").and_then(|s| s.get("conversation_id")))
        .or_else(|| args.get("conversation_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing conversation_id".into()))?;

    match op {
        "prepare_compaction" => {
            let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
            let usage = load_session_usage(store, conv_id);
            let settings = load_conversation_settings_str(store, conv_id).unwrap_or_default();
            let ctx_window = nola_types::resolve_context_window(
                input
                    .pointer("/budget/context_window_tokens")
                    .or_else(|| input.get("context_window_tokens"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize),
            );
            let budget = nola_types::ContextBudget::for_window(ctx_window, false);
            let estimated_tokens: usize = msgs
                .iter()
                .map(nola_types::estimate_continuation_item_tokens)
                .sum();
            let trigger_tokens = budget.auto_compact_threshold();
            let target_tokens = budget.compact_target_tokens();
            let src_fp = sha256_hex(
                json!({"conversation_id": conv_id, "messages": &msgs})
                    .to_string()
                    .as_bytes(),
            );
            let ctx_fp = sha256_hex(
                json!({"conversation_id": conv_id, "messages": &msgs, "settings": settings})
                    .to_string()
                    .as_bytes(),
            );
            Ok(json!({
                "conversation_id": conv_id,
                "needed": estimated_tokens > trigger_tokens,
                "message_count": msgs.len(),
                "estimated_tokens": estimated_tokens,
                "trigger_tokens": trigger_tokens,
                "target_tokens": target_tokens,
                "source_fingerprint": src_fp,
                "context_fingerprint": ctx_fp,
                "usage": usage
            }))
        }
        "prepare_maintenance" => {
            let source = payload
                .get("source")
                .or_else(|| input.get("source"))
                .cloned()
                .unwrap_or_else(|| json!({"conversation_id": conv_id}));
            let prep_in = payload
                .get("input")
                .cloned()
                .unwrap_or_else(|| input.clone());
            let mut in_msgs = prep_in.arr_any(&["messages"])
                .cloned()
                .unwrap_or_else(|| crate::web_api::reconstruct_v2_messages(store, conv_id).0);
            let tools = prep_in.arr_any(&["tools"])
                .cloned()
                .unwrap_or_default();
            let mode = prep_in.str_or(&["mode"], "budget");
            let keep_recent = prep_in
                .pointer("/budget/keep_recent_messages")
                .and_then(|v| v.as_u64())
                .unwrap_or(4) as usize;
            let ctx_window = nola_types::resolve_context_window(
                prep_in
                    .pointer("/budget/context_window_tokens")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize),
            ) as u64;
            let reserved_output = prep_in
                .pointer("/budget/reserved_output_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(4_096);
            let prompt_limit = prep_in
                .pointer("/budget/prompt_token_limit")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| ctx_window.saturating_sub(reserved_output));
            let target_summary_tokens = prep_in
                .pointer("/budget/target_summary_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(1_024);

            // Check already archived message IDs in conv_settings:{conv_id}
            let existing_settings = load_conversation_settings_str(store, conv_id)
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .unwrap_or_else(|| json!({}));
            let mut already_archived: HashSet<String> = HashSet::new();
            if let Some(entries) = existing_settings.arr_any(&["compactedMemoryEntries"])
            {
                for e in entries {
                    if let Some(ids) = e.arr_any(&["archivedMessageIDs"]) {
                        for mid in ids {
                            if let Some(s) = mid.as_str() {
                                already_archived.insert(s.to_string());
                            }
                        }
                    }
                }
            }
            let unarchived: Vec<(usize, Value)> = in_msgs
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    m.str_any(&["id"])
                        .is_none_or(|mid| !already_archived.contains(mid))
                })
                .map(|(i, m)| (i, m.clone()))
                .collect();
            // Only conversation messages belong to the archive. Insert authorized sources
            // into the provider payload after selecting the archive candidates.
            let (component_metrics, _) =
                crate::ffi::insert_context_components(&mut in_msgs, prep_in.get("components"));
            let msg_tokens: u64 = in_msgs
                .iter()
                .map(|m| nola_types::estimate_continuation_item_tokens(m) as u64)
                .sum();
            let tool_tokens: u64 = tools
                .iter()
                .map(|t| nola_types::estimate_json_tokens(t) as u64)
                .sum();
            let total_tokens = msg_tokens + tool_tokens;
            let trigger_tokens = (prompt_limit as f64 * 0.85) as u64;
            let target_tokens = (prompt_limit as f64 * 0.65) as u64;
            let exceeded_budget = total_tokens > trigger_tokens;
            let need_archive =
                unarchived.len() > keep_recent && (mode == "force_summary" || exceeded_budget);
            let insufficient_budget =
                ctx_window.saturating_sub(reserved_output) < 4_096 || prompt_limit < 4_096;
            let (action, reason, changed, archive_request) = if need_archive && insufficient_budget
            {
                ("cannot_fit", "insufficient_budget", false, Value::Null)
            } else if need_archive {
                let archive_count = unarchived.len().saturating_sub(keep_recent);
                let slice = &unarchived[..archive_count];
                let indices: Vec<usize> = slice.iter().map(|(i, _)| *i).collect();
                let ids: Vec<String> = slice
                    .iter()
                    .enumerate()
                    .map(|(k, (_, m))| {
                        m.str_any(&["id"])
                            .map(ToString::to_string)
                            .unwrap_or_else(|| format!("msg-{k}"))
                    })
                    .collect();
                let arc_msgs: Vec<Value> = slice.iter().map(|(_, m)| m.clone()).collect();
                let arc_digest = sha256_hex(
                    json!({"ids": &ids, "messages": &arc_msgs})
                        .to_string()
                        .as_bytes(),
                );
                let memory_allowed =
                    !super::conversation_access::blocked(store, conv_id)?.contains("memory");
                let existing_summary = existing_settings
                    .get("sessionMemory")
                    .filter(|_| memory_allowed)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string);
                (
                    "summary_required",
                    if mode == "force_summary" {
                        "force_summary"
                    } else {
                        "exceeded_budget_threshold"
                    },
                    true,
                    json!({
                        "archive_id": new_id(),
                        "archive_digest": arc_digest,
                        "message_indices": indices,
                        "message_ids": ids,
                        "messages": arc_msgs,
                        "existing_summary": existing_summary,
                        "target_summary_tokens": target_summary_tokens
                    }),
                )
            } else {
                ("ready", "within_budget", false, Value::Null)
            };
            let payload_digest = sha256_hex(
                json!({"messages": &in_msgs, "tools": &tools})
                    .to_string()
                    .as_bytes(),
            );
            let archive_msg_count = archive_request.arr_any(&["message_ids"])
                .map(|a| a.len() as u64)
                .unwrap_or(0);
            let output = json!({
                "schema_version": 1,
                "action": action,
                "messages": in_msgs,
                "tools": tools,
                "payload_digest": payload_digest,
                "changed": changed,
                "reason": reason,
                "metrics": {
                    "message_tokens": msg_tokens,
                    "tool_schema_tokens": tool_tokens,
                    "total_prompt_tokens": total_tokens,
                    "prompt_token_limit": prompt_limit,
                    "reserved_output_tokens": reserved_output,
                    "usage_percent": if prompt_limit > 0 { (total_tokens as f64 / prompt_limit as f64) * 100.0 } else { 0.0 },
                    "before_tokens": total_tokens,
                    "after_tokens": total_tokens,
                    "trigger_tokens": trigger_tokens,
                    "target_tokens": target_tokens,
                    "archive_message_count": archive_msg_count,
                    "transaction_count": if archive_msg_count > 0 { 1u64 } else { 0u64 }
                },
                "component_metrics": component_metrics,
                "archive_request": archive_request
            });
            Ok(json!({
                "conversation_id": conv_id,
                "message_count": in_msgs.len(),
                "recommended_actions": [],
                "source": source,
                "input": prep_in,
                "output": output,
                "instructions": "Summarize the archived conversation faithfully as a bounded checkpoint."
            }))
        }
        "commit_maintenance" => {
            let ts = pick_i64(&[input, payload], &["committed_at_ms"])
                .unwrap_or_else(now_ms);
            let summary = pick_str(&[input, payload], &["summary"])
                .unwrap_or("");
            let arc_req = input
                .get("archive_request")
                .or_else(|| payload.get("archive_request"))
                .or_else(|| payload.pointer("/plan/output/archive_request"));
            let mut archived_ids: Vec<String> = arc_req
                .and_then(|a| a.get("message_ids"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if archived_ids.is_empty() {
                if let Some(orig) = input
                    .get("original_input")
                    .or_else(|| payload.get("original_input"))
                {
                    let orig_msgs = orig.arr_any(&["messages"]);
                    let keep_recent = orig
                        .pointer("/budget/keep_recent_messages")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(4) as usize;
                    if let Some(msgs) = orig_msgs {
                        if msgs.len() > keep_recent {
                            let count = msgs.len().saturating_sub(keep_recent);
                            archived_ids = msgs[..count]
                                .iter()
                                .filter_map(|m| {
                                    m.str_any(&["id"])
                                        .map(ToString::to_string)
                                })
                                .collect();
                        }
                    }
                }
            }
            // Reject fabricated lineage: every archived or input message_id must exist in this conversation.
            let mut lineage_ids: Vec<String> = archived_ids.clone();
            for field in ["original_input", "current_input"] {
                if let Some(msgs) = input
                    .get(field)
                    .or_else(|| payload.get(field))
                    .and_then(|v| v.get("messages"))
                    .and_then(|v| v.as_array())
                {
                    for m in msgs {
                        if let Some(mid) = m.str_any(&["id"]) {
                            lineage_ids.push(mid.to_string());
                        }
                    }
                }
            }
            if !lineage_ids.is_empty() {
                let (actual_msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
                let actual_ids: HashSet<String> = actual_msgs
                    .iter()
                    .filter_map(|m| {
                        m.str_any(&["id"])
                            .map(|s| s.to_ascii_lowercase())
                    })
                    .collect();
                for aid in &lineage_ids {
                    if !actual_ids.contains(&aid.to_ascii_lowercase()) {
                        return Err((
                            "invalid_argument",
                            format!("fabricated lineage: message '{aid}' does not belong to conversation '{conv_id}'"),
                        ));
                    }
                }
            }
            // Persist sessionMemory, lastCompactedAt, compactedMemoryEntries into conv_settings:{conv_id}
            let mut settings_map = load_conversation_settings_str(store, conv_id)
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            let now_iso = chrono::DateTime::from_timestamp_millis(ts)
                .map(|d| d.to_rfc3339())
                .unwrap_or_else(|| "2026-01-01T00:00:00Z".into());
            if !summary.trim().is_empty() {
                settings_map.insert("sessionMemory".into(), json!(summary));
            }
            settings_map.insert("lastCompactedAt".into(), json!(now_iso));
            let mut entries = settings_map.arr_any(&["compactedMemoryEntries"])
                .cloned()
                .unwrap_or_default();
            if !archived_ids.is_empty() || !summary.trim().is_empty() {
                let raw_excerpt = input
                    .pointer("/archive_request/messages")
                    .or_else(|| input.pointer("/plan/output/archive_request/messages"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| m.str_any(&["content"]))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let raw_excerpt: String = raw_excerpt.chars().take(512).collect();
                let archive_id = input
                    .pointer("/archive_request/archive_id")
                    .or_else(|| input.pointer("/plan/output/archive_request/archive_id"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let archive_digest = input
                    .pointer("/archive_request/archive_digest")
                    .or_else(|| input.pointer("/plan/output/archive_request/archive_digest"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let payload_digest_val = input
                    .pointer("/plan/output/payload_digest")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                entries.push(json!({
                    "id": new_id(),
                    "createdAt": now_iso,
                    "summary": summary,
                    "rawExcerpt": raw_excerpt,
                    "archivedMessageIDs": archived_ids,
                    "archiveID": archive_id,
                    "archiveDigest": archive_digest,
                    "payloadDigest": payload_digest_val
                }));
                settings_map.insert("compactedMemoryEntries".into(), Value::Array(entries));
            }
            let merged_str =
                serde_json::to_string(&Value::Object(settings_map)).unwrap_or_else(|_| "{}".into());
            let _ = store.set_kv(&format!("conv_settings:{conv_id}"), &json!(merged_str));

            let rec = json!({
                "conversation_id": conv_id,
                "committed_at_ms": ts,
                "details": input
            });
            store
                .set_kv(&format!("ctx_maintenance:{conv_id}"), &rec)
                .storage_err()?;

            let (mut msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
            let current = input
                .get("current_input")
                .or_else(|| payload.get("current_input"));
            let (component_metrics, _) = crate::ffi::insert_context_components(
                &mut msgs,
                current.and_then(|c| c.get("components")),
            );
            let tools = current
                .and_then(|c| c["tools"].as_array())
                .cloned()
                .unwrap_or_default();
            let tool_tokens: u64 = tools
                .iter()
                .map(|t| nola_types::estimate_json_tokens(t) as u64)
                .sum();
            let msg_tokens: u64 = msgs
                .iter()
                .map(|m| nola_types::estimate_continuation_item_tokens(m) as u64)
                .sum();
            let payload_digest = sha256_hex(
                json!({"messages": &msgs, "summary": summary})
                    .to_string()
                    .as_bytes(),
            );
            Ok(json!({
                "ok": true,
                "conversation_id": conv_id,
                "committed_at_ms": ts,
                "schema_version": 1,
                "action": "ready",
                "messages": msgs,
                "tools": tools,
                "payload_digest": payload_digest,
                "changed": true,
                "reason": "maintenance_committed",
                "metrics": {
                    "message_tokens": msg_tokens,
                    "tool_schema_tokens": tool_tokens,
                    "total_prompt_tokens": msg_tokens + tool_tokens,
                    "prompt_token_limit": 112_000u64,
                    "reserved_output_tokens": 4_096u64,
                    "usage_percent": (msg_tokens as f64 / 112_000.0) * 100.0,
                    "before_tokens": msg_tokens,
                    "after_tokens": msg_tokens,
                    "trigger_tokens": 95_200u64,
                    "target_tokens": 72_800u64,
                    "archive_message_count": 0u64,
                    "transaction_count": 1u64
                },
                "component_metrics": component_metrics
            }))
        }
        "replace_summary" => {
            let summary = input.str_or(&["summary", "text"], "");
            let ts = now_ms();
            store
                .set_kv(
                    &format!("ctx_summary:{conv_id}"),
                    &json!({"summary": summary, "updated_at_ms": ts}),
                )
                .storage_err()?;
            Ok(
                json!({"ok": true, "conversation_id": conv_id, "summary": summary, "updated_at_ms": ts}),
            )
        }
        "commit_checkpoint" => {
            let cp_id = input.str_any(&["checkpoint_id", "id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let key = format!("ctx_checkpoints:{conv_id}");
            let mut list = store
                .get_kv(&key)
                .ok()
                .flatten()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let cp = json!({
                "checkpoint_id": cp_id,
                "conversation_id": conv_id,
                "payload": input,
                "created_at_ms": now_ms()
            });
            list.push(cp.clone());
            store
                .set_kv(&key, &Value::Array(list.clone()))
                .storage_err()?;
            Ok(json!({
                "ok": true,
                "conversation_id": conv_id,
                "checkpoint_id": cp_id,
                "checkpoint": cp,
                "count": list.len()
            }))
        }
        "count_checkpoints" => {
            let count = store
                .get_kv(&format!("ctx_checkpoints:{conv_id}"))
                .ok()
                .flatten()
                .and_then(|v| v.as_array().map(Vec::len))
                .unwrap_or(0);
            Ok(json!(count))
        }
        "load_checkpoint" => {
            let cp_id = input.str_any(&["checkpoint_id", "id"]);
            let list = store
                .get_kv(&format!("ctx_checkpoints:{conv_id}"))
                .ok()
                .flatten()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let found = if let Some(cid) = cp_id {
                list.into_iter()
                    .find(|c| c.str_any(&["checkpoint_id"]) == Some(cid))
            } else {
                list.into_iter().last()
            };
            Ok(json!({
                "conversation_id": conv_id,
                "checkpoint": found.unwrap_or(Value::Null)
            }))
        }
        other => Err((
            "unsupported_command",
            format!("unsupported context operation '{other}'"),
        )),
    }
}

pub(super) fn read_permission_state(store: &Store, conv_id: Option<&str>) -> (String, i64) {
    let Some(id) = conv_id.filter(|s| !s.trim().is_empty()) else {
        return (
            crate::web_api::global_default_permission_profile(store)
                .as_canonical_str()
                .into(),
            1,
        );
    };
    let control = crate::runtime_state::load_conversation_control_state(store, id);
    let rev = store
        .get_kv(&crate::web_api::session_meta_key(id))
        .ok()
        .flatten()
        .and_then(|v| v.i64_any(&["configurationRevision"]))
        .unwrap_or(1)
        .max(1);
    (control.permission_profile, rev)
}

pub(super) fn load_conversation_settings_str(store: &Store, id: &str) -> Option<String> {
    store
        .get_kv(&format!("conv_settings:{id}"))
        .ok()
        .flatten()
        .and_then(|v| match v {
            Value::Null => None,
            Value::String(s) => Some(s),
            other => Some(other.to_string()),
        })
}

fn estimate_json_tokens(val: &Value) -> u64 {
    match val {
        Value::Null | Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(s) => (s.len() as u64).div_ceil(4),
        Value::Array(items) => items.iter().map(estimate_json_tokens).sum(),
        Value::Object(map) => map
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "bytes_base64" | "continuation"))
            .map(|(k, v)| (k.len() as u64).div_ceil(4) + estimate_json_tokens(v))
            .sum(),
    }
}

/// Compute normalized prompt-cache hit rate (0.0..=100.0, or `None` when no
/// provider usage has been reported and no cache read tokens exist) and
/// canonical `conversation_cache_usage` payload (compatible with both Web/TS
/// and macOS `MacConversationCacheUsage` decoders).
pub(crate) fn compute_cache_usage_metrics(
    usage: &nola_types::TokenUsage,
    input_excludes_cache: bool,
) -> (Option<f64>, Value) {
    let excludes_cache = input_excludes_cache
        || usage.cache_write_tokens > 0
        || usage.cache_read_tokens > usage.input_tokens;
    let denom = if excludes_cache {
        usage
            .input_tokens
            .saturating_add(usage.cache_read_tokens)
            .saturating_add(usage.cache_write_tokens)
    } else {
        usage.input_tokens
    };
    let hit_rate_bps: Option<u16> = if denom > 0 && (usage.usage_reported || usage.cache_read_tokens > 0) {
        Some(((usage.cache_read_tokens.saturating_mul(10_000)) / denom).min(10_000) as u16)
    } else {
        None
    };
    let hit_rate: Option<f64> = hit_rate_bps.map(|bps| (bps as f64) / 10_000.0);
    let hit_rate_percent: Option<f64> = hit_rate.map(|r| (r * 100.0).min(100.0));
    let reported_requests = if usage.usage_reported { 1u64 } else { 0u64 };
    let payload = json!({
        "input_tokens": denom,
        "read_tokens": usage.cache_read_tokens,
        "write_tokens": usage.cache_write_tokens,
        "cache_read_tokens": usage.cache_read_tokens,
        "cache_write_tokens": usage.cache_write_tokens,
        "hit_rate": hit_rate,
        "hit_rate_percent": hit_rate_percent,
        "hit_rate_bps": hit_rate_bps,
        "reported_requests": reported_requests,
        "unreported_requests": 0u64,
    });
    (hit_rate_percent, payload)
}

pub(crate) fn build_context_usage_json(store: &Store, conv_id: &str, rev: i64) -> Value {
    let usage = load_session_usage(store, conv_id);
    let mut cfg = crate::config::load_active_config(store);
    if let Ok(Some(sess)) = store.get_session(conv_id) {
        if let (Some(conn), Some(model)) = (sess.model_connection, sess.model_id) {
            if !conn.trim().is_empty() && !model.trim().is_empty() {
                cfg.llm.default_model = Some(crate::config::DefaultModelSelection {
                    connection: conn,
                    model,
                });
            }
        }
    }
    let route = crate::config::resolve_model_route(&cfg).ok();
    let configured_window = route
        .as_ref()
        .map(|r| nola_types::resolve_context_window((r.context_window >= 512).then_some(r.context_window)))
        .unwrap_or(nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS);
    let session_state = store
        .get_kv(&format!("session_state:{conv_id}"))
        .ok()
        .flatten();
    // Honor dynamically halved effective_context_window if persisted for this conversation & model
    let effective_window = session_state
        .as_ref()
        .and_then(|state| {
            let saved_win = state.u64_any(&["effective_context_window"])
                .map(|v| v as usize)?;
            if saved_win < nola_types::MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS || saved_win >= configured_window {
                return None;
            }
            let saved_model = state.str_any(&["effective_context_model"]);
            let matches_model = match (saved_model, route.as_ref()) {
                (Some(sm), Some(r)) => sm == r.model,
                _ => true,
            };
            matches_model.then_some(saved_win)
        })
        .unwrap_or(configured_window);
    let budget = nola_types::ContextBudget::for_window(
        effective_window,
        route.as_ref().is_some_and(|r| r.capabilities.reasoning),
    )
    .with_explicit_output_limit(route.as_ref().and_then(|r| r.max_output_tokens))
    .with_explicit_compact_threshold(route.as_ref().and_then(|r| r.compact_threshold_tokens));
    let context_window_tokens = (budget.context_window_tokens as u64).max(1);
    let prompt_token_limit = (budget.prompt_token_limit() as u64).max(1);
    let auto_compact_threshold = budget.auto_compact_threshold() as u64;
    let output_reserved_tokens = budget.reserved_output_tokens as u64;

    let token_calibration = session_state
        .as_ref()
        .and_then(|s| s.get("token_calibration").and_then(Value::as_f64))
        .unwrap_or(1.0)
        .clamp(1.0, 2.5);
    let settings_tokens = load_conversation_settings_str(store, conv_id)
        .map(|s| (s.len() as u64).div_ceil(4))
        .unwrap_or(0);
    let system_tokens = 1_200u64.saturating_add(settings_tokens);
    let active_tool_count = session_state
        .as_ref()
        .and_then(|s| s.get("activated_tools").and_then(Value::as_array))
        .map(|a| a.len())
        .unwrap_or(12)
        .max(12) as u64;
    let tools_tokens = active_tool_count.saturating_mul(220);
    let memory_tokens = store
        .get_kv(&format!("conv_memory:{conv_id}"))
        .ok()
        .flatten()
        .map(|v| estimate_json_tokens(&v))
        .unwrap_or(0);
    let raw_history_tokens = session_state
        .as_ref()
        .and_then(|s| s.get("history").and_then(Value::as_array))
        .filter(|arr| !arr.is_empty())
        .map(|arr| {
            let sum: u64 = arr.iter().map(estimate_json_tokens).sum();
            ((sum as f64) * token_calibration).round() as u64
        })
        .unwrap_or_else(|| {
            let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
            let sum: u64 = msgs.iter().map(estimate_json_tokens).sum();
            ((sum as f64) * token_calibration).round() as u64
        });

    let baseline_tokens = system_tokens
        .saturating_add(tools_tokens)
        .saturating_add(memory_tokens);
    let estimated_active_prompt = baseline_tokens.saturating_add(raw_history_tokens);
    let (used_tokens, history_tokens) = if usage.input_tokens == 0 {
        if raw_history_tokens > 0 {
            (estimated_active_prompt.min(context_window_tokens), raw_history_tokens)
        } else {
            (0, 0)
        }
    } else if usage.input_tokens <= prompt_token_limit {
        let adjusted_history = if raw_history_tokens == 0 {
            usage.input_tokens.saturating_sub(baseline_tokens)
        } else {
            raw_history_tokens
        };
        (usage.input_tokens, adjusted_history)
    } else {
        // Multi-step cumulative `usage.input_tokens` exceeds the prompt window:
        // project active window fill from the current persisted context structure.
        let active = estimated_active_prompt.min(context_window_tokens);
        (active, raw_history_tokens)
    };
    let remaining_tokens = context_window_tokens
        .saturating_sub(used_tokens.saturating_add(output_reserved_tokens));
    let usage_percent = ((used_tokens as f64 / context_window_tokens as f64) * 100.0).min(100.0);
    let estimated = !usage.usage_reported;

    let input_excludes_cache = route
        .as_ref()
        .is_some_and(|r| r.protocol == nola_types::ModelProtocol::AnthropicMessages);
    let (cache_hit_rate, conversation_cache_usage) =
        compute_cache_usage_metrics(&usage, input_excludes_cache);
    let context_breakdown = json!({
        "system_tokens": system_tokens,
        "tools_tokens": tools_tokens,
        "memory_tokens": memory_tokens,
        "history_tokens": history_tokens,
        "output_reserved_tokens": output_reserved_tokens,
        "remaining_tokens": remaining_tokens,
        "context_window_tokens": context_window_tokens,
    });

    let usage_val = serde_json::to_value(&usage).unwrap_or_else(|_| json!({}));
    let mut val = usage_val.clone();
    if let Some(obj) = val.as_object_mut() {
        obj.insert("conversation_id".into(), json!(conv_id));
        obj.insert("usage".into(), usage_val);
        obj.insert("used_tokens".into(), json!(used_tokens));
        obj.insert("cumulative_input_tokens".into(), json!(usage.input_tokens));
        obj.insert("context_window_tokens".into(), json!(context_window_tokens));
        obj.insert("prompt_token_limit".into(), json!(prompt_token_limit));
        obj.insert("auto_compact_threshold".into(), json!(auto_compact_threshold));
        if let Some(ct) = budget.explicit_compact_threshold_tokens {
            obj.insert("compact_threshold_tokens".into(), json!(ct));
        }
        obj.insert("usage_percent".into(), json!(usage_percent));
        obj.insert("usage_is_estimated".into(), json!(estimated));
        obj.insert("estimated".into(), json!(estimated));
        obj.insert("measured_at_revision".into(), json!(rev.max(1)));
        obj.insert("cache_hit_rate".into(), json!(cache_hit_rate));
        obj.insert("conversation_cache_usage".into(), conversation_cache_usage);
        obj.insert("context_breakdown".into(), context_breakdown);
    }
    val
}

pub(super) fn build_conversation_projection_response(
    store: &Store,
    sess: &Session,
    offset: usize,
    limit: Option<usize>,
    before_ordinal: Option<i64>,
    strict_projection_v1: bool,
) -> Value {
    let conv = crate::web_api::session_to_conversation_json(store, sess);
    let revision = conv.i64_any(&["revision"])
        .unwrap_or(1)
        .max(1);
    let configuration_revision = conv.i64_any(&["configurationRevision"])
        .unwrap_or(1)
        .max(1);
    let settings_json = load_conversation_settings_str(store, &sess.id);
    // Read the cursor before the transcript so a racing append cannot stamp an
    // older snapshot with a newer cursor. A rewind also advances this cursor.
    let history_cursor = store.latest_event_sequence(&sess.id).unwrap_or(0);
    let (raw_messages, events) = crate::web_api::reconstruct_v2_messages(store, &sess.id);
    let mut placeholder = None;
    let active_run_val = super::foreground_run(store, &sess.id).ok().flatten()
        .map(|mut ar| {
            let rid = ar.str_or(&["run_id"], "");
            let committed_run = if !rid.is_empty() {
                store.get_kv(&format!("committed_run:{rid}")).ok().flatten()
            } else {
                None
            };
            let turn_st = committed_run.as_ref().and_then(|r| {
                r.str_any(&["turn_status", "status"])
                    .map(ToString::to_string)
            });
            let state = match turn_st
                .as_deref()
                .or_else(|| ar.str_any(&["status"]))
            {
                Some("awaiting_permission" | "waiting_for_permission") => "waiting_for_permission",
                Some("awaiting_input" | "waiting_for_input") => "waiting_for_input",
                Some("pending") => "pending",
                Some("completed") => "completed",
                Some("sealed") => "sealed",
                Some("cancelled") => "cancelled",
                Some("failed") => "failed",
                _ => "running",
            };
            if let Some(obj) = ar.as_object_mut() {
                obj.insert("state".into(), json!(state));
            }
            if let Some(amid) = ar.str_any(&["assistant_message_id"])
                .filter(|s| !s.is_empty())
            {
                let already_present = raw_messages.iter().any(|m| {
                    m.str_any(&["message_id", "id"]) == Some(amid)
                });
                if !already_present {
                    let ord = raw_messages.len() + 1;
                    let created = committed_run
                        .as_ref()
                        .and_then(|r| r.i64_any(&["created_at_ms"]))
                        .unwrap_or(sess.updated_at_ms);
                    placeholder = Some(json!({
                        "id": amid,
                        "message_id": amid,
                        "role": "assistant",
                        "state": "running",
                        "status": "running",
                        "ordinal": ord,
                        "revision": 1,
                        "created_at_ms": created,
                        "parts": []
                    }));
                }
            }
            ar
        })
        .unwrap_or(Value::Null);
    let message_count = raw_messages.len() + usize::from(placeholder.is_some());
    let total_message_count = message_count as i64;
    let raw_event_sequence = events
        .last()
        .and_then(|e| e.i64_any(&["seq"]))
        .unwrap_or(0);
    let proj_sequence = latest_projection_sequence(
        store,
        &projection_event_scope_key("conversation", Some(&sess.id)),
    ) as i64;
    let event_sequence = raw_event_sequence.max(history_cursor).max(proj_sequence);

    // The active assistant occupies one position in the transcript, including in offset pages.
    let (start, end, next_before_ordinal) = if let Some(before) = before_ordinal {
        let end = (before.max(0) as usize).min(message_count);
        let start = end.saturating_sub(limit.unwrap_or(message_count));
        (start, end, (start > 0).then_some(start as i64))
    } else {
        let start = offset.min(message_count);
        let end = start.saturating_add(limit.unwrap_or(message_count)).min(message_count);
        (start, end, (end < message_count).then_some(end as i64))
    };
    let has_more = next_before_ordinal.is_some();
    let raw_len = raw_messages.len();
    let mut canonical_messages: Vec<Value> = raw_messages
        .into_iter()
        .skip(start)
        .take(end - start)
        .enumerate()
        .map(|(idx, mut m)| {
            let msg_id = m.str_any(&["id"])
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("msg-{}", start + idx + 1));
            let role = m.str_or(&["role"], "assistant")
                .to_string();
            let content = m.str_or(&["content"], "")
                .to_string();
            let created_at_ms = m.i64_any(&["createdAtMs", "created_at_ms"])
                .unwrap_or(sess.created_at_ms);
            let reasoning = m.str_or(&["reasoning"], "")
                .to_string();
            let tool_calls = m.arr_any(&["toolCalls", "tool_calls"])
                .cloned()
                .unwrap_or_default();
            let part_id = format!("{msg_id}:text");
            let ordinal = (start + idx + 1) as i64;
            let state = match m["status"].as_str() {
                Some("failed") => "failed",
                Some("cancelled") => "cancelled",
                _ => "completed",
            };
            let failure = m["error"].as_str().map(ToOwned::to_owned);
            if let Some(obj) = m.as_object_mut() {
                obj.insert("id".into(), json!(msg_id));
                obj.insert("message_id".into(), json!(msg_id));
                obj.insert("role".into(), json!(role));
                obj.insert("state".into(), json!(state));
                obj.insert("status".into(), json!(state));
                obj.insert("ordinal".into(), json!(ordinal));
                obj.insert("revision".into(), json!(1));
                obj.insert("created_at_ms".into(), json!(created_at_ms));
                obj.insert(
                    "parts".into(),
                    if strict_projection_v1 {
                        let mut parts: Vec<Value> = Vec::new();
                        if !reasoning.is_empty() {
                            parts.push(json!({
                                "kind": "reasoning",
                                "part_id": format!("{msg_id}:reasoning"),
                                "revision": 1,
                                "state": "completed",
                                "title": "Thinking",
                                "summary": reasoning
                            }));
                        }
                        for (tidx, tc) in tool_calls.iter().enumerate() {
                            let call_id = tc.str_any(&["call_id", "id"])
                                .filter(|s| !s.trim().is_empty())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{msg_id}:call:{}", tidx + 1));
                            let name = tc.str_any(&["name", "tool"])
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or("tool");
                            let is_error = tc.bool_any(&["is_error", "isError"])
                                .unwrap_or(false);
                            let summary = tc.str_any(&["summary"])
                                .filter(|s| !s.is_empty());
                            let arguments = tc
                                .get("arguments")
                                .or_else(|| tc.get("input"))
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            parts.push(json!({
                                "kind": "tool",
                                "part_id": format!("tool:{call_id}"),
                                "revision": 1,
                                "execution_source": {"kind": "model"},
                                "tool_call_id": call_id,
                                "capability_id": name,
                                "title": name,
                                "summary": summary,
                                "origin": {"kind": "core"},
                                "permission": Value::Null,
                                "state": if is_error { "failed" } else { "completed" },
                                "display_key": Value::Null,
                                "input": arguments,
                                "output_preview": summary,
                                "full_output": Value::Null,
                                "artifacts": [],
                                "started_at_ms": tc.u64_any(&["started_at_ms"]),
                                "finished_at_ms": tc.u64_any(&["finished_at_ms"]),
                                "affected_resources": []
                            }));
                        }
                        if failure.as_deref() != Some(content.as_str()) {
                            parts.push(json!({
                                "kind": "text", "part_id": part_id, "revision": 1,
                                "markdown": content, "is_final": true
                            }));
                        }
                        if let Some(detail) = failure {
                            let (code, display_key) = if state == "cancelled" {
                                ("run_cancelled", "Response cancelled")
                            } else {
                                ("run_failed", "Response failed")
                            };
                            parts.push(json!({
                                "kind": "error", "part_id": format!("{msg_id}:error"),
                                "revision": 1, "code": code, "display_key": display_key,
                                "message": detail, "recoverable": false
                            }));
                        }
                        Value::Array(parts)
                    } else {
                        json!([{
                            "id": part_id,
                            "ordinal": 1,
                            "kind": "text",
                            "state": "completed",
                            "revision": 1,
                            "content_text": content,
                            "created_at_ms": created_at_ms,
                            "updated_at_ms": created_at_ms
                        }])
                    },
                );
            }
            m
        })
        .collect();

    if (start..end).contains(&raw_len) {
        canonical_messages.extend(placeholder);
    }
    let committed_message_ids: Vec<String> = canonical_messages
        .iter()
        .filter_map(|m| {
            m.str_any(&["message_id"])
                .map(ToString::to_string)
        })
        .collect();
    let context_usage = build_context_usage_json(store, &sess.id, revision);
    let surface = json!({
        "revision": revision,
        "committed_message_ids": committed_message_ids,
        "live_message_id": Value::Null,
        "current_activity_part_id": Value::Null,
        "archived_activity_part_ids": [],
        "show_assistant_placeholder": false
    });
    let projection = json!({
        "contract_version": 1,
        "conversation_id": sess.id,
        "id": sess.id,
        "title": sess.title,
        "revision": revision,
        "configuration_revision": configuration_revision,
        "execution_ownership": {"kind": "user"},
        "active_run": active_run_val,
        "messages": canonical_messages,
        "context_usage": context_usage,
        "surface": surface
    });

    let visible_assistants: HashSet<&str> = canonical_messages
        .iter()
        .filter(|message| message["role"] == "assistant")
        .filter_map(|message| {
            message["message_id"]
                .as_str()
                .or_else(|| message["id"].as_str())
        })
        .collect();
    let mut assistant_journal_heads = store
        .get_kv(&format!("journal_heads_by_conv:{}", sess.id))
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    assistant_journal_heads.retain(|head| {
        head["identity"]["assistant_message_id"]
            .as_str()
            .is_some_and(|id| visible_assistants.contains(id))
    });

    json!({
        "contract_version": 1,
        "conversation_id": sess.id,
        "id": sess.id,
        "title": sess.title,
        "revision": revision,
        "configuration_revision": configuration_revision,
        "created_at_ms": sess.created_at_ms,
        "updated_at_ms": sess.updated_at_ms,
        "settings_json": settings_json,
        "execution_ownership": {"kind": "user"},
        "active_run": active_run_val,
        "context_usage": context_usage,
        "surface": surface,
        "conversation": conv,
        "messages": canonical_messages,
        "events": events,
        "has_more": has_more,
        "projection": projection,
        "stream_owners": Value::Null,
        "event_sequence": event_sequence,
        "total_message_count": total_message_count,
        "before_ordinal": next_before_ordinal,
        "assistant_journal_heads": assistant_journal_heads,
        "deferred_text_parts": []
    })
}

pub(super) fn resolve_remote_model_profile(
    store: &Store,
    suite: &ModulesSuite,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let profile_id = pick_str(&[input, args], &["profile_id", "id"])
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "missing 'profile_id'".into()))?;

    if let Ok(Some(rec)) = suite.get_record::<Value>("model", profile_id) {
        let source_val: Value = rec.str_any(&["source_json"])
            .and_then(|s| serde_json::from_str(s).ok())
            .or_else(|| rec.get("source").cloned())
            .unwrap_or_else(|| json!({}));
        let params_val: Value = rec.str_any(&["parameters_json"])
            .and_then(|s| serde_json::from_str(s).ok())
            .or_else(|| rec.get("parameters").cloned())
            .unwrap_or_else(|| json!({}));
        let credential_ref = source_val.str_any(&["credentialRef", "credential_ref"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let provider = rec.str_or(&["provider"], "openai");
        let model_name = rec.str_any(&["model_name", "model"])
            .unwrap_or(profile_id);
        let endpoint = source_val
            .get("endpoint")
            .or_else(|| source_val.get("baseURL"))
            .or_else(|| rec.get("endpoint"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let wire_protocol = source_val
            .get("wire_protocol")
            .or_else(|| source_val.get("protocol"))
            .or_else(|| rec.get("protocol"))
            .and_then(|v| v.as_str())
            .unwrap_or("chat_completions");
        let revision = rec.u64_any(&["revision"]).unwrap_or(1);
        if let Some(exp) = pick_u64(&[input, args], &["expected_revision"])
        {
            if exp != revision {
                return Err((
                    "revision_conflict",
                    json!({
                        "scope_id": format!("model_profile:{profile_id}"),
                        "expected_revision": exp,
                        "actual_revision": revision
                    })
                    .to_string(),
                ));
            }
        }
        // Resolve runtime reasoning selection and capabilities from source_json + request + parameters.
        let req_obj = input
            .get("request")
            .or_else(|| args.get("request"))
            .and_then(|v| v.as_object());
        let src_reasoning = source_val
            .get("reasoning")
            .or_else(|| source_val.pointer("/capabilities/reasoning"))
            .and_then(|v| v.as_object());
        let control = src_reasoning
            .and_then(|r| r.get("control"))
            .and_then(|v| v.as_str());
        let efforts: Vec<String> = src_reasoning
            .and_then(|r| r.val_any(&["efforts", "effort_levels"]))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let explicit_selection = req_obj.and_then(|r| r.get("reasoning_selection"));
        let requested_tier = req_obj
            .and_then(|r| r.get("reasoning_tier"))
            .and_then(|v| v.as_str())
            .or_else(|| {
                params_val.str_any(&["reasoningTier", "reasoning_tier", "reasoningPreference", "reasoning_preference"])
            });
        let reasoning_selection = if let Some(sel) = explicit_selection {
            sel.clone()
        } else if control == Some("effort") && !efforts.is_empty() {
            let tier = requested_tier.unwrap_or("balanced");
            let idx = match tier {
                "concise" | "low" => 0,
                "detailed" | "high" => efforts.len() - 1,
                _ => efforts.len() / 2,
            };
            json!({"kind": "effort", "value": efforts[idx]})
        } else if control == Some("budget") {
            let min_t = src_reasoning
                .and_then(|r| r.get("min_tokens"))
                .and_then(|v| v.as_u64())
                .unwrap_or(1024);
            let max_t = src_reasoning
                .and_then(|r| r.get("max_tokens"))
                .and_then(|v| v.as_u64())
                .unwrap_or(16384);
            let tier = requested_tier.unwrap_or("balanced");
            let tokens = match tier {
                "concise" | "low" => min_t,
                "detailed" | "high" => max_t,
                _ => (min_t + max_t) / 2,
            };
            json!({"kind": "budget", "tokens": tokens})
        } else {
            Value::Null
        };
        let reasoning_summary_supported = source_val
            .pointer("/capabilities/reasoning_summary_supported")
            .or_else(|| source_val.get("reasoning_summary_supported"))
            .cloned()
            .unwrap_or(Value::Null);
        let runtime = json!({
            "reasoning_selection": reasoning_selection,
            "reasoning_tier": requested_tier,
            "model_capabilities": {
                "reasoning_summary_supported": reasoning_summary_supported
            }
        });
        let resolved = json!({
            "profile_id": profile_id,
            "id": profile_id,
            "provider": provider,
            "model": model_name,
            "model_name": model_name,
            "endpoint": endpoint,
            "wire_protocol": wire_protocol,
            "parameters": params_val,
            "revision": revision,
            "runtime": runtime
        });
        return Ok(json!({
            "profile_id": profile_id,
            "id": profile_id,
            "provider": provider,
            "model_name": model_name,
            "endpoint": endpoint,
            "wire_protocol": wire_protocol,
            "revision": revision,
            "credential_ref": credential_ref,
            "credential_required": credential_ref.is_some(),
            "resolved": resolved,
            "profile": rec
        }));
    }

    let cfg = crate::config::load_active_config(store);
    for conn in &cfg.llm.connections {
        for m in &conn.models {
            let full_id = format!("{}:{}", conn.id, m.id);
            if m.id == profile_id || full_id == profile_id {
                let wire_protocol = conn
                    .protocol
                    .as_deref()
                    .or(conn.provider.as_deref())
                    .unwrap_or("chat_completions");
                let provider = conn.provider.as_deref().unwrap_or(&conn.id);
                let params = json!({
                    "context_window": m.context_window,
                    "max_output_tokens": m.max_output_tokens,
                    "temperature": m.temperature,
                    "top_p": m.top_p,
                    "reasoning_effort": m.reasoning_effort
                });
                let resolved = json!({
                    "profile_id": profile_id,
                    "id": profile_id,
                    "connection_id": conn.id,
                    "provider": provider,
                    "model_name": m.id,
                    "endpoint": conn.endpoint,
                    "wire_protocol": wire_protocol,
                    "parameters": params,
                    "revision": 1
                });
                return Ok(json!({
                    "profile_id": profile_id,
                    "id": profile_id,
                    "connection_id": conn.id,
                    "provider": provider,
                    "model_name": m.id,
                    "endpoint": conn.endpoint,
                    "wire_protocol": wire_protocol,
                    "revision": 1,
                    "credential_ref": Value::Null,
                    "credential_required": false,
                    "resolved": resolved
                }));
            }
        }
    }

    Err((
        "not_found",
        format!("remote model profile '{profile_id}' not found"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_context_usage_json_emits_cache_usage_and_context_breakdown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("ctx.db")).unwrap();
        let conv_id = "conv-ctx-breakdown";
        let big_text = "alpha beta gamma delta ".repeat(200);
        store
            .set_kv(
                &format!("session_state:{conv_id}"),
                &json!({
                    "history": [
                        {"role": "user", "content": big_text},
                        {"role": "assistant", "content": "working on it"}
                    ],
                    "activated_tools": ["read_file", "edit_file", "bash", "tool_output"],
                    "usage": {
                        "input_tokens": 500_000,
                        "output_tokens": 12_000,
                        "cache_read_tokens": 400_000,
                        "cache_write_tokens": 0,
                        "reasoning_tokens": 4_000,
                        "usage_reported": true
                    },
                    "token_calibration": 1.0
                }),
            )
            .unwrap();

        let out = build_context_usage_json(&store, conv_id, 3);
        let hit_rate = out["cache_hit_rate"].as_f64().unwrap();
        assert!((hit_rate - 80.0).abs() < 0.01, "expected 80% cache hit rate, got {hit_rate}");
        assert_eq!(out["conversation_cache_usage"]["cache_read_tokens"], 400_000);
        assert_eq!(out["conversation_cache_usage"]["read_tokens"], 400_000);
        assert_eq!(out["conversation_cache_usage"]["input_tokens"], 500_000);
        assert_eq!(out["conversation_cache_usage"]["hit_rate_bps"], 8000);
        assert_eq!(out["conversation_cache_usage"]["reported_requests"], 1);
        assert_eq!(out["cumulative_input_tokens"], 500_000);
        // Active used_tokens must reflect active window fill, not cumulative 500k > 256k window
        let used = out["used_tokens"].as_u64().unwrap();
        let window = out["context_window_tokens"].as_u64().unwrap();
        assert!(used > 0 && used < window, "used_tokens={used} should be < window={window}");

        let bd = &out["context_breakdown"];
        assert!(bd["system_tokens"].as_u64().unwrap() >= 1_200);
        assert!(bd["tools_tokens"].as_u64().unwrap() >= 12 * 220);
        assert!(bd["history_tokens"].as_u64().unwrap() > 0);
        assert!(bd["output_reserved_tokens"].as_u64().unwrap() > 0);
        assert_eq!(bd["context_window_tokens"].as_u64().unwrap(), window);
        assert!(bd["remaining_tokens"].as_u64().unwrap() > 0);
    }

    #[test]
    fn build_context_usage_json_distinguishes_unreported_null_from_real_zero_cache_hit_rate() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("ctx-null.db")).unwrap();

        // 1. Fresh/unreported conversation: usage_reported == false && cache_read_tokens == 0 => null
        let conv_unreported = "conv-cache-unreported";
        store
            .set_kv(
                &format!("session_state:{conv_unreported}"),
                &json!({
                    "history": [{"role": "user", "content": "hello"}],
                    "usage": {
                        "input_tokens": 1_200,
                        "output_tokens": 200,
                        "cache_read_tokens": 0,
                        "cache_write_tokens": 0,
                        "reasoning_tokens": 0,
                        "usage_reported": false
                    }
                }),
            )
            .unwrap();
        let out_unreported = build_context_usage_json(&store, conv_unreported, 1);
        assert!(
            out_unreported["cache_hit_rate"].is_null(),
            "expected cache_hit_rate to be null when usage_reported=false and cache_read_tokens=0, got {:?}",
            out_unreported["cache_hit_rate"]
        );
        assert!(out_unreported["conversation_cache_usage"]["hit_rate_bps"].is_null());
        assert!(out_unreported["conversation_cache_usage"]["hit_rate"].is_null());
        assert!(out_unreported["conversation_cache_usage"]["hit_rate_percent"].is_null());
        assert_eq!(out_unreported["conversation_cache_usage"]["reported_requests"], 0);

        // 2. Reported turn with zero cache hits: usage_reported == true && cache_read_tokens == 0 => 0.0
        let conv_zero = "conv-cache-zero";
        store
            .set_kv(
                &format!("session_state:{conv_zero}"),
                &json!({
                    "history": [{"role": "user", "content": "hello"}],
                    "usage": {
                        "input_tokens": 1_200,
                        "output_tokens": 200,
                        "cache_read_tokens": 0,
                        "cache_write_tokens": 0,
                        "reasoning_tokens": 0,
                        "usage_reported": true
                    }
                }),
            )
            .unwrap();
        let out_zero = build_context_usage_json(&store, conv_zero, 2);
        assert_eq!(out_zero["cache_hit_rate"].as_f64(), Some(0.0));
        assert_eq!(out_zero["conversation_cache_usage"]["hit_rate_bps"], 0);
        assert_eq!(out_zero["conversation_cache_usage"]["reported_requests"], 1);
    }
}
