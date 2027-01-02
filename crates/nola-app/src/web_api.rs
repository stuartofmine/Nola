// SPDX-License-Identifier: AGPL-3.0-only
//! Clean v2 WebHost JSON projections and workspace/CRUD helpers shared across Web & Windows clients.

use crate::bot_conversation::{BotIdentity, DirectoryBots};
use crate::conversation_knowledge;
use crate::json_args::{copy_non_null_fields, JsonValueExt, KvExt};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_modules::scheduler::{ automation_stats_summary, next_scheduled_at_ms_for_raw, parse_automation_value, };
use nola_modules::ModulesSuite;
use nola_store::{EventPage, Store};
use nola_types::{new_id, now_ms, presentation::ConversationShelf, PermissionProfile, Session};
use serde_json::{json, Value};

use crate::config::{load_active_config, redacted_llm_config, AppliedConfig};

pub const MAX_REVIEW_FILES: usize = 200;
pub const MAX_REVIEW_DIFF_BYTES: usize = 256 * 1024;
mod messaging;
pub(crate) use messaging::{list_messaging_channels, messaging_worker_settings, normalize_messaging_channel};
mod workspace;
pub(crate) use workspace::build_workspace_review;
pub(crate) use workspace::{change_workspace, list_workspace_checkpoints, restore_workspace_checkpoint, workspace_diff_summary, workspace_is_git_repository};

pub fn ms_to_rfc3339(ms: i64) -> String {
    chrono::DateTime::<Utc>::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339()).unwrap_or_else(|| Utc::now().to_rfc3339())
}

/// Concurrent Web, daemon and embedded readers may all be the first reader of a
/// store. Re-read under the writer lock before allocating either persistent ID.
fn persistent_id(store: &Store, key: &str, host: bool) -> Result<String, nola_store::StoreError> {
    let parse = |value: Value| -> Result<String, nola_store::StoreError> {
        value.as_str().map(str::trim)
            .filter(|s| if host { (16..=128).contains(&s.len()) } else { !s.is_empty() })
            .map(str::to_owned)
            .ok_or_else(|| nola_store::StoreError::Other(format!("invalid {key}")))
    };
    if let Some(value) = store.get_kv(key)? { return parse(value); }
    store.with_write_tx(|tx| {
        if let Some(value) = tx.get_kv(key)? { return parse(value); }
        let id = if host { format!("nola-host-{}", new_id().replace('-', "")) } else { new_id() };
        tx.set_kv(key, &json!(id))?;
        Ok(id)
    })
}

pub(crate) fn initialize_host(store: &Store) -> Result<String, String> {
    let host = persistent_id(store, "host_id", true).map_err(|e| e.to_string())?;
    persistent_id(store, "source_store_epoch", false).map_err(|e| e.to_string())?;
    Ok(host)
}

fn invalid_source(error: nola_store::StoreError) -> String {
    // The existing infallible projection APIs use an empty value for unavailable
    // evidence. Do not issue a transient identity that another reader can never see.
    eprintln!("[Nola] source identity unavailable: {error}");
    String::new()
}

pub fn ensure_host_id(store: &Store) -> String {
    persistent_id(store, "host_id", true).unwrap_or_else(invalid_source)
}

pub(crate) fn ensure_source_store_epoch(store: &Store) -> String {
    persistent_id(store, "source_store_epoch", false).unwrap_or_else(invalid_source)
}

/// A read pinned by a remote client must never switch to another host or
/// store, including between consecutive ranges of the same document.
pub(crate) fn check_expected_source(store: &Store, args: &Value) -> Result<(), &'static str> {
    for (field, key, mismatch) in [
        ("expected_host_id", "host_id", "host_identity_mismatch"),
        ("expected_source_store_epoch", "source_store_epoch", "source_store_epoch_mismatch"),
    ] {
        let Some(expected) = args.get(field) else { continue };
        let current = store.get_kv(key).map_err(|_| "storage_error")?;
        let id = current.as_ref().and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if id.is_none() || id != expected.as_str() { return Err(mismatch); }
    }
    Ok(())
}

pub(crate) use nola_types::session_revision;

pub fn session_meta_key(id: &str) -> String { format!("conv_meta:{id}") }

/// Archived by hand and without a new message since.
pub(crate) fn session_is_archived(store: &Store, session: &Session) -> bool {
    let meta = store.get_kv(&session_meta_key(&session.id)).ok().flatten().unwrap_or_default();
    ConversationShelf::read(&meta, store.last_user_message_at_ms(&session.id).ok().flatten(), session.created_at_ms).archived
}


/// Strictly normalize any persisted or caller-supplied permission profile name to
/// `"workspace_auto"`, `"cautious"`, or `"allow_all"`, defaulting unknown/legacy values to `"workspace_auto"`.
pub fn normalize_permission_profile(raw: Option<&str>) -> &'static str {
    raw.and_then(|s| PermissionProfile::parse_strict(s).ok()).unwrap_or(PermissionProfile::WorkspaceAuto).as_canonical_str()
}

/// Read `hooks_enabled` and `plugin_hooks_enabled` from Rust Core settings (both default false)
/// and construct the active `HookRunner`.
pub(crate) fn load_configured_hooks(
    store: &Store,
    workspace_root: &Path,
    user_home: Option<&Path>,
    workspace_trusted: bool,
) -> nola_engine::hooks::HookRunner {
    nola_modules::local_models_plugins::load_configured_hooks( store, workspace_root, user_home, workspace_trusted, )
}

/// Read the host-wide default permission profile from KV `"agent_settings"`, falling back to
/// `PermissionProfile::WorkspaceAuto` when absent or invalid.
pub(crate) fn global_default_permission_profile(store: &Store) -> PermissionProfile {
    permission_from_settings(store.get_kv("agent_settings").ok().flatten())
}

pub(crate) fn permission_from_settings(settings: Option<Value>) -> PermissionProfile {
    settings.and_then(|v| {
            v.str_any(&["permission_profile", "permissionProfile"]).and_then(|s| PermissionProfile::parse_strict(s).ok())
        }).unwrap_or(PermissionProfile::WorkspaceAuto)
}

/// Resolve the authoritative active `PermissionProfile` for a conversation from `runtime_state`.
pub fn effective_conversation_permission_profile(store: &Store, conversation_id: &str) -> nola_types::PermissionProfile {
    let raw = crate::runtime_state::load_conversation_control_state(store, conversation_id).permission_profile;
    nola_types::PermissionProfile::parse_strict(&raw).unwrap_or(nola_types::PermissionProfile::WorkspaceAuto)
}

pub fn persist_always_allow_rule_with_context(
    store: &Store,
    workspace: &Path,
    tool_name: &str,
    args: &Value,
    reason: &str,
    profile: nola_types::PermissionProfile,
) {
    let meta = nola_engine::classify_approval_metadata_for_profile(tool_name, args, reason, profile);
    if !meta.allow_session_grant { return; }
    let is_sandbox_escalation = nola_engine::is_sandbox_escalation_approval(tool_name, args, reason);
    let (tool_pattern, resource_pattern) = if matches!(tool_name, "bash" | "pty_exec") {
        let Some(cmd) = args.str_any(&["command"]).map(str::trim) else { return; };
        if cmd.is_empty() || nola_engine::policy::bash_command_sensitive_reason(cmd).is_some()
            || nola_engine::policy::dangerous_shell_command_reason(cmd).is_some()
        { return; }
        if is_sandbox_escalation {
            if profile == nola_types::PermissionProfile::Cautious { return; }
            ("bash".to_string(), nola_engine::sandbox_escalate_command_pattern(cmd, workspace))
        } else if let Some(prefix) = nola_engine::policy::suggest_command_prefix(cmd) {
            ("bash".to_string(), format!("bash_prefix:{prefix}"))
        } else if !cmd.contains('\n') && !cmd.contains('\r') && cmd.chars().count() <= 240 {
            if let Some(res) = nola_engine::policy::primary_resource_pattern(tool_name, args, workspace)
            {
                (tool_name.to_string(), res)
            } else { return; }
        } else { return; }
    } else {
        let Some(res) = nola_engine::policy::primary_resource_pattern(tool_name, args, workspace)
        else { return; };
        let raw_target = res.strip_prefix("exact:").unwrap_or(&res);
        if nola_engine::is_sensitive_path(raw_target).is_some()
            || nola_engine::is_protected_workspace_meta_path(Path::new(raw_target), workspace).is_some()
        { return; }
        (tool_name.to_string(), res)
    };

    let entry = json!({
        "action": "allow", "tool_pattern": tool_pattern, "resource_pattern": resource_pattern, "enabled": true, "source": "allow_always",
        "created_at_ms": now_ms(),
    });
    let _ = store.with_write_tx(|tx| {
        let existing = tx.get_kv("permission_rules")?.unwrap_or_else(|| json!([]));
        let mut updated = existing.clone();
        let arr_opt = if updated.is_array() {
            updated.as_array_mut()
        } else if updated.get("rules").is_some_and(|v| v.is_array()) {
            updated.get_mut("rules").and_then(|v| v.as_array_mut())
        } else {
            updated = json!([]);
            updated.as_array_mut()
        };
        if let Some(arr) = arr_opt {
            let duplicate = arr.iter().any(|item| {
                item.bool_any(&["enabled"]) != Some(false) && item.str_any(&["action", "decision"])
                        .is_some_and(|a| a.eq_ignore_ascii_case("allow")) && item.str_any(&["tool_pattern", "tool"])
                        == entry["tool_pattern"].as_str() && item.str_any(&["resource_pattern", "resource"])
                        == entry["resource_pattern"].as_str()
            });
            if !duplicate {
                arr.push(entry);
                tx.set_kv("permission_rules", &updated)?;
            }
        }
        Ok(())
    });
}

/// Validate an incoming `POST /api/agent/permission_rules` payload before persisting to KV
/// `"permission_rules"`. Rejects invalid schemas, empty tool patterns, unknown actions,
/// unscoped/wildcard allow rules, sensitive paths, protected workspace metadata, and
/// sensitive/dangerous shell commands (matching `persist_always_allow_rule_with_context`).
pub fn validate_permission_rules_payload(body: &Value, workspace: &Path) -> Result<(), (&'static str, String)> {
    let inv = |msg: String| Err(("invalid_argument", msg));
    let items = body.as_array().or_else(|| body.arr_any(&["rules"])).ok_or_else(|| {
        ("invalid_argument", "permission_rules payload must be a JSON array or an object with a 'rules' array".into())
    })?;

    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else { return inv(format!("permission_rules[{idx}] must be a JSON object")); };
        let Some(tool_pattern) = item.str_non_empty(&[
            "tool_pattern", "tool", "tool_name", "capability_pattern", "capability_id", "matcher",
        ]) else { return inv(format!("permission_rules[{idx}] missing non-empty tool_pattern")); };
        let raw_action = match obj.val_any(&["action", "decision"]) {
            Some(val) => val.as_str().ok_or_else(|| ("invalid_argument", format!("permission_rules[{idx}] action must be a string")))?,
            None => "allow",
        };
        let action = raw_action.trim().to_ascii_lowercase();
        if !matches!(action.as_str(), "allow" | "ask" | "deny") {
            return inv(format!("permission_rules[{idx}] invalid action '{raw_action}': expected allow, ask, or deny"));
        }
        let mut resource_pattern: Option<&str> = None;
        for key in ["resource_pattern", "resource", "pattern"] {
            if let Some(val) = obj.get(key).filter(|v| !v.is_null()) {
                let s = val.as_str().ok_or_else(|| ("invalid_argument", format!("permission_rules[{idx}].{key} must be a string")))?;
                resource_pattern = Some(s.trim());
                break;
            }
        }
        if action == "allow" && item.bool_any(&["enabled"]) != Some(false) {
            let trimmed_res = resource_pattern.filter(|s| !s.is_empty());
            if tool_pattern == "*" && trimmed_res.is_none_or(|r| r == "*") {
                return inv(format!("permission_rules[{idx}] wildcard allow rule is not permitted"));
            }
            let is_shell = matches!(tool_pattern, "bash" | "pty_exec" | "bash_control") || tool_pattern.starts_with("pty_");
            if let Some(res) = trimmed_res {
                if is_shell || res.starts_with("bash_prefix:") {
                    if !res.starts_with("sandbox_escalate:") {
                        let cmd = res.strip_prefix("bash_prefix:").or_else(|| res.strip_prefix("exact:")).unwrap_or(res).trim();
                        if cmd.is_empty() || cmd == "*" {
                            return inv(format!("permission_rules[{idx}] shell allow rule requires a concrete command or prefix"));
                        }
                        if let Some(reason) = nola_engine::policy::bash_command_sensitive_reason(cmd) {
                            return inv(format!("permission_rules[{idx}] sensitive shell command not permitted: {reason}"));
                        }
                        if let Some(reason) = nola_engine::policy::dangerous_shell_command_reason(cmd) {
                            return inv(format!("permission_rules[{idx}] dangerous shell command not permitted: {reason}"));
                        }
                    }
                } else {
                    let raw_target = res.strip_prefix("exact:").unwrap_or(res);
                    if let Some(reason) = nola_engine::is_sensitive_path(raw_target) {
                        return inv(format!("permission_rules[{idx}] sensitive path not permitted: {reason}"));
                    }
                    if let Some(reason) = nola_engine::is_protected_workspace_meta_path(Path::new(raw_target), workspace) {
                        return inv(format!("permission_rules[{idx}] protected workspace metadata path not permitted: {reason}"));
                    }
                }
            } else if is_shell { return inv(format!("permission_rules[{idx}] unscoped shell allow rule is not permitted")); }
        }
    }
    Ok(())
}

/// Hydrate user-level permission rules from SQLite KV (`"agent_settings".bash_prefixes` and
/// `"permission_rules"`) into `policy` at `RuleScope::User`.
pub(crate) fn apply_store_user_permission_rules(store: &Store, policy: &mut nola_engine::EffectivePolicy) {
    policy.apply_stored_user_rules(store);
}

// Keep the published Rust entry points while all transports share one implementation.
pub use crate::bot_conversation::{conversation_bot_context_block, conversation_bot_record, prepare_turn_bot_context};

/// Build the `[Conversation Goal]` system block when a conversation has an active bound goal.
pub fn conversation_goal_block(store: &Store, id: &str) -> Option<nola_types::FrozenSystemBlock> {
    let canonical = crate::runtime_state::resolve_canonical_session_id(store, id);
    let goal = crate::conversation_goals::current_conversation_goal(store, &canonical).ok()?;
    let status = goal["controlState"].as_str()?;
    if matches!(status, "cancelled" | "completed" | "failed") { return None; }
    let title = goal["title"].as_str().unwrap_or("").trim();
    let objective = goal["objective"].as_str().unwrap_or("").trim();
    if title.is_empty() && objective.is_empty() { return None; }
    let mut text = format!("[Conversation Goal ({status})]\nTitle: {title}\n{objective}");
    if matches!(status, "paused" | "scheduled" | "needs_user") {
        text.push_str("\nDo not resume autonomous work while this goal is on hold.");
    }
    for constraint in goal["constraints"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        text.push_str("\n- ");
        text.push_str(constraint);
    }
    Some(nola_types::FrozenSystemBlock { id: "conversation_goal".into(), text })
}

