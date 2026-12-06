// SPDX-License-Identifier: Apache-2.0
//! Unified `FileMutationPipeline` + `FileAccessState` + `FileLockRegistry` + core file tools:
//! `read_file`, `write_file`, `edit_file`, `apply_patch`, `delete_file`.
//!
//! Compile-time invariants:
//! - Every mutation computes `before` and `after` `ContentVersion::Sha256` and returns an
//!   exhaustive `VersionTransition` (`Created`, `Modified`, `Deleted`, `Unchanged`).
//! - `path_within_workspace` canonicalizes nearest existing ancestor to block symlink escapes.
//! - Per-path `FileLockRegistry` prevents parallel tool calls from racing on the same path.
//! - Continuity guards enforce read/write awareness and prevent stale/blind overwrites & edits.
//! - `edit_file` supports tolerant indentation matching + optional `expected_replacements`.
//! - `apply_patch` defaults `dry_run = false`, checks hunk old-line coverage, and applies unified
//!   diffs in pure Rust (zero `git` dep!).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use nola_types::{
    sha256_hex, CapabilityDomain, ContentVersion, ResourceEffect, ResourceOperation,
    ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};

use crate::binary_docs::try_read_binary_document;
use crate::{ToolContext, ToolHandler};

pub(crate) const MAX_READ_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_READ_LINE_CHARS: usize = 2_000;
const MAX_READ_RESPONSE_BYTES: usize = 32 * 1024;

pub(crate) fn clip_read_line(line: &str) -> String {
    let count = line.chars().count();
    if count <= MAX_READ_LINE_CHARS {
        line.to_string()
    } else {
        let prefix: String = line.chars().take(MAX_READ_LINE_CHARS).collect();
        format!("{prefix}... [line truncated: {count} chars]")
    }
}

pub(crate) fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

/// Per-path mutex registry preventing parallel tool calls from racing on the same file.
#[derive(Default)]
pub struct FileLockRegistry {
    locks: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>,
}

impl FileLockRegistry {
    pub fn lock_for(&self, path: &Path) -> Arc<Mutex<()>> {
        let key = canonicalize_nearest_ancestor(path);
        let mut map = self.locks.lock().unwrap();
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileCoverageError {
    Unread,
    ModifiedExternally {
        last_seen_sha256: String,
        current_sha256: String,
    },
    RangeNotRead {
        start_line: usize,
        end_line: usize,
    },
}

#[derive(Clone, Debug)]
struct FileAccessRecord {
    sha256: String,
    full_coverage: bool,
    /// Merged, sorted inclusive 1-based line ranges read for `sha256`.
    line_ranges: Vec<(usize, usize)>,
}

/// Tracks SHA-256 digests and read line-range coverage of files observed via `read_file`
/// or authored by tools within the session.
#[derive(Default)]
pub struct FileAccessState {
    records: Mutex<BTreeMap<PathBuf, FileAccessRecord>>,
}

impl FileAccessState {
    fn key(path: &Path) -> PathBuf {
        canonicalize_nearest_ancestor(path)
    }

    /// Record full observation/authorship of `path` at `sha256` (empty string marks deleted).
    pub fn record(&self, path: &Path, sha256: String) {
        self.record_full_access(path, sha256);
    }

    /// Record `Full` coverage for `path` at `sha256` so subsequent `edit_file` / `apply_patch`
    /// calls succeed immediately without requiring a redundant re-read.
    pub fn record_full_access(&self, path: &Path, sha256: String) {
        let key = Self::key(path);
        if let Ok(mut g) = self.records.lock() {
            if sha256.is_empty() {
                g.insert(
                    key,
                    FileAccessRecord {
                        sha256: String::new(),
                        full_coverage: false,
                        line_ranges: Vec::new(),
                    },
                );
            } else {
                g.insert(
                    key,
                    FileAccessRecord {
                        sha256,
                        full_coverage: true,
                        line_ranges: Vec::new(),
                    },
                );
            }
        }
    }

    /// Record a 1-based inclusive line range `[start_line, end_line]` read for `path` at `sha256`.
    /// When `is_full` is true (e.g. read from line 1 through EOF without truncation), upgrades to `Full`.
    pub fn record_line_range(
        &self,
        path: &Path,
        sha256: String,
        start_line: usize,
        end_line: usize,
        is_full: bool,
    ) {
        if sha256.is_empty() {
            return;
        }
        let key = Self::key(path);
        if let Ok(mut g) = self.records.lock() {
            let entry = g.entry(key).or_insert_with(|| FileAccessRecord {
                sha256: sha256.clone(),
                full_coverage: false,
                line_ranges: Vec::new(),
            });
            if entry.sha256 != sha256 {
                entry.sha256 = sha256;
                entry.full_coverage = is_full;
                entry.line_ranges.clear();
            } else {
                entry.full_coverage |= is_full;
            }
            if !entry.full_coverage && start_line > 0 && end_line >= start_line {
                entry.line_ranges.push((start_line, end_line));
                merge_line_ranges(&mut entry.line_ranges);
            }
        }
    }

    pub fn last_seen(&self, path: &Path) -> Option<String> {
        let key = Self::key(path);
        self.records
            .lock()
            .ok()
            .and_then(|g| g.get(&key).map(|r| r.sha256.clone()))
    }

    /// Verify that `path` was previously observed/authored and has not drifted externally on disk.
    pub fn verify_observed(&self, path: &Path, current_sha: &str) -> Result<(), FileCoverageError> {
        let key = Self::key(path);
        let guard = self.records.lock().unwrap();
        let Some(rec) = guard.get(&key).filter(|r| !r.sha256.is_empty()) else {
            return Err(FileCoverageError::Unread);
        };
        if rec.sha256 != current_sha {
            return Err(FileCoverageError::ModifiedExternally {
                last_seen_sha256: rec.sha256.clone(),
                current_sha256: current_sha.to_string(),
            });
        }
        Ok(())
    }

    /// Verify that `path` was observed at `current_sha` AND either has `Full` coverage or its
    /// recorded read line ranges completely cover `[start_line, end_line]`.
    pub fn covers_line_range(
        &self,
        path: &Path,
        current_sha: &str,
        start_line: usize,
        end_line: usize,
    ) -> Result<(), FileCoverageError> {
        let key = Self::key(path);
        let guard = self.records.lock().unwrap();
        let Some(rec) = guard.get(&key).filter(|r| !r.sha256.is_empty()) else {
            return Err(FileCoverageError::Unread);
        };
        if rec.sha256 != current_sha {
            return Err(FileCoverageError::ModifiedExternally {
                last_seen_sha256: rec.sha256.clone(),
                current_sha256: current_sha.to_string(),
            });
        }
        if rec.full_coverage || start_line == 0 || end_line < start_line {
            return Ok(());
        }
        if rec
            .line_ranges
            .iter()
            .any(|&(s, e)| s <= start_line && e >= end_line)
        {
            return Ok(());
        }
        Err(FileCoverageError::RangeNotRead {
            start_line,
            end_line,
        })
    }
}

fn merge_line_ranges(ranges: &mut Vec<(usize, usize)>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges.drain(..) {
        if let Some(last) = merged.last_mut() {
            if s <= last.1.saturating_add(1) {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }
    *ranges = merged;
}

/// Resolve `raw_path` relative to `workspace_root` cleanly.
pub fn resolve_path(workspace_root: &Path, raw_path: &str) -> PathBuf {
    let p = Path::new(raw_path);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace_root.join(p)
    };
    normalize_lexically(&joined)
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Canonicalize the nearest existing ancestor + remaining tail so symlink escape checks
/// work even for not-yet-created files OR paths containing `..` after a symlink!
pub fn canonicalize_nearest_ancestor(path: &Path) -> PathBuf {
    if let Ok(existing) = fs::canonicalize(path) {
        return existing;
    }
    let normalized = normalize_lexically(path);
    let mut ancestor = normalized.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(real) = fs::canonicalize(ancestor) {
            let mut full = real;
            for seg in tail.into_iter().rev() {
                full.push(seg);
            }
            return normalize_lexically(&full);
        }
        let Some(name) = ancestor.file_name() else {
            return normalized;
        };
        tail.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            return normalized;
        };
        ancestor = parent;
    }
}

/// Verify that an existing path resolves to a regular file (never a FIFO/named pipe,
/// Unix socket, directory, or character/block device), preventing indefinite hangs
/// (e.g. `.env` FIFO mounted by secret managers) or OOM on `/dev/zero`.
pub fn ensure_regular_file(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("failed to inspect '{}': {e}", path.display()))?;
    let ft = meta.file_type();
    if ft.is_file() {
        return Ok(meta);
    }
    if ft.is_dir() {
        return Err(format!("path is a directory, not a regular file: {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let kind = if ft.is_fifo() {
            "named pipe (FIFO)"
        } else if ft.is_socket() {
            "Unix socket"
        } else if ft.is_char_device() {
            "character device"
        } else if ft.is_block_device() {
            "block device"
        } else {
            "special non-regular file"
        };
        return Err(format!(
            "refusing to read/modify {kind} '{}': only regular files are supported",
            path.display()
        ));
    }
    #[cfg(not(unix))]
    {
        Err(format!(
            "refusing to read/modify non-regular file '{}': only regular files are supported",
            path.display()
        ))
    }
}

/// Returns true iff `target` (after resolving symlinks on its nearest existing ancestor)
/// resides inside `workspace_root`.
pub fn path_within_workspace(workspace_root: &Path, target: &Path) -> bool {
    let root = fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let resolved = canonicalize_nearest_ancestor(target);
    resolved.starts_with(&root)
}

#[derive(Debug)]
pub(crate) enum BoundedReadError {
    NotRegularFile(String),
    TooLarge(String),
    Io(String),
}

impl BoundedReadError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::NotRegularFile(m) | Self::TooLarge(m) | Self::Io(m) => m,
        }
    }
}

/// Safely open and read a regular file up to `max_bytes`, checking `stat`, `fstat`,
/// and bounding the read with `Read::take(max_bytes + 1)` to prevent OOM or TOCTOU
/// swaps to non-regular files (FIFOs, sockets, device nodes).
pub(crate) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: u64,
) -> Result<(fs::Metadata, Vec<u8>), BoundedReadError> {
    let meta = ensure_regular_file(path).map_err(BoundedReadError::NotRegularFile)?;
    if meta.len() > max_bytes {
        return Err(BoundedReadError::TooLarge(format!(
            "file '{}' is {} bytes (exceeds {} byte text limit)",
            path.display(),
            meta.len(),
            max_bytes
        )));
    }
    let file = fs::File::open(path)
        .map_err(|e| BoundedReadError::Io(format!("failed to open '{}': {e}", path.display())))?;
    let fmeta = file
        .metadata()
        .map_err(|e| BoundedReadError::Io(format!("failed to fstat '{}': {e}", path.display())))?;
    if !fmeta.file_type().is_file() {
        return Err(BoundedReadError::NotRegularFile(format!(
            "refusing to read/modify non-regular file '{}': only regular files are supported",
            path.display()
        )));
    }
    if fmeta.len() > max_bytes {
        return Err(BoundedReadError::TooLarge(format!(
            "file '{}' is {} bytes (exceeds {} byte text limit)",
            path.display(),
            fmeta.len(),
            max_bytes
        )));
    }
    let mut buf = Vec::with_capacity((fmeta.len() as usize).min(64 * 1024));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| BoundedReadError::Io(format!("failed to read '{}': {e}", path.display())))?;
    if buf.len() as u64 > max_bytes {
        return Err(BoundedReadError::TooLarge(format!(
            "file '{}' exceeded {} byte text limit while reading",
            path.display(),
            max_bytes
        )));
    }
    Ok((fmeta, buf))
}

