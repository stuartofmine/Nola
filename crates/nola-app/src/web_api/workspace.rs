// SPDX-License-Identifier: AGPL-3.0-only
//! Workspace review shared by the Host, the daemon, embedded clients and composer commands.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nola_modules::ModulesSuite;
use nola_types::now_ms;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{MAX_REVIEW_DIFF_BYTES, MAX_REVIEW_FILES};
use crate::json_args::JsonValueExt;

const GIT_REVIEW_TIMEOUT: Duration = Duration::from_secs(5);
// Never treat local runtime state, checkpoint manifests or staged attachments as project edits.
const SCOPE: [&str; 4] = ["--", ".", ":(exclude).nola", ":(exclude).nola-staged-attachments"];
// Keep the path format stable even when a repository configures diff.noprefix or mnemonicPrefix.
// All review clients match these names to the inventory.
const DIFF: [&str; 7] = [
    "diff", "--relative", "--src-prefix=a/", "--dst-prefix=b/",
    "--no-ext-diff", "--no-textconv", "--no-color",
];

fn scoped<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut args = args.to_vec();
    args.extend(SCOPE);
    args
}

fn run_git_bounded(root: &Path, args: &[&str], timeout: Duration, limit: usize) -> Result<(String, bool), String> {
    let bin = nola_modules::local_models_plugins::find_binary_on_path("git").unwrap_or_else(|| PathBuf::from("git"));
    nola_tools::git::workspace_git_output(&bin, root, args, timeout, limit)
}

pub(crate) fn git_preview(root: &Path, args: &[&str], limit: usize) -> Result<(String, bool), String> {
    run_git_bounded(root, args, GIT_REVIEW_TIMEOUT, limit)
}

fn git_prefix(root: &Path) -> Option<String> {
    if root.join(".git").exists() {
        return Some(String::new());
    }
    // Porcelain v1 always lists paths relative to the repository, even inside
    // a subdirectory. Keep the exact prefix (including spaces and newlines).
    let (out, truncated) = git_preview(root, &["rev-parse", "--is-inside-work-tree", "--show-prefix"], 32 * 1024).ok()?;
    if truncated {
        return None;
    }
    Some(out.strip_prefix("true\n")?.strip_suffix('\n')?.to_owned())
}

pub(crate) fn workspace_is_git_repository(root: &Path) -> bool {
    git_prefix(root).is_some()
}

pub(crate) fn list_workspace_checkpoints(suite: &ModulesSuite, root: &Path) -> Result<Vec<Value>, String> {
    let mut items = nola_tools::CheckpointManager::default().list_in(root);
    let mut seen: HashSet<String> = items.iter().filter_map(|v| v.str_any(&["id"]).map(str::to_owned)).collect();
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    // Older v2 module entries without a path belong only to the Host's own workspace.
    for item in suite.list_records::<Value>("workspace_checkpoint").map_err(|e| e.to_string())? {
        let owner = item.str_any(&["workspace_root", "workspaceRoot", "workspace_path", "workspacePath", "workspace"])
            .map(Path::new).unwrap_or(&suite.workspace_root);
        if !owner.canonicalize().is_ok_and(|p| p == canonical_root) {
            continue;
        }
        if item.str_any(&["id"]).is_some_and(|id| !seen.insert(id.to_owned())) {
            continue;
        }
        items.push(item);
    }
    items.sort_by_key(|v| v["created_at_ms"].as_i64().unwrap_or_default());
    Ok(items)
}

pub(crate) fn restore_workspace_checkpoint(root: &Path, checkpoint_id: &str) -> Result<Value, (u16, String)> {
    let trimmed = checkpoint_id.trim();
    if trimmed.is_empty() {
        return Err((400, "checkpoint_id is required".to_owned()));
    }
    let ctx = nola_tools::ToolContext::new(root);
    let effects = nola_tools::CheckpointManager::default()
        .restore(&ctx, trimmed)
        .map_err(|err| {
            let status = if err.to_ascii_lowercase().contains("not found") { 404 } else { 409 };
            (status, err)
        })?;
    Ok(json!({
        "ok": true,
        "checkpoint_id": trimmed,
        "restored_count": effects.len(),
        "effects": effects,
    }))
}

