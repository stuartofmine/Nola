// SPDX-License-Identifier: AGPL-3.0-only
//! Workspace navigation and search tools (`list_dir`, `glob`, `grep`, `workspace_status`).
//! Guarantees FULL matched content in `ToolModelPayload::Structured::model_data`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;

use globset::Glob;
use ignore::WalkBuilder;
use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use regex::RegexBuilder;
use serde_json::{json, Value};

use crate::file_pipeline::{check_workspace_boundary, err_res, req_str, resolve_read_path};
use crate::{ToolContext, ToolHandler};

const MAX_GREP_LINE_CHARS: usize = 300;

fn is_noise_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "node_modules" | "__pycache__" | ".venv" | ".mypy_cache" | ".pytest_cache"
    )
}

fn clip_grep_line(line: &str) -> String {
    let count = line.chars().count();
    if count <= MAX_GREP_LINE_CHARS {
        line.to_string()
    } else {
        let prefix: String = line.chars().take(MAX_GREP_LINE_CHARS).collect();
        format!("{prefix}... [{count} chars]")
    }
}

pub(crate) fn resolve_search_base(ctx: &ToolContext, args: &Value) -> Result<PathBuf, ToolExecutionResult> {
    let path = args.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    resolve_read_path(ctx, path.unwrap_or("."))
}

fn build_search_walker(base: &Path, max_depth: Option<usize>, single_file_override: bool) -> ignore::Walk {
    build_search_walker_with_ignore(base, max_depth, single_file_override, false)
}

fn build_search_walker_with_ignore(
    base: &Path,
    max_depth: Option<usize>,
    single_file_override: bool,
    bypass_gitignore: bool,
) -> ignore::Walk {
    let mut builder = WalkBuilder::new(base);
    builder
        .hidden(false)
        .max_depth(max_depth)
        .filter_entry(|e| e.depth() == 0 || !is_noise_dir(&e.file_name().to_string_lossy()));
    if bypass_gitignore || (single_file_override && base.is_file()) {
        builder.ignore(false).git_ignore(false).git_global(false).git_exclude(false);
    }
    builder.build()
}

/// Extract the leading literal directory prefix of a glob pattern (before the first wildcard).
/// When the caller explicitly targets a gitignored directory like `.github/workflows/*`,
/// walking from that directory with `git_ignore(false)` returns matches instead of 0 files.
fn literal_dir_prefix(pattern: &str) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for raw_seg in pattern.split(['/', '\\']) {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".."
            || raw_seg.contains(['*', '?', '[', ']', '{', '}'])
            || is_noise_dir(raw_seg)
        {
            break;
        }
        prefix.push(raw_seg);
    }
    (!prefix.as_os_str().is_empty()).then_some(prefix)
}

fn cancelled_result(label: &str) -> ToolExecutionResult {
    ToolExecutionResult::err_structured(
        "cancelled",
        format!("{label} cancelled"),
        Some(json!({"cancelled": true, "local_stop": true})),
    )
}

pub struct ListDirTool;

impl ToolHandler for ListDirTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "list_dir".into(),
                description: "List files and subdirectories in a workspace directory (supports optional max_depth 1..4).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Directory path (default workspace root)" },
                        "max_depth": { "type": "integer", "description": "Traversal depth 1..4 (default 1)" },
                        "max_entries": { "type": "integer", "description": "Max entries returned (default 200, max 500)" }
                    }
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let dir = match resolve_search_base(ctx, &args) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let max_depth = args.get("max_depth").and_then(Value::as_u64).filter(|&n| n > 0).unwrap_or(1).clamp(1, 4) as usize;
        let max_entries = args.get("max_entries").and_then(Value::as_u64).filter(|&n| n > 0).unwrap_or(200).clamp(1, 500) as usize;

        if !dir.is_dir() {
            return err_res("not_a_directory", format!("path is not a directory: {}", dir.display()));
        }

        let mut entries: Vec<(bool, String, u64)> = Vec::new();
        let mut truncated = false;
        if max_depth == 1 {
            let rd = match fs::read_dir(&dir) {
                Ok(r) => r,
                Err(e) => return err_res("read_dir_error", format!("cannot list {}: {e}", dir.display())),
            };
            for item in rd.flatten() {
                if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return cancelled_result("list_dir");
                }
                let name = item.file_name().to_string_lossy().into_owned();
                let meta = item.metadata().ok();
                entries.push((
                    meta.as_ref().is_some_and(fs::Metadata::is_dir),
                    name,
                    meta.as_ref().map_or(0, fs::Metadata::len),
                ));
                if entries.len() >= max_entries * 4 {
                    truncated = true;
                    break;
                }
            }
        } else {
            for dent in build_search_walker(&dir, Some(max_depth), false).flatten() {
                if dent.depth() == 0 {
                    continue;
                }
                let rel = dent.path().strip_prefix(&dir).unwrap_or(dent.path()).display().to_string();
                let is_dir = dent.file_type().is_some_and(|t| t.is_dir());
                let bytes = dent.metadata().map_or(0, |m| m.len());
                entries.push((is_dir, rel, bytes));
                if entries.len() > max_entries {
                    truncated = true;
                    break;
                }
            }
        }
        // Directories first, then alphabetical
        entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        if entries.len() > max_entries {
            entries.truncate(max_entries);
            truncated = true;
        }
        let json_entries: Vec<Value> = entries
            .into_iter()
            .map(|(is_dir, name, bytes)| json!({"name": name, "is_dir": is_dir, "bytes": bytes}))
            .collect();
        let count = json_entries.len();
        ToolExecutionResult::ok_structured(
            json!({
                "path": dir.display().to_string(),
                "count": count,
                "truncated": truncated,
                "entries": json_entries
            }),
            format!("Listed {count} entries in {}", dir.display()),
        )
    }
}