struct ExistingFile {
    permissions: fs::Permissions,
    sha256: String,
}

fn write_target(path: &Path, create_only: bool) -> Result<Option<ExistingFile>, (&'static str, String)> {
    match path.symlink_metadata() {
        Ok(_) if create_only => Err(("already_exists", io::Error::from(io::ErrorKind::AlreadyExists).to_string())),
        Ok(_) => {
            let (metadata, bytes) = read_regular_file_bounded(path, MAX_READ_TEXT_BYTES).map_err(|err| match err {
                BoundedReadError::NotRegularFile(m) => ("not_regular_file", m),
                BoundedReadError::TooLarge(m) => ("file_too_large", m),
                BoundedReadError::Io(m) => ("write_error", m),
            })?;
            Ok(Some(ExistingFile { permissions: metadata.permissions(), sha256: sha256_hex(&bytes) }))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(("write_error", error.to_string())),
    }
}

/// Single authoritative pipeline for every file write, edit, patch, or delete.
pub struct FileMutationPipeline;

impl FileMutationPipeline {
    pub fn write_bytes(
        ctx: &ToolContext,
        path: &Path,
        new_bytes: &[u8],
        op_hint: ResourceOperation,
    ) -> Result<ResourceEffect, String> {
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, path)
        {
            return Err(format!(
                "write target '{}' escapes workspace boundary",
                path.display()
            ));
        }
        let existing = write_target(path, false).map_err(|(_, message)| message)?;
        Self::write_observed(ctx, path, new_bytes, op_hint, existing, sha256_hex(new_bytes))
            .map_err(|error| format!("failed to commit file {}: {error}", path.display()))
    }

    fn write_observed(
        ctx: &ToolContext,
        path: &Path,
        new_bytes: &[u8],
        op_hint: ResourceOperation,
        existing: Option<ExistingFile>,
        after_sha: String,
    ) -> io::Result<ResourceEffect> {
        let before = existing.as_ref().map(|file| ContentVersion::Sha256(file.sha256.clone()));
        let after = ContentVersion::Sha256(after_sha.clone());
        // Preserve mtime if file already exists with identical content!
        if before.as_ref() == Some(&after) {
            ctx.file_state.record_full_access(path, after_sha);
            return Ok(ResourceEffect {
                uri: path.display().to_string(),
                operation: op_hint,
                transition: VersionTransition::Unchanged { version: after },
            });
        }
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, path)
        {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "write target escapes workspace boundary"));
        }
        Self::commit_bytes(path, new_bytes, existing.as_ref().map(|file| &file.permissions))?;
        ctx.file_state.record_full_access(path, after_sha);

        let (operation, transition) = match before {
            None => (ResourceOperation::Create, VersionTransition::Created { after }),
            Some(b) => (
                if op_hint == ResourceOperation::Create {
                    ResourceOperation::Edit
                } else {
                    op_hint
                },
                VersionTransition::Modified { before: b, after },
            ),
        };
        Ok(ResourceEffect {
            uri: path.display().to_string(),
            operation,
            transition,
        })
    }

    // Only publish fully written bytes. A concurrent creator wins if the caller observed no file.
    fn commit_bytes(path: &Path, bytes: &[u8], replace: Option<&fs::Permissions>) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if replace.is_none() {
                builder.permissions(fs::Permissions::from_mode(0o666));
            }
        }
        let mut staged = builder.prefix(".nola-write-").tempfile_in(parent)?;
        staged.write_all(bytes)?;
        if let Some(perms) = replace {
            staged.as_file().set_permissions(perms.clone())?;
            staged.persist(path)?;
        } else {
            staged.persist_noclobber(path)?;
        }
        Ok(())
    }

    pub fn delete_file(ctx: &ToolContext, path: &Path) -> Result<ResourceEffect, String> {
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, path)
        {
            return Err(format!(
                "delete target '{}' escapes workspace boundary",
                path.display()
            ));
        }
        let (_, before_bytes) = read_regular_file_bounded(path, MAX_READ_TEXT_BYTES)
            .map_err(|e| format!("cannot read file before delete: {}", e.into_message()))?;
        let before = ContentVersion::Sha256(sha256_hex(&before_bytes));
        fs::remove_file(path).map_err(|e| format!("failed to delete file: {e}"))?;
        ctx.file_state.record(path, String::new());
        Ok(ResourceEffect {
            uri: path.display().to_string(),
            operation: ResourceOperation::Delete,
            transition: VersionTransition::Deleted { before },
        })
    }
}

// --- 1. read_file ---

pub struct ReadFileTool;

impl ToolHandler for ReadFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "read_file".into(),
                description: "Read UTF-8 text files (1-based line or byte ranges) or natively inspect images (PNG/JPEG/WebP/GIF as visual input), PDFs (.pdf, with page rendering), DOCX, spreadsheets (.xlsx/.xls/.ods), and audio.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to workspace or absolute" },
                        "start_line": { "type": "integer", "description": "1-based start line (default 1)" },
                        "end_line": { "type": "integer", "description": "1-based inclusive end line (default start_line + 399)" },
                        "start_byte": { "type": "integer", "description": "Optional 0-based UTF-8 byte offset for byte-range reading" },
                        "max_bytes": { "type": "integer", "description": "Optional maximum bytes to return for byte-range reading" },
                        "page": { "type": "integer", "description": "Optional 1-based page number for PDFs" }
                    },
                    "required": ["path"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'path'", None);
        };
        let path = resolve_path(&ctx.workspace_root, raw_path);
        if !path.exists() {
            return ToolExecutionResult::err_structured(
                "not_found",
                format!("file does not exist: {}", path.display()),
                None,
            );
        }
        if path.is_dir() {
            return ToolExecutionResult::err_structured(
                "is_directory",
                format!("path is a directory, use list_dir instead: {}", path.display()),
                None,
            );
        }
        if let Err(e) = ensure_regular_file(&path) {
            return ToolExecutionResult::err_structured("not_regular_file", e, None);
        }
        let page = args
            .get("page")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .map(|n| n as usize);
        if let Some(binary_res) = try_read_binary_document(&path, page, 200) {
            return binary_res;
        }
        let (_, bytes) = match read_regular_file_bounded(&path, MAX_READ_TEXT_BYTES) {
            Ok(v) => v,
            Err(BoundedReadError::NotRegularFile(e)) => {
                return ToolExecutionResult::err_structured("not_regular_file", e, None)
            }
            Err(BoundedReadError::TooLarge(e)) => {
                return ToolExecutionResult::err_structured("file_too_large", e, None)
            }
            Err(BoundedReadError::Io(e)) => {
                return ToolExecutionResult::err_structured("io_error", e, None)
            }
        };
        let digest = sha256_hex(&bytes);
        if looks_binary(&bytes) {
            return ToolExecutionResult::err_structured(
                "binary_file",
                format!(
                    "file '{}' appears to be binary ({} bytes, sha256={}); use bash (file/hexdump/strings) to inspect",
                    path.display(),
                    bytes.len(),
                    &digest[..16]
                ),
                Some(json!({"path": path.display().to_string(), "bytes": bytes.len(), "sha256": digest})),
            );
        }

        let text = String::from_utf8_lossy(&bytes);

        // Strict tool schemas (e.g. OpenAI Responses) require models to emit `0` for omitted
        // optional integer fields. Treat `start_byte: 0, max_bytes: 0` (and `max_bytes: 0` when
        // `start_byte` is 0/unset) as unset so line-range reading is used instead of clamping
        // `max_bytes` to 1 single byte!
        let start_byte_opt = args.get("start_byte").and_then(|v| v.as_u64()).map(|n| n as usize);
        let max_bytes_opt = args
            .get("max_bytes")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .map(|n| n as usize);
        let wants_byte_range = max_bytes_opt.is_some()
            || start_byte_opt.is_some_and(|sb| sb > 0);
        if wants_byte_range {
            let req_start = start_byte_opt.unwrap_or(0);
            let max_bytes = max_bytes_opt
                .unwrap_or(MAX_READ_RESPONSE_BYTES)
                .clamp(1, MAX_READ_RESPONSE_BYTES);
            let total_bytes = text.len();
            let (slice, actual_start, next_start) =
                crate::output_store::utf8_byte_slice(&text, req_start, max_bytes);
            let is_full = actual_start == 0 && next_start >= total_bytes;
            let start_ln = byte_offset_to_line(&text, actual_start);
            let end_ln = byte_offset_to_line(&text, next_start.saturating_sub(1).max(actual_start));
            ctx.file_state
                .record_line_range(&path, digest.clone(), start_ln, end_ln, is_full);
            return ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(),
                    "sha256": digest,
                    "start_byte": actual_start,
                    "bytes_returned": slice.len(),
                    "next_start_byte": next_start,
                    "total_bytes": total_bytes,
                    "truncated": next_start < total_bytes,
                    "content": slice
                }),
                format!(
                    "Read {} (bytes {}-{} of {})",
                    path.display(),
                    actual_start,
                    next_start,
                    total_bytes
                ),
            );
        }

        let lines: Vec<&str> = text.lines().collect();
        let total_lines = lines.len();
        let start = args
            .get("start_line")
            .and_then(|v| v.as_u64())
            .map(|n| (n as usize).max(1))
            .unwrap_or(1);
        let clamped_start = if total_lines == 0 {
            1
        } else {
            start.min(total_lines)
        };
        let requested_end = args
            .get("end_line")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .map(|n| (n as usize).max(clamped_start))
            .unwrap_or_else(|| clamped_start.saturating_add(399))
            .min(total_lines.max(1));

        let mut rendered = Vec::new();
        let mut bytes_used = 0usize;
        let mut actual_end = 0usize;
        let mut byte_capped = false;
        if total_lines > 0 && start <= total_lines {
            for (idx, line) in lines
                .iter()
                .enumerate()
                .skip(clamped_start.saturating_sub(1))
                .take(requested_end.saturating_sub(clamped_start).saturating_add(1))
            {
                let formatted = format!("{}: {}", idx + 1, clip_read_line(line));
                if !rendered.is_empty() && bytes_used + formatted.len() + 1 > MAX_READ_RESPONSE_BYTES {
                    byte_capped = true;
                    break;
                }
                bytes_used += formatted.len() + 1;
                actual_end = idx + 1;
                rendered.push(formatted);
            }
        }
        let numbered = rendered.join("\n");
        let truncated =
            byte_capped || (total_lines > 0 && start <= total_lines && actual_end < total_lines);

        let is_full = total_lines == 0 || (!truncated && start <= 1);
        if !(actual_end == 0 && total_lines > 0) {
            ctx.file_state.record_line_range(
                &path,
                digest.clone(),
                clamped_start,
                actual_end.max(clamped_start),
                is_full,
            );
        }

        ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(),
                "sha256": digest,
                "start_line": start,
                "end_line": actual_end,
                "total_lines": total_lines,
                "truncated": truncated,
                "content": numbered
            }),
            format!(
                "Read {} (lines {}-{} of {})",
                path.display(),
                start,
                actual_end,
                total_lines
            ),
        )
    }
}

