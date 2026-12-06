// SPDX-License-Identifier: Apache-2.0
//! Clean v2 WebHost JSON projections and workspace/CRUD helpers shared across Web & Windows clients.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::load_session_usage;
use nola_modules::scheduler::{
    automation_stats_summary, next_scheduled_at_ms_for_raw, parse_automation_value,
    AutomationRunStats, KIND_AUTOMATION_STATS,
};
use nola_modules::ModulesSuite;
use nola_store::{EventPage, Store};
use nola_types::{new_id, now_ms, MemoryItem, ModelCapabilities, PermissionProfile, Session};
use serde_json::{json, Value};

use crate::config::{load_active_config, redacted_llm_config, AppliedConfig};

pub const MAX_REVIEW_FILES: usize = 200;
pub const MAX_REVIEW_DIFF_BYTES: usize = 256 * 1024;
const GIT_REVIEW_TIMEOUT: Duration = Duration::from_secs(5);

pub fn ms_to_rfc3339(ms: i64) -> String {
    chrono::DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| Utc::now().to_rfc3339())
}

/// Load or generate a persistent host identifier stored in KV `"host_id"`.
/// Guaranteed to be 16..=128 characters so Android/iOS/macOS pairing validation always succeeds.
pub fn ensure_host_id(store: &Store) -> String {
    if let Ok(Some(val)) = store.get_kv("host_id") {
        if let Some(s) = val.as_str().map(str::trim) {
            if (16..=128).contains(&s.len()) {
                return s.to_string();
            }
        }
    }
    let id = format!("nola-host-{}", new_id().replace('-', ""));
    let _ = store.set_kv("host_id", &json!(id));
    id
}

/// Load or generate a persistent store epoch identifier stored in KV `"source_store_epoch"`.
/// Generated once per SQLite store using `new_id()` so paired clients can detect store resets.
pub(crate) fn ensure_source_store_epoch(store: &Store) -> String {
    if let Ok(Some(val)) = store.get_kv("source_store_epoch") {
        if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return s.to_string();
        }
    }
    let epoch = new_id();
    let _ = store.set_kv("source_store_epoch", &json!(epoch));
    epoch
}

pub fn session_meta_key(id: &str) -> String {
    format!("conv_meta:{id}")
}

pub fn conversation_knowledge_key(id: &str) -> String {
    format!("conv_knowledge:{id}")
}

/// Strictly normalize any persisted or caller-supplied permission profile name to
/// `"workspace_auto"`, `"cautious"`, or `"allow_all"`, defaulting unknown/legacy values to `"workspace_auto"`.
pub fn normalize_permission_profile(raw: Option<&str>) -> &'static str {
    raw.and_then(|s| PermissionProfile::parse_strict(s).ok())
        .unwrap_or(PermissionProfile::WorkspaceAuto)
        .as_canonical_str()
}

/// Read the host-wide default permission profile from KV `"agent_settings"`, falling back to
/// `PermissionProfile::WorkspaceAuto` when absent or invalid.
pub(crate) fn global_default_permission_profile(store: &Store) -> PermissionProfile {
    store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .and_then(|v| {
            v.get("permission_profile")
                .or_else(|| v.get("permissionProfile"))
                .and_then(|p| p.as_str())
                .and_then(|s| PermissionProfile::parse_strict(s).ok())
        })
        .unwrap_or(PermissionProfile::WorkspaceAuto)
}