/// Build the `[Available Experts (Callable as Subagents)]` system block from active saved experts.
pub fn available_subagent_experts_block(
    suite: &nola_modules::ModulesSuite,
) -> Option<nola_types::FrozenSystemBlock> {
    let expert_lines: Vec<String> = suite
        .list_records::<Value>("expert_peer")
        .unwrap_or_default()
        .iter()
        .filter_map(|exp| {
            if matches!(
                exp.str_or(&["availability"], "active").to_ascii_lowercase().as_str(),
                "disabled" | "archived"
            ) {
                return None;
            }
            if !exp
                .pointer("/defaults/subagentCallable")
                .or_else(|| exp.get("subagent_callable"))
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                return None;
            }
            let (eid, name) = (exp.str_or(&["id"], "").trim(), exp.str_or(&["name"], "").trim());
            if eid.is_empty() || name.is_empty() {
                return None;
            }
            let desc = exp.str_any(&["description"]).map(str::trim).unwrap_or("");
            let tools: Vec<&str> = exp
                .arr_any(&["allowed_tools"])
                .filter(|a| !a.is_empty())
                .or_else(|| exp.pointer("/defaults/allowedTools").and_then(Value::as_array))
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let mut meta = vec![format!("id={eid}")];
            let backend = nola_engine::expert_executor::read_expert_backend(exp);
            if !backend.eq_ignore_ascii_case("nola") {
                meta.push(format!("backend={backend}"));
            }
            if let Some(model) = nola_engine::subagents::expert_model_override(exp) {
                meta.push(format!("model={model}"));
            }
            meta.push(if tools.is_empty() {
                "tools: all default".into()
            } else {
                format!("tools: {}", tools.join(", "))
            });
            let meta_str = meta.join("; ");
            Some(if desc.is_empty() {
                format!("- @{name} ({meta_str})")
            } else {
                format!("- @{name} ({meta_str}) — {desc}")
            })
        })
        .collect();
    if expert_lines.is_empty() {
        return None;
    }
    Some(nola_types::FrozenSystemBlock {
        id: "available_subagent_experts".into(),
        text: format!(
            "[Available Experts (Callable as Subagents)]\nYou can directly invoke any of these saved experts as a focused subagent via `delegate_expert` or `spawn_agent(expert=...)` when delegating specialized work helps the user's request:\n{}",
            expert_lines.join("\n")
        ),
    })
}

/// Project real persisted `TokenUsage` from `session_state:{session_id}` along with
/// prompt-cache hit rate and active context breakdown.
pub fn session_usage_json(store: &Store, session_id: &str) -> Value {
    let ctx = crate::daemon::context::build_context_usage_json(store, session_id, 1); session_usage_with_context(&ctx)
}

pub(crate) fn session_usage_with_context(ctx: &Value) -> Value {
    let usage = &ctx["usage"];
    let total = usage["input_tokens"].as_u64().unwrap_or(0).saturating_add(usage["output_tokens"].as_u64().unwrap_or(0)); json!({
    "inputTokens": usage["input_tokens"], "outputTokens": usage["output_tokens"], "totalTokens": total,
    "cacheReadTokens": usage["cache_read_tokens"], "cacheWriteTokens": usage["cache_write_tokens"],
    "reasoningTokens": usage["reasoning_tokens"], "usageReported": usage["usage_reported"],
    "cumulative_input_tokens": ctx["cumulative_input_tokens"], "used_tokens": ctx["used_tokens"], "cache_hit_rate": ctx["cache_hit_rate"],
    "conversation_cache_usage": ctx["conversation_cache_usage"], "context_breakdown": ctx["context_breakdown"] })
}

pub use crate::model_catalog::infer_model_capabilities;

pub fn session_to_conversation_json(store: &Store, s: &Session) -> Value { session_to_conversation_json_with_config(store, s, None) }

pub fn session_to_conversation_json_with_config(
    store: &Store,
    s: &Session,
    preloaded_cfg: Option<&crate::config::AppliedConfig>,
) -> Value {
    let route = crate::conversation_model::context_route(store, preloaded_cfg, Some(s));
    let history = history_summary(store, &s.id);
    let header = session_header_json_inner(store, s, None, None, None, None, None, None, Some(history.total), None);
    with_usage(store, s, header, history, route.as_ref(), None, None)
}

fn with_usage(
    store: &Store, s: &Session, mut header: Value, history: HistorySlice,
    route: Option<&nola_types::ModelRouteConfig>,
    preloaded_auto_compact_percent: Option<Option<u8>>,
    preloaded_head: Option<Option<&Value>>,
) -> Value {
    let ctx = crate::daemon::context::context_usage_with_preloaded_state(
        store,
        &s.id,
        1,
        route,
        preloaded_auto_compact_percent,
        preloaded_head, || history.estimated_tokens,
    );
    header["tokenUsage"] = session_usage_with_context(&ctx);
    header["message_count"] = json!(history.total);
    header
}

pub fn sessions_to_conversation_json(store: &Store, sessions: &[Session]) -> Vec<Value> {
    session_page(store, sessions, true)
}

pub(crate) fn sessions_to_header_json(store: &Store, sessions: &[Session]) -> Vec<Value> {
    session_page(store, sessions, false)
}

fn session_page(store: &Store, sessions: &[Session], include_usage: bool) -> Vec<Value> {
    if sessions.is_empty() { return Vec::new(); }
    let cfg = include_usage.then(|| load_active_config(store));
    let auto_compact_percent = include_usage.then(|| store.get_auto_compact_percent());
    let default_profile = global_default_permission_profile(store);
    let auto_archive_days = store.get_conversation_auto_archive_days();
    let mut bots = DirectoryBots::default();
    let mut selections = crate::conversation_model::Selections::default();
    let mut routes = HashMap::new();
    let mut kv_keys = Vec::with_capacity(sessions.len() * 3);
    let mut scopes = Vec::with_capacity(sessions.len());
    for s in sessions {
        kv_keys.push(session_meta_key(&s.id));
        kv_keys.push(conversation_knowledge::key(&s.id));
        if include_usage { kv_keys.push(format!("conv_settings:{}", s.id)); }
        scopes.push(s.id.clone());
    }
    let kv_map = store.get_kv_batch(&kv_keys).unwrap_or_default();
    let heads = crate::daemon::context::state_heads(store, sessions.iter().map(|s| s.id.as_str()));
    let last_user_map = store.last_user_message_timestamps_batch(&scopes).unwrap_or_default();
    let rev_map = store.batch_transcript_scope_revisions(&scopes).unwrap_or_default();
    sessions.iter().map(|s| {
        let meta = kv_map.get(&session_meta_key(&s.id)).unwrap_or(&Value::Null);
        let bot = bots.header(store, meta);
        let head = heads.get(&s.id).map(AsRef::as_ref);
        let rev = rev_map.get(&s.id).copied();
        let history = include_usage.then(|| history_summary_with_preloaded(store, &s.id, rev));
        let count = history.as_ref().map(|h| h.total).or_else(|| rev.and_then(|(_, n)| (n == 0).then_some(0)));
        let header = session_header_json_inner(
            store, s, Some(default_profile), Some(auto_archive_days), Some((meta, &bot)),
            Some(kv_map.get(&conversation_knowledge::key(&s.id))), Some(head),
            Some(last_user_map.get(&s.id).copied()), count, rev.map(|(stamp, _)| stamp),
        );
        let (Some(cfg), Some(history)) = (&cfg, history) else { return header };
        let settings = kv_map.get(&format!("conv_settings:{}", s.id));
        let row = crate::conversation_model::effective_session_with(s, meta, settings, |_| bot.model.clone());
        // Cache misses too. A missing account must not fall back to the default or a namesake.
        let key = (row.model_connection.clone(), row.model_id.clone());
        let base = routes.entry(key).or_insert_with(|| selections.budget_route(store, cfg, Some(&row), None));
        let mut route = base.as_ref().map(std::borrow::Cow::Borrowed);
        if let (Some(route), Some(settings)) = (&mut route, settings) {
            selections.apply_overrides(store, route.to_mut(), Some(settings));
        }
        with_usage(store, s, header, history, route.as_deref(), auto_compact_percent, Some(head))
    }).collect()
}

/// Exclusive upper bound in projected messages, never raw event sequence numbers.
pub(crate) fn history_window_bounds(total: usize, before: i64, limit: Option<usize>) -> (usize, usize, Option<i64>) {
    let end = (before.max(0) as usize).min(total);
    let start = end.saturating_sub(limit.unwrap_or(total));
    (start, end, (start > 0).then_some(start as i64))
}

pub(crate) struct HistorySlice { pub rows: Vec<Value>, pub start: usize, pub total: usize, pub estimated_tokens: u64, }

type HistorySummaryCacheMap = HashMap<(u64, String), ((i64, i64), usize, u64)>;

fn history_summary_cache() -> &'static Mutex<HistorySummaryCacheMap> {
    static CACHE: OnceLock<Mutex<HistorySummaryCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn history_summary_with_preloaded(store: &Store, id: &str, preloaded_rev: Option<((i64, i64), usize)>) -> HistorySlice {
    if !id.starts_with("sub_") {
        if let Some((stamp, activity)) = preloaded_rev {
            if activity == 0 { return HistorySlice { rows: Vec::new(), start: 0, total: 0, estimated_tokens: 0, }; }
            if let Some(index) = store.transcript_index(id, stamp) {
                return HistorySlice { rows: Vec::new(), start: 0, total: index.message_count, estimated_tokens: index.estimated_tokens, };
            }
            let cache_key = (store.instance_id(), id.to_owned());
            if let Ok(guard) = history_summary_cache().lock() {
                if let Some(&(cached_stamp, total, estimated_tokens)) = guard.get(&cache_key) {
                    if cached_stamp == stamp { return HistorySlice { rows: Vec::new(), start: 0, total, estimated_tokens, }; }
                }
            }
            let slice = history_slice_with_revision(store, id, Some(stamp), |_| (0, 0));
            if let Ok(mut guard) = history_summary_cache().lock() {
                if guard.len() >= 2048 { guard.clear(); }
                guard.insert(cache_key, (stamp, slice.total, slice.estimated_tokens));
            }
            return slice;
        }
    }
    history_summary(store, id)
}

/// Use the same revision-checked counts as paging without materializing any rows.
pub(crate) fn history_summary(store: &Store, id: &str) -> HistorySlice { history_slice(store, id, |_| (0, 0)) }

pub(crate) fn history_slice(store: &Store, id: &str, bounds: impl Fn(usize) -> (usize, usize)) -> HistorySlice {
    // Child sessions can synthesize assignment and outcome rows outside the log.
    let revision = (!id.starts_with("sub_")).then(|| store.transcript_scope_revision(id).ok()).flatten();
    history_slice_with_revision(store, id, revision, bounds)
}

fn history_slice_with_revision(
    store: &Store, id: &str, revision: Option<(i64, i64)>, bounds: impl Fn(usize) -> (usize, usize),
) -> HistorySlice {
    if let Some(stamp) = revision {
        if let Some(index) = store.transcript_index(id, stamp) {
            let (start, end) = bounds(index.message_count);
            if start == end {
                return HistorySlice { rows: Vec::new(), start, total: index.message_count, estimated_tokens: index.estimated_tokens, };
            }
            // Expand both ends to whole turns. A trailing chat_assistant can
            // replace turn_completed, and failures can modify the preceding reply.
            let left = index.turns.partition_point(|&(ordinal, _)| ordinal <= start);
            let right = index.turns.partition_point(|&(ordinal, _)| ordinal < end);
            let (base, first) = left.checked_sub(1).map(|i| index.turns[i]).unwrap_or((0, 1));
            let (stop, last) = index.turns.get(right).map(|&(ordinal, seq)| (ordinal, seq - 1)).unwrap_or((index.message_count, i64::MAX));
            if let Ok(events) = store.transcript_events(id, first, last) {
                let (mut rows, _) = project_events(store, id, &events, false, true);
                if rows.len() == stop - base && store.transcript_scope_revision(id).ok() == Some(stamp) {
                    return HistorySlice {
                        rows: rows.drain(start - base..end - base).collect(),
                        start, total: index.message_count, estimated_tokens: index.estimated_tokens,
                    };
                }
            }
        }
    }
    let mut rows = if revision.is_some() {
        match store.transcript_events(id, 1, i64::MAX) {
            Ok(events) => project_events(store, id, &events, false, true).0,
            Err(_) => reconstruct_v2_messages_only(store, id),
        }
    } else { reconstruct_v2_messages_only(store, id) };
    let total = rows.len();
    let (start, end) = bounds(total);
    let tokens = crate::daemon::context::estimate_history_tokens(&rows);
    if let Some(stamp) = revision {
        if total > 0 && store.transcript_scope_revision(id).ok() == Some(stamp) {
            let turns = rows.iter().enumerate().filter_map(|(i, row)| {
                if row["role"] != "user" { return None; }
                // Recovered paired inputs have no event sequence.
                Some((i, row["seq"].as_i64()?))
            }).collect();
            store.remember_transcript(id, stamp, nola_store::TranscriptIndex { message_count: total, estimated_tokens: tokens, turns, });
        }
    }
    HistorySlice { rows: rows.drain(start..end).collect(), start, total, estimated_tokens: tokens, }
}

pub fn conversation_message_window(store: &Store, id: &str, before: Option<i64>, from: Option<i64>, limit: Option<i64>) -> Value {
    let sequence = store.latest_event_sequence(id).unwrap_or(0);
    let page = history_slice(store, id, |total| {
        let end = before.unwrap_or(i64::MAX);
        let length = match from {
            Some(n) if n >= 0 && (n == 0 || (n as usize) < total) => (end.max(0) as usize).min(total).saturating_sub(n as usize),
            _ => limit.unwrap_or(80).clamp(1, 500) as usize,
        };
        let (start, end, _) = history_window_bounds(total, end, Some(length));
        (start, end)
    });
    let cursor = (page.start > 0).then_some(page.start);
    let ctx = crate::daemon::context::context_usage_with_history(store, id, 1, || page.estimated_tokens);
    json!({
        "conversationId": id, "messages": page.rows, "usage": session_usage_with_context(&ctx),
        "beforeOrdinal": cursor, "totalMessageCount": page.total, "hasMore": cursor.is_some(),
        "projectionRevision": 1, "eventSequence": sequence
    })
}

pub(crate) fn conversation_preview(store: &Store, id: &str, locale: Option<crate::tui::i18n::TuiLocale>) -> Value {
    // Start at a user boundary so tool/assistant merging uses exactly the same
    // projection as the transcript. Fall back for long runs or empty captions.
    let after = store.latest_event_sequence(id).unwrap_or(0).saturating_sub(16).max(0);
    if after > 0 && !id.starts_with("sub_") {
        if let Ok(EventPage::Events(events)) = store.events_after(id, after, i64::MAX as usize) {
            if let Some(index) = events.iter().rposition(|e| matches!(e.kind.as_str(), "user_message" | "chat_user" | "messaging_inbound")) {
                let (rows, _) = project_events(store, id, &events[index..], false, false);
                if let Some(row) = preview_row(rows, locale) { return json!({"conversationId": id, "messages": [row]}); }
            }
        }
    }
    let (rows, _) = reconstruct_v2_messages_inner(store, id, false, false);
    let messages = preview_row(rows, locale).into_iter().collect::<Vec<_>>();
    json!({"conversationId": id, "messages": messages})
}