// --- 2. write_file ---

pub struct WriteFileTool;

impl ToolHandler for WriteFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "write_file".into(),
                description: "Create or overwrite a UTF-8 file atomically (guards against blind overwrites of unread/externally-modified files; supports expected_sha256 and dry_run) and return its SHA-256 version transition.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" },
                        "create_only": { "type": "boolean", "description": "For a new checkpoint or artifact, set true to atomically refuse replacement of any existing destination, including files already read." },
                        "expected_sha256": { "type": "string", "description": "Expected SHA-256 hex digest of existing file when overwriting an unread or externally-modified file" },
                        "dry_run": { "type": "boolean", "description": "Validate and preview transition without writing to disk (default false)" }
                    },
                    "required": ["path", "content"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesWrite,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'path'", None);
        };
        let Some(content) = args.get("content").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'content'", None);
        };
        let expected_sha256 = args
            .get("expected_sha256")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let dry_run = args
            .get("dry_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let path = resolve_path(&ctx.workspace_root, raw_path);
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, &path)
        {
            return ToolExecutionResult::err_structured(
                "write_error",
                format!("write target '{}' escapes workspace boundary", path.display()),
                None,
            );
        }

        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();

        let create_only = match args.get("create_only") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return ToolExecutionResult::err_structured("invalid_param", "create_only must be a boolean", None),
        };
        if create_only && expected_sha256.is_some() {
            return ToolExecutionResult::err_structured("invalid_param", "create_only conflicts with expected_sha256", None);
        }
        let existing = match write_target(&path, create_only) {
            Ok(file) => file,
            Err((code, message)) => return ToolExecutionResult::err_structured(code, message, None),
        };
        let existing_sha = existing.as_ref().map(|file| file.sha256.as_str());
        let new_sha = sha256_hex(content.as_bytes());

        if let Some(expected) = expected_sha256 {
            if existing_sha != Some(expected) {
                return ToolExecutionResult::err_structured(
                    "existing_file_version_mismatch",
                    format!(
                        "existing file version mismatch for {}: expected sha256 '{}', actual '{}'",
                        path.display(),
                        expected,
                        existing_sha.unwrap_or("<missing>")
                    ),
                    Some(json!({
                        "path": path.display().to_string(),
                        "expected_sha256": expected,
                        "actual_sha256": existing_sha
                    })),
                );
            }
        } else if let Some(disk_sha) = existing_sha {
            // Overwriting an existing file with different content requires either prior observation
            // of this exact disk version in this run OR an explicit matching `expected_sha256`.
            if disk_sha != new_sha {
                match ctx.file_state.verify_observed(&path, disk_sha) {
                    Ok(()) => {}
                    Err(FileCoverageError::Unread) => {
                        return ToolExecutionResult::err_structured(
                            "existing_file_version_required",
                            format!(
                                "cannot overwrite unread existing file {} without expected_sha256 (current sha256: {disk_sha}); read the file first or pass expected_sha256",
                                path.display()
                            ),
                            Some(json!({
                                "path": path.display().to_string(),
                                "actual_sha256": disk_sha
                            })),
                        );
                    }
                    Err(FileCoverageError::ModifiedExternally {
                        last_seen_sha256,
                        current_sha256,
                    }) => {
                        return ToolExecutionResult::err_structured(
                            "file_modified_externally",
                            format!(
                                "file {} was modified externally since last read/write (current sha256: {current_sha256}); re-read or pass matching expected_sha256",
                                path.display()
                            ),
                            Some(json!({
                                "path": path.display().to_string(),
                                "last_seen_sha256": last_seen_sha256,
                                "actual_sha256": current_sha256
                            })),
                        );
                    }
                    Err(FileCoverageError::RangeNotRead { .. }) => {}
                }
            }
        }

        if dry_run {
            let after = ContentVersion::Sha256(new_sha.clone());
            let transition = match existing_sha {
                None => VersionTransition::Created { after },
                Some(b) if b == new_sha => VersionTransition::Unchanged { version: after },
                Some(b) => VersionTransition::Modified {
                    before: ContentVersion::Sha256(b.to_owned()),
                    after,
                },
            };
            let bytes = content.len();
            let lines = content.lines().count();
            return ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(),
                    "dry_run": true,
                    "would_change": transition.changed(),
                    "bytes": bytes,
                    "lines": lines,
                    "sha256": new_sha,
                    "transition": transition
                }),
                format!(
                    "Dry-run write {} ({bytes} bytes, {lines} lines, sha256: {new_sha})",
                    path.display()
                ),
            );
        }

        match FileMutationPipeline::write_observed(
            ctx, &path, content.as_bytes(), ResourceOperation::Create, existing, new_sha.clone(),
        ) {
            Ok(effect) => {
                let bytes = content.len();
                let lines = content.lines().count();
                ToolExecutionResult::ok_structured(
                    json!({
                        "path": path.display().to_string(),
                        "bytes": bytes,
                        "lines": lines,
                        "sha256": new_sha,
                        "transition": effect.transition
                    }),
                    format!(
                        "Wrote {} ({bytes} bytes, {lines} lines, sha256: {new_sha})",
                        path.display()
                    ),
                )
                .with_effects(vec![effect])
            }
            Err(error) => {
                let code = if error.kind() == io::ErrorKind::AlreadyExists { "already_exists" } else { "write_error" };
                ToolExecutionResult::err_structured(code, error.to_string(), None)
            }
        }
    }
}

// --- 3. edit_file ---

pub struct EditFileTool;

impl ToolHandler for EditFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "edit_file".into(),
                description: "Replace exact text (or whitespace-tolerant block) in an existing file after reading it. Supports single edit (old_text/new_text) or atomic batch edits via `edits: [{old_text, new_text}]`.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "old_text": { "type": "string", "description": "Exact text to replace (single-edit mode)" },
                        "new_text": { "type": "string", "description": "Replacement text (single-edit mode)" },
                        "edits": {
                            "type": "array",
                            "description": "Optional atomic batch of sequential edits [{old_text, new_text, replace_all?, expected_replacements?}]",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "old_text": { "type": "string" },
                                    "new_text": { "type": "string" },
                                    "replace_all": { "type": "boolean" },
                                    "expected_replacements": { "type": "integer" }
                                },
                                "required": ["old_text", "new_text"]
                            }
                        },
                        "replace_all": { "type": "boolean", "description": "Replace all occurrences (default false)" },
                        "expected_replacements": { "type": "integer", "description": "Optional exact expected match count" }
                    },
                    "required": ["path"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesWrite,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'path'", None);
        };
        struct PendingEdit {
            old_text: String,
            new_text: String,
            replace_all: bool,
            expected: Option<usize>,
        }
        let default_replace_all = args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
        let default_expected = args
            .get("expected_replacements")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);

        let pending_edits: Vec<PendingEdit> = if let Some(arr) = args.get("edits").and_then(|v| v.as_array()) {
            if arr.is_empty() {
                return ToolExecutionResult::err_structured("invalid_param", "'edits' array must be non-empty", None);
            }
            let mut list = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let Some(old_t) = item.get("old_text").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        format!("edits[{idx}] missing required 'old_text'"),
                        None,
                    );
                };
                let Some(new_t) = item.get("new_text").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        format!("edits[{idx}] missing required 'new_text'"),
                        None,
                    );
                };
                if old_t.is_empty() {
                    return ToolExecutionResult::err_structured(
                        "invalid_param",
                        format!("edits[{idx}].old_text must be non-empty"),
                        None,
                    );
                }
                list.push(PendingEdit {
                    old_text: old_t.to_string(),
                    new_text: new_t.to_string(),
                    replace_all: item
                        .get("replace_all")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(default_replace_all),
                    expected: item
                        .get("expected_replacements")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize),
                });
            }
            list
        } else {
            let Some(old_text) = args.get("old_text").and_then(|v| v.as_str()) else {
                return ToolExecutionResult::err_structured("missing_param", "missing required 'old_text' (or 'edits' array)", None);
            };
            let Some(new_text) = args.get("new_text").and_then(|v| v.as_str()) else {
                return ToolExecutionResult::err_structured("missing_param", "missing required 'new_text'", None);
            };
            if old_text.is_empty() {
                return ToolExecutionResult::err_structured("invalid_param", "old_text must be non-empty", None);
            }
            vec![PendingEdit {
                old_text: old_text.to_string(),
                new_text: new_text.to_string(),
                replace_all: default_replace_all,
                expected: default_expected,
            }]
        };

        let path = resolve_path(&ctx.workspace_root, raw_path);
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, &path)
        {
            return ToolExecutionResult::err_structured(
                "write_error",
                format!("edit target '{}' escapes workspace boundary", path.display()),
                None,
            );
        }

        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();

        let (metadata, raw_bytes) = match read_regular_file_bounded(&path, MAX_READ_TEXT_BYTES) {
            Ok(v) => v,
            Err(BoundedReadError::NotRegularFile(e)) => {
                return ToolExecutionResult::err_structured("not_regular_file", e, None)
            }
            Err(BoundedReadError::TooLarge(e)) => {
                return ToolExecutionResult::err_structured("file_too_large", e, None)
            }
            Err(BoundedReadError::Io(e)) => {
                return ToolExecutionResult::err_structured("read_error", e, None)
            }
        };
        let original = match String::from_utf8(raw_bytes) {
            Ok(s) => s,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "read_error",
                    format!("cannot read {}: {e}", path.display()),
                    None,
                )
            }
        };

        let current_sha = sha256_hex(original.as_bytes());
        match ctx.file_state.verify_observed(&path, &current_sha) {
            Ok(()) => {}
            Err(FileCoverageError::Unread) => {
                return ToolExecutionResult::err_structured(
                    "read_required",
                    format!(
                        "read_file required before editing {} (current sha256: {current_sha})",
                        path.display()
                    ),
                    Some(json!({
                        "path": path.display().to_string(),
                        "actual_sha256": current_sha
                    })),
                );
            }
            Err(FileCoverageError::ModifiedExternally {
                last_seen_sha256,
                current_sha256,
            }) => {
                return ToolExecutionResult::err_structured(
                    "file_modified_externally",
                    format!(
                        "file {} was modified externally since last read (current sha256: {current_sha256}); call read_file again before editing",
                        path.display()
                    ),
                    Some(json!({
                        "path": path.display().to_string(),
                        "last_seen_sha256": last_seen_sha256,
                        "actual_sha256": current_sha256
                    })),
                );
            }
            Err(FileCoverageError::RangeNotRead { .. }) => {}
        }

        let mut updated = original.clone();
        let mut total_replaced = 0usize;
        let mut last_match_mode = "exact";
        let mut last_line_hint = json!({});
        let mut edit_ranges = Vec::with_capacity(pending_edits.len());
        let is_batch = pending_edits.len() > 1;
        for (idx, edit) in pending_edits.iter().enumerate() {
            match apply_text_edit(
                &updated,
                &edit.old_text,
                &edit.new_text,
                edit.replace_all,
                edit.expected,
            ) {
                Ok((next_text, count, mode, hint)) => {
                    updated = next_text;
                    total_replaced += count;
                    last_match_mode = mode;
                    last_line_hint = hint.clone();
                    edit_ranges.push(hint);
                }
                Err(mut err_res) => {
                    if is_batch {
                        if let nola_types::ToolModelPayload::Structured {
                            ref mut model_data,
                            ref mut ui_summary,
                        } = err_res.payload
                        {
                            if let Some(obj) = model_data.as_object_mut() {
                                obj.insert("failed_edit_index".into(), json!(idx));
                                obj.insert("edits_applied_before_abort".into(), json!(0));
                            }
                            *ui_summary = format!("edits[{idx}] failed (atomic abort): {ui_summary}");
                        }
                    }
                    return err_res;
                }
            }
        }
        let replaced_count = total_replaced;
        let match_mode = last_match_mode;
        let line_hint = if is_batch {
            json!(edit_ranges)
        } else {
            last_line_hint
        };

        let existing = ExistingFile {
            permissions: metadata.permissions(),
            sha256: current_sha,
        };
        let after_sha = sha256_hex(updated.as_bytes());
        match FileMutationPipeline::write_observed(
            ctx,
            &path,
            updated.as_bytes(),
            ResourceOperation::Edit,
            Some(existing),
            after_sha.clone(),
        ) {
            Ok(effect) => {
                let payload = json!({
                    "path": path.display().to_string(),
                    "replacements": replaced_count,
                    "match_mode": match_mode,
                    "changed_lines": line_hint,
                    "sha256": after_sha,
                    "transition": effect.transition
                });
                ToolExecutionResult::ok_structured(
                    payload,
                    format!("Edited {} ({replaced_count} replacement(s), {match_mode})", path.display()),
                )
                .with_effects(vec![effect])
            }
            Err(e) => ToolExecutionResult::err_structured(
                "write_error",
                format!("failed to commit file {}: {e}", path.display()),
                None,
            ),
        }
    }
}