/// Persist an "Always allow" (`allow_always`) rule into KV `"permission_rules"`:
/// - For `bash`/`pty_exec`: persists a safe non-chaining `bash_prefix:<prefix>` rule when
///   `suggest_command_prefix` returns `Some`, or a narrow exact command rule otherwise.
/// - For other tools: persists a narrow single-target resource rule.
/// - Strictly refuses to persist rules for sensitive paths, protected workspace metadata,
///   dangerous commands, or wildcard/unscoped targets.
pub fn persist_always_allow_rule(
    store: &Store,
    workspace: &Path,
    tool_name: &str,
    args: &Value,
) {
    let meta = nola_engine::classify_approval_metadata(tool_name, args, "");
    if !meta.allow_session_grant {
        return;
    }
    let (tool_pattern, resource_pattern) = if matches!(tool_name, "bash" | "pty_exec") {
        let Some(cmd) = args.get("command").and_then(|v| v.as_str()).map(str::trim) else {
            return;
        };
        if cmd.is_empty()
            || nola_engine::policy::bash_command_sensitive_reason(cmd).is_some()
            || nola_engine::policy::dangerous_shell_command_reason(cmd).is_some()
        {
            return;
        }
        if let Some(prefix) = nola_engine::policy::suggest_command_prefix(cmd) {
            ("bash".to_string(), format!("bash_prefix:{prefix}"))
        } else if let Some(res) =
            nola_engine::policy::primary_resource_pattern(tool_name, args, workspace)
        {
            (tool_name.to_string(), res)
        } else {
            return;
        }
    } else {
        let Some(res) = nola_engine::policy::primary_resource_pattern(tool_name, args, workspace)
        else {
            return;
        };
        let raw_target = res.strip_prefix("exact:").unwrap_or(&res);
        if nola_engine::is_sensitive_path(raw_target).is_some()
            || nola_engine::is_protected_workspace_meta_path(Path::new(raw_target), workspace)
                .is_some()
        {
            return;
        }
        (tool_name.to_string(), res)
    };

    let entry = json!({
        "action": "allow",
        "tool_pattern": tool_pattern,
        "resource_pattern": resource_pattern,
        "enabled": true,
        "source": "allow_always",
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
                item.get("enabled").and_then(|v| v.as_bool()) != Some(false)
                    && item
                        .get("action")
                        .or_else(|| item.get("decision"))
                        .and_then(|v| v.as_str())
                        .is_some_and(|a| a.eq_ignore_ascii_case("allow"))
                    && item
                        .get("tool_pattern")
                        .or_else(|| item.get("tool"))
                        .and_then(|v| v.as_str())
                        == entry["tool_pattern"].as_str()
                    && item
                        .get("resource_pattern")
                        .or_else(|| item.get("resource"))
                        .and_then(|v| v.as_str())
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

/// Hydrate user-level permission rules from SQLite KV (`"agent_settings".bash_prefixes` and
/// `"permission_rules"`) into `policy` at `RuleScope::User`.
pub(crate) fn apply_store_user_permission_rules(
    store: &Store,
    policy: &mut nola_engine::EffectivePolicy,
) {
    use nola_types::{PermissionAction, PermissionRule, RuleScope};

    if let Ok(Some(settings)) = store.get_kv("agent_settings") {
        if let Some(prefixes) = settings.get("bash_prefixes").and_then(|v| v.as_array()) {
            for item in prefixes {
                if let Some(raw) = item.as_str() {
                    let prefix = raw.trim();
                    if prefix.is_empty()
                        || prefix.contains('\n')
                        || prefix.contains('\r')
                        || prefix.contains(';')
                        || prefix.contains('|')
                        || prefix.contains('&')
                        || prefix.contains('>')
                        || prefix.contains('<')
                        || prefix.contains('`')
                        || prefix.contains("$(")
                        || nola_engine::policy::dangerous_shell_command_reason(prefix).is_some()
                        || nola_engine::policy::bash_command_sensitive_reason(prefix).is_some()
                    {
                        continue;
                    }
                    let rule = PermissionRule {
                        scope: RuleScope::User,
                        action: PermissionAction::Allow,
                        tool_pattern: "bash".into(),
                        resource_pattern: Some(format!("bash_prefix:{prefix}")),
                    };
                    if !policy.rules.contains(&rule) {
                        policy.rules.push(rule);
                    }
                }
            }
        }
    }

    if let Ok(Some(raw_rules)) = store.get_kv("permission_rules") {
        let items = raw_rules
            .as_array()
            .or_else(|| raw_rules.get("rules").and_then(|v| v.as_array()));
        if let Some(arr) = items {
            for item in arr {
                if item.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                    continue;
                }
                let Some(tool_pattern) = item
                    .get("tool_pattern")
                    .or_else(|| item.get("tool"))
                    .or_else(|| item.get("tool_name"))
                    .or_else(|| item.get("capability_pattern"))
                    .or_else(|| item.get("capability_id"))
                    .or_else(|| item.get("matcher"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let action_str = item
                    .get("action")
                    .or_else(|| item.get("decision"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let action = match action_str.as_str() {
                    "allow" | "allow_once" | "allow_session" | "allow_conversation"
                    | "allow_always" | "approve" | "approved" => PermissionAction::Allow,
                    "ask" | "prompt" => PermissionAction::Ask,
                    "deny" | "block" | "reject" => PermissionAction::Deny,
                    _ => continue,
                };
                let resource_pattern = item
                    .get("resource_pattern")
                    .or_else(|| item.get("resource"))
                    .or_else(|| item.get("pattern"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "*")
                    .map(ToString::to_string);
                let rule = PermissionRule {
                    scope: RuleScope::User,
                    action,
                    tool_pattern: tool_pattern.to_string(),
                    resource_pattern,
                };
                if !policy.rules.contains(&rule) {
                    policy.rules.push(rule);
                }
            }
        }
    }
}

/// Load a conversation's persisted knowledge document from `conv_knowledge:{id}`,
/// returning a valid schema-complete object (never missing/null) so `InformationKnowledge.svelte`
/// (`chatKnowledge.ts`) never throws `Missing knowledge document`.
pub fn load_conversation_knowledge(store: &Store, id: &str) -> Value {
    let raw = store.get_kv(&conversation_knowledge_key(id)).ok().flatten();
    let obj = raw.as_ref().and_then(|v| v.as_object());
    let key_points = obj
        .and_then(|m| m.get("keyPointsMarkdown"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let wiki = obj
        .and_then(|m| m.get("wikiMarkdown"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let summary = obj
        .and_then(|m| m.get("summary"))
        .and_then(|v| v.as_str())
        .unwrap_or(key_points);
    let entries = obj
        .and_then(|m| m.get("entries"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let updated_at = obj
        .and_then(|m| m.get("updatedAt"))
        .and_then(|v| v.as_i64())
        .map(|n| json!(n))
        .unwrap_or(Value::Null);

    json!({
        "keyPointsMarkdown": key_points,
        "wikiMarkdown": wiki,
        "summary": summary,
        "entries": entries,
        "updatedAt": updated_at
    })
}

/// Project real persisted `TokenUsage` from `session_state:{session_id}`.
pub fn session_usage_json(store: &Store, session_id: &str) -> Value {
    let usage = load_session_usage(store, session_id);
    let total_tokens = usage.input_tokens.saturating_add(usage.output_tokens);
    json!({
        "inputTokens": usage.input_tokens,
        "outputTokens": usage.output_tokens,
        "totalTokens": total_tokens,
        "cacheReadTokens": usage.cache_read_tokens,
        "cacheWriteTokens": usage.cache_write_tokens,
        "reasoningTokens": usage.reasoning_tokens,
        "usageReported": usage.usage_reported
    })
}

/// Infer default model capabilities when not explicitly declared.
/// Multimodal `image_input` is NOT gated on a preset model-name allowlist: undeclared
/// models default to `image_input: true` (matching `tool_calls: true`), explicit
/// `image_input: false` declarations are honored, and `AgentEngine` automatically
/// downgrades and retries without images if the provider rejects image input at runtime.
pub fn infer_model_capabilities(
    model_id: &str,
    declared: Option<&ModelCapabilities>,
) -> ModelCapabilities {
    if let Some(c) = declared {
        return c.clone();
    }
    let lower = model_id.trim().to_ascii_lowercase();
    let base_name = lower.rsplit('/').next().unwrap_or(lower.as_str());

    let reasoning = base_name == "o1"
        || base_name.starts_with("o1-")
        || base_name == "o3"
        || base_name.starts_with("o3-")
        || base_name == "o4"
        || base_name.starts_with("o4-")
        || base_name.starts_with("gpt-5")
        || base_name.starts_with("gpt-6")
        || base_name.contains("deepseek-r1")
        || base_name.contains("deepseek-reasoner")
        || base_name.starts_with("qwq")
        || base_name.contains("thinking")
        || base_name.starts_with("claude-3-7")
        || base_name.starts_with("claude-3.7")
        || base_name.starts_with("claude-4")
        || base_name.starts_with("claude-opus-4")
        || base_name.starts_with("claude-sonnet-4")
        || base_name.starts_with("gemini-2.5")
        || base_name.starts_with("gemini-3");

    ModelCapabilities {
        tool_calls: true,
        image_input: true,
        native_pdf_input: false,
        reasoning,
        // Optional sampling controls require an explicit capability declaration.
        sampling_parameters: false,
        stream_reasoning: reasoning,
        supported_reasoning_levels: if reasoning {
            vec!["low".into(), "medium".into(), "high".into()]
        } else {
            Vec::new()
        },
        supports_reasoning_summary: reasoning,
    }
}

pub fn session_to_conversation_json(store: &Store, s: &Session) -> Value {
    let meta = store
        .get_kv(&session_meta_key(&s.id))
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    let is_pinned = meta
        .get("isPinned")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let revision = meta
        .get("revision")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1);
    let config_rev = meta
        .get("configurationRevision")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1);
    let explicit_perm = meta
        .get("permissionProfile")
        .or_else(|| meta.get("permission_profile"));
    let permission_profile = match explicit_perm {
        Some(v) if !v.is_null() && v.as_str().map(str::trim) != Some("") => {
            normalize_permission_profile(v.as_str())
        }
        _ => global_default_permission_profile(store).as_canonical_str(),
    };
    let reasoning_effort = meta
        .get("reasoningEffort")
        .and_then(|v| v.as_str())
        .unwrap_or("automatic");
    let knowledge = load_conversation_knowledge(store, &s.id);
    let token_usage = session_usage_json(store, &s.id);
    let (reconstructed_msgs, _) = reconstruct_v2_messages(store, &s.id);
    let msg_count = reconstructed_msgs.len();

    json!({
        "conversationId": s.id,
        "id": s.id,
        "title": s.title,
        "isPinned": is_pinned,
        "createdAt": ms_to_rfc3339(s.created_at_ms),
        "updatedAt": ms_to_rfc3339(s.updated_at_ms),
        "selectedModelSource": s.model_connection.as_deref().unwrap_or(""),
        "selectedModelId": s.model_id.as_deref().unwrap_or(""),
        "permissionProfile": permission_profile,
        "reasoningEffort": reasoning_effort,
        "executionBackend": "nola-v2",
        "revision": revision,
        "configurationRevision": config_rev,
        "knowledge": knowledge,
        "tokenUsage": token_usage,
        "message_count": msg_count,
        "workspace_root": s.workspace_root,
        "created_at_ms": s.created_at_ms,
        "updated_at_ms": s.updated_at_ms
    })
}

/// Alias explicitly returning the conversation configuration snapshot (including `knowledge` and `tokenUsage`).
pub fn conversation_configuration_json(store: &Store, s: &Session) -> Value {
    session_to_conversation_json(store, s)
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
            call["summary"] = payload["summary"].clone();
        }
    }
}

/// Reconstruct clean v2 conversation messages from persisted `session_events` for history reload.
pub fn reconstruct_v2_messages(store: &Store, conversation_id: &str) -> (Vec<Value>, Vec<Value>) {
    let events = match store.events_after(conversation_id, 0, i64::MAX as usize) {
        Ok(EventPage::Events(ev)) => ev,
        _ => Vec::new(),
    };
    let live_surfaces: std::collections::HashMap<(String, u64), Value> =
        nola_modules::a2ui::list_conversation_surfaces(store, conversation_id)
            .into_iter()
            .filter_map(|snap| {
                let key = (snap.identity.surface_id.clone(), snap.identity.generation);
                serde_json::to_value(snap).ok().map(|v| (key, v))
            })
            .collect();
    let mut messages: Vec<Value> = Vec::new();
    let mut raw_events: Vec<Value> = Vec::new();
    let mut last_was_turn_completed = false;
    let mut turn_tools = TurnToolHistory::default();
    for ev in &events {
        raw_events.push(serde_json::to_value(ev).unwrap_or(json!({})));
        match ev.kind.as_str() {
            "tool_started" | "tool_finished" => turn_tools.record(ev),
            "user_message" | "chat_user" => {
                turn_tools.take();
                last_was_turn_completed = false;
                let text = ev
                    .payload
                    .get("content")
                    .or_else(|| ev.payload.get("text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let attachments = ev
                    .payload
                    .get("attachments")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let msg_id = ev
                    .payload
                    .get("id")
                    .or_else(|| ev.payload.get("message_id"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("msg-{}", ev.seq));
                let mut entry = json!({
                    "id": msg_id,
                    "seq": ev.seq,
                    "role": "user",
                    "content": text,
                    "reasoning": "",
                    "toolCalls": [],
                    "attachments": attachments,
                    "createdAtMs": ev.created_at_ms
                });
                if let Some(run_id) = ev
                    .payload
                    .get("run_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    entry["run_id"] = json!(run_id);
                }
                if let Some(mentions) = ev.payload.get("expertMentions").filter(|v| v.is_array()) {
                    entry["expertMentions"] = mentions.clone();
                }
                if let Some(parts) = ev.payload.get("parts").filter(|v| v.is_array()) {
                    entry["parts"] = parts.clone();
                }
                messages.push(entry);
            }
            "assistant_message" | "chat_assistant" | "turn_completed" => {
                let text = ev
                    .payload
                    .get("content")
                    .or_else(|| ev.payload.get("final_text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let reasoning = ev
                    .payload
                    .get("reasoning")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let recorded = turn_tools.take();
                let tool_calls = ev.payload.get("toolCalls")
                    .filter(|calls| calls.as_array().is_some_and(|items| !items.is_empty()))
                    .cloned()
                    .unwrap_or(Value::Array(recorded));
                let ui_surfaces = match ev.payload.get("uiSurfaces").and_then(Value::as_array) {
                    Some(arr) if !arr.is_empty() && !live_surfaces.is_empty() => {
                        let hydrated: Vec<Value> = arr
                            .iter()
                            .map(|surf| {
                                let conv = surf
                                    .pointer("/identity/owner/conversation_id")
                                    .and_then(Value::as_str);
                                let sid = surf
                                    .pointer("/identity/surface_id")
                                    .and_then(Value::as_str);
                                let gen = surf
                                    .pointer("/identity/generation")
                                    .and_then(Value::as_u64);
                                if let (Some(c), Some(s), Some(g)) = (conv, sid, gen) {
                                    if c == conversation_id {
                                        if let Some(live) = live_surfaces.get(&(s.to_string(), g)) {
                                            return live.clone();
                                        }
                                    }
                                }
                                surf.clone()
                            })
                            .collect();
                        Value::Array(hydrated)
                    }
                    Some(arr) => Value::Array(arr.clone()),
                    None => json!([]),
                };
                let expert_replies = ev
                    .payload
                    .get("expertReplies")
                    .or_else(|| ev.payload.get("expert_replies"))
                    .cloned();
                let room_id = ev
                    .payload
                    .get("roomId")
                    .or_else(|| ev.payload.get("room_id"))
                    .cloned();
                let usage = ev.payload.get("usage").cloned();
                let has_tools = tool_calls.as_array().is_some_and(|a| !a.is_empty());
                let has_surfaces = ui_surfaces.as_array().is_some_and(|a| !a.is_empty());
                let has_expert_replies = expert_replies
                    .as_ref()
                    .and_then(|v| v.as_array())
                    .is_some_and(|a| !a.is_empty());
                let stop_reason = ev.payload["stop_reason"].as_str();
                let status = ev.payload["status"].as_str()
                    .or_else(|| (ev.payload["cancelled"] == true).then_some("cancelled"))
                    .or_else(|| stop_reason.map(|_| "incomplete"));
                let run_id = ev
                    .payload
                    .get("run_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                if matches!(status, Some("failed" | "cancelled" | "incomplete"))
                    || !text.is_empty()
                    || !reasoning.is_empty()
                    || has_surfaces
                    || has_tools
                    || has_expert_replies
                    || (ev.kind == "assistant_message" && run_id.is_some())
                {
                    let msg_id = ev
                        .payload
                        .get("id")
                        .or_else(|| ev.payload.get("message_id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("msg-{}", ev.seq));
                    let mut entry = json!({
                        "id": msg_id,
                        "seq": ev.seq,
                        "role": "assistant",
                        "content": text,
                        "reasoning": reasoning,
                        "toolCalls": tool_calls,
                        "uiSurfaces": ui_surfaces,
                        "createdAtMs": ev.created_at_ms
                    });
                    if let Some(run_id) = run_id {
                        entry["run_id"] = json!(run_id);
                    }
                    if let Some(status) = status {
                        entry["status"] = json!(status);
                    }
                    if let Some(reason) = stop_reason {
                        entry["stop_reason"] = json!(reason);
                    }
                    if status == Some("failed") {
                        for field in ["error", "error_code"] {
                            if let Some(value) = ev.payload[field].as_str() {
                                entry[field] = json!(value);
                            }
                        }
                    }
                    if let Some(er) = expert_replies.filter(|v| !v.is_null()) {
                        entry["expertReplies"] = er;
                    }
                    if let Some(rid) = room_id.filter(|v| !v.is_null()) {
                        entry["roomId"] = rid;
                    }
                    if let Some(u) = usage {
                        entry["usage"] = u;
                    }
                    if let Some(parts) = ev.payload.get("parts").filter(|v| v.is_array()) {
                        entry["parts"] = parts.clone();
                    }
                    // WebHost emits `chat_assistant` right after `AgentEngine`'s `turn_completed`
                    // with richer `reasoning`, `toolCalls`, and `uiSurfaces`; upgrade in-place.
                    let should_replace_prev = ev.kind == "chat_assistant"
                        && (last_was_turn_completed
                            || messages.last().is_some_and(|prev| {
                                prev.get("role").and_then(|v| v.as_str()) == Some("assistant")
                                    && prev.get("content").and_then(|v| v.as_str()) == Some(text)
                                    && prev
                                        .get("reasoning")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .is_empty()
                            }));
                    if should_replace_prev {
                        if let Some(last) = messages.last_mut() {
                            if text.is_empty() {
                                if let Some(prev_text) = last
                                    .get("content")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                {
                                    entry["content"] = json!(prev_text);
                                }
                            }
                            if last_was_turn_completed && !has_tools {
                                entry["toolCalls"] = last["toolCalls"].take();
                            }
                            if last_was_turn_completed && status.is_none() && last["status"] == "incomplete" {
                                entry["status"] = last["status"].clone();
                                entry["stop_reason"] = last["stop_reason"].clone();
                            }
                            if entry.get("run_id").is_none() {
                                if let Some(prev_run) = last.get("run_id").filter(|v| v.is_string()) {
                                    entry["run_id"] = prev_run.clone();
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
                let detail = ev
                    .payload
                    .get("error")
                    .or_else(|| ev.payload.get("message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let has_trailing_assistant = messages
                    .last()
                    .is_some_and(|m| m.get("role").and_then(|v| v.as_str()) == Some("assistant"));
                if has_trailing_assistant {
                    if let Some(last) = messages.last_mut() {
                        if !recorded.is_empty() && last["toolCalls"].as_array().is_none_or(Vec::is_empty) {
                            last["toolCalls"] = Value::Array(recorded);
                        }
                        if last.get("status").and_then(|v| v.as_str()) != Some("failed") {
                            last["status"] = json!("failed");
                        }
                        if last
                            .get("error")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .is_empty()
                            && !detail.is_empty()
                        {
                            last["error"] = json!(detail);
                        }
                    }
                } else {
                    let msg_id = ev
                        .payload
                        .get("id")
                        .or_else(|| ev.payload.get("message_id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("msg-{}", ev.seq));
                    let mut failed_entry = json!({
                        "id": msg_id,
                        "seq": ev.seq,
                        "role": "assistant",
                        "status": "failed",
                        "content": detail,
                        "reasoning": "",
                        "toolCalls": recorded,
                        "uiSurfaces": [],
                        "error": detail,
                        "createdAtMs": ev.created_at_ms
                    });
                    if let Some(run_id) = ev
                        .payload
                        .get("run_id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
                        failed_entry["run_id"] = json!(run_id);
                    }
                    messages.push(failed_entry);
                }
                last_was_turn_completed = false;
            }
            "run_error" => {
                let Some(run) = ev.payload["run_id"].as_str() else {
                    continue;
                };
                let id = ev.payload["assistant_message_id"]
                    .as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("{run}:assistant"));
                let detail = ev.payload["error"].as_str().unwrap_or_default();
                let state = if ev.payload["status"] == "cancelled" {
                    "cancelled"
                } else {
                    "failed"
                };
                let recorded = turn_tools.take();
                let existing = messages
                    .iter_mut()
                    .rev()
                    .take_while(|message| message["role"] != "user")
                    .find(|message| message["id"] == id);
                if let Some(message) = existing {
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
                // Older worker runs stored the assignment only in engine history.
                if !messages.iter().any(|m| m["role"] == "user") {
                    let state = store.get_kv(&format!("session_state:{conversation_id}")).ok().flatten();
                    let first = state.as_ref().and_then(|v| v["history"].as_array())
                        .and_then(|history| history.iter().find(|m| m["role"] == "user"));
                    if let Some(prompt) = first.and_then(|m| m["content"].as_str())
                        .or_else(|| task["prompt_summary"].as_str()) {
                        messages.insert(0, json!({
                            "id": format!("{conversation_id}:assignment"),
                            "seq": events.first().map(|e| e.seq).unwrap_or(0),
                            "role": "user", "content": prompt, "reasoning": "",
                            "toolCalls": [], "attachments": [], "createdAtMs": task["started_at_ms"]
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
                            "id": format!("{conversation_id}:result"),
                            "seq": events.last().map(|e| e.seq).unwrap_or(0),
                            "role": "assistant", "content": task["output"], "reasoning": "",
                            "toolCalls": [], "createdAtMs": task["ended_at_ms"]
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

pub fn memory_meta_key(id: &str) -> String {
    format!("memory_meta:{id}")
}

/// Persist canonical Memory v2 sidecar metadata (`module_records("memory_meta")`)
/// so `memory_search` and Web/macOS/CLI UI share a single source of truth.
pub fn persist_memory_v2_metadata(
    store: &Store,
    id: &str,
    scope: &str,
    kind: &str,
    kv_meta: &Value,
) {
    let mut v2 = store
        .get_module_record::<nola_modules::MemoryMetadata>(
            nola_modules::memory::KIND_MEMORY_META,
            id,
        )
        .ok()
        .flatten()
        .unwrap_or_default();
    if !scope.trim().is_empty() {
        v2.scope = nola_modules::MemoryScope::parse(scope);
    }
    if let Some(parsed_kind) = nola_modules::MemoryKind::parse(kind) {
        v2.kind = parsed_kind;
    }
    if let Some(c) = kv_meta
        .get("confidence")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
    {
        v2.confidence = (c as f32).clamp(0.0, 1.0);
    }
    if let Some(imp) = kv_meta
        .get("importance")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
    {
        v2.importance = (imp as f32).clamp(0.0, 1.0);
    }
    if let Some(sens_raw) = kv_meta.get("sensitivity").and_then(|v| v.as_str()) {
        let norm = sens_raw.trim().to_ascii_lowercase();
        if let Some(parsed) = nola_modules::MemorySensitivity::parse(&norm) {
            v2.sensitivity = parsed;
        } else if matches!(norm.as_str(), "private" | "secret" | "restricted") {
            v2.sensitivity = nola_modules::MemorySensitivity::Sensitive;
        }
    }
    if let Some(src) = kv_meta
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        v2.provenance.source = src.to_string();
    }
    if let Some(arr) = kv_meta.get("supersedes").and_then(|v| v.as_array()) {
        for s in arr
            .iter()
            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
        {
            if !v2.provenance.supersedes.iter().any(|x| x == s) {
                v2.provenance.supersedes.push(s.to_string());
            }
        }
    }
    v2.provenance.supersedes.retain(|other| other != id);
    let _ = store.put_module_record(nola_modules::memory::KIND_MEMORY_META, id, &v2);
}

pub fn memory_item_to_record_with_store(store: &Store, item: &MemoryItem) -> Value {
    let v2_meta = store
        .get_module_record::<nola_modules::MemoryMetadata>(
            nola_modules::memory::KIND_MEMORY_META,
            &item.id,
        )
        .ok()
        .flatten();
    let kv_meta = store.get_kv(&memory_meta_key(&item.id)).ok().flatten();
    memory_item_to_record_with_meta_v2(item, v2_meta.as_ref(), kv_meta.as_ref())
}

pub fn memory_item_to_record(item: &MemoryItem) -> Value {
    memory_item_to_record_with_meta_v2(item, None, None)
}

fn memory_item_to_record_with_meta_v2(
    item: &MemoryItem,
    v2_meta: Option<&nola_modules::MemoryMetadata>,
    meta: Option<&Value>,
) -> Value {
    let created = ms_to_rfc3339(item.created_at_ms);
    let updated = ms_to_rfc3339(item.updated_at_ms);
    let (ns_scope, ns_kind) = item.namespace.split_once(':').unwrap_or((
        "global",
        if item.namespace.is_empty() {
            "preference"
        } else {
            &item.namespace
        },
    ));
    let scope = v2_meta
        .map(|v2| v2.scope.as_string())
        .unwrap_or_else(|| ns_scope.to_string());
    let kind = v2_meta
        .map(|v2| v2.kind.as_str().to_string())
        .unwrap_or_else(|| ns_kind.to_string());
    let source = v2_meta
        .map(|v2| v2.provenance.source.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            meta.and_then(|m| m.get("source"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("user");
    let round4 = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
    let confidence = v2_meta
        .map(|v2| round4(v2.confidence))
        .filter(|v| v.is_finite())
        .or_else(|| {
            meta.and_then(|m| m.get("confidence"))
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        })
        .unwrap_or(1.0);
    let importance = v2_meta
        .map(|v2| round4(v2.importance))
        .filter(|v| v.is_finite())
        .or_else(|| {
            meta.and_then(|m| m.get("importance"))
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        })
        .unwrap_or(0.5);
    let mut supersedes: Vec<String> = v2_meta
        .map(|v2| v2.provenance.supersedes.clone())
        .unwrap_or_default();
    if let Some(arr) = meta.and_then(|m| m.get("supersedes")).and_then(|v| v.as_array()) {
        for s in arr
            .iter()
            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
        {
            if !supersedes.iter().any(|x| x == s) {
                supersedes.push(s.to_string());
            }
        }
    }
    supersedes.retain(|other| other != &item.id);
    let sensitivity = match v2_meta {
        Some(v2) => match v2.sensitivity {
            nola_modules::MemorySensitivity::Sensitive => json!("sensitive"),
            nola_modules::MemorySensitivity::Normal => meta
                .and_then(|m| m.get("sensitivity"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| json!(s))
                .unwrap_or_else(|| json!("normal")),
        },
        None => meta
            .and_then(|m| m.get("sensitivity"))
            .and_then(|v| v.as_str())
            .map(|s| json!(s))
            .unwrap_or(Value::Null),
    };
    let expires_at = meta
        .and_then(|m| m.get("expires_at"))
        .and_then(|v| v.as_str())
        .map(|s| json!(s))
        .unwrap_or(Value::Null);
    let mut provenance = json!({
        "kind": source,
        "source": source,
        "observed_at": updated
    });
    if let Some(v2) = v2_meta {
        if let Some(obj) = provenance.as_object_mut() {
            if let Some(ref sid) = v2.provenance.session_id {
                obj.insert("session_id".into(), json!(sid));
            }
            if let Some(ref tid) = v2.provenance.turn_id {
                obj.insert("turn_id".into(), json!(tid));
            }
        }
    }

    json!({
        "id": item.id,
        "scope": scope,
        "kind": kind,
        "content": item.content,
        "summary": if item.title.is_empty() { Value::Null } else { Value::String(item.title.clone()) },
        "tags": item.tags,
        "source": source,
        "confidence": confidence,
        "supersedes": supersedes,
        "importance": importance,
        "sensitivity": sensitivity,
        "expires_at": expires_at,
        "created_at": created,
        "updated_at": updated,
        "provenance": provenance
    })
}

fn project_host_skill(
    mut item: Value,
    builtins: &[nola_types::SkillDescriptor],
    revision: u64,
) -> Value {
    let builtin = item["source"] == "builtin";
    if builtin {
        item["source"] = json!("built_in");
        if let Some(default) = builtins.iter().find(|sk| item["id"] == sk.name) {
            item["default_content"] = json!(default.body);
        }
    }
    item["built_in"] = json!(builtin);
    item["category_id"] = json!(if builtin { "workspace" } else { "custom" });
    item["display_name"] = item["name"].clone();
    item["content"] = item["body"].clone();
    item["revision"] = json!(revision);
    item
}

pub fn project_skill_descriptor(s: &nola_types::SkillDescriptor, store: &Store) -> Value {
    let name = s.name.trim();
    project_host_skill(
        json!({
            "id":name, "name":name, "description":s.description, "path":s.path, "body":s.body,
            "source":if s.path.starts_with("builtin://") {"builtin"} else {"discovered"},
            "enabled":nola_modules::skills::is_skill_enabled(store,name)
        }),
        &nola_modules::skills::builtin_skills(),
        1,
    )
}

pub fn host_skills(store: &Store, suite: &ModulesSuite) -> Vec<Value> {
    let builtins = nola_modules::skills::builtin_skills();
    let revision = store
        .get_kv("skill_settings_revision")
        .ok()
        .flatten()
        .and_then(|r| r.as_u64())
        .unwrap_or(1);
    nola_modules::skills::discover_skills_detailed(
        Some(store),
        &suite.workspace_root,
        suite.user_home.as_deref(),
    )
    .into_iter()
    .map(|item| project_host_skill(item, &builtins, revision))
    .collect()
}

pub fn is_scratch_workspace_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    normalized.ends_with("/Workspaces/Default")
        || normalized.contains("/Workspaces/Sessions/")
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") {
        let home = std::env::var("NOLA_EXTERNAL_EXECUTION_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.trim().is_empty()));
        if let Some(home) = home {
            if trimmed == "~" {
                return PathBuf::from(home);
            }
            return PathBuf::from(home).join(trimmed.trim_start_matches("~/"));
        }
    }
    PathBuf::from(trimmed)
}

fn is_sensitive_workspace_dir(path: &Path) -> bool {
    let s = path.to_string_lossy();
    nola_engine::is_sensitive_path(&s).is_some()
        || nola_modules::data_sources::is_sensitive_local_path(path)
}

pub fn validate_host_shared_root_candidate(candidate: &str) -> Result<PathBuf, (&'static str, String)> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return Err(("invalid_workspace_path", "Workspace path cannot be empty.".into()));
    }
    let expanded = expand_tilde_path(trimmed);
    let canon = std::fs::canonicalize(&expanded).map_err(|_| {
        (
            "workspace_not_found",
            format!("Directory does not exist: {trimmed}"),
        )
    })?;
    if !canon.is_dir() {
        return Err((
            "invalid_workspace_path",
            format!("Path is not a directory: {}", canon.display()),
        ));
    }
    if is_sensitive_workspace_dir(&canon) {
        return Err((
            "sensitive_workspace_path",
            "Sensitive or internal Nola directories cannot be shared.".into(),
        ));
    }
    Ok(canon)
}

pub fn host_effective_default_workspace(store: &Store, suite: &ModulesSuite) -> PathBuf {
    let saved = store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    if let Some(raw) = saved
        .get("default_workspace_dir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let candidate = expand_tilde_path(raw);
        if let Ok(canon) = std::fs::canonicalize(&candidate) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) {
                return canon;
            }
        }
    }
    std::fs::canonicalize(&suite.workspace_root).unwrap_or_else(|_| suite.workspace_root.clone())
}

pub fn host_shared_root_dirs(store: &Store, suite: &ModulesSuite) -> Vec<PathBuf> {
    let saved = store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    let raw_list = saved
        .get("shared_root_dirs")
        .and_then(|v| v.as_array())
        .or_else(|| saved.get("allowed_dirs").and_then(|v| v.as_array()));

    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut push_valid = |p: PathBuf| {
        if let Ok(canon) = std::fs::canonicalize(&p) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) && seen.insert(canon.clone()) {
                roots.push(canon);
            }
        }
    };

    if let Some(arr) = raw_list {
        for item in arr {
            if let Some(raw) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                push_valid(expand_tilde_path(raw));
            }
        }
    }

    let default_ws = host_effective_default_workspace(store, suite);
    push_valid(default_ws);
    drop(push_valid);
    if roots.is_empty() {
        if let Ok(canon) = std::fs::canonicalize(&suite.workspace_root) {
            if canon.is_dir() && !is_sensitive_workspace_dir(&canon) {
                roots.push(canon);
            }
        }
    }
    roots
}

pub fn validate_host_workspace_directory(
    store: &Store,
    suite: &ModulesSuite,
    candidate: &str,
) -> Result<PathBuf, (&'static str, String)> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return Err(("invalid_workspace_path", "Workspace path cannot be empty.".into()));
    }
    let expanded = expand_tilde_path(trimmed);
    let canon = std::fs::canonicalize(&expanded).map_err(|_| {
        (
            "workspace_not_found",
            format!("Directory does not exist: {trimmed}"),
        )
    })?;
    if !canon.is_dir() {
        return Err((
            "invalid_workspace_path",
            format!("Path is not a directory: {}", canon.display()),
        ));
    }
    if is_sensitive_workspace_dir(&canon) {
        return Err((
            "sensitive_workspace_path",
            "Access to sensitive or internal Nola system directories is blocked.".into(),
        ));
    }
    let shared_roots = host_shared_root_dirs(store, suite);
    if !shared_roots.iter().any(|root| canon.starts_with(root)) {
        return Err((
            "workspace_outside_shared_roots",
            "Directory is outside the host's configured shareable root directories.".into(),
        ));
    }
    Ok(canon)
}

pub fn host_recent_workspaces(store: &Store, suite: &ModulesSuite) -> Vec<String> {
    let shared_roots = host_shared_root_dirs(store, suite);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for sess in store.list_root_sessions(24).unwrap_or_default() {
        let raw = sess.workspace_root.trim();
        if raw.is_empty() || raw == "/" {
            continue;
        }
        if let Ok(canon) = std::fs::canonicalize(raw) {
            if canon.is_dir()
                && !is_sensitive_workspace_dir(&canon)
                && shared_roots.iter().any(|r| canon.starts_with(r))
            {
                let s = canon.display().to_string();
                if seen.insert(s.clone()) {
                    out.push(s);
                    if out.len() >= 8 {
                        break;
                    }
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
    let shared_root_strings: Vec<String> = shared_roots
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let recent = host_recent_workspaces(store, suite);
    let is_scratch = is_scratch_workspace_path(&default_ws);

    let trimmed_req = requested_path.map(str::trim).filter(|s| !s.is_empty());
    let Some(req_path) = trimmed_req else {
        let entries: Vec<Value> = shared_roots
            .iter()
            .map(|p| {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| p.display().to_string());
                json!({
                    "name": name,
                    "path": p.display().to_string(),
                    "is_root": true
                })
            })
            .collect();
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
    let parent = current
        .parent()
        .filter(|p| shared_roots.iter().any(|root| p.starts_with(root)))
        .map(|p| p.display().to_string());

    let mut children: Vec<(String, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&current) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let child_path = entry.path();
            if let Ok(canon) = std::fs::canonicalize(&child_path) {
                if canon.is_dir()
                    && !is_sensitive_workspace_dir(&canon)
                    && shared_roots.iter().any(|root| canon.starts_with(root))
                {
                    children.push((name, canon.display().to_string()));
                }
            }
        }
    }
    children.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    children.truncate(200);
    let entries: Vec<Value> = children
        .into_iter()
        .map(|(name, path)| json!({ "name": name, "path": path, "is_root": false }))
        .collect();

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

pub fn build_agent_settings_snapshot(store: &Store, suite: &ModulesSuite) -> Value {
    let saved = store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    let host_id = ensure_host_id(store);
    let source_store_epoch = ensure_source_store_epoch(store);
    let host_name = saved
        .get("host_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            std::env::var("COMPUTERNAME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Nola Host".into());
    let permission_profile =
        normalize_permission_profile(saved.get("permission_profile").and_then(|v| v.as_str()));
    let custom_system_prompt = saved
        .get("custom_system_prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let enable_local_dev_tools = saved
        .get("enable_local_dev_tools")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let allowed_dirs = saved
        .get("allowed_dirs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_else(|| vec![json!(suite.workspace_root.display().to_string())]);
    let bash_prefixes = saved
        .get("bash_prefixes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let auto_recall_memory = saved
        .get("auto_recall_memory")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let skills = host_skills(store, suite);

    let store_mcp_servers = store.list_mcp_servers_with_revisions().unwrap_or_default();
    let mcp_servers: Vec<Value> =
        if let Some(arr) = saved.get("mcp_servers").and_then(|v| v.as_array()) {
            let mut merged: Vec<Value> = Vec::new();
            let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            let saved_by_id: std::collections::BTreeMap<String, Value> = arr
                .iter()
                .filter_map(|item| {
                    let id = item
                        .get("server_id")
                        .or_else(|| item.get("id"))
                        .and_then(|v| v.as_str())?
                        .to_string();
                    Some((id, item.clone()))
                })
                .collect();
            for (srv, revision) in &store_mcp_servers {
                seen_ids.insert(srv.id.clone());
                merged.push(project_store_mcp_server(srv, *revision, saved_by_id.get(&srv.id)));
            }
            for item in arr {
                let id = item
                    .get("server_id")
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !id.is_empty() && seen_ids.contains(id) {
                    continue;
                }
                let mut normalized = item.clone();
                if let Some(map) = normalized.as_object_mut() {
                    let ep = map.get("endpoint").cloned();
                    let u = map.get("url").cloned();
                    if ep.is_some() && u.is_none() {
                        map.insert("url".into(), ep.unwrap_or(Value::Null));
                    } else if u.is_some() && ep.is_none() {
                        map.insert("endpoint".into(), u.unwrap_or(Value::Null));
                    }
                }
                if !id.is_empty() {
                    seen_ids.insert(id.to_string());
                }
                merged.push(normalized);
            }
            merged
        } else {
            store_mcp_servers
                .iter()
                .map(|(srv, revision)| project_store_mcp_server(srv, *revision, None))
                .collect()
        };

    let uploaded_documents = saved
        .get("uploaded_documents")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let worker_saved = store
        .get_kv("messaging_channel_worker")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));
    let messaging_worker = json!({
        "enabled": worker_saved.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
        "backend_url": worker_saved.get("backend_url").or_else(|| worker_saved.get("url")).and_then(|v| v.as_str()).unwrap_or(""),
        "has_access_token": worker_saved.get("has_access_token").and_then(|v| v.as_bool()).unwrap_or(false),
        "execution_backend": worker_saved.get("execution_backend").and_then(|v| v.as_str()).unwrap_or("nola"),
        "turn_timeout_seconds": worker_saved.get("turn_timeout_seconds").and_then(|v| v.as_i64()).unwrap_or(600).clamp(30, 14400),
        "poll_seconds": worker_saved.get("poll_seconds").and_then(|v| v.as_i64()).unwrap_or(5).clamp(1, 300),
        "project_root": worker_saved.get("project_root").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| json!(s)).unwrap_or(Value::Null)
    });
    let messaging_channels: Vec<Value> = suite
        .list_records::<Value>("messaging_channel")
        .unwrap_or_default()
        .into_iter()
        .map(|mut ch| {
            if let Some(obj) = ch.as_object_mut() {
                obj.remove("webhook_secret");
            }
            ch
        })
        .collect();

    let cfg = load_active_config(store);
    let model_profiles_resp = build_model_profiles_response(store);
    let model_profiles = model_profiles_resp
        .get("profiles")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let resolved_profile_id = cfg.llm.default_model.as_ref().map(|sel| {
        model_profiles
            .as_array()
            .and_then(|arr| {
                arr.iter().find_map(|p| {
                    let ep_id = p.pointer("/endpoint/id").and_then(|v| v.as_str());
                    let m_name = p
                        .get("modelName")
                        .or_else(|| p.get("model_name"))
                        .and_then(|v| v.as_str());
                    if ep_id == Some(sel.connection.as_str()) && m_name == Some(sel.model.as_str())
                    {
                        p.get("id")
                            .or_else(|| p.get("profile_id"))
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_else(|| format!("{}:{}", sel.connection, sel.model))
    });
    let default_chat_model_resolution = match (cfg.llm.default_model.as_ref(), resolved_profile_id)
    {
        (Some(sel), Some(pid)) => json!({
            "kind": "resolved",
            "origin": "default",
            "status": "resolved",
            "connection_id": sel.connection,
            "model_id": sel.model,
            "profile_id": pid
        }),
        _ => json!({
            "kind": "no_automatic_candidate",
            "origin": "default",
            "status": "no_automatic_candidate",
            "connection_id": Value::Null,
            "model_id": Value::Null,
            "profile_id": Value::Null
        }),
    };
    let native_browser_token_configured = std::env::var("NOLA_NATIVE_BROWSER_TOKEN")
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
        || store
            .get_kv("native_browser_token")
            .ok()
            .flatten()
            .and_then(|v| v.as_str().map(|s| !s.trim().is_empty()))
            .unwrap_or(false);

    let default_workspace_dir = host_effective_default_workspace(store, suite);
    let shared_root_dirs: Vec<String> = host_shared_root_dirs(store, suite)
        .into_iter()
        .map(|p| p.display().to_string())
        .collect();
    let is_scratch_workspace = is_scratch_workspace_path(&default_workspace_dir);
    let recent_workspaces = host_recent_workspaces(store, suite);

    json!({
        "source_store_epoch": source_store_epoch,
        "host_identity": {
            "id": host_id,
            "name": host_name,
            "display_name": host_name,
            "source_store_epoch": source_store_epoch,
            "permission_protocol_version": 1
        },
        "permission_profile": permission_profile,
        "custom_system_prompt": custom_system_prompt,
        "enable_local_dev_tools": enable_local_dev_tools,
        "allowed_dirs": allowed_dirs,
        "shared_root_dirs": shared_root_dirs,
        "default_workspace_dir": default_workspace_dir.display().to_string(),
        "workspace_root": default_workspace_dir.display().to_string(),
        "workspaceRoot": default_workspace_dir.display().to_string(),
        "is_scratch_workspace": is_scratch_workspace,
        "recent_workspaces": recent_workspaces,
        "bash_prefixes": bash_prefixes,
        "auto_recall_memory": auto_recall_memory,
        "skills": skills,
        "uploaded_skills": skills,
        "uploaded_documents": uploaded_documents,
        "mcp_servers": mcp_servers,
        "messaging": {
            "worker": messaging_worker,
            "channels": messaging_channels,
            "management_path": "/settings?section=messaging"
        },
        "computer_use": {
            "feature_enabled": false,
            "token_configured": false,
            "connected": false,
            "available": false
        },
        "native_browser": {
            "feature_enabled": true,
            "token_configured": native_browser_token_configured,
            "connected": false,
            "available": true
        },
        "model_profiles": model_profiles,
        "default_chat_model_resolution": default_chat_model_resolution,
        "default_chat_model_revision": 1,
        "skill_settings_backup_key": Value::Null,
        "execution_backends": crate::execution_backends::inventory(true)
    })
}

pub(crate) fn project_store_mcp_server(
    srv: &nola_types::McpServerConfig,
    revision: i64,
    existing: Option<&Value>,
) -> Value {
    let mut obj = existing
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    for key in ["env", "headers", "oauth_client_id", "oauth_scopes"] {
        obj.remove(key);
    }
    obj.insert("id".into(), json!(srv.id));
    obj.insert("server_id".into(), json!(srv.id));
    obj.insert("name".into(), json!(srv.name));
    obj.insert("display_name".into(), json!(srv.name));
    obj.insert("enabled".into(), json!(srv.enabled));
    obj.insert("endpoint".into(), json!(srv.url));
    obj.insert("url".into(), json!(srv.url));
    obj.insert("command".into(), json!(srv.command));
    obj.insert("args".into(), json!(srv.args));
    obj.insert("revision".into(), json!(revision));
    Value::Object(obj)
}

/// Keep `agent_settings.mcp_servers` consistent with the authoritative `store.list_mcp_servers()`
/// table after `/api/mcp` mutations so Capabilities immediately reflects additions, edits, and deletions.
pub fn sync_agent_settings_mcp_servers(store: &Store) {
    let result = store.with_write_tx(|tx| {
        let Some(mut saved) = tx.get_kv("agent_settings")? else {
            return Ok(());
        };
        let Some(obj) = saved.as_object_mut() else {
            return Ok(());
        };
        let prev_by_id: std::collections::BTreeMap<String, Value> = obj
            .get("mcp_servers")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let id = item
                    .get("server_id")
                    .or_else(|| item.get("id"))
                    .and_then(|v| v.as_str())?
                    .to_string();
                Some((id, item.clone()))
            })
            .collect();
        let updated: Vec<Value> = tx
            .list_mcp_servers_with_revisions()?
            .iter()
            .map(|(srv, rev)| project_store_mcp_server(srv, *rev, prev_by_id.get(&srv.id)))
            .collect();
        obj.insert("mcp_servers".into(), Value::Array(updated));
        tx.set_kv("agent_settings", &saved)
    });
    if let Err(error) = result {
        eprintln!("MCP settings projection: {error}");
    }
}

fn scrub_secret_fields(val: &mut Value) {
    match val {
        Value::Object(map) => {
            for key in ["api_key", "apiKey", "secret"] {
                if map.contains_key(key) {
                    map.insert(key.to_string(), json!(""));
                }
            }
            for v in map.values_mut() {
                scrub_secret_fields(v);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                scrub_secret_fields(item);
            }
        }
        _ => {}
    }
}

fn normalize_wire_protocol(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("openai_chat") {
        "anthropic" | "anthropic_messages" => "anthropic",
        "responses" | "openai_responses" => "responses",
        "siwc_responses" => "siwc_responses",
        "gemini" | "google_gemini" => "gemini",
        _ => "chat_completions",
    }
}

fn load_enabled_selection_set(
    store: &Store,
    conn_id: &str,
) -> Option<std::collections::HashSet<String>> {
    store
        .get_kv(&format!("model_conn_selections:{conn_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.get("enabled").and_then(|a| a.as_array()).cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
}

fn project_connection_model_profile(
    conn: &crate::config::ConnectionConfig,
    ep_idx: usize,
    m: &crate::config::ModelEntry,
    m_idx: usize,
    default_sel: Option<&crate::config::DefaultModelSelection>,
    conn_rec: Option<&Value>,
    saved_enabled: Option<&std::collections::HashSet<String>>,
) -> Value {
    let wire_protocol = normalize_wire_protocol(conn.protocol.as_deref());
    let catalog_key = format!("{wire_protocol}:{}", m.id);
    let enabled = match saved_enabled {
        Some(set) => set.contains(&catalog_key) || set.contains(&m.id),
        None => conn_rec
            .and_then(|r| r.get("enabled").and_then(|v| v.as_bool()))
            .unwrap_or(true),
    };
    let selected = default_sel
        .map(|d| d.connection == conn.id && d.model == m.id)
        .unwrap_or(false);
    let mut caps = infer_model_capabilities(&m.id, m.capabilities.as_ref());
    caps.sampling_parameters = crate::model_catalog::resolve_sampling_parameters_capability(
        m.capabilities.as_ref(),
        &conn.endpoint,
        &m.id,
        m.temperature.is_some() || m.top_p.is_some() || m.top_k.is_some(),
        false,
    );
    let capabilities = vec!["chat".to_string()];
    let exec_caps = json!({
        "toolCalls": caps.tool_calls,
        "imageInput": caps.image_input,
        "reasoning": caps.reasoning,
        "samplingParameters": caps.sampling_parameters,
        "samplingRequiresNoReasoning": false,
        "chatOutputTokenField": "auto"
    });
    let mut params = serde_json::Map::new();
    if let Some(t) = m.temperature {
        params.insert("temperature".into(), json!(t));
    }
    if let Some(p) = m.top_p {
        params.insert("topP".into(), json!(p));
    }
    if let Some(k) = m.top_k {
        params.insert("topK".into(), json!(k));
    }
    if let Some(max_out) = m.max_output_tokens {
        params.insert("maxOutputTokens".into(), json!(max_out));
    }
    if let Some(ctx) = m.context_window {
        params.insert("maxContextLength".into(), json!(ctx));
    }
    if let Some(ct) = m.compact_threshold_tokens {
        params.insert("compactThresholdTokens".into(), json!(ct));
    }
    let reasoning_obj = if caps.reasoning {
        json!({
            "control": "automatic",
            "supportedLevels": caps.supported_reasoning_levels,
            "efforts": caps.supported_reasoning_levels,
            "supportsSummary": caps.supports_reasoning_summary
        })
    } else {
        json!({ "control": "unsupported" })
    };
    let ep_name = conn_rec
        .and_then(|r| {
            r.get("display_name")
                .or_else(|| r.pointer("/connection/display_name"))
                .and_then(|v| v.as_str())
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&conn.id);
    let ep_enabled = conn_rec
        .and_then(|r| {
            r.get("enabled")
                .or_else(|| r.pointer("/connection/enabled"))
                .and_then(|v| v.as_bool())
        })
        .unwrap_or(true);
    let is_managed = conn.id.starts_with("local:")
        || conn
            .provider
            .as_deref()
            .is_some_and(|p| !p.is_empty() && p != "manual_legacy" && p != "openai-compatible")
        || conn_rec.is_some_and(|r| {
            r.get("source")
                .or_else(|| r.pointer("/connection/source"))
                .and_then(|v| v.as_str())
                .unwrap_or("custom")
                != "manual_legacy"
        });
    let connection_id_val = if is_managed {
        json!(conn.id)
    } else {
        Value::Null
    };
    let provider_label = if conn.id.starts_with("local:") {
        "local"
    } else {
        "openai-compatible"
    };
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
        "revision": conn_rec.and_then(|r| r.get("revision").and_then(|v| v.as_i64())).unwrap_or(1),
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

fn build_merged_model_profiles(
    store: &Store,
    cfg: &AppliedConfig,
    prune_removed: bool,
) -> Vec<Value> {
    let default_sel = cfg.llm.default_model.as_ref();
    let conn_records: std::collections::BTreeMap<String, Value> = store
        .list_module_records::<Value>("model_connection")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|rec| {
            let id = rec
                .get("id")
                .or_else(|| rec.pointer("/connection/id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            Some((id, rec))
        })
        .collect();

    let live_pairs: std::collections::HashSet<(String, String)> = {
        let mut set = std::collections::HashSet::new();
        for conn in &cfg.llm.connections {
            for m in &conn.models {
                set.insert((conn.id.clone(), m.id.clone()));
            }
        }
        for (cid, rec) in &conn_records {
            if let Some(models) = rec
                .pointer("/catalog/models")
                .or_else(|| rec.get("models"))
                .and_then(|v| v.as_array())
            {
                for m in models {
                    if let Some(mid) = m
                        .get("model_id")
                        .or_else(|| m.get("id"))
                        .or_else(|| m.get("modelId"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        set.insert((cid.clone(), mid.to_string()));
                    }
                }
            }
        }
        set
    };

    let mut stored_profiles: Vec<Value> = store
        .get_kv("web_model_profiles")
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    for p in &mut stored_profiles {
        scrub_secret_fields(p);
        ensure_profile_snake_case_aliases(p);
    }

    let mut out: Vec<Value> = Vec::new();
    let mut seen_pairs: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();

    for mut p in stored_profiles {
        let ep_id = p
            .pointer("/endpoint/id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let model_name = p
            .get("modelName")
            .or_else(|| p.get("model_name"))
            .or_else(|| p.get("modelId"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if prune_removed
            && !live_pairs.is_empty()
            && !ep_id.is_empty()
            && !model_name.is_empty()
            && !live_pairs.contains(&(ep_id.clone(), model_name.clone()))
        {
            continue;
        }
        if let Some(def) = default_sel {
            if let Some(obj) = p.as_object_mut() {
                obj.insert(
                    "selected".into(),
                    json!(ep_id == def.connection && model_name == def.model),
                );
            }
        }
        if let Some(sel_set) = load_enabled_selection_set(store, &ep_id) {
            let wire_proto = p
                .get("protocol")
                .or_else(|| p.pointer("/endpoint/wireProtocol"))
                .and_then(|v| v.as_str())
                .unwrap_or("chat_completions");
            let ckey = format!("{wire_proto}:{model_name}");
            let is_en = sel_set.contains(&ckey) || sel_set.contains(&model_name);
            if let Some(obj) = p.as_object_mut() {
                obj.insert("enabled".into(), json!(is_en));
            }
        }
        if !ep_id.is_empty() && !model_name.is_empty() {
            seen_pairs.insert((ep_id, model_name));
        }
        out.push(p);
    }

    for (ep_idx, conn) in cfg.llm.connections.iter().enumerate() {
        let conn_rec = conn_records.get(&conn.id);
        let saved_enabled = load_enabled_selection_set(store, &conn.id);
        for (m_idx, m) in conn.models.iter().enumerate() {
            let pair = (conn.id.clone(), m.id.clone());
            if seen_pairs.contains(&pair) {
                continue;
            }
            seen_pairs.insert(pair);
            out.push(project_connection_model_profile(
                conn,
                ep_idx,
                m,
                m_idx,
                default_sel,
                conn_rec,
                saved_enabled.as_ref(),
            ));
        }
    }

    let base_ep_idx = cfg.llm.connections.len();
    for (rec_idx, (cid, rec)) in conn_records.iter().enumerate() {
        let base_url = rec
            .get("base_url")
            .or_else(|| rec.get("endpoint"))
            .or_else(|| rec.pointer("/connection/base_url"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let proto = rec
            .get("protocol")
            .or_else(|| rec.pointer("/connection/protocols/0"))
            .or_else(|| rec.pointer("/protocols/0"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let source = rec
            .get("source")
            .or_else(|| rec.pointer("/connection/source"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let Some(models_arr) = rec
            .pointer("/catalog/models")
            .or_else(|| rec.get("models"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        let saved_enabled = load_enabled_selection_set(store, cid);
        let synth_conn = crate::config::ConnectionConfig {
            id: cid.clone(),
            endpoint: base_url,
            protocol: proto,
            provider: source,
            api_key: None,
            api_key_env: None,
            models: Vec::new(),
        };
        for (m_idx, m_val) in models_arr.iter().enumerate() {
            let Some(mid) = m_val
                .get("model_id")
                .or_else(|| m_val.get("id"))
                .or_else(|| m_val.get("modelId"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let pair = (cid.clone(), mid.to_string());
            if seen_pairs.contains(&pair) {
                continue;
            }
            seen_pairs.insert(pair);
            let entry = crate::config::ModelEntry {
                id: mid.to_string(),
                context_window: m_val
                    .get("context_window")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize),
                compact_threshold_tokens: m_val
                    .get("compact_threshold_tokens")
                    .or_else(|| m_val.get("compactThresholdTokens"))
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .filter(|&n| n >= 1_024),
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: m_val
                    .get("top_k")
                    .or_else(|| m_val.get("topK"))
                    .and_then(|v| v.as_u64())
                    .filter(|&n| n >= 1)
                    .and_then(|n| u32::try_from(n).ok()),
                reasoning_effort: None,
                capabilities: None,
            };
            out.push(project_connection_model_profile(
                &synth_conn,
                base_ep_idx + rec_idx,
                &entry,
                m_idx,
                default_sel,
                Some(rec),
                saved_enabled.as_ref(),
            ));
        }
    }

    out
}

/// Synchronize the `web_model_profiles` KV cache after any config/connection/import/discovery/local
/// mutation so stale cached profiles never hide newly added or modified connections.
pub fn sync_web_model_profiles_cache(store: &Store) {
    let has_cached = store
        .get_kv("web_model_profiles")
        .ok()
        .flatten()
        .is_some_and(|v| v.is_array());
    if !has_cached {
        return;
    }
    let cfg = load_active_config(store);
    let synced = build_merged_model_profiles(store, &cfg, true);
    let _ = store.set_kv("web_model_profiles", &Value::Array(synced));
}

pub fn build_model_profiles_response(store: &Store) -> Value {
    let cfg: AppliedConfig = load_active_config(store);
    let profiles = build_merged_model_profiles(store, &cfg, false);

    json!({
        "profiles": profiles,
        "llm": redacted_llm_config(&cfg.llm)
    })
}

fn ensure_profile_snake_case_aliases(p: &mut Value) {
    let Some(obj) = p.as_object_mut() else {
        return;
    };
    let id = obj
        .get("id")
        .or_else(|| obj.get("profile_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let model_name = obj
        .get("modelName")
        .or_else(|| obj.get("model_name"))
        .or_else(|| obj.get("modelId"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let display_name = obj
        .get("displayName")
        .or_else(|| obj.get("display_name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&model_name)
        .to_string();
    if !id.is_empty() {
        obj.entry("profile_id".to_string())
            .or_insert_with(|| json!(id));
        obj.entry("id".to_string()).or_insert_with(|| json!(id));
    }
    if !model_name.is_empty() {
        obj.entry("model_name".to_string())
            .or_insert_with(|| json!(model_name));
        obj.entry("modelName".to_string())
            .or_insert_with(|| json!(model_name));
    }
    if !display_name.is_empty() {
        obj.entry("display_name".to_string())
            .or_insert_with(|| json!(display_name));
        obj.entry("displayName".to_string())
            .or_insert_with(|| json!(display_name));
    }
    if let Some(reasoning) = obj.get_mut("reasoning").and_then(|v| v.as_object_mut()) {
        let levels = reasoning.get("supportedLevels").cloned();
        let efforts = reasoning.get("efforts").cloned();
        if let (Some(l), None) = (levels.as_ref(), efforts.as_ref()) {
            reasoning.insert("efforts".to_string(), l.clone());
        } else if let (None, Some(e)) = (levels.as_ref(), efforts.as_ref()) {
            reasoning.insert("supportedLevels".to_string(), e.clone());
        }
    }
}

/// Normalize any automation `format` value to the canonical set expected by the Web UI
/// (`agent`, `html`, `search`, `rss`, `json`, `icalendar`, `file`, `folder`, `script`, `reminder`),
/// mapping legacy/alias `"prompt"` values to `"agent"`.
pub fn canonical_automation_format(raw: Option<&str>) -> String {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return "agent".to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "prompt" | "agent" | "agent_prompt" | "prompt_automation" => "agent".to_string(),
        "html" | "search" | "rss" | "json" | "icalendar" | "file" | "folder" | "script"
        | "reminder" => trimmed.to_ascii_lowercase(),
        _ => trimmed.to_string(),
    }
}

/// Strictly normalize a `data_source` record so it always satisfies `dataSources.ts`'s `parseSource`
/// validator (`id`, `name`, `kind`, `location`, `accessPolicy`, and optional `validationContract`).
pub fn normalize_data_source_record(raw: &Value) -> Value {
    const MAX_JS_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    let id = raw
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let name = raw
        .get("name")
        .or_else(|| raw.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let kind_raw = raw
        .get("kind")
        .or_else(|| raw.get("type"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("localFile");
    let kind = match kind_raw.to_ascii_lowercase().as_str() {
        "localfile" | "local_file" | "file" | "local" => "localFile".to_string(),
        "http" | "https" | "url" | "web" | "api" => "http".to_string(),
        _ => kind_raw.to_string(),
    };
    let location = raw
        .get("location")
        .or_else(|| raw.get("path"))
        .or_else(|| raw.get("url"))
        .or_else(|| raw.get("endpoint"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let policy_raw = raw
        .get("accessPolicy")
        .or_else(|| raw.get("access_policy"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("conversationOptIn");
    let access_policy = match policy_raw.to_ascii_lowercase().as_str() {
        "conversationoptin" | "conversation_opt_in" | "opt_in" => "conversationOptIn".to_string(),
        "askwhenrelevant" | "ask_when_relevant" | "ask" => "askWhenRelevant".to_string(),
        "defaultenabled" | "default_enabled" | "default" => "defaultEnabled".to_string(),
        "blocked" | "deny" | "disabled" => "blocked".to_string(),
        _ => policy_raw.to_string(),
    };
    let max_age = raw
        .get("maximumAgeMinutes")
        .or_else(|| raw.get("maximum_age_minutes"))
        .or_else(|| raw.pointer("/validationContract/maximumAgeMinutes"))
        .and_then(|v| v.as_i64())
        .unwrap_or(60)
        .clamp(1, 10_080);
    let updated_at = raw
        .get("updatedAt")
        .or_else(|| raw.get("updated_at"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());

    let mut out = serde_json::Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(name));
    out.insert("kind".into(), json!(kind));
    out.insert("location".into(), json!(location));
    out.insert("accessPolicy".into(), json!(access_policy));
    out.insert("maximumAgeMinutes".into(), json!(max_age));
    out.insert("updatedAt".into(), json!(updated_at));

    if let Some(last_err) = raw
        .get("lastError")
        .or_else(|| raw.get("last_error"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.insert("lastError".into(), json!(last_err));
    }

    if let Some(vc) = raw.get("validationContract").and_then(|v| v.as_object()) {
        let reader_description = vc
            .get("readerDescription")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{kind} reader"));
        let schema_fields: Vec<String> = vc
            .get("schemaFields")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_else(|| vec!["content".to_string()]);
        let redacted_sample = vc
            .get("redactedSample")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let record_count = vc
            .get("recordCount")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
            })
            .unwrap_or(0)
            .min(MAX_JS_SAFE_INTEGER);
        let contract_max_age = vc
            .get("maximumAgeMinutes")
            .and_then(|v| v.as_i64())
            .unwrap_or(max_age)
            .clamp(1, 10_080);
        let raw_state = vc
            .get("validationState")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("failed");
        let validation_state = match raw_state.to_ascii_lowercase().as_str() {
            "ok" | "verified" => "verified".to_string(),
            "empty" | "verifiedempty" | "verified_empty" => "verifiedEmpty".to_string(),
            "error" | "failed" => "failed".to_string(),
            "blocked" => "blocked".to_string(),
            _ => raw_state.to_string(),
        };
        let validated_at = vc
            .get("validatedAt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| updated_at.clone());
        let mut contract = serde_json::Map::new();
        contract.insert("sourceId".into(), json!(id));
        contract.insert("readerDescription".into(), json!(reader_description));
        contract.insert("schemaFields".into(), json!(schema_fields));
        contract.insert("redactedSample".into(), json!(redacted_sample));
        contract.insert("recordCount".into(), json!(record_count));
        contract.insert("maximumAgeMinutes".into(), json!(contract_max_age));
        contract.insert("validationState".into(), json!(validation_state));
        contract.insert("validatedAt".into(), json!(validated_at));
        if let Some(err_msg) = vc
            .get("errorMessage")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            contract.insert("errorMessage".into(), json!(err_msg));
        }
        if let Some(recipe) = vc.get("readRecipe").filter(|v| !v.is_null()) {
            contract.insert("readRecipe".into(), recipe.clone());
        }
        out.insert("validationContract".into(), Value::Object(contract));
    }

    Value::Object(out)
}

pub fn normalize_automation_record(raw: &Value) -> Value {
    let id = raw
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let name = raw
        .get("name")
        .or_else(|| raw.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Automation");
    let format = canonical_automation_format(raw.get("format").and_then(|v| v.as_str()));
    let url = if format == "agent" || format == "script" {
        ""
    } else {
        raw.get("url")
            .or_else(|| raw.get("path"))
            .or_else(|| raw.get("query"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    };
    let mut prompt = raw
        .get("userPrompt")
        .or_else(|| raw.get("prompt"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let (script_approved, script_cwd) = if format == "script" {
        let cwd_opt = raw
            .get("cwd")
            .or_else(|| raw.get("scriptCwd"))
            .and_then(|v| v.as_str());
        let cwd = cwd_opt.unwrap_or("");
        if let Some(script) = raw.get("script").and_then(|v| v.as_str()) {
            prompt = serde_json::to_string(&json!({
                "kind": "script_automation",
                "runtime": "bash",
                "script": script,
                "cwd": cwd
            }))
            .unwrap_or(prompt);
        }
        let approved = raw
            .get("scriptApproved")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let cwd_val = cwd_opt
            .map(|c| json!(c))
            .unwrap_or_else(|| raw.get("scriptCwd").cloned().unwrap_or(Value::Null));
        (json!(approved), cwd_val)
    } else {
        (Value::Null, Value::Null)
    };
    let frequency = raw
        .get("frequency")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("daily");
    let weekday = if frequency == "weekly" {
        raw.get("weekday").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let time = raw
        .get("time")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("09:00");
    let timezone = raw
        .get("timezone")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local");
    let enabled = raw.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let updated_at = raw
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let revision = raw
        .get("revision")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1);
    json!({
        "id": id,
        "name": name,
        "url": url,
        "format": format,
        "userPrompt": prompt,
        "revision": revision,
        "frequency": frequency,
        "weekday": weekday,
        "time": time,
        "timezone": timezone,
        "enabled": enabled,
        "updatedAt": updated_at,
        "scriptApproved": script_approved,
        "scriptCwd": script_cwd,
        "latestResult": raw.get("latestResult").cloned().unwrap_or(Value::Null),
        "executionSpec": raw.get("executionSpec").cloned().unwrap_or(Value::Null)
    })
}

pub fn build_dashboard_snapshot(suite: &ModulesSuite) -> Value {
    let raw_items: Vec<Value> = suite.list_records("automation").unwrap_or_default();
    let (success_count, failed_count, mut earliest_next_ms) =
        automation_stats_summary(&suite.store);
    let now = Utc::now();

    let tasks: Vec<Value> = raw_items
        .iter()
        .map(|item| {
            let norm = normalize_automation_record(item);
            let id = norm["id"].as_str().unwrap_or("");
            let enabled = norm["enabled"].as_bool().unwrap_or(true);
            let persisted_next = suite
                .store
                .get_module_record::<AutomationRunStats>(KIND_AUTOMATION_STATS, id)
                .ok()
                .flatten()
                .and_then(|st| st.next_scheduled_at_ms);
            let task_next_ms = if enabled {
                persisted_next.or_else(|| {
                    parse_automation_value(item, &suite.workspace_root)
                        .and_then(|rec| next_scheduled_at_ms_for_raw(&rec.schedule, now, Some(item)))
                })
            } else {
                None
            };
            if let Some(ms) = task_next_ms {
                earliest_next_ms = Some(match earliest_next_ms {
                    Some(cur) => cur.min(ms),
                    None => ms,
                });
            }
            json!({
                "sourceId": norm["id"],
                "name": norm["name"],
                "format": norm["format"],
                "enabled": enabled,
                "scheduleFrequency": norm["frequency"],
                "scheduledTimeISO": norm["time"],
                "scheduledWeekday": norm["weekday"],
                "nextScheduledAt": task_next_ms.map(ms_to_rfc3339),
                "latestResult": norm["latestResult"]
            })
        })
        .collect();

    let total = tasks.len();
    let next_scheduled_iso = earliest_next_ms.map(ms_to_rfc3339);
    json!({
        "tasks": tasks,
        "stats": {
            "totalTasks": total,
            "successCount": success_count,
            "failedCount": failed_count,
            "nextScheduledAt": next_scheduled_iso
        },
        "nextScheduledAt": next_scheduled_iso,
        "backend": "cli-rust",
        "localFirst": true
    })
}

/// Run a git command with a strict wall-clock timeout and bounded stdout capture.
/// Returns `Ok((stdout_text, truncated))` on exit 0, or `Err(error_message)` on spawn error,
/// timeout, or non-zero exit code.
fn run_git_bounded(
    root: &Path,
    args: &[&str],
    timeout: Duration,
    max_bytes: usize,
) -> Result<(String, bool), String> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn git {}: {e}", args.join(" ")))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let out_handle = std::thread::spawn(move || -> (Vec<u8>, bool) {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            let cap = (max_bytes as u64).saturating_add(1);
            let _ = pipe.take(cap).read_to_end(&mut buf);
        }
        let truncated = buf.len() > max_bytes;
        if truncated {
            buf.truncate(max_bytes);
        }
        (buf, truncated)
    });
    let err_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(16 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(format!(
                        "git {} timed out after {}s",
                        args.join(" "),
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} wait failed: {e}", args.join(" ")));
            }
        }
    };

    let (stdout_bytes, truncated) = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();

    if !status.success() {
        let err_text = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        let msg = if err_text.is_empty() {
            format!("git {} exited with status {}", args.join(" "), status)
        } else {
            err_text
        };
        return Err(msg);
    }

    Ok((
        String::from_utf8_lossy(&stdout_bytes).into_owned(),
        truncated,
    ))
}

pub(crate) fn workspace_is_git_repository(root: &Path) -> bool {
    root.join(".git").exists()
        || run_git_bounded(
            root,
            &["rev-parse", "--is-inside-work-tree"],
            Duration::from_secs(2),
            256,
        )
        .map(|(out, _)| out.trim() == "true")
        .unwrap_or(false)
}

pub fn build_workspace_review(host_id: &str, conversation_id: &str, root: &Path) -> Value {
    if !workspace_is_git_repository(root) {
        let mut files = Vec::new();
        let mut truncated = false;
        let mut dir_error: Option<String> = None;
        match std::fs::read_dir(root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    if files.len() >= MAX_REVIEW_FILES {
                        truncated = true;
                        break;
                    }
                    if let Ok(meta) = entry.metadata() {
                        let modified_ms = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or_else(now_ms);
                        files.push(json!({
                            "path": name,
                            "size": meta.len(),
                            "is_dir": meta.is_dir(),
                            "modified_at_ms": modified_ms
                        }));
                    }
                }
            }
            Err(e) => {
                dir_error = Some(format!("failed to read workspace directory: {e}"));
            }
        }
        return json!({
            "source_host_id": host_id,
            "conversation_id": conversation_id,
            "workspace_root": root.display().to_string(),
            "is_git_repository": false,
            "is_session_sandbox": false,
            "truncated": truncated,
            "error": dir_error,
            "files": files
        });
    }

    let status_res = run_git_bounded(
        root,
        &["status", "--porcelain=v1", "-uall"],
        GIT_REVIEW_TIMEOUT,
        MAX_REVIEW_DIFF_BYTES,
    );
    let (entries, status_truncated, status_error) = match status_res {
        Ok((status_out, bytes_trunc)) => {
            let mut entries = Vec::new();
            let mut files_trunc = bytes_trunc;
            for line in status_out.lines().filter(|l| l.len() >= 4) {
                if entries.len() >= MAX_REVIEW_FILES {
                    files_trunc = true;
                    break;
                }
                let bytes = line.as_bytes();
                entries.push(json!({
                    "path": line[3..].trim(),
                    "index_status": (bytes[0] as char).to_string(),
                    "worktree_status": (bytes[1] as char).to_string()
                }));
            }
            (entries, files_trunc, Value::Null)
        }
        Err(err) => (Vec::new(), false, Value::String(err)),
    };

    let (unstaged_obj, unstaged_trunc, unstaged_err) =
        match run_git_bounded(root, &["diff"], GIT_REVIEW_TIMEOUT, MAX_REVIEW_DIFF_BYTES) {
            Ok((text, trunc)) => (
                json!({ "text": text, "error": Value::Null, "truncated": trunc }),
                trunc,
                None,
            ),
            Err(err) => (
                json!({ "text": Value::Null, "error": err, "truncated": false }),
                false,
                Some(err),
            ),
        };

    let (staged_obj, staged_trunc, staged_err) = match run_git_bounded(
        root,
        &["diff", "--cached"],
        GIT_REVIEW_TIMEOUT,
        MAX_REVIEW_DIFF_BYTES,
    ) {
        Ok((text, trunc)) => (
            json!({ "text": text, "error": Value::Null, "truncated": trunc }),
            trunc,
            None,
        ),
        Err(err) => (
            json!({ "text": Value::Null, "error": err, "truncated": false }),
            false,
            Some(err),
        ),
    };

    let any_truncated = status_truncated || unstaged_trunc || staged_trunc;
    let top_error = if !status_error.is_null() {
        status_error.clone()
    } else if let Some(e) = staged_err.or(unstaged_err) {
        Value::String(e)
    } else {
        Value::Null
    };

    json!({
        "source_host_id": host_id,
        "conversation_id": conversation_id,
        "workspace_root": root.display().to_string(),
        "is_git_repository": true,
        "is_session_sandbox": false,
        "truncated": any_truncated,
        "error": top_error,
        "review": {
            "inventory": {
                "entries": entries,
                "truncated": any_truncated,
                "error": status_error
            },
            "staged": staged_obj,
            "unstaged": unstaged_obj
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        bind_store_vault_path, save_applied_config, ConnectionConfig, DefaultModelSelection,
        LlmSection, ModelEntry,
    };
    use nola_modules::scheduler::record_automation_run_stats;

    #[test]
    fn conversation_json_defaults_to_cautious_and_includes_knowledge() {
        let store = Store::open_in_memory().unwrap();
        let sess = Session {
            id: "conv-1".into(),
            title: "Test".into(),
            workspace_root: "/tmp".into(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        };
        store.upsert_session(&sess).unwrap();

        let proj = conversation_configuration_json(&store, &sess);
        assert_eq!(proj["permissionProfile"], "workspace_auto");
        assert!(proj["knowledge"].is_object());
        assert_eq!(proj["knowledge"]["keyPointsMarkdown"], "");
        assert_eq!(proj["knowledge"]["wikiMarkdown"], "");
        assert!(proj["knowledge"]["entries"].is_array());

        // Known profiles (`allow_all`, `cautious`) are preserved; removed/unknown normalize to workspace_auto
        store
            .set_kv(
                &session_meta_key("conv-1"),
                &json!({"permissionProfile": "allow_all"}),
            )
            .unwrap();
        let proj2 = conversation_configuration_json(&store, &sess);
        assert_eq!(proj2["permissionProfile"], "allow_all");

        store
            .set_kv(
                &session_meta_key("conv-1"),
                &json!({"permissionProfile": "cautious"}),
            )
            .unwrap();
        assert_eq!(
            conversation_configuration_json(&store, &sess)["permissionProfile"],
            "cautious"
        );

        for rejected in ["accept_edits", "unknown_legacy_mode"] {
            store
                .set_kv(
                    &session_meta_key("conv-1"),
                    &json!({"permissionProfile": rejected}),
                )
                .unwrap();
            let proj3 = conversation_configuration_json(&store, &sess);
            assert_eq!(proj3["permissionProfile"], "workspace_auto");
        }
    }

    #[test]
    fn model_profiles_redacts_api_keys_and_uses_honest_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        let cfg = AppliedConfig {
            llm: LlmSection {
                default_model: Some(DefaultModelSelection {
                    connection: "custom".into(),
                    model: "my-local-7b".into(),
                }),
                connections: vec![ConnectionConfig {
                    id: "custom".into(),
                    endpoint: "http://127.0.0.1:8080/v1".into(),
                    protocol: Some("chat_completions".into()),
                    provider: None,
                    api_key: Some("sk-never-leak-me".into()),
                    api_key_env: None,
                    models: vec![ModelEntry {
                        id: "my-local-7b".into(),
                        context_window: Some(32_768),
                        compact_threshold_tokens: None,
                        max_output_tokens: None,
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        capabilities: None,
                    }],
                }],
            },
            ..Default::default()
        };
        save_applied_config(&store, &cfg).unwrap();

        let resp = build_model_profiles_response(&store);
        let raw = serde_json::to_string(&resp).unwrap();
        assert!(!raw.contains("sk-never-leak-me"));
        assert_eq!(resp["llm"]["connections"][0]["hasApiKey"], true);
        assert_eq!(
            resp["profiles"][0]["executionCapabilities"]["imageInput"],
            true
        );
        assert_eq!(
            resp["profiles"][0]["executionCapabilities"]["reasoning"],
            false
        );
    }

    #[test]
    fn dashboard_snapshot_uses_real_automation_stats() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        save_applied_config(&store, &AppliedConfig::default()).unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
        suite
            .upsert_record(
                "automation",
                "a1",
                &json!({"id": "a1", "name": "Digest", "frequency": "daily", "time": "09:00", "enabled": true}),
            )
            .unwrap();
        record_automation_run_stats(&store, "a1", "0 9 * * *", Utc::now(), true, None).unwrap();
        record_automation_run_stats(&store, "a1", "0 9 * * *", Utc::now(), false, Some("err"))
            .unwrap();

        let snap = build_dashboard_snapshot(&suite);
        assert_eq!(snap["stats"]["successCount"], 1);
        assert_eq!(snap["stats"]["failedCount"], 1);
        assert!(snap["stats"]["nextScheduledAt"].is_string());
        assert!(snap["tasks"][0]["nextScheduledAt"].is_string());
    }

    #[test]
    fn agent_settings_snapshot_includes_host_identity_and_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        save_applied_config(&store, &AppliedConfig::default()).unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
        store
            .upsert_mcp_server(&nola_types::McpServerConfig {
                id: "srv-1".into(),
                name: "Local MCP".into(),
                transport: nola_types::McpTransport::StreamableHttp,
                enabled: true,
                command: None,
                args: vec![],
                env: Default::default(),
                url: Some("http://127.0.0.1:9000/mcp".into()),
                headers: Default::default(),
                oauth_client_id: None,
                oauth_scopes: vec![],
            })
            .unwrap();

        let snap = build_agent_settings_snapshot(&store, &suite);
        let hid = snap["host_identity"]["id"].as_str().unwrap();
        assert!((16..=128).contains(&hid.len()));
        assert_eq!(snap["host_identity"]["permission_protocol_version"], 1);
        assert_eq!(snap["uploaded_skills"], snap["skills"]);
        assert_eq!(snap["uploaded_documents"], json!([]));
        assert_eq!(
            snap["messaging"]["management_path"],
            "/settings?section=messaging"
        );
        assert_eq!(snap["computer_use"]["available"], false);
        assert_eq!(snap["computer_use"]["feature_enabled"], false);
        assert_eq!(snap["computer_use"]["token_configured"], false);
        assert_eq!(snap["computer_use"]["connected"], false);
        assert_eq!(snap["native_browser"]["available"], true);
        assert_eq!(snap["native_browser"]["feature_enabled"], true);
        assert!(snap["native_browser"]["token_configured"].is_boolean());
        assert_eq!(snap["native_browser"]["connected"], false);
        assert_eq!(snap["default_chat_model_revision"], 1);
        assert!(snap["model_profiles"].is_array());
        assert!(snap["default_chat_model_resolution"].is_object());
        assert_eq!(
            snap["default_chat_model_resolution"]["kind"],
            "no_automatic_candidate"
        );
        assert_eq!(snap["default_chat_model_resolution"]["origin"], "default");
        let codex = snap["execution_backends"].as_array().unwrap().iter().find(|b| b["id"] == "codex").unwrap();
        assert_eq!(codex["available"], crate::execution_backends::inventory(false).iter().find(|b| b["id"] == "codex").unwrap()["available"]);
        assert_eq!(snap["execution_backends"][0]["id"], "nola");
        assert_eq!(snap["execution_backends"][0]["availability"], "available");
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["streams_text"],
            true
        );
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["streams_reasoning"],
            true
        );
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["streams_tools"],
            true
        );
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["supports_resume"],
            true
        );
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["supports_cancel"],
            true
        );
        assert_eq!(
            snap["execution_backends"][0]["capabilities"]["supports_permission_bridge"],
            true
        );
        assert_eq!(
            snap["mcp_servers"][0]["endpoint"],
            "http://127.0.0.1:9000/mcp"
        );
        assert_eq!(snap["mcp_servers"][0]["url"], "http://127.0.0.1:9000/mcp");
        let epoch = snap["source_store_epoch"].as_str().unwrap();
        assert!(!epoch.is_empty());
        assert_eq!(snap["host_identity"]["source_store_epoch"], epoch);
        assert_eq!(ensure_source_store_epoch(&store), epoch);
        assert_eq!(snap["messaging"]["worker"]["execution_backend"], "nola");
    }

    #[test]
    fn memory_meta_and_conversation_message_count_and_profile_aliases_persist() {
        let store = Store::open_in_memory().unwrap();
        let sess = Session {
            id: "conv-cnt".into(),
            title: "Count Test".into(),
            workspace_root: "/tmp".into(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        };
        store.upsert_session(&sess).unwrap();
        store
            .append_event("conv-cnt", "chat_user", json!({"content": "hi"}), 100)
            .unwrap();
        store
            .append_event(
                "conv-cnt",
                "chat_assistant",
                json!({"content": "hello"}),
                100,
            )
            .unwrap();
        let proj = session_to_conversation_json(&store, &sess);
        assert_eq!(proj["message_count"], 2);

        let mem = MemoryItem {
            id: "mem-meta-1".into(),
            namespace: "global:preference".into(),
            title: "Editor".into(),
            content: "Prefers neovim".into(),
            tags: vec!["dev".into()],
            created_at_ms: 1000,
            updated_at_ms: 2000,
        };
        store
            .set_kv(
                &memory_meta_key("mem-meta-1"),
                &json!({
                    "supersedes": ["mem-old-0", "mem-meta-1"],
                    "confidence": 0.9,
                    "importance": 0.85,
                    "sensitivity": "private",
                    "expires_at": "2027-01-01T00:00:00Z",
                    "source": "user"
                }),
            )
            .unwrap();
        let rec = memory_item_to_record_with_store(&store, &mem);
        assert_eq!(rec["supersedes"], json!(["mem-old-0"]));
        assert_eq!(rec["confidence"], 0.9);
        assert_eq!(rec["importance"], 0.85);
        assert_eq!(rec["sensitivity"], "private");
        assert_eq!(rec["expires_at"], "2027-01-01T00:00:00Z");

        // Ensure model profile response includes snake_case aliases alongside camelCase
        let dir = tempfile::tempdir().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        save_applied_config(
            &store,
            &AppliedConfig {
                llm: LlmSection {
                    default_model: Some(DefaultModelSelection {
                        connection: "ep".into(),
                        model: "gpt-4o".into(),
                    }),
                    connections: vec![ConnectionConfig {
                        id: "ep".into(),
                        endpoint: "http://127.0.0.1:8080/v1".into(),
                        protocol: Some("chat_completions".into()),
                        provider: None,
                        api_key: None,
                        api_key_env: None,
                        models: vec![ModelEntry {
                            id: "gpt-4o".into(),
                            context_window: Some(128_000),
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        }],
                    }],
                },
                ..Default::default()
            },
        )
        .unwrap();
        let profs = build_model_profiles_response(&store);
        assert_eq!(profs["profiles"][0]["profile_id"], "ep:gpt-4o");
        assert_eq!(profs["profiles"][0]["display_name"], "gpt-4o");
        assert_eq!(profs["profiles"][0]["model_name"], "gpt-4o");
    }

    #[test]
    fn memory_item_to_record_includes_provenance_and_script_automation_normalizes() {
        let mem = MemoryItem {
            id: "m1".into(),
            namespace: "global:fact".into(),
            title: "Pref".into(),
            content: "Likes Rust".into(),
            tags: vec!["rust".into()],
            created_at_ms: 1000,
            updated_at_ms: 2000,
        };
        let rec = memory_item_to_record(&mem);
        assert_eq!(rec["provenance"]["kind"], "user");
        assert_eq!(rec["provenance"]["source"], "user");
        assert_eq!(rec["provenance"]["observed_at"], rec["updated_at"]);

        let norm = normalize_automation_record(&json!({
            "id": "auto-1",
            "name": "Backup",
            "format": "script",
            "script": "echo hi",
            "cwd": "/tmp"
        }));
        let decoded: Value = serde_json::from_str(norm["userPrompt"].as_str().unwrap()).unwrap();
        assert_eq!(decoded["kind"], "script_automation");
        assert_eq!(decoded["runtime"], "bash");
        assert_eq!(decoded["script"], "echo hi");
        assert_eq!(decoded["cwd"], "/tmp");
        assert_eq!(norm["scriptCwd"], "/tmp");
        assert_eq!(norm["scriptApproved"], false);
    }

    #[test]
    fn data_source_normalization_passes_strict_frontend_contract() {
        // Legacy/partial record missing accessPolicy, using title/path, and broken contract fields
        let norm = normalize_data_source_record(&json!({
            "id": "ds-1",
            "title": "Project Notes",
            "kind": "local_file",
            "path": "/tmp/notes.md",
            "validationContract": {
                "sourceId": "wrong-id",
                "recordCount": -5,
                "maximumAgeMinutes": 0,
                "schemaFields": ["content", 123],
                "validationState": "ok",
                "errorMessage": null
            }
        }));
        for key in ["id", "name", "kind", "location", "accessPolicy"] {
            assert!(
                norm.get(key).and_then(|v| v.as_str()).is_some(),
                "missing required string field {key}: {norm}"
            );
        }
        assert_eq!(norm["id"], "ds-1");
        assert_eq!(norm["name"], "Project Notes");
        assert_eq!(norm["kind"], "localFile");
        assert_eq!(norm["location"], "/tmp/notes.md");
        assert_eq!(norm["accessPolicy"], "conversationOptIn");

        let vc = norm["validationContract"].as_object().unwrap();
        assert_eq!(vc["sourceId"], "ds-1");
        assert!(vc["readerDescription"].is_string());
        assert!(vc["redactedSample"].is_string());
        assert_eq!(vc["validationState"], "verified");
        assert!(vc["validatedAt"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(vc["schemaFields"], json!(["content"]));
        assert_eq!(vc["recordCount"], 0);
        assert_eq!(vc["maximumAgeMinutes"], 1);
        assert!(vc.get("errorMessage").is_none());

        // Minimal newly created record without validationContract
        let minimal = normalize_data_source_record(&json!({
            "name": "API Feed",
            "kind": "http",
            "location": "https://example.com/feed.json"
        }));
        assert!(minimal["id"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(minimal["name"], "API Feed");
        assert_eq!(minimal["kind"], "http");
        assert_eq!(minimal["location"], "https://example.com/feed.json");
        assert_eq!(minimal["accessPolicy"], "conversationOptIn");
        assert!(minimal.get("validationContract").is_none());
    }

    #[test]
    fn builtin_skills_have_builtin_source_and_non_custom_category() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        save_applied_config(&store, &AppliedConfig::default()).unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

        // Fresh discovery
        let snap = build_agent_settings_snapshot(&store, &suite);
        let skills = snap["skills"].as_array().unwrap();
        for name in ["code-review", "debugging", "tdd"] {
            let sk = skills
                .iter()
                .find(|s| s["name"] == name)
                .unwrap_or_else(|| panic!("expected built-in skill {name}"));
            assert_eq!(sk["built_in"], true);
            assert_eq!(sk["source"], "built_in");
            assert_eq!(sk["category_id"], "workspace");
            assert!(sk["default_content"]
                .as_str()
                .is_some_and(|s| !s.is_empty()));
        }

        // Legacy persisted agent_settings with source="discovered" upgrades cleanly
        store
            .set_kv(
                "agent_settings",
                &json!({
                    "skills": [
                        {"id": "code-review", "name": "code-review", "source": "discovered", "enabled": true},
                        {"id": "my-custom", "name": "my-custom", "source": "custom", "enabled": true}
                    ]
                }),
            )
            .unwrap();
        let upgraded = build_agent_settings_snapshot(&store, &suite);
        let upgraded_skills = upgraded["skills"].as_array().unwrap();
        let cr = upgraded_skills
            .iter()
            .find(|s| s["name"] == "code-review")
            .unwrap();
        assert_eq!(cr["built_in"], true);
        assert_eq!(cr["source"], "built_in");
        assert_eq!(cr["category_id"], "workspace");
        assert!(cr["default_content"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        let custom = upgraded_skills
            .iter()
            .find(|s| s["name"] == "my-custom")
            .unwrap();
        assert_eq!(custom["built_in"], false);
        assert_eq!(custom["category_id"], "custom");
    }

    #[test]
    fn prompt_automation_normalizes_to_canonical_agent_format_and_multistep_messages_reconstruct() {
        let prompt_auto = normalize_automation_record(&json!({
            "id": "auto-prompt-1",
            "name": "Daily Briefing",
            "format": "prompt",
            "userPrompt": "Summarize open PRs",
            "frequency": "daily",
            "time": "08:30"
        }));
        assert_eq!(prompt_auto["format"], "agent");
        assert_eq!(prompt_auto["url"], "");
        assert_eq!(prompt_auto["userPrompt"], "Summarize open PRs");

        // Multi-step turn_completed + chat_assistant deduplicates in-place without losing Markdown
        let store = Store::open_in_memory().unwrap();
        store
            .append_event(
                "conv-multi",
                "chat_user",
                json!({"content": "show table","expertMentions":[{"id":"exp-1","name":"Architect"}]}),
                100,
            )
            .unwrap();
        store
            .append_event(
                "conv-multi",
                "turn_completed",
                json!({"final_text": "| a | b |\n|---|---|\n| 1 | 2 |\n\nRendered UI."}),
                100,
            )
            .unwrap();
        store
            .append_event(
                "conv-multi",
                "chat_assistant",
                json!({
                    "content": "| a | b |\n|---|---|\n| 1 | 2 |\n\nRendered UI.",
                    "reasoning": "checked metrics",
                    "toolCalls": [{"callId": "c1", "name": "render_ui_surface", "ok": true, "summary": "rendered"}],
                    "uiSurfaces": [],
                    "roomId": "room-1",
                    "expertReplies": [{"expert_id": "exp-1", "expert_name": "Architect", "content": "Looks good"}]
                }),
                100,
            )
            .unwrap();
        for _ in 0..2000 {
            store
                .append_event("conv-multi", "step", json!({}), 3000)
                .unwrap();
        }
        store
            .append_event(
                "conv-multi",
                "chat_user",
                json!({"content": "latest"}),
                3000,
            )
            .unwrap();
        store.append_event("conv-multi", "assistant_message", json!({
            "status": "failed", "error": "Unsupported parameter", "error_code": "invalid_input",
            "content": "", "message_id": "failed-answer"
        }), 3000).unwrap();
        let (msgs, _) = reconstruct_v2_messages(&store, "conv-multi");
        assert_eq!(msgs[0]["expertMentions"][0], json!({"id":"exp-1","name":"Architect"}));
        assert!(msgs[2].get("expertMentions").is_none());
        assert_eq!(msgs[2]["content"], "latest");
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[3]["id"], "failed-answer");
        assert_eq!(msgs[3]["error"], "Unsupported parameter");
        assert_eq!(msgs[3]["status"], "failed");
        assert_eq!(msgs[3]["error_code"], "invalid_input");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(
            msgs[1]["content"],
            "| a | b |\n|---|---|\n| 1 | 2 |\n\nRendered UI."
        );
        assert_eq!(msgs[1]["reasoning"], "checked metrics");
        assert_eq!(msgs[1]["toolCalls"][0]["name"], "render_ui_surface");
        assert_eq!(msgs[1]["roomId"], "room-1");
        assert_eq!(msgs[1]["expertReplies"][0]["expert_name"], "Architect");
    }

    #[test]
    fn model_profiles_merges_config_and_module_records_when_kv_nonempty_and_syncs_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();

        // Populate legacy cached `web_model_profiles` with one profile
        store
            .set_kv(
                "web_model_profiles",
                &json!([{
                    "id": "legacy:gpt-4o",
                    "modelName": "gpt-4o",
                    "displayName": "Legacy GPT-4o",
                    "enabled": true,
                    "selected": true,
                    "endpoint": { "id": "legacy", "name": "Legacy", "baseURL": "https://legacy.invalid/v1", "wireProtocol": "chat_completions", "enabled": true, "order": 0 }
                }]),
            )
            .unwrap();

        // Also save a config connection + a managed module record
        let cfg = AppliedConfig {
            llm: crate::config::LlmSection {
                default_model: Some(crate::config::DefaultModelSelection {
                    connection: "imported-conn".into(),
                    model: "claude-sonnet-4".into(),
                }),
                connections: vec![
                    crate::config::ConnectionConfig {
                        id: "legacy".into(),
                        endpoint: "https://legacy.invalid/v1".into(),
                        protocol: Some("openai_chat".into()),
                        provider: None,
                        api_key: None,
                        api_key_env: None,
                        models: vec![crate::config::ModelEntry {
                            id: "gpt-4o".into(),
                            context_window: None,
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        }],
                    },
                    crate::config::ConnectionConfig {
                        id: "imported-conn".into(),
                        endpoint: "https://api.anthropic.com".into(),
                        protocol: Some("anthropic".into()),
                        provider: Some("open_code".into()),
                        api_key: None,
                        api_key_env: None,
                        models: vec![crate::config::ModelEntry {
                            id: "claude-sonnet-4".into(),
                            context_window: Some(200_000),
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        }],
                    },
                ],
            },
            ..Default::default()
        };
        save_applied_config(&store, &cfg).unwrap();
        store
            .put_module_record(
                "model_connection",
                "record-only",
                &json!({
                    "id": "record-only",
                    "display_name": "Record Only",
                    "base_url": "https://rec.invalid/v1",
                    "protocol": "gemini",
                    "source": "import",
                    "catalog": {
                        "models": [{"model_id": "gemini-2.5-pro", "protocol": "gemini"}]
                    }
                }),
            )
            .unwrap();

        let resp = build_model_profiles_response(&store);
        let profiles = resp["profiles"].as_array().unwrap();
        assert_eq!(profiles.len(), 3);
        let legacy = profiles
            .iter()
            .find(|p| p["modelName"] == "gpt-4o")
            .unwrap();
        assert_eq!(legacy["displayName"], "Legacy GPT-4o");
        assert_eq!(legacy["selected"], false);
        let imported = profiles
            .iter()
            .find(|p| p["modelName"] == "claude-sonnet-4")
            .unwrap();
        assert_eq!(imported["selected"], true);
        assert_eq!(imported["connectionId"], "imported-conn");
        assert!(profiles.iter().any(|p| p["modelName"] == "gemini-2.5-pro"));

        // sync_web_model_profiles_cache persists the merged set into KV
        sync_web_model_profiles_cache(&store);
        let cached = store.get_kv("web_model_profiles").unwrap().unwrap();
        assert_eq!(cached.as_array().unwrap().len(), 3);
    }

    #[test]
    fn mcp_servers_sync_keeps_agent_settings_and_store_consistent() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        save_applied_config(&store, &AppliedConfig::default()).unwrap();
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

        // Pre-seed stale empty mcp_servers in agent_settings KV
        store
            .set_kv("agent_settings", &json!({ "mcp_servers": [] }))
            .unwrap();

        // Add MCP server to store -> immediately visible in build_agent_settings_snapshot
        store
            .upsert_mcp_server(&nola_types::McpServerConfig {
                id: "mcp-1".into(),
                name: "Docs MCP".into(),
                transport: nola_types::McpTransport::StreamableHttp,
                command: None,
                args: vec![],
                env: Default::default(),
                url: Some("https://docs.example.com/mcp".into()),
                headers: Default::default(),
                enabled: true,
                oauth_client_id: None,
                oauth_scopes: vec![],
            })
            .unwrap();
        sync_agent_settings_mcp_servers(&store);
        let snap = build_agent_settings_snapshot(&store, &suite);
        let srvs = snap["mcp_servers"].as_array().unwrap();
        assert_eq!(srvs.len(), 1);
        assert_eq!(srvs[0]["server_id"], "mcp-1");
        assert_eq!(srvs[0]["endpoint"], "https://docs.example.com/mcp");

        // Delete MCP server + sync -> immediately removed from agent_settings snapshot
        store.delete_mcp_server("mcp-1").unwrap();
        sync_agent_settings_mcp_servers(&store);
        let snap2 = build_agent_settings_snapshot(&store, &suite);
        assert!(snap2["mcp_servers"].as_array().unwrap().is_empty());
    }

    #[test]
    fn reconstruct_v2_messages_preserves_turn_failed_standalone_and_partial() {
        let store = Store::open_in_memory().unwrap();
        let sid = "conv-failed-reload";
        store
            .upsert_session(&nola_types::Session {
                id: sid.into(),
                title: "Failed Turn Test".into(),
                workspace_root: "/tmp".into(),
                model_connection: None,
                model_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        // Turn 1: immediate failure (no partial assistant output)
        store
            .append_event(sid, "chat_user", json!({"content": "Hello"}), 100)
            .unwrap();
        store
            .append_event(
                sid,
                "turn_failed",
                json!({"type": "turn_failed", "error": "Rate limit exceeded", "message": "Rate limit exceeded"}),
                100,
            )
            .unwrap();

        // Turn 2: partial output followed by turn_failed (must NOT duplicate)
        store
            .append_event(sid, "chat_user", json!({"content": "Try again"}), 100)
            .unwrap();
        store
            .append_event(
                sid,
                "chat_assistant",
                json!({
                    "content": "Partial reply...",
                    "reasoning": "",
                    "toolCalls": [],
                    "uiSurfaces": [],
                    "partial": true,
                    "status": "failed",
                    "error": "Stream dropped"
                }),
                100,
            )
            .unwrap();
        store
            .append_event(
                sid,
                "turn_failed",
                json!({"type": "turn_failed", "error": "Stream dropped"}),
                100,
            )
            .unwrap();

        let (msgs, _) = reconstruct_v2_messages(&store, sid);
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["status"], "failed");
        assert_eq!(msgs[1]["error"], "Rate limit exceeded");
        assert_eq!(msgs[1]["content"], "Rate limit exceeded");
        assert_eq!(msgs[2]["role"], "user");
        assert_eq!(msgs[3]["role"], "assistant");
        assert_eq!(msgs[3]["status"], "failed");
        assert_eq!(msgs[3]["content"], "Partial reply...");
        assert_eq!(msgs[3]["error"], "Stream dropped");

        for (kind, payload) in [
            ("chat_user", json!({"content":"Resume"})),
            ("tool_started", json!({"call_id":"first","name":"read_file","arguments":{"path":"ledger"}})),
            ("tool_started", json!({"call_id":"second","name":"read_file","arguments":{"path":"missing"}})),
            ("tool_finished", json!({"call_id":"second","name":"read_file","is_error":true,"summary":"missing"})),
            ("tool_finished", json!({"call_id":"first","name":"read_file","is_error":false,"summary":"found"})),
            ("turn_completed", json!({"stop_reason":"no_progress","final_text":"partial"})),
            ("chat_assistant", json!({"content":"partial","toolCalls":[]})),
            ("chat_user", json!({"content":"Cancel"})),
            ("chat_assistant", json!({"status":"cancelled","content":""})),
        ] {
            store.append_event(sid, kind, payload, 100).unwrap();
        }
        let (msgs, _) = reconstruct_v2_messages(&store, sid);
        assert_eq!(msgs.len(), 8);
        assert_eq!(msgs[5]["status"], "incomplete");
        assert_eq!(msgs[5]["stop_reason"], "no_progress");
        let tools = msgs[5]["toolCalls"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["arguments"]["path"], "ledger");
        assert_eq!(tools[0]["status"], "completed");
        assert_eq!(tools[1]["callId"], "second");
        assert_eq!(tools[1]["ok"], false);
        assert_eq!(msgs[7]["toolCalls"], json!([]));
        assert_eq!(msgs[7]["status"], "cancelled");

        // A persisted worker predating assignment events must remain readable under its parent.
        let child = "sub_task_legacy";
        let mut session = store.get_session(sid).unwrap().unwrap();
        session.id = child.into();
        session.updated_at_ms += 10;
        store.upsert_session(&session).unwrap();
        store.put_module_record("durable_task", "task_legacy", &json!({
            "task_id":"task_legacy", "session_id":child, "parent_session_id":sid,
            "status":"failed", "output":"", "error":"Worker timeout", "ended_at_ms":11
        })).unwrap();
        store.set_kv(&format!("session_state:{child}"), &json!({
            "history":[{"role":"user","content":"Verify the ledger"}]
        })).unwrap();
        assert_eq!(store.list_root_sessions(1).unwrap()[0].id, sid);
        assert_eq!(store.list_sessions(1).unwrap()[0].id, child);
        let (history, _) = reconstruct_v2_messages(&store, child);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["content"], "Verify the ledger");
        assert_eq!(history[0]["role"], "user");
        assert_eq!(history[1]["status"], "failed");
        assert_eq!(history[1]["error"], "Worker timeout");
    }

    #[test]
    fn reconstruct_v2_messages_hydrates_embedded_ui_surfaces_from_live_store() {
        let store = Store::open_in_memory().unwrap();
        let conv_id = "conv-ui-hydrate";
        let owner = nola_modules::a2ui::UiSurfaceOwner {
            authority_id: ensure_source_store_epoch(&store),
            conversation_id: conv_id.into(),
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: "run-1".into(),
            message_id: "msg-1".into(),
            part_id: "part-prefs".into(),
        };
        let (root, nodes) = nola_modules::a2ui::build_nodes_from_spec(&json!({
            "root_id": "inp",
            "components": [
                { "id": "inp", "component": "TextField", "label": "Name", "bind": "/name" }
            ]
        }))
        .unwrap();
        let rev1 = nola_modules::a2ui::upsert_ui_surface(
            &store,
            owner.clone(),
            "prefs",
            "Prefs",
            root.clone(),
            nodes.clone(),
            json!({ "name": "Alice" }),
        )
        .unwrap();
        assert_eq!(rev1.revision, 1);

        // Persist chat_assistant with the initial rev 1 snapshot
        store
            .append_event(
                conv_id,
                "chat_assistant",
                json!({
                    "id": "msg-1",
                    "content": "Here is your form.",
                    "uiSurfaces": [rev1]
                }),
                100,
            )
            .unwrap();

        // User edits surface -> live store advances to rev 2
        let committed = nola_modules::a2ui::commit_ui_interaction(
            &store,
            &nola_modules::a2ui::UiInteraction {
                identity: rev1.identity.clone(),
                expected_surface_revision: 1,
                edits: vec![nola_modules::a2ui::UiEdit::Set {
                    instance_id: "inp".into(),
                    binding: "value".into(),
                    value: json!("Bob"),
                }],
                action: None,
            },
        )
        .unwrap();
        assert_eq!(committed.snapshot.revision, 2);

        // Reload must hydrate to live rev 2
        let (msgs, _) = reconstruct_v2_messages(&store, conv_id);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["uiSurfaces"][0]["revision"], json!(2));
        assert_eq!(
            msgs[0]["uiSurfaces"][0]["nodes"]["inp"]["props"]["value"],
            json!("Bob")
        );

        // Delete surface -> live store advances to rev 3 (phase = "deleted", same generation 1)
        let _ = nola_modules::a2ui::delete_ui_surface(&store, conv_id, "prefs").unwrap();
        let (msgs_del, _) = reconstruct_v2_messages(&store, conv_id);
        assert_eq!(msgs_del[0]["uiSurfaces"][0]["phase"], json!("deleted"));

        // Recreate surface -> generation 2; historical gen-1 message must NOT be overwritten by gen 2
        let rev1_gen2 = nola_modules::a2ui::upsert_ui_surface(
            &store,
            owner,
            "prefs",
            "Prefs Gen 2",
            root,
            nodes,
            json!({ "name": "Charlie" }),
        )
        .unwrap();
        assert_eq!(rev1_gen2.identity.generation, 2);
        let (msgs_gen2, _) = reconstruct_v2_messages(&store, conv_id);
        assert_eq!(
            msgs_gen2[0]["uiSurfaces"][0]["identity"]["generation"],
            json!(1)
        );
    }

    #[test]
    fn host_workspace_shared_roots_and_sensitive_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        let sandbox = tmp.path().join("Workspaces/Default");
        let shared = tmp.path().join("Projects");
        let child_repo = shared.join("alpha");
        let outside = tmp.path().join("OutsideSecret");
        let sensitive_ssh = shared.join(".ssh");
        std::fs::create_dir_all(&sandbox).unwrap();
        std::fs::create_dir_all(&child_repo).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&sensitive_ssh).unwrap();

        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), sandbox.clone(), Some(tmp.path().to_path_buf()));

        // Default is sandbox workspace when unconfigured.
        let default_ws = host_effective_default_workspace(&store, &suite);
        assert_eq!(default_ws, std::fs::canonicalize(&sandbox).unwrap());
        assert!(is_scratch_workspace_path(&default_ws));

        // Configure shared_root_dirs = [shared] and keep default sandbox.
        store
            .set_kv("agent_settings", &json!({ "shared_root_dirs": [shared.display().to_string()] }))
            .unwrap();

        // Inside shared root -> allowed.
        let ok = validate_host_workspace_directory(&store, &suite, &child_repo.display().to_string())
            .expect("child inside shared root should be allowed");
        assert_eq!(ok, std::fs::canonicalize(&child_repo).unwrap());

        // Outside shared root -> rejected with workspace_outside_shared_roots.
        let err_out = validate_host_workspace_directory(&store, &suite, &outside.display().to_string())
            .unwrap_err();
        assert_eq!(err_out.0, "workspace_outside_shared_roots");

        // Sensitive dir even inside shared root -> rejected with sensitive_workspace_path.
        let err_sens = validate_host_workspace_directory(&store, &suite, &sensitive_ssh.display().to_string())
            .unwrap_err();
        assert_eq!(err_sens.0, "sensitive_workspace_path");

        // Directory listing at root returns shared roots; inside shared returns only non-hidden non-sensitive dirs.
        let root_listing = list_host_workspace_directories(&store, &suite, None).unwrap();
        assert_eq!(root_listing["is_scratch_workspace"], json!(true));
        let sub_listing =
            list_host_workspace_directories(&store, &suite, Some(&shared.display().to_string()))
                .unwrap();
        let names: Vec<&str> = sub_listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["name"].as_str())
            .collect();
        assert_eq!(names, vec!["alpha"]);
        assert_eq!(sub_listing["parent"], Value::Null);

        // Configuring custom default_workspace_dir updates default away from scratch sandbox.
        store
            .set_kv(
                "agent_settings",
                &json!({
                    "shared_root_dirs": [shared.display().to_string()],
                    "default_workspace_dir": child_repo.display().to_string()
                }),
            )
            .unwrap();
        let custom_default = host_effective_default_workspace(&store, &suite);
        assert_eq!(custom_default, std::fs::canonicalize(&child_repo).unwrap());
        assert!(!is_scratch_workspace_path(&custom_default));
    }

    #[test]
    fn batch1_global_permission_profile_fallback_and_store_user_rules_apply() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sess = Session {
            id: "conv-global-fallback".into(),
            title: "Test".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_session(&sess).unwrap();

        // Global agent_settings.permission_profile = "allow_all" is honored when conv_meta has none.
        store
            .set_kv(
                "agent_settings",
                &json!({
                    "permission_profile": "allow_all",
                    "bash_prefixes": ["cargo test", "rm -rf /"]
                }),
            )
            .unwrap();
        let conv = session_to_conversation_json(&store, &sess);
        assert_eq!(conv["permissionProfile"], "allow_all");

        // Explicit conv_meta overrides global default; invalid explicit falls back to cautious.
        store
            .set_kv(
                &session_meta_key(&sess.id),
                &json!({"permissionProfile": "cautious"}),
            )
            .unwrap();
        assert_eq!(
            session_to_conversation_json(&store, &sess)["permissionProfile"],
            "cautious"
        );
        store
            .set_kv(
                &session_meta_key(&sess.id),
                &json!({"permissionProfile": "legacy_invalid"}),
            )
            .unwrap();
        assert_eq!(
            session_to_conversation_json(&store, &sess)["permissionProfile"],
            "workspace_auto"
        );

        // apply_store_user_permission_rules hydrates bash_prefixes (safely) + KV permission_rules.
        store
            .set_kv(
                "permission_rules",
                &json!({
                    "rules": [
                        {"tool_pattern": "web_fetch", "action": "deny"},
                        {"tool": "edit_file", "decision": "allow", "resource_pattern": "*.rs"},
                        {"tool": "bash", "action": "allow", "enabled": false}
                    ]
                }),
            )
            .unwrap();
        let mut policy = nola_engine::EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        };
        apply_store_user_permission_rules(&store, &mut policy);
        let reg = nola_tools::ToolRegistry::with_builtin_tools();
        let bash_spec = reg.get("bash").unwrap().spec();
        let fetch_spec = reg.get("web_fetch").unwrap().spec();
        assert_eq!(
            policy
                .evaluate(&bash_spec, &json!({"command": "cargo test --lib"}), dir.path())
                .action,
            nola_types::PermissionAction::Allow
        );
        assert_eq!(
            policy
                .evaluate(&bash_spec, &json!({"command": "cargo test && id"}), dir.path())
                .action,
            nola_types::PermissionAction::Ask
        );
        assert_eq!(
            policy
                .evaluate(&bash_spec, &json!({"command": "rm -rf /"}), dir.path())
                .action,
            nola_types::PermissionAction::Ask
        );
        assert_eq!(
            policy
                .evaluate(&fetch_spec, &json!({"url": "https://example.com"}), dir.path())
                .action,
            nola_types::PermissionAction::Deny
        );
    }

    #[test]
    fn allow_always_persists_bash_prefix_rule_and_auto_allows_in_new_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        let store = Store::open_in_memory().unwrap();
        let reg = nola_tools::ToolRegistry::with_builtin_tools();
        let bash_spec = reg.get("bash").unwrap().spec();

        // 1. Persist `allow_always` for `cargo test -p nola-types` -> stores `bash_prefix:cargo test`.
        persist_always_allow_rule(
            &store,
            ws,
            "bash",
            &json!({"command": "cargo test -p nola-types --lib"}),
        );
        let stored_rules = store.get_kv("permission_rules").unwrap().unwrap();
        let arr = stored_rules.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["tool_pattern"], "bash");
        assert_eq!(arr[0]["resource_pattern"], "bash_prefix:cargo test");
        assert_eq!(arr[0]["action"], "allow");

        // Deduplicates repeated calls for same prefix
        persist_always_allow_rule(
            &store,
            ws,
            "bash",
            &json!({"command": "cargo test -p nola-engine"}),
        );
        assert_eq!(
            store
                .get_kv("permission_rules")
                .unwrap()
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // 2. Refuses to persist dangerous commands, sensitive paths, or protected meta-paths!
        persist_always_allow_rule(&store, ws, "bash", &json!({"command": "rm -rf target"}));
        persist_always_allow_rule(&store, ws, "bash", &json!({"command": "cat .env"}));
        persist_always_allow_rule(
            &store,
            ws,
            "write_file",
            &json!({"path": ".git/hooks/pre-commit"}),
        );
        assert_eq!(
            store
                .get_kv("permission_rules")
                .unwrap()
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1,
            "dangerous/sensitive/protected-meta targets must never be persisted by allow_always"
        );

        // 3. A brand-new conversation (even in strict Cautious mode!) auto-allows future commands
        //    matching the persisted prefix, while still asking on chained or different commands!
        let mut new_conv_policy = nola_engine::EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        };
        apply_store_user_permission_rules(&store, &mut new_conv_policy);
        assert_eq!(
            new_conv_policy
                .evaluate(&bash_spec, &json!({"command": "cargo test --workspace"}), ws)
                .action,
            nola_types::PermissionAction::Allow
        );
        assert_eq!(
            new_conv_policy
                .evaluate(&bash_spec, &json!({"command": "cargo test && id"}), ws)
                .action,
            nola_types::PermissionAction::Ask
        );
        assert_eq!(
            new_conv_policy
                .evaluate(&bash_spec, &json!({"command": "cargo publish"}), ws)
                .action,
            nola_types::PermissionAction::Ask
        );
    }
}