fn preview_row(rows: Vec<Value>, locale: Option<crate::tui::i18n::TuiLocale>) -> Option<Value> {
    rows.into_iter().rev().filter(|m| m["role"] != "system").find_map(|mut m| {
        if let Some(locale) = locale {
            crate::reasons::describe_failure(&mut m, locale);
        } else if m["status"] == "failed" && m["role"] == "assistant"
            && (m["content"] == m["error"] || m.str_non_empty(&["content"]).is_none())
        {
            // The shared directory cache has no reader locale. Preview the
            // question when there is no answer, never a cached diagnostic.
            return None;
        }
        // A reply that is only an interface is known by what the interface says.
        let shown = m["uiSurfaces"].as_array().and_then(|shown| shown.first()).filter(|_| m.str_non_empty(&["content"]).is_none())
            .and_then(|surface| serde_json::from_value(surface.clone()).ok()).map(|surface| nola_modules::a2ui_text::as_markdown(&surface).replace("\\\n", "\n")).unwrap_or_default();
        let text = m.str_non_empty(&["content"]).or_else(|| m.str_non_empty(&["error"])).or(Some(shown.as_str()).filter(|words| !words.is_empty()))?;
        Some(json!({"id": m["id"], "role": m["role"], "content": text.trim().chars().take(640).collect::<String>()}))
    })
}

pub(crate) fn workspace_display_name(workspace_root: &str) -> Option<String> {
    let cleaned = workspace_root.trim().trim_end_matches(['/', '\\']);
    if cleaned.is_empty() || cleaned.eq_ignore_ascii_case("default") || is_scratch_workspace_path(Path::new(cleaned))
    { return None; }
    cleaned.rsplit(['/', '\\']).find(|segment| !segment.is_empty()).map(ToString::to_string)
}

type PreviewCacheMap = HashMap<(u64, String), ((i64, i64), Option<String>)>;

fn preview_cache() -> &'static Mutex<PreviewCacheMap> {
    static CACHE: OnceLock<Mutex<PreviewCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_conversation_preview(store: &Store, id: &str, preloaded_stamp: Option<(i64, i64)>) -> Option<String> {
    if let Some(stamp) = preloaded_stamp {
        let key = (store.instance_id(), id.to_owned());
        if let Ok(guard) = preview_cache().lock() {
            if let Some((cached_stamp, cached_preview)) = guard.get(&key) { if *cached_stamp == stamp { return cached_preview.clone(); } }
        }
        let computed = conversation_preview_text(store, id);
        if let Ok(mut guard) = preview_cache().lock() {
            if guard.len() >= 2048 { guard.clear(); }
            guard.insert(key, (stamp, computed.clone()));
        }
        return computed;
    }
    conversation_preview_text(store, id)
}

/// The one-line plain text every conversation list shows for its latest message.
pub(crate) fn conversation_preview_text(store: &Store, id: &str) -> Option<String> {
    let prev = conversation_preview(store, id, None);
    prev["messages"].as_array().and_then(|arr| arr.last()).and_then(|m| m.str_non_empty(&["content"]))
        .map(|raw| nola_types::strip_markdown_preview(raw, 160)).filter(|clean| !clean.is_empty())
}

pub(crate) fn session_header_json(store: &Store, s: &Session) -> Value {
    session_header_json_inner(store, s, None, None, None, None, None, None, None, None)
}

#[allow(clippy::too_many_arguments)]
fn session_header_json_inner(
    store: &Store,
    s: &Session,
    preloaded_default_profile: Option<PermissionProfile>,
    preloaded_auto_archive_days: Option<u16>,
    preloaded_meta: Option<(&Value, &BotIdentity)>,
    preloaded_knowledge: Option<Option<&Value>>,
    preloaded_head: Option<Option<&Value>>,
    preloaded_last_user_ms: Option<Option<i64>>,
    known_message_count: Option<usize>,
    preloaded_stamp: Option<(i64, i64)>,
) -> Value {
    let (owned_meta, owned_bot);
    let (meta, bot) = match preloaded_meta {
        Some(pair) => pair,
        None => {
            owned_meta = store.get_kv(&session_meta_key(&s.id)).ok().flatten().unwrap_or_default();
            owned_bot = BotIdentity::resolve(store, &owned_meta, &Value::Null);
            (&owned_meta, &owned_bot)
        }
    };
    let revision = session_revision(meta);
    let config_rev = meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1);
    let has_bot = bot.id.is_some();
    let explicit_perm_flag = meta.bool_any(&["permissionProfileExplicit", "permission_profile_explicit"]).unwrap_or(false);
    let explicit_perm = meta.val_any(&["permissionProfile", "permission_profile"]);
    let permission_profile = if !has_bot || explicit_perm_flag {
        match explicit_perm {
            Some(v) if !v.is_null() && v.as_str().map(str::trim) != Some("") => normalize_permission_profile(v.as_str()),
            _ => bot.permission_profile.as_deref()
                .map(|p| normalize_permission_profile(Some(p)))
                .unwrap_or_else(|| preloaded_default_profile.unwrap_or_else(|| global_default_permission_profile(store)).as_canonical_str()),
        }
    } else {
        bot.permission_profile.as_deref()
            .map(|p| normalize_permission_profile(Some(p)))
            .unwrap_or_else(|| preloaded_default_profile.unwrap_or_else(|| global_default_permission_profile(store)).as_canonical_str())
    };
    let explicit_effort_flag = meta.bool_any(&["reasoningEffortExplicit", "reasoning_effort_explicit"]).unwrap_or(false);
    let reasoning_effort = if !has_bot || explicit_effort_flag {
        meta.str_non_empty(&["reasoningEffort", "reasoning_effort"])
            .or(bot.reasoning_effort.as_deref())
            .unwrap_or("automatic")
    } else {
        bot.reasoning_effort.as_deref().unwrap_or("automatic")
    };
    let explicit_model_flag = meta.bool_any(&["modelExplicit", "model_explicit"]).unwrap_or(false);
    let selected_model_id = if !has_bot || explicit_model_flag {
        meta.str_non_empty(&["selectedModelId"])
            .or(s.model_id.as_deref())
            .or(bot.model.as_deref())
            .unwrap_or("")
    } else {
        bot.model.as_deref().unwrap_or("")
    };
    let execution_backend = if meta.bool_any(&["executionBackendExplicit", "execution_backend_explicit"]).unwrap_or(false) {
        meta.str_non_empty(&["execution_backend", "executionBackend"])
            .or(bot.execution_backend.as_deref())
            .unwrap_or("nola-v2")
    } else if has_bot {
        bot.execution_backend.as_deref().unwrap_or("nola-v2")
    } else {
        meta.str_non_empty(&["execution_backend", "executionBackend"]).unwrap_or("nola-v2")
    };
    let knowledge = match preloaded_knowledge {
        Some(raw) => conversation_knowledge::document(raw),
        None => conversation_knowledge::load(store, &s.id),
    };
    let last_user_ms = match preloaded_last_user_ms { Some(ts) => ts, None => store.last_user_message_at_ms(&s.id).ok().flatten(), };
    let auto_archive_days = preloaded_auto_archive_days.unwrap_or_else(|| store.get_conversation_auto_archive_days());
    let shelf = ConversationShelf::read(meta, last_user_ms, s.created_at_ms);
    let ws_display_name = workspace_display_name(&s.workspace_root);
    let preview = meta.str_non_empty(&["preview", "lastMessagePreview", "last_message_preview"])
        .map(|raw| nola_types::strip_markdown_preview(raw, 160)).filter(|clean| !clean.is_empty()).or_else(|| {
            if known_message_count == Some(0) { return None; }
            if last_user_ms.is_none() && !s.id.starts_with("sub_") && preloaded_stamp.is_none_or(|(max_seq, _)| max_seq == 0)
                && (preloaded_stamp.is_some() || store.latest_event_sequence(&s.id).unwrap_or(0) == 0)
            { return None; }
            cached_conversation_preview(store, &s.id, preloaded_stamp)
        }).or_else(|| {
            // Some older chats have a history for the model but no events.
            preloaded_head.flatten()?["history_preview"].as_str().map(ToOwned::to_owned)
        }).unwrap_or_default();

    let display_title = bot.display_title(s, meta, last_user_ms.is_some(), || {
        store.first_user_value(&s.id, nola_engine::conversation_title::first_caption).ok().flatten()
    });
    let mut out = json!({
        "conversationId": s.id, "id": s.id, "title": display_title, "preview": preview, "isPinned": shelf.pinned, "isArchived": shelf.archived,
        "idleSinceMs": shelf.idle_since_ms, "is_auto_archived": shelf.auto_archived(auto_archive_days, now_ms()),
        "createdAt": ms_to_rfc3339(s.created_at_ms), "updatedAt": ms_to_rfc3339(s.updated_at_ms),
        "lastUserMessageAt": last_user_ms.map(ms_to_rfc3339), "selectedModelSource": s.model_connection.as_deref().unwrap_or(""),
        "selectedModelId": selected_model_id,
        "permissionProfile": permission_profile, "reasoningEffort": reasoning_effort,
        "executionBackend": execution_backend, "revision": revision,
        "configurationRevision": config_rev, "knowledge": knowledge, "workspace_root": s.workspace_root,
        "workspace_display_name": ws_display_name, "created_at_ms": s.created_at_ms, "updated_at_ms": s.updated_at_ms,
        "last_user_message_at_ms": last_user_ms
    });
    if let Some(map) = out.as_object_mut() {
        map.insert("botId".into(), json!(bot.id));
        map.insert("bot_id".into(), json!(bot.id));
        map.insert("botName".into(), json!(bot.name));
        map.insert("bot_name".into(), json!(bot.name));
        map.insert("botAvatarColor".into(), json!(bot.color));
        map.insert("bot_avatar_color".into(), json!(bot.color));
        map.insert("botAvatarImage".into(), json!(bot.image));
        map.insert("bot_avatar_image".into(), json!(bot.image));
        map.insert("botModelOverride".into(), json!(bot.model));
        map.insert("bot_model_override".into(), json!(bot.model));
        map.insert("botReasoningEffort".into(), json!(bot.reasoning_effort));
        map.insert("bot_reasoning_effort".into(), json!(bot.reasoning_effort));
        map.insert("botPermissionProfile".into(), json!(bot.permission_profile));
        map.insert("bot_permission_profile".into(), json!(bot.permission_profile));
        map.insert("botExecutionBackend".into(), json!(bot.execution_backend));
        map.insert("bot_execution_backend".into(), json!(bot.execution_backend));
        map.insert("botEnabled".into(), json!(bot.enabled.unwrap_or(true)));
        map.insert("bot_enabled".into(), json!(bot.enabled.unwrap_or(true)));
    }
    out
}

/// Alias explicitly returning the conversation configuration snapshot (including `knowledge` and `tokenUsage`).
pub fn conversation_configuration_json(store: &Store, s: &Session) -> Value { with_choices(store, s, session_to_conversation_json(store, s)) }

/// The header of one chat together with what the person chose for it alone. Lists do not need the choices.
pub(crate) fn configuration_header_json(store: &Store, s: &Session) -> Value { with_choices(store, s, session_header_json(store, s)) }

fn with_choices(store: &Store, s: &Session, mut configuration: Value) -> Value {
    let settings = crate::answering::settings_of(store, &s.id);
    for field in ["memoryEnabledOverride", "promptResponseStyle"] { configuration[field] = settings[field].clone(); }
    configuration
}

/// Authoritative remote API model provider presets shared across Web, macOS, iOS, and Android.
pub fn canonical_model_provider_presets() -> Value {
    json!([
        {
            "id": "openai",
            "title": "OpenAI",
            "group": "global",
            "endpoint": "https://api.openai.com/v1",
            "wire": "responses",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "gpt-5.4",
            "suggested_models": ["gpt-5.4", "gpt-5.4-mini", "o3"]
        },
        {
            "id": "anthropic",
            "title": "Anthropic",
            "group": "global",
            "endpoint": "https://api.anthropic.com/v1",
            "wire": "anthropic",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "claude-sonnet-4-5",
            "suggested_models": ["claude-sonnet-4-5", "claude-opus-4-1", "claude-haiku-3-5"]
        },
        {
            "id": "gemini",
            "title": "Google Gemini",
            "group": "global",
            "endpoint": "https://generativelanguage.googleapis.com/v1beta",
            "wire": "gemini",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "gemini-2.5-pro",
            "suggested_models": ["gemini-2.5-pro", "gemini-2.5-flash"]
        },
        {
            "id": "openrouter",
            "title": "OpenRouter",
            "group": "global",
            "endpoint": "https://openrouter.ai/api/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "openai/gpt-5.4",
            "suggested_models": ["openai/gpt-5.4", "anthropic/claude-sonnet-4.5", "google/gemini-2.5-pro"]
        },
        {
            "id": "xai",
            "title": "xAI Grok",
            "group": "global",
            "endpoint": "https://api.x.ai/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "grok-4",
            "suggested_models": ["grok-4", "grok-3-mini"]
        },
        {
            "id": "groq",
            "title": "Groq",
            "group": "global",
            "endpoint": "https://api.groq.com/openai/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "llama-3.3-70b-versatile",
            "suggested_models": ["llama-3.3-70b-versatile", "qwen/qwen3-32b"]
        },
        {
            "id": "mistral",
            "title": "Mistral",
            "group": "global",
            "endpoint": "https://api.mistral.ai/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "mistral-large-latest",
            "suggested_models": ["mistral-large-latest", "magistral-medium-latest"]
        },
        {
            "id": "together",
            "title": "Together AI",
            "group": "global",
            "endpoint": "https://api.together.xyz/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "deepseek-ai/DeepSeek-R1",
            "suggested_models": ["deepseek-ai/DeepSeek-R1", "Qwen/Qwen3-235B-A22B-Instruct-2507-tput"]
        },
        {
            "id": "deepseek",
            "title": "DeepSeek",
            "group": "asia",
            "endpoint": "https://api.deepseek.com/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "deepseek-flash",
            "suggested_models": ["deepseek-flash", "deepseek-v4-pro"]
        },
        {
            "id": "dashscope",
            "title": "Alibaba Qwen",
            "group": "asia",
            "endpoint": "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "qwen3-max",
            "suggested_models": ["qwen3-max", "qwen-plus", "qwq-plus"]
        },
        {
            "id": "volcengine_ark",
            "title": "Volcengine Ark",
            "group": "asia",
            "endpoint": "https://ark.cn-beijing.volces.com/api/v3",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": false,
            "default_model": "doubao-seed-1-6-250615",
            "suggested_models": ["doubao-seed-1-6-250615", "deepseek-r1-250528"]
        },
        {
            "id": "zhipu_glm",
            "title": "Zhipu GLM",
            "group": "asia",
            "endpoint": "https://open.bigmodel.cn/api/paas/v4",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "glm-4.5",
            "suggested_models": ["glm-4.5", "glm-4.5-air", "glm-4.5v"]
        },
        {
            "id": "moonshot_kimi",
            "title": "Moonshot Kimi",
            "group": "asia",
            "endpoint": "https://api.moonshot.cn/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "kimi-k2.5",
            "suggested_models": ["kimi-k2.5", "kimi-k2-thinking"]
        },
        {
            "id": "minimax",
            "title": "MiniMax",
            "group": "asia",
            "endpoint": "https://api.minimaxi.com/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": false,
            "default_model": "MiniMax-M2",
            "suggested_models": ["MiniMax-M2", "MiniMax-Text-01"]
        },
        {
            "id": "siliconflow",
            "title": "SiliconFlow",
            "group": "asia",
            "endpoint": "https://api.siliconflow.cn/v1",
            "wire": "chat_completions",
            "requires_api_key": true,
            "supports_model_discovery": true,
            "default_model": "deepseek-ai/DeepSeek-R1",
            "suggested_models": ["deepseek-ai/DeepSeek-R1", "Qwen/Qwen3-235B-A22B"]
        },
        {
            "id": "ollama",
            "title": "Ollama",
            "group": "local",
            "endpoint": "http://127.0.0.1:11434/v1",
            "wire": "chat_completions",
            "requires_api_key": false,
            "supports_model_discovery": true,
            "default_model": "qwen3:14b",
            "suggested_models": ["qwen3:14b", "llama3.2", "deepseek-r1:14b"]
        },
        {
            "id": "lm_studio",
            "title": "LM Studio",
            "group": "local",
            "endpoint": "http://127.0.0.1:1234/v1",
            "wire": "chat_completions",
            "requires_api_key": false,
            "supports_model_discovery": true,
            "default_model": "local-model",
            "suggested_models": []
        },
        {
            "id": "vllm",
            "title": "vLLM / SGLang",
            "group": "local",
            "endpoint": "http://127.0.0.1:8000/v1",
            "wire": "chat_completions",
            "requires_api_key": false,
            "supports_model_discovery": true,
            "default_model": "default",
            "suggested_models": []
        },
        {
            "id": "custom",
            "title": "Custom",
            "group": "local",
            "endpoint": "",
            "wire": "chat_completions",
            "requires_api_key": false,
            "supports_model_discovery": true,
            "default_model": "",
            "suggested_models": []
        }
    ])
}