/// Shared 3-tier replacement engine (exact -> CRLF-normalized -> indent-preserving trimmed block)
/// with actionable line-number diagnostics and closest-match snippets on failure!
pub(crate) fn apply_text_edit(
    original: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
    expected: Option<usize>,
) -> Result<(String, usize, &'static str, Value), ToolExecutionResult> {
    let exact_positions: Vec<usize> = original.match_indices(old_text).map(|(i, _)| i).collect();
    let exact_count = exact_positions.len();
    if exact_count > 0 {
        if let Some(exp) = expected {
            if exact_count != exp {
                let match_lines: Vec<usize> = exact_positions
                    .iter()
                    .take(20)
                    .map(|&off| byte_offset_to_line(original, off))
                    .collect();
                return Err(ToolExecutionResult::err_structured(
                    "replacement_count_mismatch",
                    format!("expected {exp} matches but found {exact_count} at line(s) {match_lines:?}"),
                    Some(json!({"found": exact_count, "expected": exp, "match_lines": match_lines})),
                ));
            }
        } else if !replace_all && exact_count > 1 {
            let match_lines: Vec<usize> = exact_positions
                .iter()
                .take(20)
                .map(|&off| byte_offset_to_line(original, off))
                .collect();
            return Err(ToolExecutionResult::err_structured(
                "ambiguous_match",
                format!(
                    "old_text matched {exact_count} locations at line(s) {match_lines:?}; provide more context or set replace_all=true"
                ),
                Some(json!({"found": exact_count, "match_lines": match_lines})),
            ));
        }
        let first_line = byte_offset_to_line(original, exact_positions[0]);
        let new_line_count = new_text.lines().count().max(1);
        let do_all = replace_all || expected.map(|e| e > 1).unwrap_or(false);
        let out = if do_all {
            original.replace(old_text, new_text)
        } else {
            original.replacen(old_text, new_text, 1)
        };
        let count = if do_all { exact_count } else { 1 };
        return Ok((
            out,
            count,
            "exact",
            json!({"start_line": first_line, "end_line": first_line + new_line_count.saturating_sub(1)}),
        ));
    }

    // Tier 2: CRLF-normalized exact match (preserves original file's CRLF line endings!)
    if original.contains("\r\n") && !old_text.contains("\r\n") {
        let crlf_old = old_text.replace('\n', "\r\n");
        let crlf_new = new_text.replace("\r\n", "\n").replace('\n', "\r\n");
        let crlf_positions: Vec<usize> = original.match_indices(&crlf_old).map(|(i, _)| i).collect();
        let crlf_count = crlf_positions.len();
        if crlf_count > 0 {
            if let Some(exp) = expected {
                if crlf_count != exp {
                    let match_lines: Vec<usize> = crlf_positions
                        .iter()
                        .take(20)
                        .map(|&off| byte_offset_to_line(original, off))
                        .collect();
                    return Err(ToolExecutionResult::err_structured(
                        "replacement_count_mismatch",
                        format!("expected {exp} matches but found {crlf_count} at line(s) {match_lines:?}"),
                        Some(json!({"found": crlf_count, "expected": exp, "match_lines": match_lines})),
                    ));
                }
            } else if !replace_all && crlf_count > 1 {
                let match_lines: Vec<usize> = crlf_positions
                    .iter()
                    .take(20)
                    .map(|&off| byte_offset_to_line(original, off))
                    .collect();
                return Err(ToolExecutionResult::err_structured(
                    "ambiguous_match",
                    format!(
                        "old_text matched {crlf_count} locations at line(s) {match_lines:?}; provide more context or set replace_all=true"
                    ),
                    Some(json!({"found": crlf_count, "match_lines": match_lines})),
                ));
            }
            let first_line = byte_offset_to_line(original, crlf_positions[0]);
            let new_line_count = new_text.lines().count().max(1);
            let do_all = replace_all || expected.map(|e| e > 1).unwrap_or(false);
            let out = if do_all {
                original.replace(&crlf_old, &crlf_new)
            } else {
                original.replacen(&crlf_old, &crlf_new, 1)
            };
            let count = if do_all { crlf_count } else { 1 };
            return Ok((
                out,
                count,
                "crlf_normalized",
                json!({"start_line": first_line, "end_line": first_line + new_line_count.saturating_sub(1)}),
            ));
        }
    }

    // Tier 3: Unique whitespace-trimmed block match preserving indentation delta
    if expected.is_none_or(|e| e == 1) {
        if let Some((out, start_line, end_line)) = tolerant_trimmed_replace(original, old_text, new_text) {
            return Ok((
                out,
                1,
                "trimmed_lines",
                json!({"start_line": start_line, "end_line": end_line}),
            ));
        }
    }

    // Failure: compute closest-matching file window so the model can fix the edit in 1 step!
    let hint = find_closest_match_snippet(original, old_text);
    Err(ToolExecutionResult::err_structured(
        "not_found",
        "old_text not found in file (checked exact, CRLF, and whitespace-trimmed line match)",
        hint,
    ))
}

/// Locate a unique byte span `(start_byte, end_byte, replacement_text)` in `original`
/// without mutating `original`, for non-overlapping multi-edit validation.
pub(crate) fn find_unique_edit_span(
    original: &str,
    old_text: &str,
    new_text: &str,
) -> Result<(usize, usize, String), ToolExecutionResult> {
    // Tier 1: Exact match
    let exact: Vec<usize> = original.match_indices(old_text).map(|(i, _)| i).collect();
    if exact.len() == 1 {
        let start = exact[0];
        return Ok((start, start + old_text.len(), new_text.to_string()));
    }
    if exact.len() > 1 {
        let match_lines: Vec<usize> = exact
            .iter()
            .take(20)
            .map(|&off| byte_offset_to_line(original, off))
            .collect();
        return Err(ToolExecutionResult::err_structured(
            "ambiguous_match",
            format!(
                "old_text matched {} locations at line(s) {match_lines:?}; provide more context",
                exact.len()
            ),
            Some(json!({"found": exact.len(), "match_lines": match_lines})),
        ));
    }

    // Tier 2: CRLF-normalized exact match
    if original.contains("\r\n") && !old_text.contains("\r\n") {
        let crlf_old = old_text.replace('\n', "\r\n");
        let crlf_new = new_text.replace("\r\n", "\n").replace('\n', "\r\n");
        let crlf: Vec<usize> = original.match_indices(&crlf_old).map(|(i, _)| i).collect();
        if crlf.len() == 1 {
            let start = crlf[0];
            return Ok((start, start + crlf_old.len(), crlf_new));
        }
        if crlf.len() > 1 {
            let match_lines: Vec<usize> = crlf
                .iter()
                .take(20)
                .map(|&off| byte_offset_to_line(original, off))
                .collect();
            return Err(ToolExecutionResult::err_structured(
                "ambiguous_match",
                format!(
                    "old_text matched {} locations at line(s) {match_lines:?}; provide more context",
                    crlf.len()
                ),
                Some(json!({"found": crlf.len(), "match_lines": match_lines})),
            ));
        }
    }

    // Tier 3: Unique whitespace-trimmed line block
    if let Some((start, end, repl)) = tolerant_trimmed_span(original, old_text, new_text) {
        return Ok((start, end, repl));
    }

    let hint = find_closest_match_snippet(original, old_text);
    Err(ToolExecutionResult::err_structured(
        "not_found",
        "old_text not found in file (checked exact, CRLF, and whitespace-trimmed line match)",
        hint,
    ))
}

pub(crate) fn byte_offset_to_line(text: &str, byte_offset: usize) -> usize {
    let bytes = text.as_bytes();
    bytes[..byte_offset.min(bytes.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

fn leading_ws(s: &str) -> &str {
    let idx = s.find(|c: char| !c.is_whitespace()).unwrap_or(s.len());
    &s[..idx]
}

fn tolerant_trimmed_span(original: &str, old_text: &str, new_text: &str) -> Option<(usize, usize, String)> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    // Collect (line_str_without_ending, byte_start, byte_end_without_ending)
    let mut orig_spans: Vec<(&str, usize, usize)> = Vec::new();
    let mut pos = 0usize;
    for chunk in original.split_inclusive('\n') {
        let len = chunk.len();
        let trimmed_eol = chunk.strip_suffix("\r\n").or_else(|| chunk.strip_suffix('\n')).unwrap_or(chunk);
        orig_spans.push((trimmed_eol, pos, pos + trimmed_eol.len()));
        pos += len;
    }
    let needle_lines: Vec<&str> = old_text.lines().collect();
    if needle_lines.is_empty() || needle_lines.len() > orig_spans.len() {
        return None;
    }
    let mut hits = Vec::new();
    for i in 0..=(orig_spans.len() - needle_lines.len()) {
        if orig_spans[i..i + needle_lines.len()]
            .iter()
            .zip(needle_lines.iter())
            .all(|((a, _, _), b)| a.trim() == b.trim())
        {
            hits.push(i);
        }
    }
    if hits.len() != 1 {
        return None;
    }
    let idx = hits[0];
    let orig_indent = orig_spans[idx..idx + needle_lines.len()]
        .iter()
        .find(|(l, _, _)| !l.trim().is_empty())
        .map(|(l, _, _)| leading_ws(l))
        .unwrap_or("");
    let needle_indent = needle_lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| leading_ws(l))
        .unwrap_or("");

    let adjusted_new: Vec<String> = new_text
        .lines()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else if orig_indent != needle_indent {
                let stripped = l.strip_prefix(needle_indent).unwrap_or(l);
                format!("{orig_indent}{stripped}")
            } else {
                l.to_string()
            }
        })
        .collect();
    let start_byte = orig_spans[idx].1;
    let end_byte = orig_spans[idx + needle_lines.len() - 1].2;
    Some((start_byte, end_byte, adjusted_new.join(line_ending)))
}