pub struct GlobTool;

impl ToolHandler for GlobTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "glob".into(),
                description: "Find files matching a glob pattern (respects .gitignore and skips build/cache noise dirs).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string" },
                        "path": { "type": "string", "description": "Optional base directory" },
                        "max_results": { "type": "integer", "description": "Maximum matches (default 200)" }
                    },
                    "required": ["pattern"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let pattern = match req_str(&args, "pattern", "missing 'pattern'") {
            Ok(p) => p,
            Err(e) => return e,
        };
        if pattern.len() > 512 {
            return err_res("invalid_glob", "glob pattern exceeds 512 bytes");
        }
        let matcher = match Glob::new(pattern).map(|g| g.compile_matcher()) {
            Ok(m) => m,
            Err(e) => return err_res("invalid_glob", format!("invalid glob '{pattern}': {e}")),
        };
        let base = match resolve_search_base(ctx, &args) {
            Ok(b) => b,
            Err(e) => return e,
        };
        let max_results = args.get("max_results").and_then(Value::as_u64).filter(|&n| n > 0).map_or(200, |n| (n as usize).clamp(1, 2000));
        let mut matches: Vec<(u128, String)> = Vec::new();
        let mut truncated = false;
        let (walk_root, bypass_gitignore) = literal_dir_prefix(pattern)
            .map(|p| base.join(p))
            .filter(|p| p.is_dir())
            .map_or_else(|| (base.clone(), false), |p| (p, true));
        if bypass_gitignore && crate::path_within_workspace(&ctx.workspace_root, &base) {
            if let Err(err) = check_workspace_boundary(ctx, &walk_root, "workspace_escape", "glob root") {
                return err;
            }
        }
        for dent in build_search_walker_with_ignore(&walk_root, None, false, bypass_gitignore).flatten() {
            if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return cancelled_result("glob search");
            }
            if !dent.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let rel = dent.path().strip_prefix(&base).unwrap_or(dent.path());
            if matcher.is_match(rel) || matcher.is_match(dent.path()) {
                let mtime = dent
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                matches.push((mtime, rel.display().to_string()));
                if matches.len() >= max_results * 4 {
                    truncated = true;
                    break;
                }
            }
        }
        if matches.len() > max_results {
            // Keep the most recently modified matches when truncated
            matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            matches.truncate(max_results);
            truncated = true;
        }
        let mut files: Vec<String> = matches.into_iter().map(|(_, p)| p).collect();
        files.sort();
        let count = files.len();
        ToolExecutionResult::ok_structured(
            json!({"pattern": pattern, "count": count, "truncated": truncated, "files": files}),
            format!("Found {count} file(s) matching '{pattern}'"),
        )
    }
}

pub struct GrepTool;