/// CLI and expert turns can persist tool events without a rich chat_assistant row.
/// Preserve start order across parallel finishes. Without a finish the outcome is unknown.
#[derive(Default)]
struct TurnToolHistory<'a> {
    calls: Vec<Value>,
    indices: std::collections::HashMap<&'a str, usize>,
}

impl<'a> TurnToolHistory<'a> {
    fn take(&mut self) -> Vec<Value> {
        self.indices.clear();
        std::mem::take(&mut self.calls)
    }

    fn record(&mut self, event: &'a nola_types::SessionEvent) {
        let payload = &event.payload;
        let Some(id) = payload["call_id"].as_str().filter(|id| !id.is_empty()) else { return };
        let index = *self.indices.entry(id).or_insert_with(|| {
            self.calls.push(json!({"callId": id, "name": payload["name"], "status": "unknown"}));
            self.calls.len() - 1
        });
        let call = &mut self.calls[index];
        if event.kind == "tool_started" {
            call["arguments"] = payload["arguments"].clone();
        } else {
            if let Some(failed) = payload["is_error"].as_bool() {
                call["status"] = json!(if failed { "failed" } else { "completed" });
                call["ok"] = json!(!failed);
            }
            if payload["cancelled"].as_bool() == Some(true) { call["cancelled"] = json!(true); }
            call["summary"] = payload["summary"].clone();
        }
    }
}

/// Reconstruct clean v2 conversation messages from persisted `session_events` for history reload.
pub fn reconstruct_v2_messages(store: &Store, conversation_id: &str) -> (Vec<Value>, Vec<Value>) {
    reconstruct_v2_messages_inner(store, conversation_id, true, true)
}

/// Reconstruct clean v2 conversation messages without serializing unused `raw_events`.
pub fn reconstruct_v2_messages_only(store: &Store, conversation_id: &str) -> Vec<Value> {
    reconstruct_v2_messages_inner(store, conversation_id, false, true).0
}

fn reconstruct_v2_messages_inner(
    store: &Store,
    conversation_id: &str,
    include_raw_events: bool,
    hydrate_surfaces: bool,
) -> (Vec<Value>, Vec<Value>) {
    let canonical = crate::runtime_state::resolve_canonical_session_id(store, conversation_id);
    let events = match store.events_after(&canonical, 0, i64::MAX as usize) { Ok(EventPage::Events(ev)) => ev, _ => Vec::new(), };
    project_events(store, &canonical, &events, include_raw_events, hydrate_surfaces)
}

fn event_message_id(ev: &nola_store::StoredEvent) -> String {
    ev.payload.str_non_empty(&["id", "message_id"]).map(ToString::to_string).unwrap_or_else(|| format!("msg-{}", ev.seq))
}

fn project_events(
    store: &Store,
    conversation_id: &str,
    events: &[nola_store::StoredEvent],
    include_raw_events: bool,
    hydrate_surfaces: bool,
) -> (Vec<Value>, Vec<Value>) {
    let mut live_surfaces_cache: Option<std::collections::HashMap<(String, u64), Value>> = None;
    let mut messages: Vec<Value> = Vec::new();
    let mut raw_events: Vec<Value> = if include_raw_events { Vec::with_capacity(events.len()) } else { Vec::new() };
    let mut last_was_turn_completed = false;
    let mut turn_tools = TurnToolHistory::default();
    for ev in events {
        if include_raw_events { raw_events.push(serde_json::to_value(ev).unwrap_or(json!({}))); }
        match ev.kind.as_str() {
            "tool_started" | "tool_finished" => turn_tools.record(ev),
            "user_message" | "chat_user" | "messaging_inbound" => {
                turn_tools.take();
                last_was_turn_completed = false;
                let mut entry = json!({
                    "id": event_message_id(ev), "seq": ev.seq, "role": "user",
                    "content": nola_engine::conversation_title::user_display_text(&ev.payload),
                    "reasoning": "", "toolCalls": [],
                    "attachments": ev.payload.get("attachments").cloned().unwrap_or_else(|| json!([])),
                    "createdAtMs": ev.created_at_ms
                });
                // Project the URL for this owner only. The event stores a stable
                // resource reference and never embeds the host or its credentials.
                if let Some(files) = entry["attachments"].as_array_mut() {
                    for file in files {
                        if let Some(id) = file["resourceId"].as_str().filter(|id| nola_types::is_question_resource_id(id)) {
                            file["url"] = json!(crate::conversation_resources::preview_url(conversation_id, id));
                        }
                    }
                }
                if let Some(payload) = ev.payload["attachment_payload"].as_str() { entry["attachment_payload"] = json!(payload); }
                if let Some(run_id) = ev.payload.str_non_empty(&["run_id"]) { entry["run_id"] = json!(run_id); }
                for key in ["expertMentions", "parts"] {
                    if let Some(arr) = ev.payload.get(key).filter(|v| v.is_array()) { entry[key] = arr.clone(); }
                }
                messages.push(entry);
            }
            "messaging_outbound" => {
                // Only project messaging_outbound when no assistant turn_completed/chat_assistant
                // already emitted this reply (e.g. direct slash command replies in IM channels).
                let already_emitted = last_was_turn_completed
                    || messages.last().is_some_and(|m| m["role"] == "assistant");
                if !already_emitted {
                    let text = ev.payload.str_or(&["reply", "content", "text"], "");
                    if !text.trim().is_empty() {
                        messages.push(json!({
                            "id": event_message_id(ev), "seq": ev.seq, "role": "assistant",
                            "content": text, "reasoning": "", "toolCalls": [],
                            "attachments": [], "createdAtMs": ev.created_at_ms
                        }));
                    }
                }
            }
            "assistant_message" | "chat_assistant" | "turn_completed" => {
                let text = ev.payload.str_or(&["content", "final_text"], "");
                let reasoning = ev.payload.str_or(&["reasoning"], "");
                let recorded = turn_tools.take();
                let tool_calls = ev.payload.get("toolCalls").filter(|calls| calls.as_array().is_some_and(|items| !items.is_empty()))
                    .cloned().unwrap_or(Value::Array(recorded));
                let ui_surfaces = match ev.payload.arr_any(&["uiSurfaces"]) {
                    Some(arr) if !arr.is_empty() && hydrate_surfaces => {
                        let live = live_surfaces_cache.get_or_insert_with(|| {
                            nola_modules::a2ui::list_conversation_surfaces(store, conversation_id).into_iter().filter_map(|snap| {
                                    let key = (snap.identity.surface_id.clone(), snap.identity.generation);
                                    serde_json::to_value(snap).ok().map(|v| (key, v))
                                }).collect()
                        });
                        if live.is_empty() {
                            Value::Array(arr.clone())
                        } else {
                            Value::Array(arr.iter().map(|surf| {
                                if let (Some(c), Some(s), Some(g)) = (
                                    surf.ptr_str(&["/identity/owner/conversation_id"]),
                                    surf.ptr_str(&["/identity/surface_id"]),
                                    surf.ptr_u64(&["/identity/generation"]),
                                ) { if c == conversation_id { if let Some(found) = live.get(&(s.to_string(), g)) {
                                    let mut found = found.clone();
                                    found["place"] = surf["place"].clone();
                                    return found;
                                } } }
                                surf.clone()
                            }).collect())
                        }
                    }
                    Some(arr) => Value::Array(arr.clone()),
                    None => json!([]),
                };
                let expert_replies = ev.payload.val_any(&["expertReplies", "expert_replies"]).cloned();
                let room_id = ev.payload.val_any(&["roomId", "room_id"]).cloned();
                let attachments = ev.payload.get("attachments").filter(|v| v.is_array()).cloned();
                let has_tools = tool_calls.as_array().is_some_and(|a| !a.is_empty());
                let has_surfaces = ui_surfaces.as_array().is_some_and(|a| !a.is_empty());
                let has_expert_replies = expert_replies.as_ref().and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                let has_attachments = attachments.as_ref().and_then(Value::as_array).is_some_and(|a| !a.is_empty());
                let stop_reason = ev.payload["stop_reason"].as_str();
                let status = ev.payload["status"].as_str().or_else(|| (ev.payload["cancelled"] == true).then_some("cancelled"))
                    .or_else(|| stop_reason.map(|_| "incomplete"));
                let run_id = ev.payload.str_non_empty(&["run_id"]);
                if matches!(status, Some("failed" | "cancelled" | "incomplete"))
                    || !text.is_empty() || !reasoning.is_empty() || has_surfaces || has_tools
                    || has_expert_replies || has_attachments || (ev.kind == "assistant_message" && run_id.is_some())
                {
                    let mut entry = json!({
                        "id": event_message_id(ev), "seq": ev.seq, "role": "assistant",
                        "content": text, "reasoning": reasoning, "toolCalls": tool_calls,
                        "uiSurfaces": ui_surfaces, "createdAtMs": ev.created_at_ms
                    });
                    if let Some(run_id) = run_id { entry["run_id"] = json!(run_id); }
                    if let Some(status) = status { entry["status"] = json!(status); }
                    if let Some(reason) = stop_reason { entry["stop_reason"] = json!(reason); }
                    if status == Some("failed") {
                        for field in ["error", "error_code"] {
                            if let Some(value) = ev.payload[field].as_str() { entry[field] = json!(value); }
                        }
                    }
                    if let Some(er) = expert_replies.filter(|v| !v.is_null()) { entry["expertReplies"] = er; }
                    if let Some(rid) = room_id.filter(|v| !v.is_null()) { entry["roomId"] = rid; }
                    copy_non_null_fields(&mut entry, &ev.payload, &["usage", "reply_progress"]);
                    if let Some(parts) = ev.payload.get("parts").filter(|v| v.is_array()) { entry["parts"] = parts.clone(); }
                    if let Some(atts) = attachments { entry["attachments"] = atts; }

                    let persisted_expert_id = ev.payload.str_any(&["expert_id", "expertId"]);
                    let persisted_expert_name = ev.payload.str_any(&["expert_name", "expertName"]);
                    let persisted_execution_backend = ev.payload.str_any(&["execution_backend", "executionBackend", "backend_id", "backendId"]);
                    let persisted_model_id = ev.payload.str_any(&["model_id", "modelId", "model"]);
                    for (dst, val) in [
                        ("model_id", persisted_model_id), ("execution_backend", persisted_execution_backend),
                        ("expert_id", persisted_expert_id), ("expert_name", persisted_expert_name),
                    ] { if let Some(v) = val.filter(|s| !s.trim().is_empty()) { entry[dst] = json!(v); } }
                    let attribution = ev.payload.val_any(&["reply_attribution", "replyAttribution"]).filter(|v| v.is_object()).cloned()
                        .unwrap_or_else(|| serde_json::to_value(nola_types::ReplyAttribution::resolve(
                            persisted_expert_id, persisted_expert_name, persisted_execution_backend, persisted_model_id,
                        )).unwrap_or(Value::Null));
                    if attribution.str_any(&["kind"]).is_some_and(|k| k != "nola") {
                        entry["reply_attribution"] = attribution.clone();
                        entry["replyAttribution"] = attribution;
                    }
                    let should_replace_prev = ev.kind == "chat_assistant" && (last_was_turn_completed
                        || messages.last().is_some_and(|prev| prev.str_any(&["role"]) == Some("assistant")
                            && prev.str_any(&["content"]) == Some(text) && prev.str_or(&["reasoning"], "").is_empty()));
                    if should_replace_prev {
                        if let Some(last) = messages.last_mut() {
                            // A reply that is only an interface has no words. The step before it holds the source.
                            if text.is_empty() && !has_surfaces {
                                if let Some(prev_text) = last.str_any(&["content"]).filter(|s| !s.is_empty()) {
                                    entry["content"] = json!(prev_text);
                                }
                            }
                            if last_was_turn_completed && !has_tools { entry["toolCalls"] = last["toolCalls"].take(); }
                            if last_was_turn_completed && status.is_none() && last["status"] == "incomplete" {
                                entry["status"] = last["status"].clone();
                                entry["stop_reason"] = last["stop_reason"].clone();
                            }
                            for key in ["run_id", "model_id"] {
                                if entry.get(key).is_none() {
                                    if let Some(known) = last.get(key).filter(|v| v.is_string()) { entry[key] = known.clone(); }
                                }
                            }
                            if !has_attachments {
                                if let Some(prev_atts) = last.get("attachments").filter(|v| v.as_array().is_some_and(|a| !a.is_empty())) {
                                    entry["attachments"] = prev_atts.clone();
                                }
                            }
                            *last = entry;
                        }
                        last_was_turn_completed = false;
                    } else {
                        messages.push(entry);
                        last_was_turn_completed = ev.kind == "turn_completed";
                    }
                }
            }
            "turn_failed" => {
                let recorded = turn_tools.take();
                let detail = ev.payload.str_or(&["error", "message"], "");
                if messages.last().is_some_and(|m| m.str_any(&["role"]) == Some("assistant")) {
                    if let Some(last) = messages.last_mut() {
                        if !recorded.is_empty() && last["toolCalls"].as_array().is_none_or(Vec::is_empty) {
                            last["toolCalls"] = Value::Array(recorded);
                        }
                        if last.str_any(&["status"]) != Some("failed") { last["status"] = json!("failed"); }
                        if last.str_or(&["error"], "").is_empty() && !detail.is_empty() { last["error"] = json!(detail); }
                    }
                } else {
                    let mut failed_entry = json!({
                        "id": event_message_id(ev), "seq": ev.seq, "role": "assistant", "status": "failed",
                        "content": detail, "reasoning": "", "toolCalls": recorded, "uiSurfaces": [],
                        "error": detail, "createdAtMs": ev.created_at_ms
                    });
                    if let Some(run_id) = ev.payload.str_non_empty(&["run_id"]) { failed_entry["run_id"] = json!(run_id); }
                    messages.push(failed_entry);
                }
                last_was_turn_completed = false;
            }
            "run_error" => {
                let Some(run) = ev.payload["run_id"].as_str() else { continue };
                let id = ev.payload["assistant_message_id"].as_str().map(ToOwned::to_owned).unwrap_or_else(|| format!("{run}:assistant"));
                let detail = ev.payload["error"].as_str().unwrap_or_default();
                let state = if ev.payload["status"] == "cancelled" { "cancelled" } else { "failed" };
                let recorded = turn_tools.take();
                if let Some(message) = messages.iter_mut().rev().take_while(|m| m["role"] != "user").find(|m| m["id"] == id) {
                    if !recorded.is_empty() && message["toolCalls"].as_array().is_none_or(Vec::is_empty) {
                        message["toolCalls"] = Value::Array(recorded);
                    }
                    message["run_id"] = json!(run);
                    message["status"] = json!(state);
                    message["error"] = json!(detail);
                } else {
                    messages.push(json!({
                        "id": id, "seq": ev.seq, "run_id": run, "role": "assistant", "status": state,
                        "content": detail, "error": detail, "toolCalls": recorded, "createdAtMs": ev.created_at_ms
                    }));
                }
                last_was_turn_completed = false;
            }
            _ => {}
        }
    }
    if let Some(task_id) = conversation_id.strip_prefix("sub_") {
        if let Ok(Some(task)) = store.get_module_record::<Value>("durable_task", task_id) {
            if task["session_id"] == conversation_id && task["parent_session_id"].is_string() {
                if !messages.iter().any(|m| m["role"] == "user") {
                    let state = store.kv_opt(&format!("session_state:{conversation_id}"));
                    let first = state.as_ref().and_then(|v| v["history"].as_array())
                        .and_then(|history| history.iter().find(|m| m["role"] == "user"));
                    if let Some(prompt) = first.and_then(|m| m["content"].as_str()).or_else(|| task["prompt_summary"].as_str()) {
                        messages.insert(0, json!({
                            "id": format!("{conversation_id}:assignment"), "seq": events.first().map(|e| e.seq).unwrap_or(0),
                            "role": "user", "content": prompt, "reasoning": "", "toolCalls": [],
                            "attachments": [], "createdAtMs": task["started_at_ms"]
                        }));
                    }
                }
                if let Some(status) = match task["status"].as_str() {
                    Some("failed" | "interrupted") => Some("failed"),
                    Some("stopped") => Some("cancelled"),
                    _ => None,
                } {
                    if messages.last().is_none_or(|m| m["role"] != "assistant") {
                        messages.push(json!({
                            "id": format!("{conversation_id}:result"), "seq": events.last().map(|e| e.seq).unwrap_or(0),
                            "role": "assistant", "content": task["output"], "reasoning": "", "toolCalls": [], "createdAtMs": task["ended_at_ms"]
                        }));
                    }
                    if let Some(result) = messages.last_mut() {
                        result["status"] = json!(status);
                        result["error"] = task["error"].clone();
                    }
                }
            }
        }
    }
    if messages.iter().any(|m| m["role"] == "assistant" && m["run_id"].is_string()) {
        let mut recovered: std::collections::HashMap<_, _> = store.recovered_paired_inputs(conversation_id)
            .unwrap_or_default().into_iter().collect();
        if !recovered.is_empty() {
            messages = messages.into_iter().flat_map(|reply| {
                let input = reply["seq"].as_i64().and_then(|seq| recovered.remove(&seq))
                    .filter(|input| reply["role"] == "assistant" && input["run_id"] == reply["run_id"]);
                input.into_iter().chain(std::iter::once(reply))
            }).collect();
        }
    }
    (messages, raw_events)
}