fn inventory(root: &Path, prefix: &str) -> (Vec<Value>, bool, Value) {
    let result = git_preview(root, &scoped(&["status", "--porcelain=v1", "-z", "-uall"]), MAX_REVIEW_DIFF_BYTES);
    let (out, mut truncated) = match result {
        Ok(v) => v,
        Err(message) => return (Vec::new(), false, Value::String(message)),
    };
    let mut entries = Vec::new();
    let mut records = out.split_inclusive('\0');
    while let Some(record) = records.next() {
        if entries.len() >= MAX_REVIEW_FILES {
            truncated = true;
            break;
        }
        let Some(line) = record.strip_suffix('\0') else { break };
        let [x, y, b' ', ..] = line.as_bytes() else { continue };
        // In -z mode the destination comes first and the original path is a
        // second, unprefixed field. Never parse it as another status record.
        if matches!(*x, b'R' | b'C') || matches!(*y, b'R' | b'C') {
            records.next();
        }
        let Some(path) = line.get(3..).and_then(|s| s.strip_prefix(prefix)) else { continue };
        entries.push(json!({
            "path": path, "index_status": char::from(*x).to_string(), "worktree_status": char::from(*y).to_string()
        }));
    }
    (entries, truncated, Value::Null)
}

pub(crate) fn workspace_diff_summary(root: &Path, staged: bool) -> Result<(String, bool), String> {
    let mut parts = Vec::new();
    let mut truncated = false;
    if !staged {
        let (status, more) = git_preview(root, &scoped(&["status", "--short", "-unormal"]), 7 * 1024)?;
        if !status.is_empty() { parts.push(status.trim_end_matches('\n').to_owned()); }
        truncated |= more;
    }
    let mut args = vec!["diff", "--stat", "--relative", "--no-ext-diff", "--no-textconv", "--no-color"];
    if staged { args.push("--cached"); }
    let (stat, more) = git_preview(root, &scoped(&args), 7 * 1024)?;
    if !stat.is_empty() { parts.push(stat.trim_end_matches('\n').to_owned()); }
    Ok((parts.join("\n\n"), truncated || more))
}

fn review_diff(root: &Path, staged: bool) -> Value {
    let mut args = DIFF.to_vec();
    if staged {
        args.push("--cached");
    }
    args.extend(SCOPE);
    match git_preview(root, &args, MAX_REVIEW_DIFF_BYTES) {
        Ok((text, truncated)) => json!({ "text": text, "error": Value::Null, "truncated": truncated }),
        Err(error) => json!({ "text": Value::Null, "error": error, "truncated": false }),
    }
}

/// The files Git does not follow yet, written as added files. They get a list of their own,
/// so neither the project's index nor its objects change.
fn new_files_diff(root: &Path, entries: &[Value], budget: usize) -> Option<(String, bool)> {
    let shown = |path: &&str| {
        let Ok(meta) = root.join(path).symlink_metadata() else { return false };
        meta.is_symlink() || meta.is_file() && meta.len() <= MAX_REVIEW_DIFF_BYTES as u64 && std::fs::File::open(root.join(path)).is_ok()
    };
    let paths: Vec<&str> = entries.iter().filter(|e| e["index_status"] == "?").filter_map(|e| e["path"].as_str())
        .filter(|path| !path.ends_with('/')).filter(shown).collect();
    if paths.is_empty() || budget == 0 {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let index = dir.path().join("index");
    let envs = [("GIT_INDEX_FILE", index.to_str()?)];
    let bin = nola_modules::local_models_plugins::find_binary_on_path("git").unwrap_or_else(|| PathBuf::from("git"));
    let git = |args: &[&str], limit| {
        let args: Vec<&str> = args.iter().copied().chain(["--"]).chain(paths.iter().copied()).collect();
        nola_tools::git::workspace_git_bytes(&bin, root, &args, &envs, GIT_REVIEW_TIMEOUT, limit).ok()
    };
    git(&["--literal-pathspecs", "add", "--intent-to-add"], 1024)?;
    let out = git(&[&["--literal-pathspecs"][..], &DIFF[..]].concat(), budget)?;
    let truncated = out.len() > budget;
    Some((String::from_utf8_lossy(&out[..out.len().min(budget)]).into_owned(), truncated))
}

pub(crate) fn build_workspace_review(host_id: &str, conversation_id: &str, root: &Path, locale: crate::tui::i18n::TuiLocale) -> Value {
    let Some(prefix) = git_prefix(root) else {
        let mut files = Vec::new();
        let mut truncated = false;
        let mut dir_error: Option<String> = None;
        match std::fs::read_dir(root) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') { continue; }
                    if files.len() >= MAX_REVIEW_FILES { truncated = true; break; }
                    if let Ok(meta) = entry.metadata() {
                        let modified_ms = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as i64).unwrap_or_else(now_ms);
                        files.push(json!({
                            "path": name,
                            "size": meta.len(),
                            "is_dir": meta.is_dir(),
                            "modified_at_ms": modified_ms
                        }));
                    }
                }
            }
            Err(e) => { dir_error = Some(format!("failed to read workspace directory: {e}")); }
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
    };

    let (entries, status_truncated, status_error) = inventory(root, &prefix);
    let mut unstaged_obj = review_diff(root, false);
    if unstaged_obj["error"].is_null() && unstaged_obj["truncated"] == false {
        let tracked = unstaged_obj["text"].as_str().unwrap_or_default();
        if let Some((added, truncated)) = new_files_diff(root, &entries, MAX_REVIEW_DIFF_BYTES.saturating_sub(tracked.len())) {
            unstaged_obj["text"] = Value::String(format!("{tracked}{added}"));
            unstaged_obj["truncated"] = Value::Bool(truncated);
        }
    }
    let staged_obj = review_diff(root, true);
    let any_truncated = status_truncated || unstaged_obj["truncated"] == true || staged_obj["truncated"] == true;
    let top_error = [&status_error, &staged_obj["error"], &unstaged_obj["error"]]
        .into_iter().find(|err| !err.is_null()).cloned().unwrap_or_default();

    let text = |diff: &Value| diff["text"].as_str().unwrap_or_default().to_owned();
    let changes = crate::change_list::workspace(&entries, &text(&staged_obj), &text(&unstaged_obj), locale);

    json!({
        "source_host_id": host_id,
        "conversation_id": conversation_id,
        "workspace_root": root.display().to_string(),
        "is_git_repository": true,
        "is_session_sandbox": false,
        "truncated": any_truncated,
        "error": top_error,
        "changes": changes,
        "review": {
            "inventory": {
                "entries": entries,
                "truncated": status_truncated,
                "error": status_error
            },
            "staged": staged_obj,
            "unstaged": unstaged_obj
        }
    })
}