fn tolerant_trimmed_replace(original: &str, old_text: &str, new_text: &str) -> Option<(String, usize, usize)> {
    let (start_byte, end_byte, repl) = tolerant_trimmed_span(original, old_text, new_text)?;
    let start_line = byte_offset_to_line(original, start_byte);
    let new_len = repl.lines().count().max(1);
    let mut out = String::with_capacity(original.len() + repl.len());
    out.push_str(&original[..start_byte]);
    out.push_str(&repl);
    out.push_str(&original[end_byte..]);
    Some((out, start_line, start_line + new_len.saturating_sub(1)))
}

fn find_closest_match_snippet(original: &str, old_text: &str) -> Option<Value> {
    let orig_lines: Vec<&str> = original.lines().collect();
    let needle_lines: Vec<&str> = old_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if orig_lines.is_empty() || needle_lines.is_empty() {
        return None;
    }
    let tokenize = |s: &str| -> Vec<String> {
        let mut out = Vec::new();
        for tok in s.split(|c: char| !c.is_alphanumeric() && c != '_') {
            let lower = tok.to_ascii_lowercase();
            if lower.len() >= 2 && !out.contains(&lower) {
                out.push(lower);
            }
        }
        out
    };
    let needle_toks: Vec<Vec<String>> = needle_lines.iter().map(|l| tokenize(l)).collect();
    let win = needle_lines.len().clamp(1, 15);
    let mut best_score = 0usize;
    let mut best_start = 0usize;
    for i in 0..orig_lines.len() {
        let end = (i + win).min(orig_lines.len());
        let mut score = 0usize;
        for (nl_idx, nl) in needle_lines.iter().enumerate() {
            let mut best_line_score = 0usize;
            for ol in &orig_lines[i..end] {
                let ot = ol.trim();
                if ot.is_empty() {
                    continue;
                }
                let ls = if ot == *nl {
                    100
                } else if ot.contains(nl) || nl.contains(ot) {
                    60
                } else {
                    let toks = &needle_toks[nl_idx];
                    if toks.is_empty() {
                        0
                    } else {
                        let ol_lower = ot.to_ascii_lowercase();
                        let mut matched_weight = 0usize;
                        let mut total_weight = 0usize;
                        for tok in toks {
                            let w = tok.len().min(12);
                            total_weight += w;
                            if ol_lower.contains(tok.as_str()) {
                                matched_weight += w;
                            }
                        }
                        if matched_weight * 3 >= total_weight && total_weight > 0 {
                            (matched_weight * 50) / total_weight
                        } else {
                            0
                        }
                    }
                };
                if ls > best_line_score {
                    best_line_score = ls;
                }
            }
            score += best_line_score;
        }
        if score > best_score {
            best_score = score;
            best_start = i;
        }
    }
    if best_score < 12 {
        return None;
    }
    let ctx_start = best_start.saturating_sub(2);
    let ctx_end = (best_start + win + 2).min(orig_lines.len());
    let snippet = orig_lines[ctx_start..ctx_end]
        .iter()
        .enumerate()
        .map(|(k, l)| format!("{}: {}", ctx_start + k + 1, clip_read_line(l)))
        .collect::<Vec<_>>()
        .join("\n");
    Some(json!({
        "closest_match": {
            "start_line": ctx_start + 1,
            "end_line": ctx_end,
            "snippet": snippet
        }
    }))
}

// --- 4. apply_patch (Pure Rust Unified Diff + Codex Structured Patch, dry_run = false by default) ---

pub struct ApplyPatchTool;

impl ToolHandler for ApplyPatchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "apply_patch".into(),
                description: "Apply a unified diff or Codex structured patch (*** Begin Patch / *** Add File / *** Update File / *** Delete File / *** Move to / *** End Patch) in pure Rust without requiring git; verifies read coverage of every hunk range. dry_run defaults to false.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "patch": { "type": "string", "description": "Unified diff text (--- a/... / +++ b/... / @@ ... @@) or Codex structured patch (*** Begin Patch ... *** End Patch)" },
                        "dry_run": { "type": "boolean", "description": "Validate without writing (default false)" }
                    },
                    "required": ["patch"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesWrite,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(patch) = args.get("patch").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'patch'", None);
        };
        let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);
        if looks_like_codex_patch(patch) {
            return execute_codex_patch(ctx, patch, dry_run);
        }
        let file_patches = match parse_unified_diff(patch) {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => {
                return ToolExecutionResult::err_structured(
                    "empty_patch",
                    "no file hunks found in patch",
                    None,
                )
            }
            Err(e) => return ToolExecutionResult::err_structured("invalid_patch", e, None),
        };

        // Acquire per-path locks in deterministic sorted canonical order to prevent deadlocks
        // across parallel calls or when a single patch touches both a file and a symlink to it.
        let mut unique_targets: BTreeSet<PathBuf> = BTreeSet::new();
        for fp in &file_patches {
            let is_delete = fp.new_path == "/dev/null";
            let rel = if is_delete { &fp.old_path } else { &fp.new_path };
            unique_targets.insert(canonicalize_nearest_ancestor(&resolve_path(
                &ctx.workspace_root,
                rel,
            )));
        }
        let lock_arcs: Vec<Arc<Mutex<()>>> = unique_targets
            .iter()
            .map(|p| ctx.file_locks.lock_for(p))
            .collect();
        let mut _guards = Vec::with_capacity(lock_arcs.len());
        for arc in &lock_arcs {
            _guards.push(arc.lock().unwrap());
        }

        let mut planned: Vec<(PathBuf, Option<String>)> = Vec::new();
        for fp in &file_patches {
            let is_delete = fp.new_path == "/dev/null";
            let rel = if is_delete { &fp.old_path } else { &fp.new_path };
            let target = resolve_path(&ctx.workspace_root, rel);
            if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                && !path_within_workspace(&ctx.workspace_root, &target)
            {
                return ToolExecutionResult::err_structured(
                    "workspace_escape",
                    format!("patch target '{}' escapes workspace boundary", target.display()),
                    None,
                );
            }
            if is_delete {
                if !target.exists() {
                    return ToolExecutionResult::err_structured(
                        "patch_target_missing",
                        format!("cannot delete missing file {}", target.display()),
                        None,
                    );
                }
                if let Err(e) = ensure_regular_file(&target) {
                    return ToolExecutionResult::err_structured("not_regular_file", e, None);
                }
                let existing_bytes = match fs::read(&target) {
                    Ok(b) => b,
                    Err(e) => {
                        return ToolExecutionResult::err_structured(
                            "read_error",
                            format!("cannot read {}: {e}", target.display()),
                            None,
                        );
                    }
                };
                let current_sha = sha256_hex(&existing_bytes);
                if let Err(err) = ctx.file_state.verify_observed(&target, &current_sha) {
                    return coverage_err_to_result(&target, err, &current_sha);
                }
                planned.push((target, None));
            } else {
                let original = if target.exists() {
                    if let Err(e) = ensure_regular_file(&target) {
                        return ToolExecutionResult::err_structured("not_regular_file", e, None);
                    }
                    let text = match fs::read_to_string(&target) {
                        Ok(s) => s,
                        Err(e) => {
                            return ToolExecutionResult::err_structured(
                                "read_error",
                                format!("cannot read {}: {e}", target.display()),
                                None,
                            )
                        }
                    };
                    let current_sha = sha256_hex(text.as_bytes());
                    if let Err(err) = ctx.file_state.verify_observed(&target, &current_sha) {
                        return coverage_err_to_result(&target, err, &current_sha);
                    }
                    // Verify read coverage of every hunk's old-line range
                    for hunk in &fp.hunks {
                        let (start_line, end_line) = if hunk.old_count > 0 {
                            let s = hunk.old_start.max(1);
                            (s, s.saturating_add(hunk.old_count - 1))
                        } else if hunk.old_start > 0 {
                            (hunk.old_start, hunk.old_start)
                        } else {
                            (0, 0)
                        };
                        if start_line > 0 {
                            if let Err(err) = ctx.file_state.covers_line_range(
                                &target,
                                &current_sha,
                                start_line,
                                end_line,
                            ) {
                                return coverage_err_to_result(&target, err, &current_sha);
                            }
                        }
                    }
                    text
                } else {
                    String::new()
                };
                match apply_hunks(&original, &fp.hunks) {
                    Ok(updated) => planned.push((target, Some(updated))),
                    Err(e) => {
                        return ToolExecutionResult::err_structured(
                            "hunk_apply_failed",
                            format!("{}: {e}", target.display()),
                            None,
                        )
                    }
                }
            }
        }

        if dry_run {
            let files: Vec<String> = planned.iter().map(|(p, _)| p.display().to_string()).collect();
            return ToolExecutionResult::ok_structured(
                json!({"dry_run": true, "files": files}),
                format!("Dry-run validated patch for {} file(s)", files.len()),
            );
        }

        let mut effects = Vec::new();
        for (target, maybe_content) in planned {
            let res = match maybe_content {
                Some(content) => FileMutationPipeline::write_bytes(
                    ctx,
                    &target,
                    content.as_bytes(),
                    ResourceOperation::Edit,
                ),
                None => FileMutationPipeline::delete_file(ctx, &target),
            };
            match res {
                Ok(eff) => effects.push(eff),
                Err(e) => return ToolExecutionResult::err_structured("patch_write_error", e, None),
            }
        }
        let count = effects.len();
        ToolExecutionResult::ok_structured(
            json!({"dry_run": false, "files_changed": count, "effects": effects}),
            format!("Applied patch to {count} file(s)"),
        )
        .with_effects(effects)
    }
}

fn coverage_err_to_result(
    path: &Path,
    err: FileCoverageError,
    current_sha: &str,
) -> ToolExecutionResult {
    match err {
        FileCoverageError::Unread => ToolExecutionResult::err_structured(
            "read_required",
            format!(
                "read_file required before patching {} (current sha256: {current_sha})",
                path.display()
            ),
            Some(json!({
                "path": path.display().to_string(),
                "actual_sha256": current_sha
            })),
        ),
        FileCoverageError::ModifiedExternally {
            last_seen_sha256,
            current_sha256,
        } => ToolExecutionResult::err_structured(
            "file_modified_externally",
            format!(
                "file {} was modified externally since last read (current sha256: {current_sha256}); re-read with read_file before patching",
                path.display()
            ),
            Some(json!({
                "path": path.display().to_string(),
                "last_seen_sha256": last_seen_sha256,
                "actual_sha256": current_sha256
            })),
        ),
        FileCoverageError::RangeNotRead {
            start_line,
            end_line,
        } => ToolExecutionResult::err_structured(
            "unread_patch_range",
            format!(
                "patch hunk lines {start_line}-{end_line} in {} were not read via read_file; read that range first",
                path.display()
            ),
            Some(json!({
                "path": path.display().to_string(),
                "start_line": start_line,
                "end_line": end_line,
                "actual_sha256": current_sha
            })),
        ),
    }
}