fn project_host_skill(mut item: Value, builtins: &[nola_types::SkillDescriptor], revision: u64) -> Value {
    let builtin = item["source"] == "builtin"; if builtin { item["source"] = json!("built_in");
    if let Some(default) = builtins.iter().find(|sk| item["id"] == sk.name) { item["default_content"] = json!(default.body); } }
    item["built_in"] = json!(builtin); item["category_id"] = json!(if builtin { "workspace" } else { "custom" });
    item["display_name"] = item["name"].clone(); item["content"] = item["body"].clone(); item["revision"] = json!(revision); item
}

pub fn host_skills(store: &Store, suite: &ModulesSuite) -> Vec<Value> {
    let builtins = nola_modules::skills::builtin_skills();
    let revision = store.get_kv("skill_settings_revision").ok().flatten().and_then(|r| r.as_u64()).unwrap_or(1);
    nola_modules::skills::discover_skills_detailed(
        store,
        &suite.workspace_root,
        suite.user_home.as_deref(),
    ).into_iter().map(|item| project_host_skill(item, &builtins, revision)).collect()
}

pub fn is_scratch_workspace_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    normalized.ends_with("/Workspaces/Default") || normalized.contains("/Workspaces/Sessions/")
}

fn user_home_env_string() -> Option<String> {
    std::env::var("HOME").ok().filter(|s| !s.trim().is_empty()).or_else(|| std::env::var("USERPROFILE").ok().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            let drive = std::env::var("HOMEDRIVE").ok()?;
            let path = std::env::var("HOMEPATH").ok()?;
            let combined = format!("{drive}{path}");
            (!combined.trim().is_empty()).then_some(combined)
        })
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim(); if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
    let home = std::env::var("NOLA_EXTERNAL_EXECUTION_HOME").ok().filter(|s| !s.trim().is_empty()).or_else(user_home_env_string);
    if let Some(home) = home { if trimmed == "~" { return PathBuf::from(home); }
    let rest = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")).unwrap_or(trimmed); return PathBuf::from(home).join(rest); } }
    PathBuf::from(trimmed)
}

fn is_sensitive_workspace_dir(path: &Path) -> bool {
    let s = path.to_string_lossy();
    nola_engine::is_sensitive_path(&s).is_some() || nola_modules::data_sources::is_sensitive_local_path(path)
}

pub fn validate_host_shared_root_candidate(candidate: &str) -> Result<PathBuf, (&'static str, String)> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() { return Err(("invalid_workspace_path", "Workspace path cannot be empty.".into())); }
    let expanded = expand_tilde_path(trimmed);
    let canon = nola_tools::canonicalize_clean(&expanded).map_err(|_| { ("workspace_not_found", format!("Directory does not exist: {trimmed}")) })?;
    if !canon.is_dir() { return Err(("invalid_workspace_path", format!("Path is not a directory: {}", canon.display()))); }
    if is_sensitive_workspace_dir(&canon) {
        return Err(("sensitive_workspace_path", "Sensitive or internal Nola directories cannot be shared.".into()));
    }
    Ok(canon)
}

pub fn host_effective_default_workspace(store: &Store, suite: &ModulesSuite) -> PathBuf {
    let saved = store.get_kv("agent_settings").ok().flatten().unwrap_or_else(|| json!({}));
    if let Some(raw) = saved.str_non_empty(&["default_workspace_dir"])
    {
        let candidate = expand_tilde_path(raw);
        if let Ok(canon) = std::fs::canonicalize(&candidate) { if canon.is_dir() && !is_sensitive_workspace_dir(&canon) { return canon; } }
    }
    std::fs::canonicalize(&suite.workspace_root).unwrap_or_else(|_| suite.workspace_root.clone())
}

pub fn host_shared_root_dirs(store: &Store, suite: &ModulesSuite) -> Vec<PathBuf> {
    let saved = store.get_kv("agent_settings").ok().flatten().unwrap_or_else(|| json!({}));
    let raw_list = saved.arr_any(&["shared_root_dirs"]).or_else(|| saved.arr_any(&["allowed_dirs"]));

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut push_valid = |p: PathBuf| {
        if let Ok(canon) = std::fs::canonicalize(&p) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) && seen.insert(canon.clone()) { roots.push(canon); }
        }
    };

    if let Some(arr) = raw_list {
        for item in arr { if let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) { push_valid(expand_tilde_path(raw)); } }
    }

    let default_ws = host_effective_default_workspace(store, suite);
    push_valid(default_ws);
    drop(push_valid);
    if roots.is_empty() {
        if let Ok(canon) = std::fs::canonicalize(&suite.workspace_root) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) { roots.push(canon); }
        }
    }
    roots
}

pub fn validate_host_workspace_directory(store: &Store, suite: &ModulesSuite, candidate: &str) -> Result<PathBuf, (&'static str, String)> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() { return Err(("invalid_workspace_path", "Workspace path cannot be empty.".into())); }
    let expanded = expand_tilde_path(trimmed);
    let canon = std::fs::canonicalize(&expanded).map_err(|_| { ("workspace_not_found", format!("Directory does not exist: {trimmed}")) })?;
    if !canon.is_dir() { return Err(("invalid_workspace_path", format!("Path is not a directory: {}", canon.display()))); }
    if is_sensitive_workspace_dir(&canon) {
        return Err(("sensitive_workspace_path", "Access to sensitive or internal Nola system directories is blocked.".into()));
    }
    let shared_roots = host_shared_root_dirs(store, suite);
    if !shared_roots.iter().any(|root| canon.starts_with(root)) {
        return Err(("workspace_outside_shared_roots", "Directory is outside the host's configured shareable root directories.".into()));
    }
    Ok(canon)
}

pub fn host_recent_workspaces(store: &Store, suite: &ModulesSuite) -> Vec<String> {
    let shared_roots = host_shared_root_dirs(store, suite);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for sess in store.list_root_sessions(24).unwrap_or_default() {
        let raw = sess.workspace_root.trim();
        if raw.is_empty() || raw == "/" { continue; }
        if let Ok(canon) = std::fs::canonicalize(raw) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) && shared_roots.iter().any(|r| canon.starts_with(r))
            {
                let s = canon.display().to_string();
                if seen.insert(s.clone()) {
                    out.push(s);
                    if out.len() >= 8 { break; }
                }
            }
        }
    }
    out
}

pub fn list_host_workspace_directories(
    store: &Store,
    suite: &ModulesSuite,
    requested_path: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let default_ws = host_effective_default_workspace(store, suite);
    let shared_roots = host_shared_root_dirs(store, suite);
    let shared_root_strings: Vec<String> = shared_roots.iter().map(|p| p.display().to_string()).collect();
    let recent = host_recent_workspaces(store, suite);
    let is_scratch = is_scratch_workspace_path(&default_ws);

    let trimmed_req = requested_path.map(str::trim).filter(|s| !s.is_empty());
    let Some(req_path) = trimmed_req else {
        let entries: Vec<Value> = shared_roots.iter().map(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()).map(ToString::to_string)
                    .unwrap_or_else(|| p.display().to_string());
                json!({"name": name, "path": p.display().to_string(), "is_root": true})
            }).collect();
        return Ok(json!({
            "path": Value::Null,
            "parent": Value::Null,
            "entries": entries,
            "shared_root_dirs": shared_root_strings,
            "default_workspace_dir": default_ws.display().to_string(),
            "is_scratch_workspace": is_scratch,
            "recent_workspaces": recent
        }));
    };

    let current = validate_host_workspace_directory(store, suite, req_path)?;
    let parent = current.parent().filter(|p| shared_roots.iter().any(|root| p.starts_with(root))).map(|p| p.display().to_string());

    let mut children: Vec<(String, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&current) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') { continue; }
            let child_path = entry.path();
            if let Ok(canon) = std::fs::canonicalize(&child_path) {
                if canon.is_dir() && !is_sensitive_workspace_dir(&canon) && shared_roots.iter().any(|root| canon.starts_with(root))
                { children.push((name, canon.display().to_string())); }
            }
        }
    }
    children.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    children.truncate(200);
    let entries: Vec<Value> = children.into_iter().map(|(name, path)| json!({ "name": name, "path": path, "is_root": false })).collect();

    Ok(json!({
        "path": current.display().to_string(),
        "parent": parent,
        "entries": entries,
        "shared_root_dirs": shared_root_strings,
        "default_workspace_dir": default_ws.display().to_string(),
        "is_scratch_workspace": is_scratch,
        "recent_workspaces": recent
    }))
}

const READ_CACHE_TTL: Duration = Duration::from_secs(2);

// The build runs without holding the cache lock. A mutation can finish while
// SQLite is being read, so an invalidated in-flight read must not repopulate it.
struct ResponseCache<K, V> {
    generation: u64,
    responses: HashMap<K, (Instant, (i64, i64), Arc<V>)>,
}

impl<K: Eq + std::hash::Hash, V> ResponseCache<K, V> {
    fn empty() -> Mutex<Self> {
        Mutex::new(Self { generation: 0, responses: HashMap::new() })
    }

    fn invalidate(&mut self, matches: impl Fn(&K) -> bool) {
        self.generation = self.generation.wrapping_add(1);
        self.responses.retain(|k, _| !matches(k));
    }

    fn read<E>(
        store: &Store,
        cache: &Mutex<Self>,
        key: K,
        build: impl FnOnce() -> Result<V, E>,
    ) -> Result<Arc<V>, E> {
        // A page reads right after the change feed told it of a change. It must never get the answer
        // from before, whoever wrote: this process, a desktop app beside its Host or a terminal.
        let Some(version) = store.data_version() else { return build().map(Arc::new) };
        let started = Instant::now();
        let generation = {
            let guard = cache.lock().unwrap_or_else(|err| err.into_inner());
            if let Some((at, cached_version, data)) = guard.responses.get(&key) {
                if *cached_version == version && at.elapsed() < READ_CACHE_TTL { return Ok(Arc::clone(data)); }
            }
            guard.generation
        };
        let data = Arc::new(build()?);
        let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
        if guard.generation == generation && started.elapsed() < READ_CACHE_TTL
            && guard.responses.get(&key).is_none_or(|(at, ..)| *at <= started)
        {
            if guard.responses.len() >= 64 {
                guard.responses.retain(|_, (at, ..)| at.elapsed() < READ_CACHE_TTL);
                if guard.responses.len() >= 64 { guard.responses.clear(); }
            }
            guard.responses.insert(key, (started, version, Arc::clone(&data)));
        }
        Ok(data)
    }

    fn read_infallible(store: &Store, cache: &Mutex<Self>, key: K, build: impl FnOnce() -> V) -> Arc<V> {
        match Self::read(store, cache, key, || Ok::<_, std::convert::Infallible>(build())) {
            Ok(data) => data,
            Err(never) => match never {},
        }
    }
}

type SettingsCache = ResponseCache<(u64, PathBuf), Vec<u8>>;
type ProfilesCache = ResponseCache<u64, Value>;
type ConversationsCache = ResponseCache<(u64, bool, bool, usize), Vec<u8>>;

static SETTINGS_CACHE: OnceLock<Mutex<SettingsCache>> = OnceLock::new();
static CAPABILITIES_SETTINGS_CACHE: OnceLock<Mutex<SettingsCache>> = OnceLock::new();
static PROFILES_CACHE: OnceLock<Mutex<ProfilesCache>> = OnceLock::new();
static CONVERSATIONS_CACHE: OnceLock<Mutex<ConversationsCache>> = OnceLock::new();