impl ToolHandler for GrepTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "grep".into(),
                description: "Search file contents with regex or fixed_strings (respects .gitignore; supports include glob filter, context_lines, and files_only).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string" },
                        "path": { "type": "string", "description": "Optional file or directory to search" },
                        "include": { "type": "string", "description": "Optional file glob filter, e.g. '*.rs' or '**/*.py'" },
                        "case_insensitive": { "type": "boolean" },
                        "fixed_strings": { "type": "boolean", "description": "Treat pattern as literal text instead of regex" },
                        "context_lines": { "type": "integer", "description": "Lines of surrounding context (0..5, default 0)" },
                        "files_only": { "type": "boolean", "description": "Return only matching file paths with counts" },
                        "max_matches": { "type": "integer", "description": "Default 150" }
                    },
                    "required": ["pattern"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let pattern = match req_str(&args, "pattern", "missing 'pattern'") {
            Ok(p) => p,
            Err(e) => return e,
        };
        if pattern.len() > 512 {
            return err_res("invalid_regex", "grep pattern exceeds 512 bytes");
        }
        let case_insensitive = args.get("case_insensitive").and_then(Value::as_bool).unwrap_or(false);
        let fixed_strings = args.get("fixed_strings").and_then(Value::as_bool).unwrap_or(false);
        let effective_pattern = if fixed_strings { regex::escape(pattern) } else { pattern.to_string() };
        let re = match RegexBuilder::new(&effective_pattern)
            .case_insensitive(case_insensitive)
            .size_limit(2 * 1024 * 1024)
            .dfa_size_limit(2 * 1024 * 1024)
            .build()
        {
            Ok(r) => r,
            Err(e) => return err_res("invalid_regex", format!("invalid regex '{pattern}': {e}")),
        };
        let include_matcher = match args.get("include").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            Some(pat) if pat.len() > 512 => {
                return err_res("invalid_include_glob", "include glob exceeds 512 bytes");
            }
            Some(pat) => match Glob::new(pat).map(|g| g.compile_matcher()) {
                Ok(m) => Some(m),
                Err(e) => return err_res("invalid_include_glob", format!("invalid include glob '{pat}': {e}")),
            },
            None => None,
        };
        let context_lines = args.get("context_lines").and_then(Value::as_u64).unwrap_or(0).min(5) as usize;
        let files_only = args.get("files_only").and_then(Value::as_bool).unwrap_or(false);
        let base = match resolve_search_base(ctx, &args) {
            Ok(b) => b,
            Err(e) => return e,
        };
        let max_matches = args.get("max_matches").and_then(Value::as_u64).filter(|&n| n > 0).map_or(150, |n| (n as usize).clamp(1, 1000));

        let mut matches = Vec::new();
        let mut file_hits = Vec::new();
        let mut truncated = false;
        'outer: for dent in build_search_walker(&base, None, true).flatten() {
            if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return cancelled_result("grep search");
            }
            if !dent.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let rel_path = dent.path().strip_prefix(&ctx.workspace_root).unwrap_or(dent.path());
            if let Some(ref inc) = include_matcher {
                let file_name = dent.path().file_name().unwrap_or_default();
                if !inc.is_match(rel_path) && !inc.is_match(file_name) {
                    continue;
                }
            }
            let Ok((_, bytes)) = crate::file_pipeline::read_regular_file_bounded(dent.path(), 10 * 1024 * 1024) else {
                continue;
            };
            if bytes.iter().take(4096).any(|&b| b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let rel = rel_path.display().to_string();
            let lines: Vec<&str> = text.lines().collect();
            let mut count_in_file = 0usize;
            for (idx, line) in lines.iter().enumerate() {
                if re.is_match(line) {
                    count_in_file += 1;
                    if !files_only {
                        let mut item = json!({
                            "file": rel,
                            "line": idx + 1,
                            "text": clip_grep_line(line)
                        });
                        if context_lines > 0 {
                            let b_start = idx.saturating_sub(context_lines);
                            let before: Vec<String> = lines[b_start..idx]
                                .iter()
                                .map(|l| clip_grep_line(l))
                                .collect();
                            let a_end = (idx + 1 + context_lines).min(lines.len());
                            let after: Vec<String> = lines[idx + 1..a_end]
                                .iter()
                                .map(|l| clip_grep_line(l))
                                .collect();
                            item["before"] = json!(before);
                            item["after"] = json!(after);
                        }
                        matches.push(item);
                        if matches.len() >= max_matches {
                            truncated = true;
                            break 'outer;
                        }
                    }
                }
            }
            if files_only && count_in_file > 0 {
                file_hits.push(json!({"file": rel, "matches": count_in_file}));
                if file_hits.len() >= max_matches {
                    truncated = true;
                    break 'outer;
                }
            }
        }
        if files_only {
            let count = file_hits.len();
            return ToolExecutionResult::ok_structured(
                json!({
                    "pattern": pattern,
                    "files_only": true,
                    "count": count,
                    "truncated": truncated,
                    "files": file_hits
                }),
                format!("Found {count} file(s) matching '{pattern}'"),
            );
        }
        let count = matches.len();
        ToolExecutionResult::ok_structured(
            json!({
                "pattern": pattern,
                "count": count,
                "truncated": truncated,
                "matches": matches
            }),
            format!("Found {count} grep match(es) for '{pattern}'"),
        )
    }
}

pub struct WorkspaceStatusTool;

impl ToolHandler for WorkspaceStatusTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "workspace_status".into(),
                description: "Inspect workspace root, git status summary, and running background jobs.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let mut git_cmd = Command::new("git");
        crate::process_util::hide_console_window(&mut git_cmd);
        let git_status = git_cmd
            .args(["status", "--short", "--branch"])
            .current_dir(&ctx.workspace_root)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "(not a git repository)".into());
        let jobs = ctx.shell.list_jobs_for(Some(&ctx.session_id));
        ToolExecutionResult::ok_structured(
            json!({
                "workspace_root": ctx.workspace_root.display().to_string(),
                "git_status": git_status,
                "background_jobs": jobs
            }),
            format!("Workspace status ({} background job(s))", jobs.len()),
        )
    }
}
