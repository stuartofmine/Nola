// SPDX-License-Identifier: AGPL-3.0-only
//! Conversation context, permission state, projection building, and remote model profile resolution.

use crate::json_args::{pick_str, pick_u64, JsonValueExt, StorageErrExt};
use nola_engine::load_session_usage;
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex, Session};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use super::extract_sub_command;
use super::projection::{latest_projection_sequence, projection_event_scope_key};

use crate::context_preparation::{ephemeral, prepare, Limits};
use crate::reply_order::{reply_pieces, ReplyPiece};

type ContextResult<T> = Result<T, (&'static str, String)>;

fn context_settings(store: &Store, id: &str) -> ContextResult<(Option<Value>, Value)> {
    let raw = store.get_kv(&format!("conv_settings:{id}")).storage_err()?;
    let settings = match &raw {
        Some(Value::String(text)) if !text.trim().is_empty() => {
            serde_json::from_str(text).storage_err()?
        }
        Some(Value::Object(_)) => raw.clone().unwrap(),
        None | Some(Value::Null | Value::String(_)) => json!({}),
        _ => return Err(("storage_error", "invalid conversation settings".into())),
    };
    if !settings.is_object() {
        return Err(("storage_error", "invalid conversation settings".into()));
    }
    Ok((raw, settings))
}

fn message_id(m: &Value) -> String {
    m.str_or(&["id"], "").to_ascii_lowercase()
}

fn archived_ids(settings: &Value) -> HashSet<String> {
    settings
        .arr_any(&["compactedMemoryEntries"])
        .into_iter()
        .flatten()
        .flat_map(|entry| entry.arr_any(&["archivedMessageIDs"]).into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::to_ascii_lowercase)
        .collect()
}

fn memory_blocked(blocked: &BTreeSet<String>) -> bool {
    blocked.contains("session_memory") || blocked.contains("memory")
}

fn apply_context_access(
    input: &mut Value,
    blocked: &BTreeSet<String>,
    id: &str,
    summary: Option<&str>,
) {
    let summary = summary.filter(|_| !memory_blocked(blocked));
    input["existing_summary"] = json!(summary);
    let mut items = match input["components"].take() {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    items.retain(|c| {
        !blocked.contains(c.str_or(&["kind"], ""))
            && !(c["kind"] == "session_memory" && (summary.is_some() || memory_blocked(blocked)))
            && !blocked.contains(c.str_or(&["context_source_id"], ""))
    });
    if let Some(content) = summary {
        items.push(json!({"kind":"session_memory","id":format!("conversation:{id}:session_memory"),"content":content}));
    }
    input["components"] = Value::Array(items);
}

fn context_fingerprint(id: &str, messages: &[Value], raw: Option<Value>) -> String {
    let settings = raw.and_then(settings_json_string).unwrap_or_default();
    sha256_hex(
        json!({"conversation_id":id,"messages":messages,"settings":settings})
            .to_string()
            .as_bytes(),
    )
}

fn commit_maintenance(store: &Store, id: &str, input: &Value) -> ContextResult<Value> {
    let conflict = || {
        (
            "revision_conflict",
            "conversation changed during compaction".to_string(),
        )
    };
    let summary = input
        .str_non_empty(&["summary"])
        .ok_or(("invalid_argument", "empty summary".into()))?;
    let original = &input["original_input"];
    let mut current = input["current_input"].clone();
    let source = &input["source"];
    let validated = &input["validated_source"];
    let seq = store.latest_event_sequence(id).storage_err()?;
    let (raw, mut settings) = context_settings(store, id)?;
    let actual = crate::web_api::reconstruct_v2_messages_only(store, id);
    let fingerprint = context_fingerprint(id, &actual, raw.clone());
    if source["conversation_id"] != id
        || validated["conversation_id"] != id
        || source["context_fingerprint"] != fingerprint
        || validated["context_fingerprint"] != fingerprint
    {
        return Err(conflict());
    }
    // Only accept an ordered subsequence of persisted messages, never client-only IDs.
    let mut known = actual.iter().map(message_id);
    let mut archived = archived_ids(&settings);
    let old = original.arr_any(&["messages"]).ok_or_else(conflict)?;
    let latest = current.arr_any(&["messages"]).ok_or_else(conflict)?;
    let canonical = |ms: &[Value]| {
        ms.iter()
            .filter(|m| !ephemeral(m))
            .map(message_id)
            .collect::<Vec<_>>()
    };
    let ids = canonical(old);
    if ids != canonical(latest)
        || ids.iter().any(|mid| {
            mid.is_empty() || !known.any(|candidate| candidate == *mid) || archived.contains(mid)
        })
    {
        return Err(conflict());
    }
    let plan = prepare(original, old.clone(), false);
    let arc = &plan["archive_request"];
    let selected = arc.arr_any(&["message_ids"]).ok_or_else(conflict)?;
    archived.extend(
        selected
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_ascii_lowercase),
    );
    let retained: Vec<_> = latest
        .iter()
        .filter(|m| ephemeral(m) || !archived.contains(&message_id(m)))
        .cloned()
        .collect();
    let blocked = super::conversation_access::blocked(store, id)?;
    apply_context_access(&mut current, &blocked, id, Some(summary));
    let mut output = prepare(&current, retained, true);
    if output["action"] != "ready" {
        return Ok(output);
    }
    let ts = input.i64_any(&["committed_at_ms"]).unwrap_or_else(now_ms);
    let created = chrono::DateTime::from_timestamp_millis(ts)
        .ok_or(("invalid_argument", "invalid timestamp".into()))?
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    settings["sessionMemory"] = json!(summary);
    settings["lastCompactedAt"] = json!(created);
    let entries = settings
        .as_object_mut()
        .unwrap()
        .entry("compactedMemoryEntries")
        .or_insert_with(|| json!([]));
    let excerpt: String = arc
        .arr_any(&["messages"])
        .into_iter()
        .flatten()
        .filter_map(|m| m["content"].as_str())
        .flat_map(|s| s.chars().chain(['\n']))
        .take(512)
        .collect();
    entries.as_array_mut().ok_or(("storage_error","invalid archive entries".into()))?.push(json!({
        "id":new_id(), "createdAt":created, "summary":summary, "rawExcerpt":excerpt,
        "archivedMessageIDs":selected,"archiveID":arc["archive_id"],"archiveDigest":arc["archive_digest"],
        "payloadDigest":plan["payload_digest"]
    }));
    let saved = store
        .with_write_tx(|tx| {
            let key = format!("conv_settings:{id}");
            if tx.latest_event_sequence(id)? != seq
                || tx.get_kv(&key)? != raw
                || nola_store::conversation_access::inherited(&|k| tx.get_kv(k), id)? != blocked
            {
                return Ok(false);
            }
            tx.set_kv(&key, &Value::String(settings.to_string()))?;
            tx.set_kv(
                &format!("ctx_maintenance:{id}"),
                &json!({"conversation_id":id,"committed_at_ms":ts,
            "archive_digest":arc["archive_digest"],"payload_digest":output["payload_digest"]}),
            )?;
            Ok(true)
        })
        .storage_err()?;
    if !saved {
        return Err(conflict());
    }
    output["ok"] = json!(true);
    output["conversation_id"] = json!(id);
    output["committed_at_ms"] = json!(ts);
    Ok(output)
}

pub(super) fn dispatch_context_command(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let (op, payload) = extract_sub_command(args);
    let input = payload.get("input").unwrap_or(payload);
    let raw_conv_id = input
        .get("conversation_id")
        .or_else(|| input.get("id"))
        .or_else(|| input.get("source").and_then(|s| s.get("conversation_id")))
        .or_else(|| payload.get("conversation_id"))
        .or_else(|| payload.get("source").and_then(|s| s.get("conversation_id")))
        .or_else(|| args.get("conversation_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing conversation_id".into()))?;
    let conv_id_owned = super::resolve_canonical_session_id(store, raw_conv_id);
    let conv_id = conv_id_owned.as_str();

    match op {
        "prepare_compaction" => {
            let msgs = crate::web_api::reconstruct_v2_messages_only(store, conv_id);
            let usage = load_session_usage(store, conv_id);
            let (raw, settings) = context_settings(store, conv_id)?;
            let archived = archived_ids(&settings);
            let limits = Limits::new(input.get("budget").unwrap_or(input));
            let mut estimated_tokens: usize = msgs
                .iter()
                .filter(|m| !archived.contains(&message_id(m)))
                .map(nola_types::estimate_continuation_item_tokens)
                .sum();
            if !memory_blocked(&super::conversation_access::blocked(store, conv_id)?) {
                if let Some(summary) = settings.str_non_empty(&["sessionMemory"]) {
                    let bounded = summary.chars().take(16_000).collect::<String>();
                    estimated_tokens += nola_types::estimate_continuation_item_tokens(
                        &json!({"role":"system","content":bounded}),
                    );
                }
            }
            let src_fp = sha256_hex(
                json!({"conversation_id": conv_id, "messages": &msgs})
                    .to_string()
                    .as_bytes(),
            );
            let ctx_fp = context_fingerprint(conv_id, &msgs, raw);
            Ok(json!({
                "conversation_id": conv_id,
                "needed": estimated_tokens >= limits.trigger,
                "message_count": msgs.len(),
                "estimated_tokens": estimated_tokens,
                "trigger_tokens": limits.trigger,
                "target_tokens": limits.target,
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
                .unwrap_or_else(|| json!({"conversation_id":conv_id}));
            let settings = context_settings(store, conv_id)?.1;
            let blocked = super::conversation_access::blocked(store, conv_id)?;
            if !input.is_object() {
                return Err(("invalid_argument", "invalid context input".into()));
            }
            let mut prep = input.clone();
            let mut messages = prep
                .as_object_mut()
                .and_then(|m| m.remove("messages"))
                .and_then(|v| match v {
                    Value::Array(ms) => Some(ms),
                    _ => None,
                })
                .unwrap_or_else(|| crate::web_api::reconstruct_v2_messages_only(store, conv_id));
            let archived = archived_ids(&settings);
            messages.retain(|m| !archived.contains(&message_id(m)));
            apply_context_access(
                &mut prep,
                &blocked,
                conv_id,
                settings.str_non_empty(&["sessionMemory"]),
            );
            let output = prepare(&prep, messages.clone(), false);
            prep["messages"] = Value::Array(messages);
            let mut plan = json!({
                "conversation_id": conv_id, "message_count": output["messages"].as_array().map_or(0, Vec::len),
                "recommended_actions": [], "source": source,
                "instructions": super::compaction_aux::CHECKPOINT
            });
            plan["input"] = prep;
            plan["output"] = output;
            Ok(plan)
        }
        "commit_maintenance" => commit_maintenance(store, conv_id, input),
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
    let meta = store.get_kv(&crate::web_api::session_meta_key(id)).ok().flatten().unwrap_or_default();
    settings_with_meta(store, id, &meta)
}

pub(super) fn settings_with_meta(store: &Store, id: &str, meta: &Value) -> Option<String> {
    let raw = store.get_kv(&format!("conv_settings:{id}")).ok().flatten().and_then(settings_json_string);
    crate::conversation_model::projected_settings(store, id, meta, crate::bot_conversation::live_settings(store, meta, raw))
}

pub(super) fn settings_with_header(store: &Store, id: &str, header: &Value) -> Option<String> {
    let raw = store.get_kv(&format!("conv_settings:{id}")).ok().flatten().and_then(settings_json_string);
    // The header does not say whether the conversation overrides its Bot's model.
    let meta = store.get_kv(&crate::web_api::session_meta_key(id)).ok().flatten().unwrap_or_default();
    crate::conversation_model::projected_settings(store, id, &meta, crate::bot_conversation::settings_from_header(store, header, raw))
}

pub(super) fn settings_json_string(value: Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(raw) => Some(raw),
        other => Some(other.to_string()),
    }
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
    stats: &nola_engine::loop_runner::SessionAccounting,
) -> (Option<f64>, Value) {
    let denom = usage.prompt_tokens(input_excludes_cache);
    let hit_rate_bps = usage.cache_hit_rate_bps_normalized(input_excludes_cache);
    let hit_rate: Option<f64> = hit_rate_bps.map(|bps| (bps as f64) / 10_000.0);
    let hit_rate_percent: Option<f64> = hit_rate.map(|r| (r * 100.0).min(100.0));
    let payload = json!({
        "input_tokens": denom,
        "read_tokens": usage.cache_read_tokens,
        "write_tokens": usage.cache_write_tokens,
        "cache_read_tokens": usage.cache_read_tokens,
        "cache_write_tokens": usage.cache_write_tokens,
        "hit_rate": hit_rate,
        "hit_rate_percent": hit_rate_percent,
        "hit_rate_bps": hit_rate_bps,
        "reported_requests": stats.reported,
        "unreported_requests": stats.unreported,
    });
    (hit_rate_percent, payload)
}

pub(crate) fn build_context_usage_json(store: &Store, conv_id: &str, rev: i64) -> Value {
    context_usage_with_history(store, conv_id, rev, || {
        crate::web_api::history_summary(store, conv_id).estimated_tokens
    })
}

pub(crate) fn estimate_history_tokens(rows: &[Value]) -> u64 {
    rows.iter().map(estimate_json_tokens).sum()
}

/// What a chat's saved model state says about it, without the messages themselves:
/// they can be megabytes, and a list of chats asks for every chat at once.
/// `history_tokens` and `history_preview` stand in for them.
pub(crate) fn state_heads<'a>(store: &Store, ids: impl Iterator<Item = &'a str>) -> HashMap<String, Arc<Value>> {
    type Heads = HashMap<(u64, String), ((i64, i64), Arc<Value>)>;
    static HEADS: OnceLock<Mutex<Heads>> = OnceLock::new();
    let heads = || HEADS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let keys: Vec<String> = ids.map(|id| format!("session_state:{id}")).collect();
    store.kv_stamps(&keys).unwrap_or_default().into_iter().filter_map(|(key, stamp)| {
        let id = key["session_state:".len()..].to_owned();
        let place = (store.instance_id(), key);
        if let Some((_, head)) = heads().get(&place).filter(|(known, _)| *known == stamp) { return Some((id, head.clone())); }
        let mut state = store.get_kv(&place.1).ok()??;
        let history = state.as_object_mut()?.remove("history");
        if let Some(history) = history.as_ref().and_then(Value::as_array) {
            state["history_tokens"] = json!(estimate_history_tokens(history));
            state["history_preview"] = json!(history.iter().rev()
                .filter(|m| matches!(m["role"].as_str(), Some("user" | "assistant")))
                .filter_map(|m| m["content"].as_str()).map(|text| nola_types::strip_markdown_preview(text, 160))
                .find(|text| !text.is_empty()));
        }
        let head = Arc::new(state);
        let mut heads = heads();
        if heads.len() >= 4096 { heads.clear(); }
        heads.insert(place, (stamp, head.clone()));
        Some((id, head))
    }).collect()
}

pub(crate) fn context_usage_with_history(store: &Store, conv_id: &str, rev: i64, history_tokens: impl FnOnce() -> u64) -> Value {
    let session = store.get_session(conv_id).ok().flatten();
    let route = crate::conversation_model::context_route(store, None, session.as_ref());
    context_usage_with_preloaded_state(store, conv_id, rev, route.as_ref(), None, None, history_tokens)
}

pub(crate) fn context_usage_with_preloaded_state(
    store: &Store,
    conv_id: &str,
    rev: i64,
    route: Option<&nola_types::ModelRouteConfig>,
    preloaded_auto_compact_percent: Option<Option<u8>>,
    preloaded_head: Option<Option<&Value>>,
    history_tokens: impl FnOnce() -> u64,
) -> Value {
    let read = if preloaded_head.is_none() { state_heads(store, std::iter::once(conv_id)).remove(conv_id) } else { None };
    let state = preloaded_head.flatten().or(read.as_deref()).unwrap_or(&Value::Null);
    let usage: nola_types::TokenUsage = state
        .get("usage")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let percent = preloaded_auto_compact_percent
        .unwrap_or_else(|| store.get_auto_compact_percent());
    let budget = nola_engine::loop_runner::session_budget(percent, route, state);
    let context_window_tokens = (budget.context_window_tokens as u64).max(1);
    let prompt_token_limit = (budget.prompt_token_limit() as u64).max(1);
    let auto_compact_threshold = budget.auto_compact_threshold() as u64;
    let output_reserved_tokens = budget.reserved_output_tokens as u64;

    // Cumulative usage is for billing and cache statistics only. Each model call
    // resends its prefix, including intermediate calls within the same turn.
    let stats: nola_engine::loop_runner::SessionAccounting = state
        .get("accounting")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let last = stats.last.as_ref().filter(|last| route.as_ref().is_some_and(|r| r.model == last.model));
    let measured = last.and_then(|last| last.input).filter(|&input| input <= context_window_tokens);
    let counts = last.map(|last| last.components).unwrap_or_else(|| {
        let history = state["history_tokens"].as_u64().unwrap_or_else(history_tokens);
        nola_types::RequestTokens { history: history as usize, ..Default::default() }
    });
    let calibration = state["token_calibration"].as_f64().unwrap_or(1.0).clamp(1.0, 2.5);
    let used_tokens = measured.unwrap_or_else(||
        ((counts.total() as f64 * calibration).round() as u64).min(context_window_tokens));
    // The provider measures the total only. Allocate it by request component
    // weights, assigning rounding residue to history.
    let share = |n: usize| (n as u128 * used_tokens as u128 / counts.total().max(1) as u128) as u64;
    let system_tokens = share(counts.system);
    let tools_tokens = share(counts.tools);
    let memory_tokens = share(counts.memory);
    let history_tokens = used_tokens - system_tokens - tools_tokens - memory_tokens;
    let remaining_tokens = context_window_tokens
        .saturating_sub(used_tokens.saturating_add(output_reserved_tokens));
    let usage_percent = ((used_tokens as f64 / context_window_tokens as f64) * 100.0).min(100.0);
    let estimated = measured.is_none();

    let input_excludes_cache = route
        .as_ref()
        .is_some_and(|r| r.protocol == nola_types::ModelProtocol::AnthropicMessages);
    let (cache_hit_rate, conversation_cache_usage) =
        compute_cache_usage_metrics(&usage, input_excludes_cache, &stats);
    let context_breakdown = json!({
        "estimated": true,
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

/// The live journal's part names: `id:text`, `id:text:1`, `id:text:2`.
fn numbered(message_id: &str, kind: &str, n: usize) -> String {
    if n == 0 { format!("{message_id}:{kind}") } else { format!("{message_id}:{kind}:{n}") }
}

pub(super) fn build_conversation_projection_response(
    store: &Store,
    sess: &Session,
    offset: usize,
    limit: Option<usize>,
    before_ordinal: Option<i64>,
    strict_projection_v1: bool,
) -> Value {
    projection_response(store, sess, offset, limit, before_ordinal, strict_projection_v1, false)
}

pub(super) fn conversation_window_response(
    store: &Store, sess: &Session, limit: Option<usize>, before_ordinal: Option<i64>,
    projected: bool,
) -> Value {
    projection_response(store, sess, 0, limit, before_ordinal, projected, true)
}

fn projection_response(
    store: &Store, sess: &Session, offset: usize, limit: Option<usize>,
    before_ordinal: Option<i64>, strict_projection_v1: bool, window_only: bool,
) -> Value {
    // Read both monotonic cursors before the transcript so a racing append cannot
    // stamp an older snapshot with a newer cursor. A rewind also advances this cursor.
    let history_cursor = store.latest_event_sequence(&sess.id).unwrap_or(0).max(0);
    let proj_sequence = latest_projection_sequence(
        store,
        &projection_event_scope_key("conversation", Some(&sess.id)),
    ) as i64;
    // Embedded turns publish their first journal head before the final assistant
    // event. Resolve the active identity before loading messages so completion
    // cannot leave a gap between the live placeholder and the committed row.
    let foreground = super::foreground_run(store, &sess.id).ok().flatten().or_else(|| {
        let run_id = crate::shared_conversation_runtime().active_run_id(&sess.id)?;
        let head = store.get_kv(&format!("journal_head:{}:{run_id}", sess.id)).ok()??;
        let identity = &head["identity"];
        if identity["conversation_id"] != sess.id || identity["run_id"] != run_id {
            return None;
        }
        Some(json!({
            "conversation_id": sess.id,
            "run_id": run_id,
            "assistant_message_id": identity["assistant_message_id"].as_str()?,
            "status": "running"
        }))
    });
    // A live placeholder needs a full identity check against committed rows.
    let page = if window_only && foreground.is_none() {
        before_ordinal.map(|before| crate::web_api::history_slice(store, &sess.id, |total| {
            let (start, end, _) = crate::web_api::history_window_bounds(total, before, limit);
            (start, end)
        }))
    } else {
        None
    };
    let (raw_messages, events, base, raw_len, estimated_tokens) = if let Some(page) = page {
        (page.rows, Vec::new(), page.start, page.total, Some(page.estimated_tokens))
    } else {
        let (rows, events) = if window_only {
            (crate::web_api::reconstruct_v2_messages_only(store, &sess.id), Vec::new())
        } else {
            crate::web_api::reconstruct_v2_messages(store, &sess.id)
        };
        let len = rows.len();
        (rows, events, 0, len, None)
    };
    // A strict window only carries messages and revisions. Avoid constructing
    // an unused directory entry (including its avatar and knowledge payload).
    let mut conv = if window_only {
        store.get_kv(&crate::web_api::session_meta_key(&sess.id)).ok().flatten().unwrap_or_default()
    } else {
        crate::web_api::session_header_json(store, sess)
    };
    let revision = crate::web_api::session_revision(&conv);
    let configuration_revision = conv.i64_any(&["configurationRevision"]).unwrap_or(1).max(1);
    let settings_json = if window_only {
        if strict_projection_v1 { None } else { settings_with_meta(store, &sess.id, &conv) }
    } else {
        settings_with_header(store, &sess.id, &conv)
    };
    let context_usage = context_usage_with_history(store, &sess.id, revision, || {
        estimated_tokens.unwrap_or_else(|| estimate_history_tokens(&raw_messages))
    });
    if !window_only {
        conv["tokenUsage"] = crate::web_api::session_usage_with_context(&context_usage);
        conv["message_count"] = json!(raw_messages.len());
    }
    let mut placeholder = None;
    let active_run_val = foreground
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
                    let mut ph = json!({
                        "id": amid,
                        "message_id": amid,
                        "role": "assistant",
                        "state": "running",
                        "status": "running",
                        "ordinal": ord,
                        "revision": 1,
                        "created_at_ms": created,
                        "parts": []
                    });
                    if let Some(lt) = crate::shared_conversation_runtime()
                        .snapshot(&sess.id)
                        .live_turn
                    {
                        let model_id = lt
                            .resolved_model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                let m = lt.model.trim();
                                (!m.is_empty()).then_some(m)
                            });
                        if let Some(m) = model_id {
                            ph["model_id"] = json!(m);
                        }
                        if let Some(ref backend) = lt.execution_backend {
                            if !backend.trim().is_empty() {
                                ph["execution_backend"] = json!(backend);
                            }
                        }
                        if let Some(ref attr) = lt.reply_attribution {
                            ph["reply_attribution"] = json!(attr);
                        }
                    }
                    placeholder = Some(ph);
                }
            }
            ar
        })
        .unwrap_or(Value::Null);
    let message_count = raw_len + usize::from(placeholder.is_some());
    let total_message_count = message_count as i64;
    let raw_event_sequence = events
        .last()
        .and_then(|e| e.i64_any(&["seq"]))
        .unwrap_or(0);
    let raw_seq = raw_event_sequence.max(history_cursor).max(0);
    let event_sequence = raw_seq.saturating_add(proj_sequence.max(0));

    // The active assistant occupies one position in the transcript, including in offset pages.
    let (start, end, next_before_ordinal) = if let Some(before) = before_ordinal {
        crate::web_api::history_window_bounds(message_count, before, limit)
    } else {
        let start = offset.min(message_count);
        let end = start.saturating_add(limit.unwrap_or(message_count)).min(message_count);
        (start, end, (end < message_count).then_some(end as i64))
    };
    let has_more = next_before_ordinal.is_some();
    let mut canonical_messages: Vec<Value> = raw_messages
        .into_iter()
        .skip(start - base)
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
                        // The same order and part names as the live journal, so a
                        // reply keeps its layout when it is committed.
                        let failed_only = failure.as_deref() == Some(content.as_str());
                        let mut tidx = 0;
                        for piece in reply_pieces(&reasoning, if failed_only { "" } else { &content }, &tool_calls) {
                            let tc = match piece {
                                ReplyPiece::Reasoning(n, summary) => {
                                    parts.push(json!({
                                        "kind": "reasoning", "part_id": numbered(&msg_id, "reasoning", n), "revision": 1,
                                        "state": "completed", "title": "Thinking", "summary": summary.trim()
                                    }));
                                    continue;
                                }
                                ReplyPiece::Text(n, markdown) => {
                                    parts.push(json!({
                                        "kind": "text", "part_id": numbered(&msg_id, "text", n), "revision": 1,
                                        "markdown": markdown, "is_final": true
                                    }));
                                    continue;
                                }
                                ReplyPiece::Tool(call) => call,
                            };
                            tidx += 1;
                            // Runtime chat history uses callId, while journal and CLI
                            // events use call_id. A reload must keep the same disclosure.
                            let call_id = tc.str_non_empty(&["call_id", "callId", "id"])
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{msg_id}:call:{tidx}"));
                            let name = tc.str_any(&["name", "tool"])
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or("tool");
                            let prior = tc.str_or(&["status", "state"], "");
                            let interrupted = matches!(prior, "running" | "pending" | "unknown");
                            let tool_state = if tc.bool_any(&["cancelled"]) == Some(true)
                                || prior == "cancelled" || (interrupted && state == "cancelled") {
                                "cancelled"
                            } else if matches!(prior, "failed" | "incomplete")
                                || tc.bool_any(&["is_error", "isError"]) == Some(true)
                                || tc.bool_any(&["ok"]) == Some(false) || interrupted {
                                "failed"
                            } else {
                                "completed"
                            };
                            let summary = tc.str_any(&["summary"])
                                .filter(|s| !s.is_empty());
                            let arguments = tc
                                .get("arguments")
                                .or_else(|| tc.get("input"))
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            let display_title =
                                nola_engine::runtime::format_tool_activity_title(name, &arguments);
                            let tool_meta = nola_types::tool_presentation_meta(name);
                            let execution_stage =
                                nola_types::classify_tool_execution_stage(name, &arguments);
                            parts.push(json!({
                                "kind": "tool",
                                "part_id": format!("tool:{call_id}"),
                                "revision": 1,
                                "execution_source": {"kind": "model"},
                                "tool_call_id": call_id,
                                "capability_id": name,
                                "title": display_title,
                                "summary": summary,
                                "display_category": tool_meta.display_category,
                                "is_plumbing": tool_meta.is_plumbing,
                                "execution_stage": execution_stage,
                                "origin": {"kind": "core"},
                                "permission": Value::Null,
                                "state": tool_state,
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
                        if !failed_only && !parts.iter().any(|part| part["kind"] == "text") {
                            parts.push(json!({
                                "kind": "text", "part_id": numbered(&msg_id, "text", 0), "revision": 1,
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
                            "id": numbered(&msg_id, "text", 0),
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
    // Admission needs the exact last canonical row and the configuration it
    // belongs to, without an additional UI projection or raw event history.
    if window_only && !strict_projection_v1 {
        return json!({
            "id": sess.id, "title": sess.title, "revision": revision,
            "configuration_revision": configuration_revision, "settings_json": settings_json,
            "created_at_ms": sess.created_at_ms, "updated_at_ms": sess.updated_at_ms,
            "messages": canonical_messages, "total_message_count": total_message_count,
            "before_ordinal": next_before_ordinal, "has_more": has_more
        });
    }
    let committed_message_ids: Vec<String> = canonical_messages
        .iter()
        .filter_map(|m| {
            m.str_any(&["message_id"])
                .map(ToString::to_string)
        })
        .collect();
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

    if window_only {
        return json!({
            "projection": projection,
            "stream_owners": Value::Null,
            "deferred_text_parts": [],
            "event_sequence": event_sequence,
            "total_message_count": total_message_count,
            "before_ordinal": next_before_ordinal,
            "has_more": has_more,
            "assistant_journal_heads": assistant_journal_heads,
        });
    }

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
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let profile_id = pick_str(&[input, args], &["profile_id", "id"])
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "missing 'profile_id'".into()))?;

    let rec = crate::model_control::profiles::get(store, profile_id)?;
    if !rec.is_null() {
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
            .str_any(&["wire_protocol", "wireProtocol", "protocol"])
            .or_else(|| rec.str_any(&["wire_protocol", "wireProtocol", "protocol"]))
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
        let mut resolved = json!({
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
        if crate::model_control::chatgpt_plan::is_plan_reference(profile_id) {
            let facts = crate::model_control::chatgpt_plan::profile_facts(store, profile_id, endpoint)
                .filter(|_| model_name == profile_id && credential_ref.is_none())
                .ok_or(("model_unavailable", "chatgpt_model_unavailable".into()))?;
            resolved["model"] = facts["model"].clone();
            resolved["endpoint"] = facts["endpoint"].clone();
            resolved["wire_protocol"] = facts["wire_protocol"].clone();
            resolved["runtime"]["model_capabilities"] = facts["capabilities"].clone();
        }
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