pub(crate) fn invalidate_read_caches(instance_id: u64) {
    if let Some(cache) = SETTINGS_CACHE.get() {
        cache.lock().unwrap_or_else(|err| err.into_inner()).invalidate(|(id, _)| *id == instance_id);
    }
    if let Some(cache) = CAPABILITIES_SETTINGS_CACHE.get() {
        cache.lock().unwrap_or_else(|err| err.into_inner()).invalidate(|(id, _)| *id == instance_id);
    }
    if let Some(cache) = PROFILES_CACHE.get() {
        cache.lock().unwrap_or_else(|err| err.into_inner()).invalidate(|id| *id == instance_id);
    }
    if let Some(cache) = CONVERSATIONS_CACHE.get() {
        cache.lock().unwrap_or_else(|err| err.into_inner()).invalidate(|(id, ..)| *id == instance_id);
    }
}

pub(crate) fn build_agent_settings_snapshot_cached_bytes(store: &Store, suite: &ModulesSuite) -> Arc<Vec<u8>> {
    let key = (store.instance_id(), suite.workspace_root.clone());
    SettingsCache::read_infallible(store, SETTINGS_CACHE.get_or_init(SettingsCache::empty), key, || {
        serde_json::to_vec(&build_agent_settings_snapshot(store, suite)).unwrap_or_else(|_| b"{}".to_vec())
    })
}

pub(crate) fn agent_capability_settings_snapshot_cached_bytes(store: &Store, suite: &ModulesSuite) -> Arc<Vec<u8>> {
    let key = (store.instance_id(), suite.workspace_root.clone());
    SettingsCache::read_infallible(store, CAPABILITIES_SETTINGS_CACHE.get_or_init(SettingsCache::empty), key, || {
        serde_json::to_vec(&agent_capability_settings_snapshot(store, suite)).unwrap_or_else(|_| b"{}".to_vec())
    })
}

pub(crate) fn build_conversations_list_cached_bytes(
    store: &Store,
    is_sessions: bool,
    header_only: bool,
    limit: usize,
) -> Result<Arc<Vec<u8>>, String> {
    let key = (store.instance_id(), is_sessions, header_only, limit);
    ConversationsCache::read(store, CONVERSATIONS_CACHE.get_or_init(ConversationsCache::empty), key, || {
        let directory = if is_sessions { store.list_root_sessions(limit) } else { store.list_root_directory(limit) };
        let list = directory.map_err(|e| e.to_string())?;
        let mut conversations = if header_only {
            sessions_to_header_json(store, &list)
        } else {
            sessions_to_conversation_json(store, &list)
        };
        crate::continuity::annotate_directory(store, &mut conversations);
        let payload = json!({"conversations": conversations, "sessions": list});
        serde_json::to_vec(&payload).map_err(|e| e.to_string())
    })
}

pub(crate) fn build_model_profiles_response_cached(store: &Store) -> Value {
    let data = ProfilesCache::read_infallible(store, PROFILES_CACHE.get_or_init(ProfilesCache::empty), store.instance_id(), || {
        build_model_profiles_response(store)
    });
    (*data).clone()
}


