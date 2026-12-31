// SPDX-License-Identifier: AGPL-3.0-only
//! Phase 2: One-Task-Per-Worktree & Multi-Target Fanout Orchestration.
//!
//! Creates isolated Git worktrees + child conversations in one call so a user or
//! coordinator can race multiple execution backends / experts (e.g. Claude Code vs
//! Codex vs Nola) on the same prompt, compare live diffs side-by-side, integrate
//! the winner, and clean up rejected branches/worktrees.

use std::path::{Path, PathBuf};

use nola_store::Store;
use nola_tools::workspace_isolation::{create_task_worktree, git_output, remove_task_worktree, worktree_diff};
use nola_types::{new_id, now_ms, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const FANOUT_KV_PREFIX: &str = "worktree_fanout:";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanoutTargetInput {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub execution_backend: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub expert_id: Option<String>,
    #[serde(default)]
    pub branch_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanoutMemberRecord {
    pub conversation_id: String,
    pub label: String,
    pub execution_backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_id: Option<String>,
    pub worktree_path: String,
    pub branch: String,
    pub base_oid: String,
    pub cleaned_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanoutGroupRecord {
    pub fanout_id: String,
    pub parent_conversation_id: Option<String>,
    pub repo_root: String,
    pub base_oid: String,
    pub prompt: String,
    pub created_at_ms: i64,
    pub members: Vec<FanoutMemberRecord>,
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | ' ') && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn create_worktree_fanout(
    store: &Store,
    parent_conversation_id: Option<&str>,
    repo_root: &Path,
    prompt: &str,
    targets: Vec<FanoutTargetInput>,
) -> Result<Value, (&'static str, String)> {
    if targets.is_empty() {
        return Err(("invalid_params", "at least one fanout target is required".into()));
    }
    if targets.len() > 6 {
        return Err(("invalid_params", "fanout supports at most 6 targets per batch".into()));
    }
    let workspace = nola_tools::canonicalize_clean(repo_root).map_err(|e| ("io_error", e.to_string()))?;
    git_output(&workspace, &["rev-parse", "--show-toplevel"]).map_err(|e| ("not_a_git_repo", e))?;
    let base_oid = git_output(&workspace, &["rev-parse", "HEAD"]).map_err(|e| ("git_error", e))?.trim().to_string();

    let fanout_id = format!("fanout_{}", new_id().replace('-', ""));
    let short_id = &fanout_id[7..15.min(fanout_id.len())];

    let now = now_ms();
    let prompt_snippet: String = prompt.trim().chars().take(48).collect();
    let mut members: Vec<FanoutMemberRecord> = Vec::with_capacity(targets.len());
    // A failed batch leaves no checkout, branch or empty conversation behind.
    let roll_back = |members: &[FanoutMemberRecord]| {
        for created in members {
            let _ = remove_task_worktree(&workspace, Path::new(&created.worktree_path), Some(&created.branch));
            let _ = store.delete_session(&created.conversation_id);
            let _ = store.delete_kv(&crate::web_api::session_meta_key(&created.conversation_id));
        }
    };

    for (idx, target) in targets.into_iter().enumerate() {
        let backend = target
            .execution_backend
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("nola")
            .to_ascii_lowercase();
        let label = if target.label.trim().is_empty() {
            format!("{backend}-{}", idx + 1)
        } else {
            target.label.trim().to_string()
        };
        let slug = sanitize_slug(&label);
        let branch = target
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("nola/fanout/{short_id}-{}-{slug}", idx + 1));
        let tree = match create_task_worktree(&workspace, &format!("{short_id}-{}-{slug}", idx + 1), &branch, &base_oid) {
            Ok(tree) => tree,
            Err(err) => {
                roll_back(&members);
                return Err(("git_error", err));
            }
        };

        let conv_id = new_id();
        let title = if prompt_snippet.is_empty() {
            format!("[{label}] {branch}")
        } else {
            format!("[{label}] {prompt_snippet}")
        };
        let session = Session {
            id: conv_id.clone(),
            title,
            workspace_root: tree.work_dir.to_string_lossy().to_string(),
            model_connection: None,
            model_id: target.model_id.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        if let Err(e) = store.upsert_session(&session) {
            let _ = remove_task_worktree(&workspace, &tree.root, Some(&branch));
            roll_back(&members);
            return Err(("storage_error", e.to_string()));
        }

        // Persist execution backend + fanout lineage metadata on the child conversation.
        let meta_key = crate::web_api::session_meta_key(&conv_id);
        let meta = json!({
            "executionBackend": backend,
            "fanoutGroupId": fanout_id,
            "fanoutParentId": parent_conversation_id,
            "worktreeBranch": branch,
            "fanoutLabel": label,
            "expertId": target.expert_id,
            "configurationRevision": 1,
        });
        let _ = store.set_kv(&meta_key, &meta);

        members.push(FanoutMemberRecord {
            conversation_id: conv_id,
            label,
            execution_backend: backend,
            model_id: target.model_id,
            expert_id: target.expert_id,
            worktree_path: tree.root.to_string_lossy().to_string(),
            branch,
            base_oid: base_oid.clone(),
            cleaned_up: false,
        });
    }

    let record = FanoutGroupRecord {
        fanout_id: fanout_id.clone(),
        parent_conversation_id: parent_conversation_id.map(ToString::to_string),
        repo_root: workspace.to_string_lossy().to_string(),
        base_oid,
        prompt: prompt.to_string(),
        created_at_ms: now,
        members,
    };
    let val = serde_json::to_value(&record).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .set_kv(&format!("{FANOUT_KV_PREFIX}{fanout_id}"), &val)
        .map_err(|e| ("storage_error", e.to_string()))?;

    Ok(build_fanout_status_json(store, &record))
}

pub fn get_worktree_fanout_status(
    store: &Store,
    fanout_id: &str,
) -> Result<Value, (&'static str, String)> {
    let raw = store
        .get_kv(&format!("{FANOUT_KV_PREFIX}{fanout_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", format!("fanout group '{fanout_id}' not found")))?;
    let record: FanoutGroupRecord =
        serde_json::from_value(raw).map_err(|e| ("storage_error", e.to_string()))?;
    Ok(build_fanout_status_json(store, &record))
}

pub fn list_worktree_fanouts(store: &Store, parent_conversation_id: Option<&str>) -> Value {
    let rows = store.list_kv_prefix(FANOUT_KV_PREFIX).unwrap_or_default();
    let mut groups: Vec<FanoutGroupRecord> = rows
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_value::<FanoutGroupRecord>(v).ok())
        .filter(|g| {
            parent_conversation_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none_or(|pid| g.parent_conversation_id.as_deref() == Some(pid))
        })
        .collect();
    groups.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    let items: Vec<Value> = groups
        .iter()
        .map(|g| build_fanout_status_json(store, g))
        .collect();
    json!({ "ok": true, "fanouts": items })
}

pub fn cleanup_worktree_fanout(
    store: &Store,
    fanout_id: &str,
    keep_conversation_id: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let key = format!("{FANOUT_KV_PREFIX}{fanout_id}");
    let raw = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", format!("fanout group '{fanout_id}' not found")))?;
    let mut record: FanoutGroupRecord =
        serde_json::from_value(raw).map_err(|e| ("storage_error", e.to_string()))?;
    let repo_root = PathBuf::from(&record.repo_root);
    let mut removed = Vec::new();

    for member in &mut record.members {
        if member.cleaned_up {
            continue;
        }
        if keep_conversation_id.is_some_and(|keep| keep == member.conversation_id) {
            continue;
        }
        // Cancel any active turn on this member conversation and wait briefly for it to exit
        // before removing its worktree so active file writes/locks don't race deletion.
        let runtime = crate::shared_conversation_runtime();
        let _ = runtime.request_cancel(&member.conversation_id);
        let stop_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while runtime.is_conversation_active(&member.conversation_id)
            && std::time::Instant::now() < stop_deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if runtime.is_conversation_active(&member.conversation_id) {
            continue;
        }
        if remove_task_worktree(&repo_root, Path::new(&member.worktree_path), Some(&member.branch)).is_ok() {
            member.cleaned_up = true;
            removed.push(member.conversation_id.clone());
        }
    }

    let val = serde_json::to_value(&record).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .set_kv(&key, &val)
        .map_err(|e| ("storage_error", e.to_string()))?;

    let mut resp = build_fanout_status_json(store, &record);
    resp["removed_conversation_ids"] = json!(removed);
    Ok(resp)
}

fn build_fanout_status_json(store: &Store, record: &FanoutGroupRecord) -> Value {
    let runtime = crate::shared_conversation_runtime();
    let members: Vec<Value> = record
        .members
        .iter()
        .map(|m| {
            let diff = (!m.cleaned_up)
                .then(|| worktree_diff(Path::new(&m.worktree_path), &m.base_oid).unwrap_or_default())
                .unwrap_or_default();
            let is_running = runtime.active_run_id(&m.conversation_id).is_some();
            let msgs = crate::web_api::reconstruct_v2_messages_only(store, &m.conversation_id);
            let latest_reply: String = msgs
                .iter()
                .rev()
                .find(|msg| msg["role"] == "assistant")
                .and_then(|msg| msg["content"].as_str())
                .map(|s| s.trim().chars().take(240).collect())
                .unwrap_or_default();
            json!({
                "conversation_id": m.conversation_id,
                "label": m.label,
                "execution_backend": m.execution_backend,
                "model_id": m.model_id,
                "expert_id": m.expert_id,
                "worktree_path": m.worktree_path,
                "branch": m.branch,
                "base_oid": m.base_oid,
                "cleaned_up": m.cleaned_up,
                "running": is_running,
                "files_changed": diff.files_changed,
                "insertions": diff.insertions,
                "deletions": diff.deletions,
                "dirty_files": diff.uncommitted,
                "latest_reply_preview": latest_reply,
            })
        })
        .collect();

    json!({
        "ok": true,
        "fanout_id": record.fanout_id,
        "parent_conversation_id": record.parent_conversation_id,
        "repo_root": record.repo_root,
        "base_oid": record.base_oid,
        "prompt": record.prompt,
        "created_at_ms": record.created_at_ms,
        "members": members,
    })
}