struct FilePatch {
    old_path: String,
    new_path: String,
    hunks: Vec<Hunk>,
}

struct Hunk {
    old_start: usize,
    old_count: usize,
    lines: Vec<(char, String)>,
    old_no_trailing_newline: bool,
    new_no_trailing_newline: bool,
}

fn unquote_diff_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        trimmed.to_string()
    }
}

fn strip_diff_prefix(raw: &str) -> String {
    let before_tab = raw.trim().split('\t').next().unwrap_or("").trim();
    let unquoted = unquote_diff_path(before_tab);
    if unquoted == "/dev/null" {
        return "/dev/null".into();
    }
    unquoted
        .strip_prefix("a/")
        .or_else(|| unquoted.strip_prefix("b/"))
        .unwrap_or(&unquoted)
        .to_string()
}

fn parse_unified_diff(patch: &str) -> Result<Vec<FilePatch>, String> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ")
        {
            let old_path = strip_diff_prefix(&lines[i][4..]);
            let new_path = strip_diff_prefix(&lines[i + 1][4..]);
            i += 2;
            let mut hunks = Vec::new();
            while i < lines.len()
                && !lines[i].starts_with("--- ")
                && !lines[i].starts_with("diff --git ")
            {
                if lines[i].starts_with("@@ ") {
                    let (old_start, old_count, mut new_rem) = parse_hunk_header(lines[i])?;
                    let mut old_rem = old_count;
                    i += 1;
                    let mut hlines = Vec::new();
                    let mut old_no_trailing_newline = false;
                    let mut new_no_trailing_newline = false;
                    let mut last_tag = ' ';
                    while i < lines.len() && (old_rem > 0 || new_rem > 0) {
                        let l = lines[i];
                        if l.starts_with("\\ No newline") {
                            if last_tag == '-' {
                                old_no_trailing_newline = true;
                            } else if last_tag == '+' {
                                new_no_trailing_newline = true;
                            } else if last_tag == ' ' {
                                old_no_trailing_newline = true;
                                new_no_trailing_newline = true;
                            }
                            i += 1;
                            continue;
                        }
                        let mut chars = l.chars();
                        match chars.next() {
                            Some(' ') => {
                                hlines.push((' ', chars.as_str().to_string()));
                                old_rem = old_rem.saturating_sub(1);
                                new_rem = new_rem.saturating_sub(1);
                                last_tag = ' ';
                            }
                            Some('-') => {
                                hlines.push(('-', chars.as_str().to_string()));
                                old_rem = old_rem.saturating_sub(1);
                                last_tag = '-';
                            }
                            Some('+') => {
                                hlines.push(('+', chars.as_str().to_string()));
                                new_rem = new_rem.saturating_sub(1);
                                last_tag = '+';
                            }
                            None => {
                                hlines.push((' ', String::new()));
                                old_rem = old_rem.saturating_sub(1);
                                new_rem = new_rem.saturating_sub(1);
                                last_tag = ' ';
                            }
                            _ => break,
                        }
                        i += 1;
                    }
                    if i < lines.len() && lines[i].starts_with("\\ No newline") {
                        if last_tag == '-' {
                            old_no_trailing_newline = true;
                        } else if last_tag == '+' {
                            new_no_trailing_newline = true;
                        } else if last_tag == ' ' {
                            old_no_trailing_newline = true;
                            new_no_trailing_newline = true;
                        }
                        i += 1;
                    }
                    hunks.push(Hunk {
                        old_start,
                        old_count,
                        lines: hlines,
                        old_no_trailing_newline,
                        new_no_trailing_newline,
                    });
                } else {
                    i += 1;
                }
            }
            out.push(FilePatch {
                old_path,
                new_path,
                hunks,
            });
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn parse_hunk_header(header: &str) -> Result<(usize, usize, usize), String> {
    let mut parts = header.split_whitespace();
    let _at = parts.next();
    let old_part = parts
        .next()
        .ok_or_else(|| format!("malformed hunk header: {header}"))?;
    let new_part = parts
        .next()
        .ok_or_else(|| format!("malformed hunk header: {header}"))?;
    let (old_start, old_count) = parse_range(old_part.strip_prefix('-').unwrap_or(old_part), header)?;
    let (_new_start, new_count) = parse_range(new_part.strip_prefix('+').unwrap_or(new_part), header)?;
    Ok((old_start, old_count, new_count))
}

fn parse_range(spec: &str, header: &str) -> Result<(usize, usize), String> {
    if let Some((a, b)) = spec.split_once(',') {
        let start = a.parse::<usize>().map_err(|_| format!("invalid hunk start in {header}"))?;
        let count = b.parse::<usize>().map_err(|_| format!("invalid hunk count in {header}"))?;
        Ok((start, count))
    } else {
        let start = spec.parse::<usize>().map_err(|_| format!("invalid hunk start in {header}"))?;
        Ok((start, 1))
    }
}

fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String, String> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if original.is_empty() {
        Vec::new()
    } else {
        original.lines().map(ToString::to_string).collect()
    };
    let mut offset: isize = 0;
    let mut min_next_idx: usize = 0;
    let mut no_trailing_newline = !original.is_empty() && !original.ends_with('\n');

    for hunk in hunks {
        if hunk.new_no_trailing_newline {
            no_trailing_newline = true;
        } else if hunk.old_no_trailing_newline {
            no_trailing_newline = false;
        }
        let expected_old: Vec<&str> = hunk
            .lines
            .iter()
            .filter(|(c, _)| *c == ' ' || *c == '-')
            .map(|(_, s)| s.as_str())
            .collect();
        let replacement: Vec<String> = hunk
            .lines
            .iter()
            .filter(|(c, _)| *c == ' ' || *c == '+')
            .map(|(_, s)| s.clone())
            .collect();

        if expected_old.is_empty() {
            let insert_at = (hunk.old_start as isize + offset)
                .clamp(min_next_idx as isize, lines.len() as isize)
                as usize;
            let inserted = replacement.len();
            lines.splice(insert_at..insert_at, replacement);
            offset += inserted as isize;
            min_next_idx = insert_at + inserted;
            continue;
        }

        let target_idx = ((hunk.old_start.saturating_sub(1)) as isize + offset)
            .clamp(min_next_idx as isize, lines.len() as isize) as usize;
        let found = find_hunk_position(&lines, &expected_old, target_idx, min_next_idx)
            .ok_or_else(|| {
                let s = target_idx.saturating_sub(2);
                let e = (target_idx + expected_old.len().min(8) + 2).min(lines.len());
                let actual = lines[s..e]
                    .iter()
                    .enumerate()
                    .map(|(k, l)| format!("{}: {}", s + k + 1, l))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "hunk at line {} failed to match file context; actual lines nearby:\n{actual}",
                    hunk.old_start
                )
            })?;
        let old_len = expected_old.len();
        let new_len = replacement.len();
        lines.splice(found..(found + old_len), replacement);
        offset += (found as isize - target_idx as isize) + (new_len as isize - old_len as isize);
        min_next_idx = found + new_len;
    }

    let mut out = lines.join(line_ending);
    if !out.is_empty() && !no_trailing_newline {
        out.push_str(line_ending);
    }
    Ok(out)
}

fn find_hunk_position(lines: &[String], expected: &[&str], hint: usize, min_idx: usize) -> Option<usize> {
    if expected.len() > lines.len() {
        return None;
    }
    let exact_at = |idx: usize| -> bool {
        idx >= min_idx
            && idx + expected.len() <= lines.len()
            && lines[idx..idx + expected.len()]
                .iter()
                .zip(expected.iter())
                .all(|(a, b)| a == b)
    };
    if exact_at(hint) {
        return Some(hint);
    }
    for delta in 1..=100 {
        if let Some(lo) = hint.checked_sub(delta) {
            if exact_at(lo) {
                return Some(lo);
            }
        }
        let hi = hint + delta;
        if exact_at(hi) {
            return Some(hi);
        }
    }
    // Full-file unique exact match when line numbers drifted > 100 lines
    let exact_hits: Vec<usize> = (min_idx..=lines.len().saturating_sub(expected.len()))
        .filter(|&i| exact_at(i))
        .collect();
    if exact_hits.len() == 1 {
        return Some(exact_hits[0]);
    }
    // Whitespace-trimmed fallback within ±100 lines
    let trimmed_at = |idx: usize| -> bool {
        idx >= min_idx
            && idx + expected.len() <= lines.len()
            && lines[idx..idx + expected.len()]
                .iter()
                .zip(expected.iter())
                .all(|(a, b)| a.trim() == b.trim())
    };
    if trimmed_at(hint) {
        return Some(hint);
    }
    for delta in 1..=100 {
        if let Some(lo) = hint.checked_sub(delta) {
            if trimmed_at(lo) {
                return Some(lo);
            }
        }
        let hi = hint + delta;
        if trimmed_at(hi) {
            return Some(hi);
        }
    }
    None
}

// --- Codex Structured Patch (`*** Begin Patch` ... `*** End Patch`) ---

const CODEX_BEGIN_PATCH_MARKER: &str = "*** Begin Patch";
const CODEX_END_PATCH_MARKER: &str = "*** End Patch";
const CODEX_ENV_ID_MARKER: &str = "*** Environment ID:";
const CODEX_ADD_FILE_MARKER: &str = "*** Add File: ";
const CODEX_DELETE_FILE_MARKER: &str = "*** Delete File: ";
const CODEX_UPDATE_FILE_MARKER: &str = "*** Update File: ";
const CODEX_MOVE_TO_MARKER: &str = "*** Move to: ";
const CODEX_EOF_MARKER: &str = "*** End of File";
const CODEX_CHANGE_CONTEXT_MARKER: &str = "@@ ";
const CODEX_EMPTY_CHANGE_CONTEXT_MARKER: &str = "@@";

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum CodexHunk {
    AddFile {
        path: String,
        contents: String,
    },
    DeleteFile {
        path: String,
    },
    UpdateFile {
        path: String,
        move_path: Option<String>,
        chunks: Vec<CodexUpdateChunk>,
    },
}

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(crate) struct CodexUpdateChunk {
    pub(crate) change_context: Option<String>,
    pub(crate) old_lines: Vec<String>,
    pub(crate) new_lines: Vec<String>,
    pub(crate) is_end_of_file: bool,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) struct ParsedCodexPatch {
    pub(crate) hunks: Vec<CodexHunk>,
    pub(crate) environment_id: Option<String>,
}