fn non_empty_host_env(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub(crate) fn host_display_name(saved: &Value) -> String {
    saved.str_non_empty(&["host_name"]).map(ToString::to_string)
        .or_else(|| non_empty_host_env("HOSTNAME")).or_else(|| non_empty_host_env("COMPUTERNAME"))
        .unwrap_or_else(crate::lan_discovery::local_host_display_name)
}

/// Both views project the same model selection, host identity, and connection report.
/// A connection probe must not wait for CLI catalog probes, skill scans or hook loading.
pub(crate) fn agent_model_settings_snapshot(store: &Store, suite: &ModulesSuite) -> Value {
    let saved = store.kv_opt("agent_settings").unwrap_or_else(|| json!({}));
    model_settings_fields(store, suite, &saved, &host_effective_default_workspace(store, suite))
}

fn model_settings_fields(
    store: &Store, suite: &ModulesSuite, saved: &Value, default_workspace_dir: &Path,
) -> Value {
    let host_id = ensure_host_id(store);
    let source_store_epoch = ensure_source_store_epoch(store);
    let host_name = host_display_name(saved);
    let allowed_dirs = saved.arr_any(&["allowed_dirs"]).cloned().unwrap_or_else(|| vec![json!(suite.workspace_root.display().to_string())]);
    let worker_saved = store.kv_opt("messaging_channel_worker").unwrap_or_else(|| json!({}));
    let messaging_worker = messaging_worker_settings(&worker_saved);
    let messaging_channels = list_messaging_channels(store).unwrap_or_default();

    let cfg = load_active_config(store);
    let mut model_profiles = projected_model_profiles(store, &cfg);
    let running_local_ids: std::collections::HashSet<String> =
        nola_modules::local_models_plugins::LocalModelProcessManager::global()
            .list_running_models()
            .into_iter()
            .filter_map(|r| r.str_any(&["id"]).map(ToString::to_string))
            .collect();
    let mut first_running_local: Option<(String, String)> = None;
    for lm in suite.list_records::<Value>("local_model").unwrap_or_default() {
        let Some(id) = lm.str_non_empty(&["id"]).map(str::to_owned) else { continue };
        let profile_id = format!("local:{id}");
        if model_profiles.iter().any(|p| p.str_any(&["id", "profile_id"]) == Some(profile_id.as_str())) {
            continue;
        }
        let is_running = running_local_ids.contains(&id);
        let display_name = lm.str_non_empty(&["name"]).unwrap_or(&id).to_owned();
        if is_running && first_running_local.is_none() {
            first_running_local = Some((id.clone(), profile_id.clone()));
        }
        model_profiles.push(json!({
            "id": profile_id,
            "profile_id": profile_id,
            "displayName": display_name,
            "display_name": display_name,
            "modelName": id,
            "model_name": id,
            "provider": "Local",
            "source": "local",
            "enabled": is_running,
            "selected": false,
            "revision": 1
        }));
    }
    let default_chat_model_resolution = match crate::model_control::routing::chat_route(store, &cfg, None, None) {
        Ok(route) => {
            let profile_id = model_profiles.iter().find(|p| p["endpoint"]["id"] == route.connection_id && p["modelName"] == route.model)
                .and_then(|p| p.str_any(&["id", "profile_id"])).map(str::to_owned)
                .unwrap_or_else(|| format!("{}:{}", route.connection_id, route.model));
            json!({"kind": "resolved", "origin": "default", "status": "resolved",
                "connection_id": route.connection_id, "model_id": route.model, "profile_id": profile_id})
        }
        Err(_) => match first_running_local {
            Some((model_id, profile_id)) => json!({"kind": "resolved", "origin": "default", "status": "resolved",
                "connection_id": "local", "model_id": model_id, "profile_id": profile_id}),
            None => json!({"kind": "no_automatic_candidate", "origin": "default", "status": "no_automatic_candidate",
                "connection_id": null, "model_id": null, "profile_id": null}),
        },
    };
    let default_ws_str = default_workspace_dir.display().to_string();
    let shared_root_dirs: Vec<String> = host_shared_root_dirs(store, suite).into_iter().map(|p| p.display().to_string()).collect();

    json!({
        "source_store_epoch": source_store_epoch,
        "host_identity": {"id": host_id, "name": host_name, "display_name": host_name,
            "source_store_epoch": source_store_epoch, "permission_protocol_version": 1},
        "permission_profile": normalize_permission_profile(saved.str_any(&["permission_profile"])),
        "allowed_dirs": allowed_dirs, "shared_root_dirs": shared_root_dirs,
        "default_workspace_dir": default_ws_str, "workspace_root": default_ws_str, "workspaceRoot": default_ws_str,
        "is_scratch_workspace": is_scratch_workspace_path(default_workspace_dir),
        "recent_workspaces": host_recent_workspaces(store, suite),
        "messaging": {"worker": messaging_worker, "channels": messaging_channels, "management_path": "/settings?section=messaging"},
        "model_profiles": model_profiles,
        "default_chat_model_resolution": default_chat_model_resolution,
        "default_chat_model_revision": 1
    })
}

fn capability_settings_fields(store: &Store, suite: &ModulesSuite) -> Value {
    json!({
        "skills": host_skills(store, suite),
        "mcp_servers": project_mcp_servers(store, suite),
        "skill_settings_backup_key": Value::Null,
    })
}

/// A projection of the normal settings response for the skill and MCP editor.
pub(crate) fn agent_capability_settings_snapshot(store: &Store, suite: &ModulesSuite) -> Value {
    let mut snapshot = capability_settings_fields(store, suite);
    snapshot["execution_backends"] = Value::Array(crate::execution_backends::permission_bridge_catalog());
    snapshot
}

pub fn build_agent_settings_snapshot(store: &Store, suite: &ModulesSuite) -> Value {
    let saved = store.kv_opt("agent_settings").unwrap_or_else(|| json!({}));
    let default_workspace_dir = host_effective_default_workspace(store, suite);
    let mut snapshot = model_settings_fields(store, suite, &saved, &default_workspace_dir);
    let capabilities = capability_settings_fields(store, suite);
    let native_browser_token_configured = non_empty_host_env("NOLA_NATIVE_BROWSER_TOKEN").is_some()
        || store.kv_str("native_browser_token").is_some_and(|s| !s.trim().is_empty());
    let (hooks_enabled, plugin_hooks_enabled) = nola_modules::local_models_plugins::read_hooks_settings(store);
    let plugin_hook_files = nola_modules::local_models_plugins::enabled_plugin_hook_files(store, &default_workspace_dir);
    let hooks_count = nola_engine::hooks::HookRunner::load_with_options(
        &default_workspace_dir,
        suite.user_home.as_deref(),
        true,
        true,
        if plugin_hooks_enabled { &plugin_hook_files } else { &[] },
    ).hook_count();

    let external_agent_mcp_bridge_enabled =
        crate::execution_backends::read_external_agent_mcp_bridge_enabled(store);

    let extra = json!({
        "custom_system_prompt": saved.str_or(&["custom_system_prompt"], ""),
        "enable_local_dev_tools": saved.bool_any(&["enable_local_dev_tools"]).unwrap_or(true),
        "external_agent_mcp_bridge_enabled": external_agent_mcp_bridge_enabled,
        "hooks_enabled": hooks_enabled,
        "plugin_hooks_enabled": plugin_hooks_enabled,
        "hooks_count": hooks_count,
        "bash_prefixes": saved.arr_any(&["bash_prefixes"]).cloned().unwrap_or_default(),
        "auto_recall_memory": nola_modules::memory::brings_memories(store, None),
        "uploaded_skills": capabilities["skills"],
        "uploaded_documents": saved.arr_any(&["uploaded_documents"]).cloned().unwrap_or_default(),
        "computer_use": {"feature_enabled": false, "token_configured": false, "connected": false, "available": false},
        "native_browser": {"feature_enabled": true, "token_configured": native_browser_token_configured, "connected": false, "available": true},
        "execution_backends": crate::execution_backends::apply_external_agents_policy(store, crate::execution_backends::inventory(false))
    });
    if let (Value::Object(fields), Value::Object(shared), Value::Object(more)) = (&mut snapshot, capabilities, extra) {
        fields.extend(shared);
        fields.extend(more);
    }
    snapshot
}

/// Every server as a remote client may see it: no environment, no headers.
pub(crate) fn project_mcp_servers(store: &Store, suite: &ModulesSuite) -> Vec<Value> {
    nola_modules::local_models_plugins::effective_mcp_records(store, &suite.workspace_root).unwrap_or_default().iter().map(|row| project_store_mcp_server(store, row)).collect()
}

fn project_store_mcp_server(store: &Store, row: &nola_store::db::McpRecord) -> Value {
    let srv = &row.config;
    let mut result = json!({
        "id":srv.id, "server_id":srv.id, "name":srv.name, "display_name":srv.name,
        "enabled":srv.enabled, "endpoint":srv.url, "url":srv.url, "transport":srv.transport,
        "command":srv.command, "args":srv.args, "revision":row.revision
    });
    for key in ["description", "cwd", "tools", "resources", "resource_templates", "prompts",
        "availability", "protocolVersion", "protocol_version", "resourceTemplates"] {
        if let Some(value) = row.extras.get(key) { result[key] = value.clone(); }
    }
    result["timeout_ms"] = json!(srv.timeout_ms);
    let mut result = crate::mcp_control::add_state(store, result);
    if result.get("protocol_version").is_none() {
        if let Some(v) = result.get("protocolVersion").cloned() { result["protocol_version"] = v; }
    } else if result.get("protocolVersion").is_none() {
        if let Some(v) = result.get("protocol_version").cloned() { result["protocolVersion"] = v; }
    }
    if result.get("resource_templates").is_none() {
        if let Some(v) = result.get("resourceTemplates").cloned() { result["resource_templates"] = v; }
    }
    result
}

use crate::model_control::remote::load_enabled_selection_set;

/// How much a model thinks by itself, as the Web form shows it. Its entry in the catalog decides.
fn show_default_level(reasoning: &mut Value, m: &crate::config::ModelEntry) {
    use crate::conversation_model::{level_place, BUDGET_NAMES};
    let Some(fields) = reasoning.as_object_mut().filter(|fields| fields.get("control").is_some_and(|c| c != "unsupported")) else { return };
    let shown = fields.get("defaultPreference").and_then(Value::as_str);
    if crate::runtime_state::normalize_reasoning_effort(shown) == m.reasoning_effort { return; }
    let Some(level) = m.reasoning_effort.as_deref() else { fields.insert("defaultPreference".into(), Value::Null); return };
    let budgets = fields.get("control").is_some_and(|c| c == "budget");
    if !budgets { fields.insert("control".into(), json!("effort")); }
    fields.insert("defaultPreference".into(), json!(if budgets { BUDGET_NAMES[level_place(level)] } else { level }));
}

/// The model's limits and sampling, named as clients edit them.
fn entry_parameters(m: &crate::config::ModelEntry) -> serde_json::Map<String, Value> {
    let mut params = serde_json::Map::new();
    if let Some(t) = m.temperature { params.insert("temperature".into(), json!(t)); }
    if let Some(p) = m.top_p { params.insert("topP".into(), json!(p)); }
    if let Some(k) = m.top_k { params.insert("topK".into(), json!(k)); }
    if let Some(p) = m.presence_penalty { params.insert("presencePenalty".into(), json!(p)); }
    if let Some(p) = m.frequency_penalty { params.insert("frequencyPenalty".into(), json!(p)); }
    if let Some(s) = m.seed { params.insert("seed".into(), json!(s)); }
    if let Some(s) = &m.stop_sequences { params.insert("stopSequences".into(), json!(s)); }
    if let Some(max_out) = m.max_output_tokens { params.insert("maxOutputTokens".into(), json!(max_out)); }
    if let Some(ctx) = m.context_window { params.insert("maxContextLength".into(), json!(ctx)); }
    if let Some(ct) = m.compact_threshold_tokens { params.insert("compactThresholdTokens".into(), json!(ct)); }
    params
}

pub(crate) fn project_connection_model_profile(
    conn: &crate::config::ConnectionConfig,
    ep_idx: usize,
    m: &crate::config::ModelEntry,
    m_idx: usize,
    default_sel: Option<&crate::config::DefaultModelSelection>,
    conn_rec: Option<&Value>,
    saved_enabled: Option<&std::collections::HashSet<String>>,
) -> Value {
    let wire_protocol = conn.model_protocol().as_str();
    let catalog_key = format!("{wire_protocol}:{}", m.id);
    let enabled = match saved_enabled {
        Some(set) => set.contains(&catalog_key) || set.contains(&m.id),
        None => conn_rec.and_then(|r| r.bool_any(&["enabled"])).unwrap_or(true),
    };
    let selected = enabled && default_sel.map(|d| d.connection == conn.id && d.model == m.id).unwrap_or(false);
    let caps = conn.model_capabilities(&m.id, Some(m), false);
    let capabilities = vec!["chat".to_string()];
    let exec_caps = json!({
        "toolCalls": caps.tool_calls, "imageInput": caps.image_input, "reasoning": caps.reasoning,
        "samplingParameters": caps.sampling_parameters, "samplingRequiresNoReasoning": caps.sampling_requires_no_reasoning,
        "chatOutputTokenField": caps.chat_output_token_field.map_or(json!("auto"), |field| json!(field)),
        "imageGeneration": crate::model_catalog::is_image_generation_model_id(&m.id),
        "videoGeneration": crate::model_catalog::is_video_generation_model_id(&m.id)
    });
    let params = entry_parameters(m);
    let reasoning_obj = if caps.reasoning {
        let mut reasoning = json!({
            "control": "automatic", "supportedLevels": caps.supported_reasoning_levels, "efforts": caps.supported_reasoning_levels,
            "supportsSummary": caps.supports_reasoning_summary
        });
        if let Some(budgets) = m.thinking_budgets {
            reasoning["control"] = json!("budget");
            reasoning["budgets"] = json!(budgets);
        }
        show_default_level(&mut reasoning, m);
        reasoning
    } else { json!({ "control": "unsupported" }) };
    let ep_name = conn_rec.and_then(|r| r.str_non_empty(&["display_name"])).unwrap_or(&conn.id);
    let ep_enabled = conn_rec.and_then(|r| r.bool_any(&["enabled"])).unwrap_or(true);
    let connection_id_val = crate::model_control::connections::is_managed(conn, conn_rec.is_some()).then_some(&conn.id);
    let provider_label = if conn.id.starts_with("local:") {
        "local"
    } else { "openai-compatible" };
    let prof_id = format!("{}:{}", conn.id, m.id);
    json!({
        "id": prof_id,
        "profile_id": prof_id,
        "provider": provider_label,
        "connectionId": connection_id_val,
        "modelId": m.id,
        "modelName": m.id,
        "model_name": m.id,
        "displayName": m.id,
        "display_name": m.id,
        "revision": conn_rec.and_then(|r| r.i64_any(&["revision"])).unwrap_or(1),
        "enabled": enabled,
        "selected": selected,
        "priority": if selected { 100 } else { 50 },
        "order": m_idx,
        "capabilities": capabilities,
        "executionCapabilities": exec_caps,
        "executionCapabilityStatus": if caps.tool_calls { "tools_enabled" } else { "text_only" },
        "reasoning": reasoning_obj,
        "parameters": Value::Object(params),
        "protocol": wire_protocol,
        "endpoint": {
            "id": conn.id,
            "name": ep_name,
            "url": conn.endpoint,
            "baseURL": conn.endpoint,
            "protocol": wire_protocol,
            "wireProtocol": wire_protocol,
            "enabled": ep_enabled,
            "order": ep_idx
        }
    })
}

/// The name that the provider gives the model.
fn named(mut profile: Value, name: &str) -> Value {
    if !name.trim().is_empty() {
        profile["displayName"] = json!(name);
        profile["display_name"] = json!(name);
    }
    profile
}

fn build_merged_model_profiles(store: &Store, cfg: &AppliedConfig, prune_removed: bool) -> Vec<Value> {
    let default_sel = cfg.llm.default_model.as_ref();
    let conn_records: std::collections::BTreeMap<String, Value> = store.list_module_records::<Value>("model_connection").unwrap_or_default()
        .into_iter().filter_map(|rec| {
            let id = rec.str_non_empty(&["id"])?.to_owned();
            Some((id, rec))
        }).collect();

    // Disabled and non-chat profiles deliberately have no active ModelEntry.
    // Prune them only when the owning endpoint itself has been removed.
    let mut live = std::collections::HashMap::new();
    if prune_removed {
        for conn in &cfg.llm.connections {
            live.insert(conn.id.as_str(), conn.models.iter().map(|m| m.id.as_str()).collect::<std::collections::HashSet<_>>());
        }
        for (id, rec) in &conn_records {
            let models = live.entry(id).or_default();
            if let Some(rows) = rec["catalog"]["models"].as_array() {
                models.extend(rows.iter().filter_map(|m| m.str_non_empty(&["model_id"])));
            }
        }
    }

    let mut stored_profiles: Vec<Value> = store.get_kv("web_model_profiles").ok().flatten().and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    for p in &mut stored_profiles {
        crate::model_control::connections::strip_credentials(p);
        ensure_profile_snake_case_aliases(p);
    }

    let mut out: Vec<Value> = Vec::new();
    let mut seen_pairs: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();

    // Each connection can have hundreds of profiles. Read its selection once per inventory.
    let mut selections = std::collections::HashMap::new();
    let mut enabled_for = |id: &str| {
        selections.entry(id.to_owned()).or_insert_with(|| load_enabled_selection_set(store, id).map(std::sync::Arc::new)).clone()
    };
    for mut p in stored_profiles {
        let ep_id = p.pointer("/endpoint/id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let model_name = p.str_or(&["modelName", "model_name", "modelId"], "").to_string();
        let active = crate::model_control::remote::active_chat_profile(&p);
        if prune_removed && live.get(ep_id.as_str()).is_none_or(|models| active && !models.contains(model_name.as_str())) { continue; }
        if !p.is_object() { continue; }
        // A saved row is only a copy of what the record of its connection says. A person can have changed that on another client.
        if let Some(rec) = conn_records.get(&ep_id) {
            p["endpoint"]["enabled"] = json!(rec["enabled"] != false);
            if let Some(name) = rec.str_non_empty(&["display_name"]) { p["endpoint"]["name"] = json!(name); }
            if let Some(address) = rec.str_non_empty(&["base_url"]) {
                p["endpoint"]["url"] = json!(address);
                p["endpoint"]["baseURL"] = json!(address);
            }
        }
        p["selected"] = json!(active && default_sel.is_some_and(|d| ep_id == d.connection && model_name == d.model));
        // The native picker only holds chat models of enabled endpoints. For
        // anything else the saved switch stays as the user left it.
        let selectable = p["endpoint"]["enabled"] != false
            && p["capabilities"].as_array().is_none_or(|items| items.iter().any(|item| item == "chat"));
        if let Some(sel_set) = enabled_for(&ep_id).filter(|_| selectable) {
            let wire_proto = p.get("protocol").or_else(|| p.pointer("/endpoint/wireProtocol")).and_then(|v| v.as_str())
                .unwrap_or("chat_completions");
            let wire_proto = crate::model_catalog::wire_protocol(wire_proto);
            let ckey = format!("{wire_proto}:{model_name}");
            let is_en = sel_set.contains(&ckey) || sel_set.contains(&model_name);
            if let Some(obj) = p.as_object_mut() {
                obj.insert("enabled".into(), json!(is_en));
                if !is_en { obj.insert("selected".into(), json!(false)); }
            }
        }
        // The catalog entry owns limits and sampling; the saved draft keeps the rest.
        if let Some(m) = cfg.llm.connections.iter().find(|c| c.id == ep_id).and_then(|c| c.models.iter().find(|m| m.id == model_name)) {
            let mut params = p["parameters"].as_object().cloned().unwrap_or_default();
            for (key, ..) in crate::model_control::profiles::OWNED_PARAMETERS { params.remove(key); }
            params.extend(entry_parameters(m));
            p["parameters"] = Value::Object(params);
            show_default_level(&mut p["reasoning"], m);
        }
        if !ep_id.is_empty() && !model_name.is_empty() { seen_pairs.insert((ep_id, model_name)); }
        out.push(p);
    }

    for (ep_idx, conn) in cfg.llm.connections.iter().enumerate() {
        let conn_rec = conn_records.get(&conn.id);
        let saved_enabled = enabled_for(&conn.id);
        // A switch must not move a model in the list, so its place comes from the saved catalog.
        let listed: std::collections::HashMap<&str, (usize, &str)> = conn_rec.and_then(|rec| rec["catalog"]["models"].as_array()).into_iter().flatten().enumerate()
            .filter_map(|(index, row)| Some((row["model_id"].as_str()?, (index, row.str_or(&["display_name"], ""))))).collect();
        for (m_idx, m) in conn.models.iter().enumerate() {
            let pair = (conn.id.clone(), m.id.clone());
            if seen_pairs.contains(&pair) { continue; }
            seen_pairs.insert(pair);
            let (place, name) = listed.get(m.id.as_str()).copied().unwrap_or((listed.len() + m_idx, ""));
            out.push(named(project_connection_model_profile(conn, ep_idx, m, place, default_sel, conn_rec, saved_enabled.as_deref()), name));
        }
        // Models that a native client turned off are no longer in the route, but must stay in the list to be turned on again.
        if saved_enabled.is_none() || conn_rec.is_some() { continue; }
        let off = store.get_kv(&format!("model_conn_selections:{}", conn.id)).ok().flatten().and_then(|mut row| serde_json::from_value::<Vec<crate::config::ModelEntry>>(row["inactive_models"].take()).ok());
        for (m_idx, m) in off.iter().flatten().enumerate() {
            if !seen_pairs.insert((conn.id.clone(), m.id.clone())) { continue; }
            out.push(project_connection_model_profile(conn, ep_idx, m, conn.models.len() + m_idx, default_sel, conn_rec, saved_enabled.as_deref()));
        }
    }

    // A connection without its own record has its name in the settings.
    for profile in out.iter_mut().filter(|p| p["endpoint"]["name"] == p["endpoint"]["id"]) {
        let name = profile["endpoint"]["id"].as_str().and_then(|id| cfg.connection_extras.get(id)).and_then(|extras| extras.name.clone());
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) { profile["endpoint"]["name"] = json!(name); }
    }

    let base_ep_idx = cfg.llm.connections.len();
    for (rec_idx, (cid, rec)) in conn_records.iter().enumerate() {
        let base_url = rec.val_any(&["base_url", "endpoint"]).or_else(|| rec.pointer("/connection/base_url")).and_then(|v| v.as_str())
            .unwrap_or("").to_string();
        let proto = rec.get("protocol").or_else(|| rec.pointer("/connection/protocols/0")).or_else(|| rec.pointer("/protocols/0"))
            .and_then(|v| v.as_str()).map(ToString::to_string);
        let source = rec.get("source").or_else(|| rec.pointer("/connection/source")).and_then(|v| v.as_str()).map(ToString::to_string);
        let Some(models_arr) = rec.pointer("/catalog/models").or_else(|| rec.get("models")).and_then(|v| v.as_array())
        else { continue; };
        // Without a saved choice, a listed model of a configured connection is on only if the route has it.
        let saved_enabled = enabled_for(cid).or_else(|| cfg.connection(cid).is_some().then(Default::default));
        let synth_conn = crate::config::ConnectionConfig {
            id: cid.clone(), endpoint: base_url, protocol: proto, provider: source, api_key: None, api_key_env: None,
            headers: Default::default(), models: Vec::new(),
        };
        for (m_idx, m_val) in models_arr.iter().enumerate() {
            let Some(mid) = m_val.str_any(&["model_id", "id", "modelId"]).filter(|s| !s.is_empty())
            else { continue; };
            let pair = (cid.clone(), mid.to_string());
            if seen_pairs.contains(&pair) { continue; }
            seen_pairs.insert(pair);
            let entry = crate::config::ModelEntry {
                id: mid.to_string(), context_window: m_val.u64_any(&["context_window"]).map(|n| n as usize),
                compact_threshold_tokens: m_val.u64_any(&["compact_threshold_tokens", "compactThresholdTokens"]).map(|n| n as usize)
                .filter(|&n| n >= 1_024), top_k: m_val.u64_any(&["top_k", "topK"]).filter(|&n| n >= 1).and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            let place = cfg.llm.connections.iter().position(|conn| conn.id == *cid).unwrap_or(base_ep_idx + rec_idx);
            out.push(named(project_connection_model_profile(&synth_conn, place, &entry, m_idx, default_sel, Some(rec), saved_enabled.as_deref()),
                m_val.str_or(&["display_name"], "")));
        }
    }

    // Saved rows, routes and records come from three places. Readers see one list.
    out.sort_by_cached_key(|row| {
        let endpoint = &row["endpoint"];
        (endpoint["order"].as_u64().unwrap_or(u64::MAX), endpoint["id"].as_str().unwrap_or("").to_owned(), row["order"].as_u64().unwrap_or(u64::MAX))
    });
    out
}

/// Synchronize the `web_model_profiles` KV cache after any config/connection/import/discovery/local
/// mutation so stale cached profiles never hide newly added or modified connections.
pub fn sync_web_model_profiles_cache(store: &Store) {
    use crate::config::KV_APPLIED_CONFIG;
    let Ok(Some(previous @ Value::Array(_))) = store.get_kv("web_model_profiles") else { return };
    let Ok(config) = store.get_kv(KV_APPLIED_CONFIG) else { return };
    let cfg = load_active_config(store);
    let synced = Value::Array(build_merged_model_profiles(store, &cfg, true));
    if synced == previous { return; }
    let _ = store.with_write_tx(|tx| {
        if tx.get_kv(KV_APPLIED_CONFIG)? == config && tx.get_kv("web_model_profiles")?.as_ref() == Some(&previous) {
            tx.set_kv("web_model_profiles", &synced)?;
        }
        Ok(())
    });
}

fn projected_model_profiles(store: &Store, cfg: &AppliedConfig) -> Vec<Value> {
    let mut profiles = build_merged_model_profiles(store, cfg, false);
    for profile in &mut profiles {
        let endpoint = &profile["endpoint"];
        if let Some(caps) = cfg.capability_override(
            endpoint.str_or(&["id"], ""), endpoint.str_or(&["wireProtocol"], ""),
            profile.str_or(&["modelName", "model_name"], ""),
        ) {
            profile["executionCapabilities"] = caps.clone();
            if caps["reasoning"] == false { profile["reasoning"] = Value::Null; }
        }
        let limit = profile["parameters"]["maxContextLength"].as_u64().map(|size| size as usize)
            .or_else(|| crate::model_catalog::known_context_window(profile["endpoint"].str_or(&["baseURL"], ""), profile.str_or(&["modelName"], "")));
        if let Some(size) = limit { profile["contextWindow"] = json!(size); }
        let (model, flags) = (profile.str_or(&["modelName", "model_name"], "").to_owned(), profile["executionCapabilities"].clone());
        crate::model_catalog::mark_only_media(profile, &model, &flags);
    }

    profiles
}

pub fn build_model_profiles_response(store: &Store) -> Value {
    let cfg = load_active_config(store);
    let mut llm = redacted_llm_config(&cfg.llm);
    llm["missing_routing_slots"] = json!(crate::model_control::routing::missing_routing_slots(store, &cfg));
    json!({"profiles": projected_model_profiles(store, &cfg), "llm": llm})
}

fn ensure_profile_snake_case_aliases(p: &mut Value) {
    let Some(obj) = p.as_object_mut() else { return };
    let id = obj.str_or(&["id", "profile_id"], "").to_string();
    let model_name = obj.str_or(&["modelName", "model_name", "modelId"], "").to_string();
    let display_name = obj.str_non_empty(&["displayName", "display_name"]).unwrap_or(&model_name).to_string();
    for (k1, k2, val) in [("profile_id", "id", id), ("model_name", "modelName", model_name), ("display_name", "displayName", display_name)] {
        if !val.is_empty() {
            obj.entry(k1.to_string()).or_insert_with(|| json!(val));
            obj.entry(k2.to_string()).or_insert_with(|| json!(val));
        }
    }
    if let Some(r) = obj.get_mut("reasoning").and_then(Value::as_object_mut) {
        match (r.get("supportedLevels").cloned(), r.get("efforts").cloned()) {
            (Some(l), None) => { r.insert("efforts".to_string(), l); }
            (None, Some(e)) => { r.insert("supportedLevels".to_string(), e); }
            _ => {}
        }
    }
}

/// Normalize any automation `format` value to the canonical set expected by the Web UI
/// (`agent`, `html`, `search`, `rss`, `json`, `icalendar`, `file`, `folder`, `script`, `reminder`),
/// mapping legacy/alias `"prompt"` values to `"agent"`.
pub fn canonical_automation_format(raw: Option<&str>) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() { return "agent".to_string(); }
    match trimmed.to_ascii_lowercase().as_str() {
        "prompt" | "agent" | "agent_prompt" | "prompt_automation" => "agent".to_string(),
        "html" | "search" | "rss" | "json" | "icalendar" | "file" | "folder" | "script"
        | "reminder" | "data_source" | "webhook" => trimmed.to_ascii_lowercase(),
        _ => trimmed.to_string(),
    }
}

/// Add the effective conversation state without changing the source's global policy.
pub(crate) fn conversation_data_source_catalog(
    store: &Store, conversation: Option<&str>,
) -> Result<Vec<Value>, nola_store::StoreError> {
    let cloud = crate::conversation_model::discloses_to_cloud(store, conversation, None);
    let rows = nola_modules::source_access::SourceAccess::catalog(store, conversation, cloud, nola_types::now_ms())?;
    Ok(rows.into_iter().filter_map(|(record, state)| {
        if state["outside_bot_scope"] == true { return None; }
        let mut source = normalize_data_source_record(&record);
        source["enabled"] = state["enabled"].clone();
        source["blocked"] = json!(state["can_select"] != true);
        source["validation_failed"] = json!(record["lifecycle"] == "failed" || record["validation"]["status"] == "failed");
        for key in ["policy_reason", "local_only", "local_override", "indexable", "validation_ready"] {
            source[key] = state[key].clone();
        }
        Some(source)
    }).collect())
}

pub(crate) fn conversation_source_items(store: &Store, conversation: &str) -> Result<Vec<Value>, nola_store::StoreError> {
    let mut sources = conversation_data_source_catalog(store, Some(conversation))?;
    for source in &mut sources {
        if let Some(fields) = source.as_object_mut() {
            fields.retain(|key, _| matches!(key.as_str(),
                "id" | "name" | "kind" | "location" | "enabled" | "blocked" | "local_only" | "local_override"
                | "policy_reason" | "validation_ready" | "validation_failed" | "indexable" | "revision"));
        }
    }
    Ok(sources)
}

/// Strictly normalize a data source for the source editor.
pub fn normalize_data_source_record(raw: &Value) -> Value {
    use nola_modules::data_sources::{connector_kind, source_location};
    let id = raw.str_non_empty(&["id"]).map(str::to_owned).unwrap_or_else(new_id);
    let kind = match raw.str_or(&["kind", "type"], "localFile") {
        "local" => "localFile",
        "web" => "http",
        k => connector_kind(k),
    };
    let enabled = raw["default_enabled"] == true;
    let policy = match raw.str_or(&["access_policy", "accessPolicy"], "conversationOptIn") {
        "read_only" if enabled => "defaultEnabled",
        "read_only" | "conversation_opt_in" | "opt_in" => "conversationOptIn",
        "ask_when_relevant" | "ask" => "askWhenRelevant",
        "default_enabled" | "default" => "defaultEnabled",
        "deny" | "disabled" => "blocked",
        other => other,
    };
    let age = raw["freshness_policy"]["maximum_age_minutes"].as_i64().or_else(|| raw.i64_any(&["maximumAgeMinutes", "maximum_age_minutes"]))
        .or_else(|| raw["validationContract"]["maximumAgeMinutes"].as_i64()).unwrap_or(60).clamp(1, 10080);
    let updated = raw["updated_at_ms"].as_i64().map(ms_to_rfc3339)
        .or_else(|| raw.str_non_empty(&["updatedAt", "updated_at"]).map(str::to_owned)).unwrap_or_else(|| Utc::now().to_rfc3339());
    let mut out = json!({
        "id":id, "name":raw.str_non_empty(&["name","title"]).unwrap_or(&id), "kind":kind,"location":source_location(raw),"accessPolicy":policy,
        "maximumAgeMinutes":age,"updatedAt":updated,"revision":raw["revision"].as_u64().unwrap_or(1),
        "privacy":nola_modules::source_access::source_privacy(raw),
    });
    // Only expose the fields used by the editor. Headers, vault references and
    // platform configuration stay in the store.
    for key in ["username", "mailbox", "hasSecret", "indexed_files", "indexed_chunks", "indexed_at_ms"] {
        if let Some(v) = raw["metadata"].get(key).or_else(|| raw["configuration"]["parameters"].get(key)) { out["metadata"][key] = v.clone(); }
    }
    let validation = &raw["validation"];
    if let Some(msg) =
        validation.str_non_empty(&["diagnostic"]).or_else(|| raw.str_non_empty(&["lastError", "last_error"]))
    {
        out["lastError"] = json!(msg);
    }
    let contract = if validation.is_object() { &validation["contract"] } else { &raw["validationContract"] };
    if contract.is_object() {
        let state = match validation.str_any(&["status"]).or_else(|| contract.str_any(&["validationState"])) {
            Some("verified" | "ok") => "verified",
            Some("verified_empty" | "verifiedEmpty" | "empty") => "verifiedEmpty",
            Some("blocked") => "blocked",
            _ => "failed",
        };
        let fields: Vec<_> = contract.arr_any(&["schemaFields"]).into_iter().flatten().filter_map(Value::as_str).collect();
        out["validationContract"] = json!({
            "sourceId":id,"readerDescription":contract.str_or(&["readerDescription"],kind),
            "schemaFields":fields,"redactedSample":contract.str_or(&["redactedSample"],""),
            "recordCount":contract["recordCount"].as_u64().unwrap_or_default().min(9_007_199_254_740_991),
            "maximumAgeMinutes":age,"validationState":state, "validatedAt":contract.str_non_empty(&["validatedAt"]).unwrap_or(&updated)
        });
        if let Some(error) = contract.str_non_empty(&["errorMessage"]) { out["validationContract"]["errorMessage"] = json!(error); }
    }
    out
}

use nola_modules::automations_messaging::automation_capabilities;

/// Compute a deterministic SHA-256 hex fingerprint over ONLY the security-sensitive
/// execution fields of a scheduled automation.
///
/// Harmless metadata and schedule fields (`name`, `enabled`, `frequency`, `time`,
/// `weekday`, `cron`, `timezone`, `revision`, `updatedAt`, `lastRunAt`) are
/// intentionally excluded so editing them never requires re-authorization.
pub fn compute_automation_authorization_fingerprint(record: &Value) -> String {
    let format = canonical_automation_format(record.str_any(&["format"]));
    let url = if matches!(format.as_str(), "agent" | "script") { "" } else { record.str_or(&["url", "sourceId", "path", "query"], "").trim() };
    let (prompt_val, script_val, cwd_val) = if format == "script" {
        let (script, cwd) = nola_modules::scheduler::automation_script(record);
        (String::new(), script, cwd)
    } else { (record.str_or(&["userPrompt", "prompt"], "").trim().to_string(), String::new(), String::new()) };
    let workspace_root = record.ptr_str(&["/executionSpec/spec/execution_scope/root", "/execution_spec/spec/execution_scope/root"])
        .or_else(|| record.str_any(&["workspaceRoot", "workspace_root"])).map(str::trim).unwrap_or("");
    let permission_profile = record.ptr_str(&["/executionSpec/spec/permission_profile", "/execution_spec/spec/permission_profile", "/executionSpec/spec/permissionProfile", "/execution_spec/spec/permissionProfile"])
        .or_else(|| record.str_any(&["permissionProfile", "permission_profile"])).map(str::trim).unwrap_or("");
    let mut approved_capabilities = automation_capabilities(record, &format);
    approved_capabilities.sort_unstable();
    nola_types::sha256_hex(json!({
        "format": format, "prompt": prompt_val, "script": script_val, "cwd": cwd_val,
        "url": url, "workspaceRoot": workspace_root, "permissionProfile": permission_profile, "approvedCapabilities": approved_capabilities,
    }).to_string().as_bytes())
}

pub fn normalize_automation_record(raw: &Value) -> Value {
    let id = raw.str_non_empty(&["id"]).map(ToString::to_string).unwrap_or_else(new_id);
    let format = canonical_automation_format(raw.str_any(&["format"]));
    let url = if matches!(format.as_str(), "agent" | "script") { "" } else { raw.str_or(&["url", "sourceId", "path", "query"], "") };
    let mut prompt = raw.str_or(&["userPrompt", "prompt"], "").to_string();
    let approved = nola_modules::scheduler::authorized(raw);
    let (script_approved, script_cwd) = if format == "script" {
        let (script, cwd) = nola_modules::scheduler::automation_script(raw);
        prompt = json!({"kind": "script_automation", "runtime": "bash", "script": script, "cwd": cwd}).to_string();
        (json!(approved), json!(cwd))
    } else { (Value::Null, Value::Null) };
    let authorized_at_ms = if approved {
        json!(raw.i64_any(&["authorizedAtMs", "authorized_at_ms"]).filter(|&v| v > 0).unwrap_or_else(now_ms))
    } else { Value::Null };
    let frequency = raw.str_non_empty(&["frequency"])
        .unwrap_or_else(|| if raw.str_non_empty(&["cron", "schedule"]).is_some() { "custom_cron" } else { "daily" });
    let weekday = if frequency == "weekly" { raw.get("weekday").cloned().unwrap_or(Value::Null) } else { Value::Null };
    let timezone = raw.str_non_empty(&["timezone"])
        .unwrap_or_else(|| if nola_modules::scheduler::should_use_local_timezone(raw) { "local" } else { "UTC" });
    let updated_at = raw.str_non_empty(&["updatedAt"]).map(ToString::to_string)
        .or_else(|| raw.i64_any(&["updated_at_ms", "updatedAtMs"]).and_then(chrono::DateTime::<Utc>::from_timestamp_millis).map(|ts| ts.to_rfc3339()))
        .unwrap_or_default();
    let enabled = raw.bool_any(&["enabled"]).unwrap_or(true);
    let is_one_shot = raw.bool_any(&["one_shot", "oneShot"]).unwrap_or(false);
    let run_at_ms = raw.i64_any(&["run_at_ms", "runAtMs"]);
    let next_ms = if enabled && approved {
        parse_automation_value(raw, Path::new("."))
            .and_then(|rec| next_scheduled_at_ms_for_raw(&rec.schedule, Utc::now(), Some(raw)))
    } else {
        None
    };
    let mut obj = json!({
        "id": id, "name": raw.str_non_empty(&["name", "title"]).unwrap_or("Automation"), "url": url, "format": format, "userPrompt": prompt,
        "revision": raw.i64_any(&["revision"]).unwrap_or(1).max(1),
        "frequency": frequency, "weekday": weekday, "time": raw.str_non_empty(&["time"]).unwrap_or("09:00"),
        "timezone": timezone, "enabled": enabled,
        "updatedAt": updated_at, "scriptApproved": script_approved, "scriptCwd": script_cwd,
        "approvedCapabilities": automation_capabilities(raw, &format), "authorizationApproved": approved, "authorizedAtMs": authorized_at_ms,
        "latestResult": raw.get("latestResult").cloned().unwrap_or(Value::Null),
        "executionSpec": raw.get("executionSpec").cloned().unwrap_or(Value::Null),
        "nextScheduledAt": next_ms.map(ms_to_rfc3339),
        "next_scheduled_at_ms": next_ms
    });
    if is_one_shot {
        obj["one_shot"] = json!(true);
        obj["oneShot"] = json!(true);
    }
    if let Some(target_ms) = run_at_ms {
        obj["run_at_ms"] = json!(target_ms);
        obj["runAtMs"] = json!(target_ms);
    }
    if let Some(ws) = raw.str_non_empty(&["workspaceRoot", "workspace_root"]) {
        obj["workspaceRoot"] = json!(ws);
        obj["workspace_root"] = json!(ws);
    }
    obj["authorizationFingerprint"] = match raw.str_non_empty(&["authorizationFingerprint", "authorization_fingerprint"]) {
        Some(fp) => json!(fp),
        None if approved => json!(compute_automation_authorization_fingerprint(&obj)),
        None => Value::Null,
    };
    if let Some(c) = raw.str_non_empty(&["cron", "schedule"]).filter(|s| nola_modules::scheduler::valid_cron_syntax(s)) {
        obj["cron"] = json!(c);
    }
    if let Some(ch) = raw.str_non_empty(&["notifyChannelId", "notify_channel_id"]) { obj["notifyChannelId"] = json!(ch); }
    obj
}

pub fn build_dashboard_snapshot(suite: &ModulesSuite) -> Value {
    let raw_items: Vec<Value> = suite.list_records("automation").unwrap_or_default();
    let (success_count, failed_count, _) = automation_stats_summary(&suite.store);
    // Historical stats can refer to a previous schedule or a disabled/deleted task.
    let mut earliest_next_ms: Option<i64> = None;
    let now = Utc::now();

    let tasks: Vec<Value> = raw_items.iter().map(|item| {
            let norm = normalize_automation_record(item);
            let enabled = norm["enabled"].as_bool().unwrap_or(true);
            let task_next_ms = if enabled && nola_modules::scheduler::authorized(item) {
                parse_automation_value(item, &suite.workspace_root).and_then(|rec| next_scheduled_at_ms_for_raw(&rec.schedule, now, Some(item)))
            } else { None };
            if let Some(ms) = task_next_ms { earliest_next_ms = Some(match earliest_next_ms { Some(cur) => cur.min(ms), None => ms, }); }
            json!({
                "sourceId": norm["id"], "name": norm["name"], "format": norm["format"], "enabled": enabled,
                "one_shot": norm.get("one_shot").and_then(Value::as_bool).unwrap_or(false),
                "run_at_ms": norm.get("run_at_ms").cloned().unwrap_or(Value::Null),
                "scheduleFrequency": norm["frequency"], "scheduledTimeISO": norm["time"], "scheduledWeekday": norm["weekday"],
                "nextScheduledAt": task_next_ms.map(ms_to_rfc3339),
                "next_scheduled_at_ms": task_next_ms,
                "latestResult": norm["latestResult"]
            })
        }).collect();

    let total = tasks.len();
    let next_scheduled_iso = earliest_next_ms.map(ms_to_rfc3339);
    json!({
        "tasks": tasks, "stats": { "totalTasks": total, "successCount": success_count, "failedCount": failed_count,
        "nextScheduledAt": next_scheduled_iso }, "nextScheduledAt": next_scheduled_iso, "backend": "cli-rust", "localFirst": true
    })
}
