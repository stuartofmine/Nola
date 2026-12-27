// SPDX-License-Identifier: AGPL-3.0-only
//! Phase 2: One-Task-Per-Worktree & Multi-Target Fanout Orchestration.
//!
//! Creates isolated Git worktrees + child conversations in one call so a user or
//! coordinator can race multiple execution backends / experts (e.g. Claude Code vs
//! Codex vs Nola) on the same prompt, compare live diffs side-by-side, integrate
//! the winner, and clean up rejected branches/worktrees.

use std::path::{Path, PathBuf};
use std::process::Command;

use nola_store::Store;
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

fn run_git_cmd(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("failed to execute git {:?}: {e}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("git {:?} failed: {msg}", args));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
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
    let top = run_git_cmd(repo_root, &["rev-parse", "--show-toplevel"])
        .map_err(|e| ("not_a_git_repo", e))?;
    let canonical_root = PathBuf::from(top.trim())
        .canonicalize()
        .map_err(|e| ("io_error", e.to_string()))?;
    let base_oid = run_git_cmd(&canonical_root, &["rev-parse", "HEAD"])
        .map_err(|e| ("git_error", e))?
        .trim()
        .to_string();

    let fanout_id = format!("fanout_{}", new_id().replace('-', ""));
    let short_id = &fanout_id[7..15.min(fanout_id.len())];
    let worktrees_base = canonical_root.join(".nola").join("worktrees");
    std::fs::create_dir_all(&worktrees_base).map_err(|e| ("io_error", e.to_string()))?;

    let now = now_ms();
    let prompt_snippet: String = prompt.trim().chars().take(48).collect();
    let mut members: Vec<FanoutMemberRecord> = Vec::with_capacity(targets.len());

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
        let wt_dir = worktrees_base.join(format!("{short_id}-{}-{slug}", idx + 1));
        let wt_str = wt_dir.to_string_lossy().to_string();

        if let Err(err) = run_git_cmd(&canonical_root, &["worktree", "add", "-b", &branch, &wt_str, &base_oid]) {
            // Roll back any already-created worktrees, branches, and SQLite sessions in this batch on failure.
            for created in &members {
                let _ = run_git_cmd(&canonical_root, &["worktree", "remove", "--force", &created.worktree_path]);
                let _ = run_git_cmd(&canonical_root, &["branch", "-D", &created.branch]);
                let _ = store.delete_session(&created.conversation_id);
                let _ = store.delete_kv(&crate::web_api::session_meta_key(&created.conversation_id));
            }
            return Err(("git_error", err));
        }

        let conv_id = new_id();
        let title = if prompt_snippet.is_empty() {
            format!("[{label}] {branch}")
        } else {
            format!("[{label}] {prompt_snippet}")
        };
        let session = Session {
            id: conv_id.clone(),
            title,
            workspace_root: wt_str.clone(),
            model_connection: None,
            model_id: target.model_id.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        if let Err(e) = store.upsert_session(&session) {
            let _ = run_git_cmd(&canonical_root, &["worktree", "remove", "--force", &wt_str]);
            let _ = run_git_cmd(&canonical_root, &["branch", "-D", &branch]);
            for created in &members {
                let _ = run_git_cmd(&canonical_root, &["worktree", "remove", "--force", &created.worktree_path]);
                let _ = run_git_cmd(&canonical_root, &["branch", "-D", &created.branch]);
                let _ = store.delete_session(&created.conversation_id);
                let _ = store.delete_kv(&crate::web_api::session_meta_key(&created.conversation_id));
            }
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
            worktree_path: wt_str,
            branch,
            base_oid: base_oid.clone(),
            cleaned_up: false,
        });
    }

    let record = FanoutGroupRecord {
        fanout_id: fanout_id.clone(),
        parent_conversation_id: parent_conversation_id.map(ToString::to_string),
        repo_root: canonical_root.to_string_lossy().to_string(),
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
        // Cancel any active turn on this member conversation before removing its worktree.
        let _ = crate::shared_conversation_runtime().request_cancel(&member.conversation_id);
        let wt_res = run_git_cmd(&repo_root, &["worktree", "remove", "--force", &member.worktree_path]);
        let _ = run_git_cmd(&repo_root, &["branch", "-D", &member.branch]);
        if wt_res.is_ok() || !Path::new(&member.worktree_path).exists() {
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

fn compute_worktree_diff_stats(worktree_path: &Path, base_oid: &str) -> (usize, usize, usize, usize) {
    if !worktree_path.is_dir() {
        return (0, 0, 0, 0);
    }
    let mut files_changed = 0usize;
    let mut insertions = 0usize;
    let mut deletions = 0usize;
    if let Ok(numstat) = run_git_cmd(worktree_path, &["diff", "--numstat", base_oid]) {
        for line in numstat.lines() {
            let mut parts = line.split('\t');
            let ins = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let del = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            if parts.next().is_some() {
                files_changed += 1;
                insertions += ins;
                deletions += del;
            }
        }
    }
    let dirty_files = run_git_cmd(worktree_path, &["status", "--porcelain"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    (files_changed, insertions, deletions, dirty_files)
}

fn build_fanout_status_json(store: &Store, record: &FanoutGroupRecord) -> Value {
    let runtime = crate::shared_conversation_runtime();
    let members: Vec<Value> = record
        .members
        .iter()
        .map(|m| {
            let wt = Path::new(&m.worktree_path);
            let (files_changed, insertions, deletions, dirty_files) = if m.cleaned_up {
                (0, 0, 0, 0)
            } else {
                compute_worktree_diff_stats(wt, &m.base_oid)
            };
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
                "files_changed": files_changed,
                "insertions": insertions,
                "deletions": deletions,
                "dirty_files": dirty_files,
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