fn looks_like_codex_patch(patch: &str) -> bool {
    let lines: Vec<&str> = patch.trim().lines().collect();
    if lines
        .first()
        .is_some_and(|l| l.trim() == CODEX_BEGIN_PATCH_MARKER)
    {
        return true;
    }
    if lines.len() >= 2
        && matches!(lines[0].trim(), "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
        && lines[1].trim() == CODEX_BEGIN_PATCH_MARKER
    {
        return true;
    }
    false
}

fn is_codex_hunk_header(trimmed: &str) -> bool {
    trimmed.starts_with(CODEX_ADD_FILE_MARKER)
        || trimmed.starts_with(CODEX_DELETE_FILE_MARKER)
        || trimmed.starts_with(CODEX_UPDATE_FILE_MARKER)
        || trimmed == CODEX_END_PATCH_MARKER
}

fn check_codex_boundaries_strict<'a>(lines: &'a [&'a str]) -> Result<&'a [&'a str], String> {
    let first = lines.first().map(|l| l.trim());
    let last = lines.last().map(|l| l.trim());
    match (first, last) {
        (Some(f), Some(l)) if f == CODEX_BEGIN_PATCH_MARKER && l == CODEX_END_PATCH_MARKER => {
            Ok(lines)
        }
        (Some(f), _) if f != CODEX_BEGIN_PATCH_MARKER => {
            Err("The first line of the patch must be '*** Begin Patch'".into())
        }
        _ => Err("The last line of the patch must be '*** End Patch'".into()),
    }
}

fn check_codex_boundaries_lenient<'a>(lines: &'a [&'a str]) -> Result<&'a [&'a str], String> {
    let strict_err = match check_codex_boundaries_strict(lines) {
        Ok(ok) => return Ok(ok),
        Err(e) => e,
    };
    if lines.len() >= 4 {
        let first = lines[0].trim();
        let last = lines[lines.len() - 1].trim();
        if matches!(first, "<<EOF" | "<<'EOF'" | "<<\"EOF\"") && last.ends_with("EOF") {
            return check_codex_boundaries_strict(&lines[1..lines.len() - 1]);
        }
    }
    Err(strict_err)
}

#[cfg(test)]
pub(crate) fn parse_codex_patch_strict(patch: &str) -> Result<ParsedCodexPatch, String> {
    parse_codex_patch_inner(patch, true)
}

pub(crate) fn parse_codex_patch(patch: &str) -> Result<ParsedCodexPatch, String> {
    parse_codex_patch_inner(patch, false)
}

fn parse_codex_patch_inner(patch: &str, strict: bool) -> Result<ParsedCodexPatch, String> {
    let raw_lines: Vec<&str> = patch.trim().lines().collect();
    let patch_lines = if strict {
        check_codex_boundaries_strict(&raw_lines)?
    } else {
        check_codex_boundaries_lenient(&raw_lines)?
    };
    if patch_lines.len() < 2 {
        return Err("The last line of the patch must be '*** End Patch'".into());
    }

    let inner = &patch_lines[1..patch_lines.len() - 1];
    let mut idx = 0usize;
    let mut environment_id: Option<String> = None;

    while idx < inner.len() && inner[idx].trim().is_empty() {
        idx += 1;
    }
    if idx < inner.len() {
        let trimmed = inner[idx].trim();
        if let Some(rest) = trimmed.strip_prefix(CODEX_ENV_ID_MARKER) {
            let env_val = rest.trim();
            if env_val.is_empty() {
                return Err("apply_patch environment_id cannot be empty".into());
            }
            environment_id = Some(env_val.to_string());
            idx += 1;
        }
    }

    let mut hunks = Vec::new();
    while idx < inner.len() {
        let trimmed = inner[idx].trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        let line_number = idx + 2; // 1-based line inside patch (line 1 is *** Begin Patch)

        if let Some(rest) = trimmed.strip_prefix(CODEX_ADD_FILE_MARKER) {
            let path = unquote_diff_path(rest.trim());
            if path.is_empty() {
                return Err(format!("invalid hunk at line {line_number}, empty add file path"));
            }
            idx += 1;
            let mut contents = String::new();
            while idx < inner.len() {
                let raw = inner[idx];
                let tr = raw.trim();
                if is_codex_hunk_header(tr) {
                    break;
                }
                if let Some(added) = raw.strip_prefix('+') {
                    contents.push_str(added);
                    contents.push('\n');
                    idx += 1;
                } else if tr.is_empty()
                    && inner[idx + 1..]
                        .iter()
                        .find(|l| !l.trim().is_empty())
                        .is_none_or(|l| is_codex_hunk_header(l.trim()))
                {
                    idx += 1;
                    break;
                } else {
                    return Err(format!(
                        "invalid hunk at line {}, expected '+' line in Add File hunk",
                        idx + 2
                    ));
                }
            }
            hunks.push(CodexHunk::AddFile { path, contents });
        } else if let Some(rest) = trimmed.strip_prefix(CODEX_DELETE_FILE_MARKER) {
            let path = unquote_diff_path(rest.trim());
            if path.is_empty() {
                return Err(format!(
                    "invalid hunk at line {line_number}, empty delete file path"
                ));
            }
            idx += 1;
            hunks.push(CodexHunk::DeleteFile { path });
        } else if let Some(rest) = trimmed.strip_prefix(CODEX_UPDATE_FILE_MARKER) {
            let path = unquote_diff_path(rest.trim());
            if path.is_empty() {
                return Err(format!(
                    "invalid hunk at line {line_number}, empty update file path"
                ));
            }
            idx += 1;
            let move_path = if idx < inner.len() {
                if let Some(mv) = inner[idx].trim().strip_prefix(CODEX_MOVE_TO_MARKER) {
                    let mv_clean = unquote_diff_path(mv.trim());
                    if mv_clean.is_empty() {
                        return Err(format!(
                            "invalid hunk at line {}, empty move target path",
                            idx + 2
                        ));
                    }
                    idx += 1;
                    Some(mv_clean)
                } else {
                    None
                }
            } else {
                None
            };

            let mut chunks = Vec::new();
            while idx < inner.len() {
                let raw = inner[idx];
                let tr = raw.trim();
                if is_codex_hunk_header(tr) {
                    break;
                }
                if tr.is_empty() {
                    idx += 1;
                    continue;
                }
                let change_context = if tr == CODEX_EMPTY_CHANGE_CONTEXT_MARKER {
                    idx += 1;
                    None
                } else if let Some(ctx_text) = tr.strip_prefix(CODEX_CHANGE_CONTEXT_MARKER) {
                    idx += 1;
                    Some(ctx_text.to_string())
                } else if chunks.is_empty()
                    && (raw.starts_with(' ') || raw.starts_with('-') || raw.starts_with('+'))
                {
                    None
                } else {
                    return Err(format!(
                        "invalid hunk at line {}, expected '@@' context header",
                        idx + 2
                    ));
                };

                let mut chunk = CodexUpdateChunk {
                    change_context,
                    old_lines: Vec::new(),
                    new_lines: Vec::new(),
                    is_end_of_file: false,
                };
                while idx < inner.len() {
                    let cline = inner[idx];
                    let ctr = cline.trim();
                    if ctr == CODEX_EOF_MARKER {
                        chunk.is_end_of_file = true;
                        idx += 1;
                        break;
                    }
                    if ctr == CODEX_EMPTY_CHANGE_CONTEXT_MARKER
                        || ctr.starts_with(CODEX_CHANGE_CONTEXT_MARKER)
                        || is_codex_hunk_header(ctr)
                    {
                        break;
                    }
                    if let Some(s) = cline.strip_prefix(' ') {
                        chunk.old_lines.push(s.to_string());
                        chunk.new_lines.push(s.to_string());
                        idx += 1;
                    } else if let Some(s) = cline.strip_prefix('-') {
                        chunk.old_lines.push(s.to_string());
                        idx += 1;
                    } else if let Some(s) = cline.strip_prefix('+') {
                        chunk.new_lines.push(s.to_string());
                        idx += 1;
                    } else if cline.is_empty() {
                        let next_is_boundary = inner[idx + 1..]
                            .iter()
                            .find(|l| !l.trim().is_empty())
                            .is_none_or(|l| {
                                let t = l.trim();
                                is_codex_hunk_header(t)
                                    || t == CODEX_EMPTY_CHANGE_CONTEXT_MARKER
                                    || t.starts_with(CODEX_CHANGE_CONTEXT_MARKER)
                            });
                        if next_is_boundary {
                            idx += 1;
                            break;
                        }
                        chunk.old_lines.push(String::new());
                        chunk.new_lines.push(String::new());
                        idx += 1;
                    } else {
                        return Err(format!(
                            "invalid hunk at line {}, unexpected line in Update File chunk",
                            idx + 2
                        ));
                    }
                }
                if !chunk.old_lines.is_empty() || !chunk.new_lines.is_empty() || chunk.is_end_of_file
                {
                    chunks.push(chunk);
                }
            }
            if chunks.is_empty() {
                return Err(format!("Update file hunk for path '{path}' is empty"));
            }
            hunks.push(CodexHunk::UpdateFile {
                path,
                move_path,
                chunks,
            });
        } else {
            return Err(format!(
                "invalid hunk at line {line_number}, '{trimmed}' is not a valid hunk header"
            ));
        }
    }

    Ok(ParsedCodexPatch {
        hunks,
        environment_id,
    })
}

fn normalize_unicode_punctuation(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

fn seek_codex_sequence(
    lines: &[String],
    pattern: &[String],
    start: usize,
    eof: bool,
) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start.min(lines.len()));
    }
    if pattern.len() > lines.len() {
        return None;
    }
    let search_start = if eof && lines.len() >= pattern.len() {
        lines.len() - pattern.len()
    } else {
        start
    };
    let max_start = lines.len() - pattern.len();

    // 1. Exact match
    for i in search_start..=max_start {
        if lines[i..i + pattern.len()] == *pattern {
            return Some(i);
        }
    }
    // 2. Right-trimmed match
    for i in search_start..=max_start {
        if lines[i..i + pattern.len()]
            .iter()
            .zip(pattern.iter())
            .all(|(a, b)| a.trim_end() == b.trim_end())
        {
            return Some(i);
        }
    }
    // 3. Fully trimmed match
    for i in search_start..=max_start {
        if lines[i..i + pattern.len()]
            .iter()
            .zip(pattern.iter())
            .all(|(a, b)| a.trim() == b.trim())
        {
            return Some(i);
        }
    }
    // 4. Unicode punctuation normalized match
    for i in search_start..=max_start {
        if lines[i..i + pattern.len()]
            .iter()
            .zip(pattern.iter())
            .all(|(a, b)| normalize_unicode_punctuation(a) == normalize_unicode_punctuation(b))
        {
            return Some(i);
        }
    }
    // If EOF-anchored search didn't find it, retry from `start`
    if eof && search_start > start {
        return seek_codex_sequence(lines, pattern, start, false);
    }
    None
}

/// Apply Codex update chunks to `original`, returning `(updated_content, touched_1based_ranges)`.
fn apply_codex_chunks(
    original: &str,
    chunks: &[CodexUpdateChunk],
) -> Result<(String, Vec<(usize, usize)>), String> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_newline = original.is_empty() || original.ends_with('\n');
    let orig_lines: Vec<String> = if original.is_empty() {
        Vec::new()
    } else {
        original.lines().map(ToString::to_string).collect()
    };

    // First locate every chunk against `orig_lines` in order so we can validate read coverage
    // against original line numbers before applying replacements!
    let mut cursor = 0usize;
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::with_capacity(chunks.len());
    let mut touched_ranges: Vec<(usize, usize)> = Vec::new();

    for chunk in chunks {
        if let Some(ctx_line) = &chunk.change_context {
            let ctx_pat = vec![ctx_line.clone()];
            let found_ctx = seek_codex_sequence(&orig_lines, &ctx_pat, cursor, false)
                .ok_or_else(|| format!("failed to find context line '{ctx_line}'"))?;
            cursor = found_ctx + 1;
        }
        if chunk.old_lines.is_empty() {
            let insert_at = if chunk.is_end_of_file {
                orig_lines.len()
            } else {
                cursor.min(orig_lines.len())
            };
            replacements.push((insert_at, 0, chunk.new_lines.clone()));
            continue;
        }
        let found = seek_codex_sequence(&orig_lines, &chunk.old_lines, cursor, chunk.is_end_of_file)
            .ok_or_else(|| {
                format!(
                    "failed to find expected lines starting with '{}'",
                    chunk.old_lines.first().map(String::as_str).unwrap_or("")
                )
            })?;
        let old_len = chunk.old_lines.len();
        touched_ranges.push((found + 1, found + old_len));
        replacements.push((found, old_len, chunk.new_lines.clone()));
        cursor = found + old_len;
    }

    let mut lines = orig_lines;
    for (pos, old_len, new_lines) in replacements.into_iter().rev() {
        lines.splice(pos..(pos + old_len), new_lines);
    }

    let mut out = lines.join(line_ending);
    if !out.is_empty() && had_trailing_newline {
        out.push_str(line_ending);
    }
    Ok((out, touched_ranges))
}