// A stash stack is shared by all linked worktrees. Serialize Nola requests and
// identify the saved change by its full object ID before applying anything.
pub(crate) fn change_workspace(root: &Path, redo: bool) -> Result<String, (u16, String)> {
    let root = crate::turn_context::checked_workspace(root).map_err(|(_, msg)| (404, msg))?;
    let _guard = nola_tools::git::acquire_git_write(&nola_tools::ToolContext::new(&root)).map_err(|e| {
        if e.payload.to_model_value()["error"] == "workspace_busy" {
            (409, "workspace_busy".to_owned())
        } else {
            (400, "workspace_repository_root_required".to_owned())
        }
    })?;
    let git = |args: &[&str]| {
        run_git_bounded(&root, args, Duration::from_secs(45), 64 * 1024)
            .map(|(out, _)| out)
            .map_err(|message| (400, message))
    };
    // Even with a pathspec, stash --include-untracked may capture the parent
    // repository's entire index. Never issue it for a subdirectory workspace.
    if git(&["rev-parse", "--show-prefix"])? != "\n" {
        return Err((400, "workspace_repository_root_required".into()));
    }
    let marker = format!("nola-v2-undo:{}", hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes())));
    let dirty = !git(&scoped(&["status", "--porcelain=v1", "-z", "-unormal"]))?.is_empty();
    if !redo {
        if !dirty {
            return Err((400, "workspace_no_changes".into()));
        }
        return git(&scoped(&["stash", "push", "--include-untracked", "-m", &marker]));
    }

    let top = git(&["stash", "list", "-1", "--format=%H%x00%s"])?;
    let unowned = || (400, "workspace_no_matching_undo".to_owned());
    let (oid, subject) = top.trim_end_matches(['\n', '\r']).split_once('\0').ok_or_else(unowned)?;
    let (source, message) = subject.split_once(": ").ok_or_else(unowned)?;
    if !oid.bytes().all(|b| b.is_ascii_hexdigit()) || !matches!(oid.len(), 40 | 64) {
        return Err(unowned());
    }
    if message != marker {
        // v2 stashes written before scoped markers are unambiguous only if
        // this repository has one worktree and the exact legacy subject.
        if message != "nola-v2-undo" {
            return Err(unowned());
        }
        let worktrees = git(&["worktree", "list", "--porcelain", "-z"])?;
        if worktrees.split('\0').filter(|field| field.starts_with("worktree ")).count() != 1 {
            return Err(unowned());
        }
    }
    if dirty {
        return Err((409, "workspace_has_changes".into()));
    }
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = match branch.trim() {
        "HEAD" => "(no branch)",
        other => other,
    };
    if source != format!("On {branch}") || git(&["rev-parse", "HEAD"])? != git(&["rev-parse", &format!("{oid}^1")])? {
        return Err((409, "workspace_head_changed".into()));
    }
    let output = git(&["stash", "apply", "--index", oid])?;
    // A concurrent user stash must never be applied or discarded by this action.
    if git(&["stash", "list", "-1", "--format=%H%x00%s"]).is_ok_and(|current| current == top) {
        git(&["stash", "drop", "stash@{0}"]).map_err(|_| (409, "workspace_restored_stash_retained".to_string()))?;
    } else {
        return Err((409, "workspace_restored_stash_retained".into()));
    }
    Ok(output)
}