enum PlannedCodexOp {
    Write(PathBuf, String, ResourceOperation),
    Delete(PathBuf),
}

fn execute_codex_patch(ctx: &ToolContext, patch: &str, dry_run: bool) -> ToolExecutionResult {
    let parsed = match parse_codex_patch(patch) {
        Ok(p) if !p.hunks.is_empty() => p,
        Ok(_) => {
            return ToolExecutionResult::err_structured(
                "empty_patch",
                "no file hunks found in patch",
                None,
            );
        }
        Err(e) => return ToolExecutionResult::err_structured("invalid_patch", e, None),
    };

    let mut unique_targets: BTreeSet<PathBuf> = BTreeSet::new();
    for hunk in &parsed.hunks {
        match hunk {
            CodexHunk::AddFile { path, .. } | CodexHunk::DeleteFile { path } => {
                unique_targets.insert(canonicalize_nearest_ancestor(&resolve_path(
                    &ctx.workspace_root,
                    path,
                )));
            }
            CodexHunk::UpdateFile {
                path, move_path, ..
            } => {
                unique_targets.insert(canonicalize_nearest_ancestor(&resolve_path(
                    &ctx.workspace_root,
                    path,
                )));
                if let Some(mv) = move_path {
                    unique_targets.insert(canonicalize_nearest_ancestor(&resolve_path(
                        &ctx.workspace_root,
                        mv,
                    )));
                }
            }
        }
    }
    let lock_arcs: Vec<Arc<Mutex<()>>> = unique_targets
        .iter()
        .map(|p| ctx.file_locks.lock_for(p))
        .collect();
    let mut _guards = Vec::with_capacity(lock_arcs.len());
    for arc in &lock_arcs {
        _guards.push(arc.lock().unwrap());
    }

    let mut planned: Vec<PlannedCodexOp> = Vec::new();
    let mut dry_run_files: Vec<String> = Vec::new();

    for hunk in &parsed.hunks {
        match hunk {
            CodexHunk::AddFile { path, contents } => {
                let target = resolve_path(&ctx.workspace_root, path);
                if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                    && !path_within_workspace(&ctx.workspace_root, &target)
                {
                    return ToolExecutionResult::err_structured(
                        "workspace_escape",
                        format!("patch target '{}' escapes workspace boundary", target.display()),
                        None,
                    );
                }
                if target.exists() {
                    if let Err(e) = ensure_regular_file(&target) {
                        return ToolExecutionResult::err_structured("not_regular_file", e, None);
                    }
                    let existing_bytes = match fs::read(&target) {
                        Ok(b) => b,
                        Err(e) => {
                            return ToolExecutionResult::err_structured(
                                "read_error",
                                format!("cannot read {}: {e}", target.display()),
                                None,
                            );
                        }
                    };
                    let current_sha = sha256_hex(&existing_bytes);
                    if let Err(err) = ctx.file_state.verify_observed(&target, &current_sha) {
                        return coverage_err_to_result(&target, err, &current_sha);
                    }
                }
                dry_run_files.push(target.display().to_string());
                planned.push(PlannedCodexOp::Write(
                    target,
                    contents.clone(),
                    ResourceOperation::Create,
                ));
            }
            CodexHunk::DeleteFile { path } => {
                let target = resolve_path(&ctx.workspace_root, path);
                if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                    && !path_within_workspace(&ctx.workspace_root, &target)
                {
                    return ToolExecutionResult::err_structured(
                        "workspace_escape",
                        format!("patch target '{}' escapes workspace boundary", target.display()),
                        None,
                    );
                }
                if !target.exists() {
                    return ToolExecutionResult::err_structured(
                        "patch_target_missing",
                        format!("cannot delete missing file {}", target.display()),
                        None,
                    );
                }
                if let Err(e) = ensure_regular_file(&target) {
                    return ToolExecutionResult::err_structured("not_regular_file", e, None);
                }
                let existing_bytes = match fs::read(&target) {
                    Ok(b) => b,
                    Err(e) => {
                        return ToolExecutionResult::err_structured(
                            "read_error",
                            format!("cannot read {}: {e}", target.display()),
                            None,
                        );
                    }
                };
                let current_sha = sha256_hex(&existing_bytes);
                if let Err(err) = ctx.file_state.verify_observed(&target, &current_sha) {
                    return coverage_err_to_result(&target, err, &current_sha);
                }
                dry_run_files.push(target.display().to_string());
                planned.push(PlannedCodexOp::Delete(target));
            }
            CodexHunk::UpdateFile {
                path,
                move_path,
                chunks,
            } => {
                let source = resolve_path(&ctx.workspace_root, path);
                if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                    && !path_within_workspace(&ctx.workspace_root, &source)
                {
                    return ToolExecutionResult::err_structured(
                        "workspace_escape",
                        format!("patch target '{}' escapes workspace boundary", source.display()),
                        None,
                    );
                }
                if !source.exists() {
                    return ToolExecutionResult::err_structured(
                        "patch_target_missing",
                        format!("cannot update missing file {}", source.display()),
                        None,
                    );
                }
                if let Err(e) = ensure_regular_file(&source) {
                    return ToolExecutionResult::err_structured("not_regular_file", e, None);
                }
                let original = match fs::read_to_string(&source) {
                    Ok(s) => s,
                    Err(e) => {
                        return ToolExecutionResult::err_structured(
                            "read_error",
                            format!("cannot read {}: {e}", source.display()),
                            None,
                        );
                    }
                };
                let current_sha = sha256_hex(original.as_bytes());
                if let Err(err) = ctx.file_state.verify_observed(&source, &current_sha) {
                    return coverage_err_to_result(&source, err, &current_sha);
                }
                let (updated, touched_ranges) = match apply_codex_chunks(&original, chunks) {
                    Ok(res) => res,
                    Err(e) => {
                        return ToolExecutionResult::err_structured(
                            "hunk_apply_failed",
                            format!("{}: {e}", source.display()),
                            None,
                        );
                    }
                };
                for (start_line, end_line) in touched_ranges {
                    if let Err(err) = ctx.file_state.covers_line_range(
                        &source,
                        &current_sha,
                        start_line,
                        end_line,
                    ) {
                        return coverage_err_to_result(&source, err, &current_sha);
                    }
                }
                if let Some(mv) = move_path {
                    let dest = resolve_path(&ctx.workspace_root, mv);
                    if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
                        && !path_within_workspace(&ctx.workspace_root, &dest)
                    {
                        return ToolExecutionResult::err_structured(
                            "workspace_escape",
                            format!(
                                "patch move target '{}' escapes workspace boundary",
                                dest.display()
                            ),
                            None,
                        );
                    }
                    let same_file = canonicalize_nearest_ancestor(&source)
                        == canonicalize_nearest_ancestor(&dest);
                    if !same_file && dest.exists() {
                        if let Err(e) = ensure_regular_file(&dest) {
                            return ToolExecutionResult::err_structured("not_regular_file", e, None);
                        }
                        let dest_bytes = match fs::read(&dest) {
                            Ok(b) => b,
                            Err(e) => {
                                return ToolExecutionResult::err_structured(
                                    "read_error",
                                    format!("cannot read {}: {e}", dest.display()),
                                    None,
                                );
                            }
                        };
                        let dest_sha = sha256_hex(&dest_bytes);
                        if let Err(err) = ctx.file_state.verify_observed(&dest, &dest_sha) {
                            return coverage_err_to_result(&dest, err, &dest_sha);
                        }
                    }
                    dry_run_files.push(dest.display().to_string());
                    planned.push(PlannedCodexOp::Write(dest, updated, ResourceOperation::Edit));
                    if !same_file {
                        planned.push(PlannedCodexOp::Delete(source));
                    }
                } else {
                    dry_run_files.push(source.display().to_string());
                    planned.push(PlannedCodexOp::Write(
                        source,
                        updated,
                        ResourceOperation::Edit,
                    ));
                }
            }
        }
    }

    if dry_run {
        return ToolExecutionResult::ok_structured(
            json!({"dry_run": true, "files": dry_run_files}),
            format!("Dry-run validated patch for {} file(s)", dry_run_files.len()),
        );
    }

    let mut effects = Vec::new();
    for op in planned {
        let res = match op {
            PlannedCodexOp::Write(target, content, op_hint) => {
                FileMutationPipeline::write_bytes(ctx, &target, content.as_bytes(), op_hint)
            }
            PlannedCodexOp::Delete(target) => FileMutationPipeline::delete_file(ctx, &target),
        };
        match res {
            Ok(eff) => effects.push(eff),
            Err(e) => return ToolExecutionResult::err_structured("patch_write_error", e, None),
        }
    }
    let count = effects.len();
    ToolExecutionResult::ok_structured(
        json!({"dry_run": false, "files_changed": count, "effects": effects}),
        format!("Applied patch to {count} file(s)"),
    )
    .with_effects(effects)
}

// --- 5. delete_file ---

pub struct DeleteFileTool;

impl ToolHandler for DeleteFileTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "delete_file".into(),
                description: "Delete a file and return its authoritative pre-delete SHA-256 transition.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" }
                    },
                    "required": ["path"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesWrite,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'path'", None);
        };
        let path = resolve_path(&ctx.workspace_root, raw_path);
        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();
        match FileMutationPipeline::delete_file(ctx, &path) {
            Ok(effect) => ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(),
                    "transition": effect.transition
                }),
                format!("Deleted {}", path.display()),
            )
            .with_effects(vec![effect]),
            Err(e) => ToolExecutionResult::err_structured("delete_error", e, None),
        }
    }
}
