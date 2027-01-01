// SPDX-License-Identifier: AGPL-3.0-only
//! Unified `FileMutationPipeline` + `FileAccessState` + `FileLockRegistry` + core file tools:
//! `read_file`, `write_file`, `edit_file`, `apply_patch`, `delete_file`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use nola_types::{
    sha256_hex, CapabilityDomain, ContentVersion, PermissionProfile, ResourceEffect,
    ResourceOperation, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};

use crate::binary_docs::read_with_options;
use crate::{ToolContext, ToolHandler};

pub(crate) const MAX_READ_TEXT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_READ_LINE_CHARS: usize = 2_000;
const MAX_READ_RESPONSE_BYTES: usize = 18 * 1024;

pub(crate) type ToolResult<T> = Result<T, ToolExecutionResult>;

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

pub(crate) fn err_res(code: &str, msg: impl Into<String>) -> ToolExecutionResult {
    ToolExecutionResult::err_structured(code, msg, None)
}

pub(crate) fn req_str<'a>(args: &'a Value, key: &str, msg: impl Into<String>) -> ToolResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| err_res("missing_param", msg))
}

fn arg_bool(args: &Value, key: &str) -> bool { args.get(key).and_then(Value::as_bool).unwrap_or(false) }
fn arg_usize(args: &Value, key: &str) -> Option<usize> { args.get(key).and_then(Value::as_u64).map(|n| n as usize) }
fn arg_pos_usize(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).filter(|&n| n > 0).map(|n| n as usize)
}

fn core_spec(name: &str, description: &str, domain: CapabilityDomain, read_only: bool, parameters: Value) -> ToolSpec {
    ToolSpec {
        schema: ToolSchema { name: name.into(), description: description.into(), parameters },
        tier: ToolTier::Core,
        domain,
        read_only,
    }
}

fn within_workspace_allowed(ctx: &ToolContext, path: &Path) -> bool {
    ctx.permission_profile == PermissionProfile::AllowAll || path_within_workspace(&ctx.workspace_root, path)
}

pub(crate) fn check_workspace_boundary(ctx: &ToolContext, path: &Path, code: &str, label: &str) -> ToolResult<()> {
    if !within_workspace_allowed(ctx, path) {
        return Err(err_res(code, format!("{label} '{}' escapes workspace boundary", path.display())));
    }
    Ok(())
}

fn resolve_patch_target(ctx: &ToolContext, raw: &str, label: &str) -> ToolResult<PathBuf> {
    let target = resolve_path(&ctx.workspace_root, raw);
    check_workspace_boundary(ctx, &target, "workspace_escape", label)?;
    Ok(target)
}

fn bounded_read_to_result(path: &Path, io_code: &str) -> ToolResult<(fs::Metadata, Vec<u8>)> {
    read_regular_file_bounded(path, MAX_READ_TEXT_BYTES).map_err(|err| match err {
        BoundedReadError::NotRegularFile(m) => err_res("not_regular_file", m),
        BoundedReadError::TooLarge(m) => err_res("file_too_large", m),
        BoundedReadError::Io(m) => err_res(io_code, m),
    })
}

fn check_observed_regular_file(ctx: &ToolContext, path: &Path) -> ToolResult<()> {
    let (_, bytes) = bounded_read_to_result(path, "read_error")?;
    let sha = sha256_hex(&bytes);
    ctx.file_state
        .verify_observed(path, &sha)
        .map_err(|err| coverage_err_to_result(path, err, &sha, "patching"))
}

fn read_observed_regular_string(ctx: &ToolContext, path: &Path) -> ToolResult<(String, String)> {
    let (_, bytes) = bounded_read_to_result(path, "read_error")?;
    let text = String::from_utf8(bytes)
        .map_err(|e| err_res("read_error", format!("cannot read {}: {e}", path.display())))?;
    let sha = sha256_hex(text.as_bytes());
    ctx.file_state
        .verify_observed(path, &sha)
        .map_err(|err| coverage_err_to_result(path, err, &sha, "patching"))?;
    Ok((text, sha))
}

pub(crate) fn lock_paths_sorted(ctx: &ToolContext, targets: BTreeSet<PathBuf>) -> Vec<Arc<Mutex<()>>> {
    targets.iter().map(|p| ctx.file_locks.lock_for(p)).collect()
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
    ModifiedExternally { last_seen_sha256: String, current_sha256: String },
    RangeNotRead { start_line: usize, end_line: usize },
}

#[derive(Clone, Debug)]
struct FileAccessRecord {
    sha256: String,
    full_coverage: bool,
    line_ranges: Vec<(usize, usize)>,
}

/// Tracks SHA-256 digests and read line-range coverage of files observed via `read_file`
/// or authored by tools within the session.
#[derive(Default)]
pub struct FileAccessState {
    records: Mutex<BTreeMap<PathBuf, FileAccessRecord>>,
}

impl FileAccessState {
    fn key(path: &Path) -> PathBuf { canonicalize_nearest_ancestor(path) }

    pub fn record(&self, path: &Path, sha256: String) { self.record_full_access(path, sha256); }

    pub fn record_full_access(&self, path: &Path, sha256: String) {
        if let Ok(mut g) = self.records.lock() {
            let full_coverage = !sha256.is_empty();
            g.insert(Self::key(path), FileAccessRecord { sha256, full_coverage, line_ranges: Vec::new() });
        }
    }

    pub fn record_line_range(&self, path: &Path, sha256: String, start_line: usize, end_line: usize, is_full: bool) {
        if sha256.is_empty() { return; }
        if let Ok(mut g) = self.records.lock() {
            let entry = g.entry(Self::key(path)).or_insert_with(|| FileAccessRecord {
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

    fn verify_record<'a>(
        records: &'a BTreeMap<PathBuf, FileAccessRecord>, path: &Path, current_sha: &str,
    ) -> Result<&'a FileAccessRecord, FileCoverageError> {
        let Some(rec) = records.get(&Self::key(path)).filter(|r| !r.sha256.is_empty()) else {
            return Err(FileCoverageError::Unread);
        };
        if rec.sha256 != current_sha {
            return Err(FileCoverageError::ModifiedExternally {
                last_seen_sha256: rec.sha256.clone(),
                current_sha256: current_sha.to_string(),
            });
        }
        Ok(rec)
    }

    pub fn verify_observed(&self, path: &Path, current_sha: &str) -> Result<(), FileCoverageError> {
        Self::verify_record(&self.records.lock().unwrap(), path, current_sha).map(|_| ())
    }

    pub fn covers_line_range(&self, path: &Path, current_sha: &str, start_line: usize, end_line: usize) -> Result<(), FileCoverageError> {
        let guard = self.records.lock().unwrap();
        let rec = Self::verify_record(&guard, path, current_sha)?;
        if rec.full_coverage || start_line == 0 || end_line < start_line
            || rec.line_ranges.iter().any(|&(s, e)| s <= start_line && e >= end_line)
        {
            return Ok(());
        }
        Err(FileCoverageError::RangeNotRead { start_line, end_line })
    }
}

fn merge_line_ranges(ranges: &mut Vec<(usize, usize)>) {
    if ranges.len() <= 1 { return; }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges.drain(..) {
        if let Some(last) = merged.last_mut().filter(|last| s <= last.1.saturating_add(1)) {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    *ranges = merged;
}

/// Resolve `raw_path` relative to `workspace_root` cleanly.
pub fn resolve_path(workspace_root: &Path, raw_path: &str) -> PathBuf {
    let p = Path::new(raw_path);
    normalize_lexically(&if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) })
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => { out.pop(); }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Canonicalize `path` and, on Windows, strip the `\\?\` verbatim prefix for short drive paths.
pub fn canonicalize_clean(path: &Path) -> io::Result<PathBuf> {
    Ok(strip_windows_verbatim_prefix(fs::canonicalize(path)?))
}

#[cfg(windows)]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else { return path };
    if let Some(unc_rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc_rest}"));
    }
    if let Some(drive_rest) = s.strip_prefix(r"\\?\") {
        let b = drive_rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && drive_rest.len() < 260 {
            return PathBuf::from(drive_rest);
        }
    }
    path
}

#[cfg(not(windows))]
#[inline]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf { path }

/// Canonicalize the nearest existing ancestor + remaining tail so symlink escape checks
/// work even for not-yet-created files or paths containing `..` after a symlink.
pub fn canonicalize_nearest_ancestor(path: &Path) -> PathBuf {
    if let Ok(existing) = canonicalize_clean(path) { return existing; }
    let normalized = normalize_lexically(path);
    let (mut ancestor, mut tail) = (normalized.as_path(), Vec::new());
    loop {
        if let Ok(mut full) = canonicalize_clean(ancestor) {
            for seg in tail.into_iter().rev() { full.push(seg); }
            return normalize_lexically(&full);
        }
        let (Some(name), Some(parent)) = (ancestor.file_name(), ancestor.parent()) else { return normalized };
        tail.push(name.to_os_string());
        ancestor = parent;
    }
}

/// Verify that an existing path resolves to a regular file (never a FIFO, socket, dir, or device).
pub fn ensure_regular_file(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::metadata(path).map_err(|e| format!("failed to inspect '{}': {e}", path.display()))?;
    let ft = meta.file_type();
    if ft.is_file() { return Ok(meta); }
    if ft.is_dir() { return Err(format!("path is a directory, not a regular file: {}", path.display())); }
    #[cfg(unix)]
    let kind = {
        use std::os::unix::fs::FileTypeExt;
        if ft.is_fifo() { "named pipe (FIFO)" }
        else if ft.is_socket() { "Unix socket" }
        else if ft.is_char_device() { "character device" }
        else if ft.is_block_device() { "block device" }
        else { "special non-regular file" }
    };
    #[cfg(not(unix))]
    let kind = "non-regular file";
    Err(format!("refusing to read/modify {kind} '{}': only regular files are supported", path.display()))
}

/// Returns true iff `target` (after resolving symlinks on its nearest existing ancestor)
/// resides inside `workspace_root`.
pub fn path_within_workspace(workspace_root: &Path, target: &Path) -> bool {
    let root = canonicalize_clean(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    path_starts_with(&canonicalize_nearest_ancestor(target), &root)
}

fn path_starts_with(resolved: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let (mut rc, mut tc) = (root.components(), resolved.components());
        loop {
            match (rc.next(), tc.next()) {
                (None, _) => return true,
                (Some(_), None) => return false,
                (Some(r), Some(t)) => {
                    if !r.as_os_str().to_string_lossy().eq_ignore_ascii_case(&t.as_os_str().to_string_lossy()) {
                        return false;
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    resolved.starts_with(root)
}

/// Absolute external paths are subject to the normal file-access policy. A
/// workspace-relative read must not silently redirect to an external file.
pub(crate) fn resolve_read_path(ctx: &ToolContext, raw: &str) -> ToolResult<PathBuf> {
    let path = resolve_path(&ctx.workspace_root, raw);
    let resolved = canonicalize_clean(&path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            err_res("not_found", format!("path does not exist: {}", path.display()))
        } else {
            err_res("io_error", format!("cannot resolve '{}': {e}", path.display()))
        }
    })?;
    if ctx.permission_profile != PermissionProfile::AllowAll {
        let root = canonicalize_clean(&ctx.workspace_root).unwrap_or_else(|_| ctx.workspace_root.clone());
        if !path_starts_with(&resolved, &root)
            && (!Path::new(raw).is_absolute() || path_starts_with(&path, &ctx.workspace_root) || path_starts_with(&path, &root))
        {
            return Err(err_res("workspace_escape", format!("read target '{}' escapes workspace boundary", path.display())));
        }
    }
    Ok(resolved)
}

#[derive(Debug)]
pub enum BoundedReadError {
    NotRegularFile(String),
    TooLarge(String),
    Io(String),
}

impl std::fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRegularFile(m) | Self::TooLarge(m) | Self::Io(m) => f.write_str(m),
        }
    }
}

impl BoundedReadError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::NotRegularFile(m) | Self::TooLarge(m) | Self::Io(m) => m,
        }
    }
}

fn check_size_limit(path: &Path, len: u64, max_bytes: u64) -> Result<(), BoundedReadError> {
    if len > max_bytes {
        return Err(BoundedReadError::TooLarge(format!(
            "file '{}' is {len} bytes (exceeds {max_bytes} byte text limit)",
            path.display()
        )));
    }
    Ok(())
}

/// Check both the path and the open file. Nonblocking mode also prevents a
/// concurrent replacement with a named pipe from hanging a worker on open.
pub fn open_regular_file_bounded(path: &Path, max_bytes: u64) -> Result<(fs::Metadata, fs::File), BoundedReadError> {
    let meta = ensure_regular_file(path).map_err(BoundedReadError::NotRegularFile)?;
    check_size_limit(path, meta.len(), max_bytes)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| BoundedReadError::Io(format!("failed to open '{}': {e}", path.display())))?;
    let fmeta = file.metadata().map_err(|e| BoundedReadError::Io(format!("failed to fstat '{}': {e}", path.display())))?;
    if !fmeta.file_type().is_file() {
        return Err(BoundedReadError::NotRegularFile(format!(
            "refusing to read/modify non-regular file '{}': only regular files are supported",
            path.display()
        )));
    }
    check_size_limit(path, fmeta.len(), max_bytes)?;
    Ok((fmeta, file))
}

/// Bound the read itself as well, in case the file grows after opening.
pub fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> Result<(fs::Metadata, Vec<u8>), BoundedReadError> {
    let (fmeta, file) = open_regular_file_bounded(path, max_bytes)?;
    let mut buf = Vec::with_capacity((fmeta.len() as usize).min(64 * 1024));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| BoundedReadError::Io(format!("failed to read '{}': {e}", path.display())))?;
    if buf.len() as u64 > max_bytes {
        return Err(BoundedReadError::TooLarge(format!(
            "file '{}' exceeded {max_bytes} byte text limit while reading",
            path.display()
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
    pub fn write_bytes(ctx: &ToolContext, path: &Path, new_bytes: &[u8], op_hint: ResourceOperation) -> Result<ResourceEffect, String> {
        if !within_workspace_allowed(ctx, path) {
            return Err(format!("write target '{}' escapes workspace boundary", path.display()));
        }
        let existing = write_target(path, false).map_err(|(_, message)| message)?;
        Self::write_observed(ctx, path, new_bytes, op_hint, existing, sha256_hex(new_bytes))
            .map_err(|error| format!("failed to commit file {}: {error}", path.display()))
    }

    fn write_observed(
        ctx: &ToolContext, path: &Path, new_bytes: &[u8], op_hint: ResourceOperation,
        existing: Option<ExistingFile>, after_sha: String,
    ) -> io::Result<ResourceEffect> {
        let before = existing.as_ref().map(|file| ContentVersion::Sha256(file.sha256.clone()));
        let after = ContentVersion::Sha256(after_sha.clone());
        if before.as_ref() == Some(&after) {
            ctx.file_state.record_full_access(path, after_sha);
            return Ok(ResourceEffect { uri: path.display().to_string(), operation: op_hint, transition: VersionTransition::Unchanged { version: after } });
        }
        if !within_workspace_allowed(ctx, path) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "write target escapes workspace boundary"));
        }
        Self::commit_bytes(path, new_bytes, existing.as_ref().map(|file| &file.permissions))?;
        ctx.file_state.record_full_access(path, after_sha);
        let (operation, transition) = match before {
            None => (ResourceOperation::Create, VersionTransition::Created { after }),
            Some(b) => (
                if op_hint == ResourceOperation::Create { ResourceOperation::Edit } else { op_hint },
                VersionTransition::Modified { before: b, after },
            ),
        };
        Ok(ResourceEffect { uri: path.display().to_string(), operation, transition })
    }

    fn commit_bytes(path: &Path, bytes: &[u8], replace: Option<&fs::Permissions>) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        if replace.is_none() {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o666));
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
        if !within_workspace_allowed(ctx, path) {
            return Err(format!("delete target '{}' escapes workspace boundary", path.display()));
        }
        let (_, before_bytes) = read_regular_file_bounded(path, MAX_READ_TEXT_BYTES)
            .map_err(|e| format!("cannot read file before delete: {}", e.into_message()))?;
        let before = ContentVersion::Sha256(sha256_hex(&before_bytes));
        fs::remove_file(path).map_err(|e| format!("failed to delete file: {e}"))?;
        ctx.file_state.record(path, String::new());
        Ok(ResourceEffect { uri: path.display().to_string(), operation: ResourceOperation::Delete, transition: VersionTransition::Deleted { before } })
    }
}

// --- 1. read_file ---

pub struct ReadFileTool;

impl ToolHandler for ReadFileTool {
    fn spec(&self) -> ToolSpec {
        core_spec(
            "read_file",
            "Read UTF-8 text files (1-based line or byte ranges) or natively inspect images (PNG/JPEG/WebP/GIF as visual input), PDFs (.pdf, with page rendering), DOC/DOCX, PPT/PPTX (slide order and speaker notes), spreadsheets (.xlsx/.xls/.ods), and audio.",
            CapabilityDomain::FilesRead,
            true,
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to workspace, absolute path or the exact attachment:// ID from this conversation" },
                    "start_line": { "type": "integer", "description": "1-based start line (default 1)" },
                    "end_line": { "type": "integer", "description": "1-based inclusive end line (default start_line + 399)" },
                    "start_byte": { "type": "integer", "description": "Optional 0-based UTF-8 byte offset for byte-range reading" },
                    "max_bytes": { "type": "integer", "description": "Optional maximum bytes to return for byte-range reading" },
                    "page": { "type": "integer", "description": "1-based PDF page or PPT/PPTX slide. For PDF query, first page to search; follow next_page for further matches." },
                    "query": { "type": "string", "description": "Optional literal text to locate in a PDF, DOC/DOCX or PPT/PPTX. Case insensitive, up to 10 excerpts. Search PDF selectable text in 100-page batches. Empty for normal read." },
                    "image_index": { "type": "integer", "description": "1-based embedded image number from a DOCX/PPTX read. Keep the same page selection. Sends that image to vision. Use 0 or omit for text. Do not combine with query." }
                },
                "required": ["path"]
            }),
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_inner(ctx, args).unwrap_or_else(|e| e)
    }
}

impl ReadFileTool {
    fn execute_inner(&self, ctx: &ToolContext, args: Value) -> ToolResult<ToolExecutionResult> {
        let raw_path = req_str(&args, "path", "missing required 'path'")?;
        if raw_path.starts_with("attachment://") {
            let text = ctx.attachment_text.get(raw_path).ok_or_else(|| {
                err_res("not_found", "Attachment unavailable in this conversation. Ask the user to reattach the file.")
            })?;
            return crate::binary_docs::search::read_attachment(text, &args);
        }
        let path = resolve_read_path(ctx, raw_path)?;
        if path.is_dir() {
            return Err(err_res("is_directory", format!("path is a directory, use list_dir instead: {}", path.display())));
        }
        ensure_regular_file(&path).map_err(|e| err_res("not_regular_file", e))?;
        let query = args.get("query").and_then(Value::as_str).unwrap_or_default();
        if let Some(binary_res) = read_with_options(&path, arg_pos_usize(&args, "page"), 200, query, arg_pos_usize(&args, "image_index")) {
            return Ok(binary_res);
        }
        let (_, bytes) = bounded_read_to_result(&path, "io_error")?;
        let digest = sha256_hex(&bytes);
        let decoded = crate::binary_docs::decode_document_text(&bytes)
            .or_else(|| crate::binary_docs::decode_older_text(&path.to_string_lossy(), &bytes).map(std::borrow::Cow::Owned));
        if decoded.is_none() && looks_binary(&bytes) {
            return Err(ToolExecutionResult::err_structured(
                "binary_file",
                format!(
                    "file '{}' appears to be binary ({} bytes, sha256={}); use bash (file/hexdump/strings) to inspect",
                    path.display(), bytes.len(), &digest[..16]
                ),
                Some(json!({"path": path.display().to_string(), "bytes": bytes.len(), "sha256": digest})),
            ));
        }

        let text = decoded.unwrap_or_else(|| String::from_utf8_lossy(&bytes));
        // Strict tool schemas may emit `0` for omitted optional integer fields; treat 0 as unset.
        let start_byte_opt = arg_usize(&args, "start_byte");
        let max_bytes_opt = arg_pos_usize(&args, "max_bytes");
        if max_bytes_opt.is_some() || start_byte_opt.is_some_and(|sb| sb > 0) {
            let max_bytes = max_bytes_opt.unwrap_or(MAX_READ_RESPONSE_BYTES).clamp(1, MAX_READ_RESPONSE_BYTES);
            let total_bytes = text.len();
            let (slice, actual_start, next_start) =
                crate::output_store::utf8_byte_slice(&text, start_byte_opt.unwrap_or(0), max_bytes);
            let start_ln = byte_offset_to_line(&text, actual_start);
            let end_ln = byte_offset_to_line(&text, next_start.saturating_sub(1).max(actual_start));
            ctx.file_state.record_line_range(&path, digest.clone(), start_ln, end_ln, actual_start == 0 && next_start >= total_bytes);
            return Ok(ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(), "sha256": digest,
                    "start_byte": actual_start, "bytes_returned": slice.len(),
                    "next_start_byte": next_start, "total_bytes": total_bytes,
                    "truncated": next_start < total_bytes, "content": slice
                }),
                format!("Read {} (bytes {actual_start}-{next_start} of {total_bytes})", path.display()),
            ));
        }

        let lines: Vec<&str> = text.lines().collect();
        let total_lines = lines.len();
        let start = arg_usize(&args, "start_line").map(|n| n.max(1)).unwrap_or(1);
        let clamped_start = if total_lines == 0 { 1 } else { start.min(total_lines) };
        let requested_end = arg_pos_usize(&args, "end_line")
            .map(|n| n.max(clamped_start))
            .unwrap_or_else(|| clamped_start.saturating_add(399))
            .min(total_lines.max(1));

        let (mut rendered, mut bytes_used, mut actual_end, mut byte_capped) = (Vec::new(), 0usize, 0usize, false);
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
        let truncated = byte_capped || (total_lines > 0 && start <= total_lines && actual_end < total_lines);
        let is_full = total_lines == 0 || (!truncated && start <= 1);
        if !(actual_end == 0 && total_lines > 0) {
            ctx.file_state.record_line_range(&path, digest.clone(), clamped_start, actual_end.max(clamped_start), is_full);
        }

        Ok(ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(), "sha256": digest,
                "start_line": start, "end_line": actual_end, "total_lines": total_lines,
                "truncated": truncated, "content": rendered.join("\n")
            }),
            format!("Read {} (lines {start}-{actual_end} of {total_lines})", path.display()),
        ))
    }
}

// --- 2. write_file ---

pub struct WriteFileTool;

impl ToolHandler for WriteFileTool {
    fn spec(&self) -> ToolSpec {
        core_spec(
            "write_file",
            "Create or overwrite a UTF-8 file atomically (guards against blind overwrites of unread/externally-modified files; supports expected_sha256 and dry_run) and return its SHA-256 version transition.",
            CapabilityDomain::FilesWrite,
            false,
            json!({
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
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_inner(ctx, args).unwrap_or_else(|e| e)
    }
}

impl WriteFileTool {
    fn execute_inner(&self, ctx: &ToolContext, args: Value) -> ToolResult<ToolExecutionResult> {
        let raw_path = req_str(&args, "path", "missing required 'path'")?;
        let content = req_str(&args, "content", "missing required 'content'")?;
        let expected_sha256 = args.get("expected_sha256").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let dry_run = arg_bool(&args, "dry_run");
        let path = resolve_path(&ctx.workspace_root, raw_path);
        check_workspace_boundary(ctx, &path, "write_error", "write target")?;

        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();

        let create_only = match args.get("create_only") {
            None => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => return Err(err_res("invalid_param", "create_only must be a boolean")),
        };
        if create_only && expected_sha256.is_some() {
            return Err(err_res("invalid_param", "create_only conflicts with expected_sha256"));
        }
        let existing = write_target(&path, create_only).map_err(|(code, msg)| err_res(code, msg))?;
        let existing_sha = existing.as_ref().map(|file| file.sha256.as_str());
        let new_sha = sha256_hex(content.as_bytes());

        if let Some(expected) = expected_sha256 {
            if existing_sha != Some(expected) {
                return Err(ToolExecutionResult::err_structured(
                    "existing_file_version_mismatch",
                    format!(
                        "existing file version mismatch for {}: expected sha256 '{expected}', actual '{}'",
                        path.display(), existing_sha.unwrap_or("<missing>")
                    ),
                    Some(json!({"path": path.display().to_string(), "expected_sha256": expected, "actual_sha256": existing_sha})),
                ));
            }
        } else if let Some(disk_sha) = existing_sha.filter(|&s| s != new_sha) {
            match ctx.file_state.verify_observed(&path, disk_sha) {
                Ok(()) | Err(FileCoverageError::RangeNotRead { .. }) => {}
                Err(FileCoverageError::Unread) => {
                    return Err(ToolExecutionResult::err_structured(
                        "existing_file_version_required",
                        format!(
                            "cannot overwrite unread existing file {} without expected_sha256 (current sha256: {disk_sha}); read the file first or pass expected_sha256",
                            path.display()
                        ),
                        Some(json!({"path": path.display().to_string(), "actual_sha256": disk_sha})),
                    ));
                }
                Err(err @ FileCoverageError::ModifiedExternally { .. }) => {
                    return Err(coverage_err_to_result(&path, err, disk_sha, "writing"));
                }
            }
        }

        let (bytes, lines) = (content.len(), content.lines().count());
        if dry_run {
            let after = ContentVersion::Sha256(new_sha.clone());
            let transition = match existing_sha {
                None => VersionTransition::Created { after },
                Some(b) if b == new_sha => VersionTransition::Unchanged { version: after },
                Some(b) => VersionTransition::Modified { before: ContentVersion::Sha256(b.to_owned()), after },
            };
            return Ok(ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(), "dry_run": true, "would_change": transition.changed(),
                    "bytes": bytes, "lines": lines, "sha256": new_sha, "transition": transition
                }),
                format!("Dry-run write {} ({bytes} bytes, {lines} lines, sha256: {new_sha})", path.display()),
            ));
        }

        let effect = FileMutationPipeline::write_observed(
            ctx, &path, content.as_bytes(), ResourceOperation::Create, existing, new_sha.clone(),
        )
        .map_err(|error| {
            let code = if error.kind() == io::ErrorKind::AlreadyExists { "already_exists" } else { "write_error" };
            err_res(code, error.to_string())
        })?;
        Ok(ToolExecutionResult::ok_structured(
            json!({"path": path.display().to_string(), "bytes": bytes, "lines": lines, "sha256": new_sha, "transition": effect.transition}),
            format!("Wrote {} ({bytes} bytes, {lines} lines, sha256: {new_sha})", path.display()),
        )
        .with_effects(vec![effect]))
    }
}

// --- 3. edit_file ---

pub struct EditFileTool;

impl ToolHandler for EditFileTool {
    fn spec(&self) -> ToolSpec {
        core_spec(
            "edit_file",
            "Replace exact text (or whitespace-tolerant block) in an existing file after reading it. Supports single edit (old_text/new_text) or atomic batch edits via `edits: [{old_text, new_text}]`.",
            CapabilityDomain::FilesWrite,
            false,
            json!({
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
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_inner(ctx, args).unwrap_or_else(|e| e)
    }
}

impl EditFileTool {
    fn execute_inner(&self, ctx: &ToolContext, args: Value) -> ToolResult<ToolExecutionResult> {
        let raw_path = req_str(&args, "path", "missing required 'path'")?;
        struct PendingEdit { old_text: String, new_text: String, replace_all: bool, expected: Option<usize> }
        let parse_edit = |item: &Value, pfx: &str, def_all: bool, def_exp: Option<usize>| -> ToolResult<PendingEdit> {
            let old_msg = if pfx.is_empty() { "missing required 'old_text' (or 'edits' array)".into() } else { format!("{pfx} missing required 'old_text'") };
            let new_msg = if pfx.is_empty() { "missing required 'new_text'".into() } else { format!("{pfx} missing required 'new_text'") };
            let old_t = req_str(item, "old_text", old_msg)?;
            let new_t = req_str(item, "new_text", new_msg)?;
            if old_t.is_empty() {
                let name = if pfx.is_empty() { "old_text".into() } else { format!("{pfx}.old_text") };
                return Err(err_res("invalid_param", format!("{name} must be non-empty")));
            }
            Ok(PendingEdit {
                old_text: old_t.to_string(),
                new_text: new_t.to_string(),
                replace_all: item.get("replace_all").and_then(Value::as_bool).unwrap_or(def_all),
                expected: arg_usize(item, "expected_replacements").or(def_exp),
            })
        };
        let default_replace_all = arg_bool(&args, "replace_all");
        let default_expected = arg_usize(&args, "expected_replacements");
        let pending_edits: Vec<PendingEdit> = if let Some(arr) = args.get("edits").and_then(Value::as_array) {
            if arr.is_empty() {
                return Err(err_res("invalid_param", "'edits' array must be non-empty"));
            }
            arr.iter()
                .enumerate()
                .map(|(i, item)| parse_edit(item, &format!("edits[{i}]"), default_replace_all, None))
                .collect::<ToolResult<Vec<_>>>()?
        } else {
            vec![parse_edit(&args, "", default_replace_all, default_expected)?]
        };

        let path = resolve_path(&ctx.workspace_root, raw_path);
        check_workspace_boundary(ctx, &path, "write_error", "edit target")?;

        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();

        let (metadata, raw_bytes) = bounded_read_to_result(&path, "read_error")?;
        let original = String::from_utf8(raw_bytes)
            .map_err(|e| err_res("read_error", format!("cannot read {}: {e}", path.display())))?;
        let current_sha = sha256_hex(original.as_bytes());
        if let Err(err) = ctx.file_state.verify_observed(&path, &current_sha) {
            if !matches!(err, FileCoverageError::RangeNotRead { .. }) {
                return Err(coverage_err_to_result(&path, err, &current_sha, "editing"));
            }
        }

        let mut updated = original;
        let (mut total_replaced, mut last_match_mode, mut last_line_hint) = (0usize, "exact", json!({}));
        let mut edit_ranges = Vec::with_capacity(pending_edits.len());
        let is_batch = pending_edits.len() > 1;
        for (idx, edit) in pending_edits.iter().enumerate() {
            match apply_text_edit(&updated, &edit.old_text, &edit.new_text, edit.replace_all, edit.expected) {
                Ok((next_text, count, mode, hint)) => {
                    updated = next_text;
                    total_replaced += count;
                    last_match_mode = mode;
                    last_line_hint = hint.clone();
                    edit_ranges.push(hint);
                }
                Err(mut err) => {
                    if is_batch {
                        if let nola_types::ToolModelPayload::Structured { ref mut model_data, ref mut ui_summary } = err.payload {
                            let hint = model_data
                                .pointer("/details/closest_match")
                                .and_then(|cm| Some((cm.get("start_line")?.as_u64()?, cm.get("end_line")?.as_u64()?)))
                                .map(|(s, e)| format!(" (closest match: L{s}-L{e})"))
                                .unwrap_or_default();
                            if let Some(obj) = model_data.as_object_mut() {
                                obj.insert("failed_edit_index".into(), json!(idx));
                                obj.insert("edits_applied_before_abort".into(), json!(0));
                            }
                            *ui_summary = format!("edits[{idx}] failed (atomic abort): {ui_summary}{hint}");
                        }
                    }
                    return Err(err);
                }
            }
        }
        let line_hint = if is_batch { json!(edit_ranges) } else { last_line_hint };
        let existing = ExistingFile { permissions: metadata.permissions(), sha256: current_sha };
        let after_sha = sha256_hex(updated.as_bytes());
        let effect = FileMutationPipeline::write_observed(
            ctx, &path, updated.as_bytes(), ResourceOperation::Edit, Some(existing), after_sha.clone(),
        )
        .map_err(|e| err_res("write_error", format!("failed to commit file {}: {e}", path.display())))?;
        Ok(ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(), "replacements": total_replaced,
                "match_mode": last_match_mode, "changed_lines": line_hint,
                "sha256": after_sha, "transition": effect.transition
            }),
            format!("Edited {} ({total_replaced} replacement(s), {last_match_mode})", path.display()),
        )
        .with_effects(vec![effect]))
    }
}

fn match_lines_preview(text: &str, positions: &[usize]) -> Vec<usize> {
    positions.iter().take(20).map(|&off| byte_offset_to_line(text, off)).collect()
}

fn ambiguous_match_err(original: &str, positions: &[usize], hint_replace_all: bool) -> ToolExecutionResult {
    let match_lines = match_lines_preview(original, positions);
    let suffix = if hint_replace_all { " or set replace_all=true" } else { "" };
    ToolExecutionResult::err_structured(
        "ambiguous_match",
        format!("old_text matched {} locations at line(s) {match_lines:?}; provide more context{suffix}", positions.len()),
        Some(json!({"found": positions.len(), "match_lines": match_lines})),
    )
}

fn crlf_pair(original: &str, old_text: &str, new_text: &str) -> Option<(String, String)> {
    (original.contains("\r\n") && !old_text.contains("\r\n")).then(|| {
        (old_text.replace('\n', "\r\n"), new_text.replace("\r\n", "\n").replace('\n', "\r\n"))
    })
}

fn edit_not_found_err(original: &str, old_text: &str) -> ToolExecutionResult {
    ToolExecutionResult::err_structured(
        "not_found",
        "old_text not found in file (checked exact, CRLF, and whitespace-trimmed line match)",
        find_closest_match_snippet(original, old_text),
    )
}

fn try_substring_edit(
    original: &str,
    needle: &str,
    replacement: &str,
    display_new_lines: usize,
    replace_all: bool,
    expected: Option<usize>,
    mode: &'static str,
) -> Option<ToolResult<(String, usize, &'static str, Value)>> {
    let positions: Vec<usize> = original.match_indices(needle).map(|(i, _)| i).collect();
    let count = positions.len();
    if count == 0 {
        return None;
    }
    if let Some(exp) = expected {
        if count != exp {
            let match_lines = match_lines_preview(original, &positions);
            return Some(Err(ToolExecutionResult::err_structured(
                "replacement_count_mismatch",
                format!("expected {exp} matches but found {count} at line(s) {match_lines:?}"),
                Some(json!({"found": count, "expected": exp, "match_lines": match_lines})),
            )));
        }
    } else if !replace_all && count > 1 {
        return Some(Err(ambiguous_match_err(original, &positions, true)));
    }
    let first_line = byte_offset_to_line(original, positions[0]);
    let do_all = replace_all || expected.is_some_and(|e| e > 1);
    let out = if do_all { original.replace(needle, replacement) } else { original.replacen(needle, replacement, 1) };
    Some(Ok((
        out,
        if do_all { count } else { 1 },
        mode,
        json!({"start_line": first_line, "end_line": first_line + display_new_lines.saturating_sub(1)}),
    )))
}

/// Shared 3-tier replacement engine (exact -> CRLF-normalized -> indent-preserving trimmed block).
pub(crate) fn apply_text_edit(
    original: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
    expected: Option<usize>,
) -> Result<(String, usize, &'static str, Value), ToolExecutionResult> {
    let new_line_count = new_text.lines().count().max(1);
    if let Some(res) = try_substring_edit(original, old_text, new_text, new_line_count, replace_all, expected, "exact") {
        return res;
    }
    if let Some((crlf_old, crlf_new)) = crlf_pair(original, old_text, new_text) {
        if let Some(res) = try_substring_edit(original, &crlf_old, &crlf_new, new_line_count, replace_all, expected, "crlf_normalized") {
            return res;
        }
    }
    if expected.is_none_or(|e| e == 1) {
        if let Some((out, start_line, end_line)) = tolerant_trimmed_replace(original, old_text, new_text) {
            return Ok((out, 1, "trimmed_lines", json!({"start_line": start_line, "end_line": end_line})));
        }
    }
    Err(edit_not_found_err(original, old_text))
}

fn try_unique_substring_span(
    original: &str,
    needle: &str,
    replacement: String,
) -> Option<ToolResult<(usize, usize, String)>> {
    let hits: Vec<usize> = original.match_indices(needle).map(|(i, _)| i).collect();
    match hits.len() {
        0 => None,
        1 => Some(Ok((hits[0], hits[0] + needle.len(), replacement))),
        _ => Some(Err(ambiguous_match_err(original, &hits, false))),
    }
}

/// Locate a unique byte span `(start_byte, end_byte, replacement_text)` in `original`
/// without mutating `original`, for non-overlapping multi-edit validation.
pub(crate) fn find_unique_edit_span(
    original: &str,
    old_text: &str,
    new_text: &str,
) -> Result<(usize, usize, String), ToolExecutionResult> {
    if let Some(res) = try_unique_substring_span(original, old_text, new_text.to_string()) {
        return res;
    }
    if let Some((crlf_old, crlf_new)) = crlf_pair(original, old_text, new_text) {
        if let Some(res) = try_unique_substring_span(original, &crlf_old, crlf_new) {
            return res;
        }
    }
    tolerant_trimmed_span(original, old_text, new_text).ok_or_else(|| edit_not_found_err(original, old_text))
}

pub(crate) fn byte_offset_to_line(text: &str, byte_offset: usize) -> usize {
    text.as_bytes()[..byte_offset.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

fn leading_ws(s: &str) -> &str {
    &s[..s.find(|c: char| !c.is_whitespace()).unwrap_or(s.len())]
}

fn tolerant_trimmed_span(original: &str, old_text: &str, new_text: &str) -> Option<(usize, usize, String)> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut orig_spans: Vec<(&str, usize, usize)> = Vec::new();
    let mut pos = 0usize;
    for chunk in original.split_inclusive('\n') {
        let trimmed = chunk.strip_suffix("\r\n").or_else(|| chunk.strip_suffix('\n')).unwrap_or(chunk);
        orig_spans.push((trimmed, pos, pos + trimmed.len()));
        pos += chunk.len();
    }
    let needle_lines: Vec<&str> = old_text.lines().collect();
    if needle_lines.is_empty() || needle_lines.len() > orig_spans.len() {
        return None;
    }
    let hits: Vec<usize> = (0..=(orig_spans.len() - needle_lines.len()))
        .filter(|&i| {
            orig_spans[i..i + needle_lines.len()]
                .iter()
                .zip(needle_lines.iter())
                .all(|((a, _, _), b)| a.trim() == b.trim())
        })
        .collect();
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
                format!("{orig_indent}{}", l.strip_prefix(needle_indent).unwrap_or(l))
            } else {
                l.to_string()
            }
        })
        .collect();
    Some((orig_spans[idx].1, orig_spans[idx + needle_lines.len() - 1].2, adjusted_new.join(line_ending)))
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
    let needle_lines: Vec<&str> = old_text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if orig_lines.is_empty() || needle_lines.is_empty() { return None; }
    let needle_toks: Vec<Vec<String>> = needle_lines
        .iter()
        .map(|s| {
            let mut out = Vec::new();
            for tok in s.split(|c: char| !c.is_alphanumeric() && c != '_') {
                let lower = tok.to_ascii_lowercase();
                let chars: Vec<char> = lower.chars().collect();
                if chars.len() >= 2 && !out.contains(&lower) { out.push(lower.clone()); }
                if chars.len() >= 3 && chars.iter().any(|c| !c.is_ascii()) {
                    for pair in chars.windows(2).take(24) {
                        let bg: String = pair.iter().collect();
                        if !out.contains(&bg) { out.push(bg); }
                    }
                }
            }
            out
        })
        .collect();
    let win = needle_lines.len().clamp(1, 15);
    let (mut best_score, mut best_start) = (0usize, 0usize);
    for i in 0..orig_lines.len() {
        let window = &orig_lines[i..(i + win).min(orig_lines.len())];
        let score: usize = needle_lines
            .iter()
            .enumerate()
            .map(|(nl_idx, nl)| {
                window
                    .iter()
                    .map(|ol| {
                        let ot = ol.trim();
                        if ot.is_empty() { return 0; }
                        if ot == *nl { return 100; }
                        if ot.contains(nl) || nl.contains(ot) { return 60; }
                        let toks = &needle_toks[nl_idx];
                        if toks.is_empty() { return 0; }
                        let ol_lower = ot.to_ascii_lowercase();
                        let (mut matched_w, mut total_w) = (0usize, 0usize);
                        for tok in toks {
                            let w = tok.len().min(12);
                            total_w += w;
                            if ol_lower.contains(tok.as_str()) { matched_w += w; }
                        }
                        if total_w > 0 && matched_w * 3 >= total_w { (matched_w * 50) / total_w } else { 0 }
                    })
                    .max()
                    .unwrap_or(0)
            })
            .sum();
        if score > best_score {
            best_score = score;
            best_start = i;
        }
    }
    if best_score < 12 { return None; }
    let (ctx_start, ctx_end) = (best_start.saturating_sub(2), (best_start + win + 2).min(orig_lines.len()));
    let snippet = orig_lines[ctx_start..ctx_end]
        .iter()
        .enumerate()
        .map(|(k, l)| format!("{}: {}", ctx_start + k + 1, clip_read_line(l)))
        .collect::<Vec<_>>()
        .join("\n");
    Some(json!({"closest_match": {"start_line": ctx_start + 1, "end_line": ctx_end, "snippet": snippet}}))
}

// --- 4. apply_patch (Pure Rust Unified Diff + Codex Structured Patch, dry_run = false by default) ---

pub struct ApplyPatchTool;

impl ToolHandler for ApplyPatchTool {
    fn spec(&self) -> ToolSpec {
        core_spec(
            "apply_patch",
            "Apply a unified diff or Codex structured patch (*** Begin Patch / *** Add File / *** Update File / *** Delete File / *** Move to / *** End Patch) in pure Rust without requiring git; verifies read coverage of every hunk range. dry_run defaults to false.",
            CapabilityDomain::FilesWrite,
            false,
            json!({
                "type": "object",
                "properties": {
                    "patch": { "type": "string", "description": "Unified diff text (--- a/... / +++ b/... / @@ ... @@) or Codex structured patch (*** Begin Patch ... *** End Patch)" },
                    "dry_run": { "type": "boolean", "description": "Validate without writing (default false)" }
                },
                "required": ["patch"]
            }),
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_inner(ctx, args).unwrap_or_else(|e| e)
    }
}

enum PlannedPatchOp {
    Write(PathBuf, String, ResourceOperation),
    Delete(PathBuf),
}

fn plan_delete_op(
    ctx: &ToolContext,
    target: PathBuf,
    dry_run_files: &mut Vec<String>,
    planned: &mut Vec<PlannedPatchOp>,
) -> ToolResult<()> {
    if !target.exists() {
        return Err(err_res("patch_target_missing", format!("cannot delete missing file {}", target.display())));
    }
    check_observed_regular_file(ctx, &target)?;
    dry_run_files.push(target.display().to_string());
    planned.push(PlannedPatchOp::Delete(target));
    Ok(())
}

fn check_patch_ranges(
    ctx: &ToolContext,
    target: &Path,
    sha: &str,
    ranges: impl IntoIterator<Item = (usize, usize)>,
) -> ToolResult<()> {
    for (start_line, end_line) in ranges {
        if start_line > 0 {
            ctx.file_state
                .covers_line_range(target, sha, start_line, end_line)
                .map_err(|err| coverage_err_to_result(target, err, sha, "patching"))?;
        }
    }
    Ok(())
}

fn commit_planned_patch(
    ctx: &ToolContext,
    planned: Vec<PlannedPatchOp>,
    dry_run: bool,
    dry_run_files: Vec<String>,
) -> ToolExecutionResult {
    if dry_run {
        return ToolExecutionResult::ok_structured(
            json!({"dry_run": true, "files": dry_run_files}),
            format!("Dry-run validated patch for {} file(s)", dry_run_files.len()),
        );
    }
    let mut effects = Vec::with_capacity(planned.len());
    for op in planned {
        let res = match op {
            PlannedPatchOp::Write(target, content, op_hint) => {
                FileMutationPipeline::write_bytes(ctx, &target, content.as_bytes(), op_hint)
            }
            PlannedPatchOp::Delete(target) => FileMutationPipeline::delete_file(ctx, &target),
        };
        match res {
            Ok(eff) => effects.push(eff),
            Err(e) => return err_res("patch_write_error", e),
        }
    }
    let count = effects.len();
    ToolExecutionResult::ok_structured(
        json!({"dry_run": false, "files_changed": count, "effects": effects}),
        format!("Applied patch to {count} file(s)"),
    )
    .with_effects(effects)
}

impl ApplyPatchTool {
    fn execute_inner(&self, ctx: &ToolContext, args: Value) -> ToolResult<ToolExecutionResult> {
        let patch = req_str(&args, "patch", "missing required 'patch'")?;
        let dry_run = arg_bool(&args, "dry_run");
        if looks_like_codex_patch(patch) {
            return execute_codex_patch(ctx, patch, dry_run);
        }
        let file_patches = match parse_unified_diff(patch) {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => return Err(err_res("empty_patch", "no file hunks found in patch")),
            Err(e) => return Err(err_res("invalid_patch", e)),
        };

        let unique_targets: BTreeSet<PathBuf> = file_patches
            .iter()
            .map(|fp| {
                let rel = if fp.new_path == "/dev/null" { &fp.old_path } else { &fp.new_path };
                canonicalize_nearest_ancestor(&resolve_path(&ctx.workspace_root, rel))
            })
            .collect();
        let lock_arcs = lock_paths_sorted(ctx, unique_targets);
        let _guards: Vec<_> = lock_arcs.iter().map(|a| a.lock().unwrap()).collect();

        let mut planned = Vec::with_capacity(file_patches.len());
        let mut dry_run_files = Vec::with_capacity(file_patches.len());
        for fp in &file_patches {
            let is_delete = fp.new_path == "/dev/null";
            let target = resolve_patch_target(ctx, if is_delete { &fp.old_path } else { &fp.new_path }, "patch target")?;
            if is_delete {
                plan_delete_op(ctx, target, &mut dry_run_files, &mut planned)?;
            } else {
                let original = if target.exists() {
                    let (text, current_sha) = read_observed_regular_string(ctx, &target)?;
                    let ranges = fp.hunks.iter().map(|h| {
                        if h.old_count > 0 {
                            let s = h.old_start.max(1);
                            (s, s.saturating_add(h.old_count - 1))
                        } else {
                            (h.old_start, h.old_start)
                        }
                    });
                    check_patch_ranges(ctx, &target, &current_sha, ranges)?;
                    text
                } else {
                    String::new()
                };
                let updated = apply_hunks(&original, &fp.hunks)
                    .map_err(|e| err_res("hunk_apply_failed", format!("{}: {e}", target.display())))?;
                dry_run_files.push(target.display().to_string());
                planned.push(PlannedPatchOp::Write(target, updated, ResourceOperation::Edit));
            }
        }
        Ok(commit_planned_patch(ctx, planned, dry_run, dry_run_files))
    }
}

pub(crate) fn coverage_err_to_result(
    path: &Path,
    err: FileCoverageError,
    current_sha: &str,
    verb: &str,
) -> ToolExecutionResult {
    let p = path.display().to_string();
    match err {
        FileCoverageError::Unread => ToolExecutionResult::err_structured(
            "read_required",
            format!("read_file required before {verb} {p} (current sha256: {current_sha})"),
            Some(json!({"path": p, "actual_sha256": current_sha})),
        ),
        FileCoverageError::ModifiedExternally { last_seen_sha256, current_sha256 } => {
            ToolExecutionResult::err_structured(
                "file_modified_externally",
                format!("file {p} was modified externally since last read (current sha256: {current_sha256}); re-read with read_file before {verb}"),
                Some(json!({"path": p, "last_seen_sha256": last_seen_sha256, "actual_sha256": current_sha256})),
            )
        }
        FileCoverageError::RangeNotRead { start_line, end_line } => {
            ToolExecutionResult::err_structured(
                "unread_patch_range",
                format!("patch hunk lines {start_line}-{end_line} in {p} were not read via read_file; read that range first"),
                Some(json!({"path": p, "start_line": start_line, "end_line": end_line, "actual_sha256": current_sha})),
            )
        }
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
    if !(trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"')) {
        return trimmed.to_string();
    }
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
                Some(other) => { out.push('\\'); out.push(other); }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn strip_diff_prefix(raw: &str) -> String {
    let before_tab = raw.trim().split('\t').next().unwrap_or("").trim();
    let unquoted = unquote_diff_path(before_tab);
    if unquoted == "/dev/null" {
        return "/dev/null".into();
    }
    unquoted.strip_prefix("a/").or_else(|| unquoted.strip_prefix("b/")).unwrap_or(&unquoted).to_string()
}

fn parse_unified_diff(patch: &str) -> Result<Vec<FilePatch>, String> {
    let lines: Vec<&str> = patch.lines().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < lines.len() {
        if !(lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ")) {
            i += 1;
            continue;
        }
        let (old_path, new_path) = (strip_diff_prefix(&lines[i][4..]), strip_diff_prefix(&lines[i + 1][4..]));
        i += 2;
        let mut hunks = Vec::new();
        while i < lines.len() && !lines[i].starts_with("--- ") && !lines[i].starts_with("diff --git ") {
            if !lines[i].starts_with("@@ ") { i += 1; continue; }
            let (old_start, old_count, mut new_rem) = parse_hunk_header(lines[i])?;
            let mut old_rem = old_count;
            i += 1;
            let (mut hlines, mut old_no_nl, mut new_no_nl, mut last_tag) = (Vec::new(), false, false, ' ');
            let mark_no_nl = |tag: char, o: &mut bool, n: &mut bool| {
                if tag == '-' || tag == ' ' { *o = true; }
                if tag == '+' || tag == ' ' { *n = true; }
            };
            while i < lines.len() && (old_rem > 0 || new_rem > 0) {
                let l = lines[i];
                if l.starts_with("\\ No newline") {
                    mark_no_nl(last_tag, &mut old_no_nl, &mut new_no_nl);
                    i += 1;
                    continue;
                }
                let mut chars = l.chars();
                let tag = match chars.next() {
                    Some(' ') | None => { old_rem = old_rem.saturating_sub(1); new_rem = new_rem.saturating_sub(1); ' ' }
                    Some('-') => { old_rem = old_rem.saturating_sub(1); '-' }
                    Some('+') => { new_rem = new_rem.saturating_sub(1); '+' }
                    _ => break,
                };
                hlines.push((tag, chars.as_str().to_string()));
                last_tag = tag;
                i += 1;
            }
            if i < lines.len() && lines[i].starts_with("\\ No newline") {
                mark_no_nl(last_tag, &mut old_no_nl, &mut new_no_nl);
                i += 1;
            }
            hunks.push(Hunk { old_start, old_count, lines: hlines, old_no_trailing_newline: old_no_nl, new_no_trailing_newline: new_no_nl });
        }
        out.push(FilePatch { old_path, new_path, hunks });
    }
    Ok(out)
}

fn parse_hunk_header(header: &str) -> Result<(usize, usize, usize), String> {
    let mut parts = header.split_whitespace();
    let _at = parts.next();
    let old_part = parts.next().ok_or_else(|| format!("malformed hunk header: {header}"))?;
    let new_part = parts.next().ok_or_else(|| format!("malformed hunk header: {header}"))?;
    let (old_start, old_count) = parse_range(old_part.strip_prefix('-').unwrap_or(old_part), header)?;
    let (_, new_count) = parse_range(new_part.strip_prefix('+').unwrap_or(new_part), header)?;
    Ok((old_start, old_count, new_count))
}

fn parse_range(spec: &str, header: &str) -> Result<(usize, usize), String> {
    if let Some((a, b)) = spec.split_once(',') {
        let start = a.parse::<usize>().map_err(|_| format!("invalid hunk start in {header}"))?;
        let count = b.parse::<usize>().map_err(|_| format!("invalid hunk count in {header}"))?;
        Ok((start, count))
    } else {
        Ok((spec.parse::<usize>().map_err(|_| format!("invalid hunk start in {header}"))?, 1))
    }
}

fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String, String> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if original.is_empty() { Vec::new() } else { original.lines().map(ToString::to_string).collect() };
    let (mut offset, mut min_next_idx) = (0isize, 0usize);
    let mut no_trailing_newline = !original.is_empty() && !original.ends_with('\n');

    for hunk in hunks {
        if hunk.new_no_trailing_newline {
            no_trailing_newline = true;
        } else if hunk.old_no_trailing_newline {
            no_trailing_newline = false;
        }
        let expected_old: Vec<&str> = hunk.lines.iter().filter(|(c, _)| *c == ' ' || *c == '-').map(|(_, s)| s.as_str()).collect();
        let replacement: Vec<String> = hunk.lines.iter().filter(|(c, _)| *c == ' ' || *c == '+').map(|(_, s)| s.clone()).collect();

        if expected_old.is_empty() {
            let insert_at = (hunk.old_start as isize + offset).clamp(min_next_idx as isize, lines.len() as isize) as usize;
            let inserted = replacement.len();
            lines.splice(insert_at..insert_at, replacement);
            offset += inserted as isize;
            min_next_idx = insert_at + inserted;
            continue;
        }

        let target_idx = ((hunk.old_start.saturating_sub(1)) as isize + offset).clamp(min_next_idx as isize, lines.len() as isize) as usize;
        let found = find_hunk_position(&lines, &expected_old, target_idx, min_next_idx).ok_or_else(|| {
            let s = target_idx.saturating_sub(2);
            let e = (target_idx + expected_old.len().min(8) + 2).min(lines.len());
            let actual = lines[s..e].iter().enumerate().map(|(k, l)| format!("{}: {l}", s + k + 1)).collect::<Vec<_>>().join("\n");
            format!("hunk at line {} failed to match file context; actual lines nearby:\n{actual}", hunk.old_start)
        })?;
        let (old_len, new_len) = (expected_old.len(), replacement.len());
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

fn lines_match<T: AsRef<str>>(slice: &[String], pattern: &[T], eq: fn(&str, &str) -> bool) -> bool {
    slice.iter().zip(pattern).all(|(a, b)| eq(a, b.as_ref()))
}

fn find_hunk_position(lines: &[String], expected: &[&str], hint: usize, min_idx: usize) -> Option<usize> {
    if expected.len() > lines.len() { return None; }
    let matches_at = |idx: usize, eq: fn(&str, &str) -> bool| {
        idx >= min_idx && idx + expected.len() <= lines.len() && lines_match(&lines[idx..idx + expected.len()], expected, eq)
    };
    let search_window = |eq: fn(&str, &str) -> bool| -> Option<usize> {
        if matches_at(hint, eq) { return Some(hint); }
        for d in 1..=100 {
            if let Some(lo) = hint.checked_sub(d).filter(|&i| matches_at(i, eq)) { return Some(lo); }
            if matches_at(hint + d, eq) { return Some(hint + d); }
        }
        None
    };
    let (exact_eq, trim_eq): (fn(&str, &str) -> bool, fn(&str, &str) -> bool) = (|a, b| a == b, |a, b| a.trim() == b.trim());
    if let Some(hit) = search_window(exact_eq) { return Some(hit); }
    let exact_hits: Vec<usize> = (min_idx..=lines.len().saturating_sub(expected.len())).filter(|&i| matches_at(i, exact_eq)).collect();
    if exact_hits.len() == 1 { return Some(exact_hits[0]); }
    search_window(trim_eq)
}

// --- Codex Structured Patch (`*** Begin Patch` ... `*** End Patch`) ---
// Derived from OpenAI Codex (https://github.com/openai/codex, codex-rs/apply-patch), Copyright 2025 OpenAI,
// Apache-2.0. Modified for Nola. See LICENSES/THIRD_PARTY_NOTICES.md.

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum CodexHunk {
    AddFile { path: String, contents: String },
    DeleteFile { path: String },
    UpdateFile { path: String, move_path: Option<String>, chunks: Vec<CodexUpdateChunk> },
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
    lines.first().is_some_and(|l| l.trim() == "*** Begin Patch")
        || (lines.len() >= 2
            && matches!(lines[0].trim(), "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
            && lines[1].trim() == "*** Begin Patch")
}

fn is_codex_hunk_header(t: &str) -> bool {
    t.starts_with("*** Add File: ")
        || t.starts_with("*** Delete File: ")
        || t.starts_with("*** Update File: ")
        || t == "*** End Patch"
}

fn is_codex_chunk_boundary(t: &str) -> bool {
    is_codex_hunk_header(t) || t == "@@" || t.starts_with("@@ ")
}

fn next_nonempty_is(slice: &[&str], pred: fn(&str) -> bool) -> bool {
    slice.iter().find(|l| !l.trim().is_empty()).is_none_or(|l| pred(l.trim()))
}

fn parse_codex_path(rest: &str, line_number: usize, kind: &str) -> Result<String, String> {
    let path = unquote_diff_path(rest.trim());
    if path.is_empty() { return Err(format!("invalid hunk at line {line_number}, empty {kind} path")); }
    Ok(path)
}

fn check_codex_boundaries<'a>(lines: &'a [&'a str]) -> Result<&'a [&'a str], String> {
    let check_strict = |slice: &'a [&'a str]| -> Result<&'a [&'a str], String> {
        match (slice.first().map(|l| l.trim()), slice.last().map(|l| l.trim())) {
            (Some("*** Begin Patch"), Some("*** End Patch")) => Ok(slice),
            (Some(f), _) if f != "*** Begin Patch" => Err("The first line of the patch must be '*** Begin Patch'".into()),
            _ => Err("The last line of the patch must be '*** End Patch'".into()),
        }
    };
    let err = match check_strict(lines) { Ok(ok) => return Ok(ok), Err(e) => e };
    if lines.len() >= 4
        && matches!(lines[0].trim(), "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
        && lines[lines.len() - 1].trim().ends_with("EOF")
    {
        return check_strict(&lines[1..lines.len() - 1]);
    }
    Err(err)
}

pub(crate) fn parse_codex_patch(patch: &str) -> Result<ParsedCodexPatch, String> {
    let raw_lines: Vec<&str> = patch.trim().lines().collect();
    let patch_lines = check_codex_boundaries(&raw_lines)?;
    if patch_lines.len() < 2 {
        return Err("The last line of the patch must be '*** End Patch'".into());
    }
    let inner = &patch_lines[1..patch_lines.len() - 1];
    let mut idx = inner.iter().position(|l| !l.trim().is_empty()).unwrap_or(inner.len());
    let mut environment_id = None;
    if let Some(rest) = inner.get(idx).and_then(|l| l.trim().strip_prefix("*** Environment ID:")) {
        let env_val = rest.trim();
        if env_val.is_empty() { return Err("apply_patch environment_id cannot be empty".into()); }
        environment_id = Some(env_val.to_string());
        idx += 1;
    }

    let mut hunks = Vec::new();
    while idx < inner.len() {
        let trimmed = inner[idx].trim();
        if trimmed.is_empty() { idx += 1; continue; }
        let line_number = idx + 2;
        if let Some(rest) = trimmed.strip_prefix("*** Add File: ") {
            let path = parse_codex_path(rest, line_number, "add file")?;
            idx += 1;
            let mut contents = String::new();
            while idx < inner.len() {
                let (raw, tr) = (inner[idx], inner[idx].trim());
                if is_codex_hunk_header(tr) { break; }
                if let Some(added) = raw.strip_prefix('+') {
                    contents.push_str(added);
                    contents.push('\n');
                    idx += 1;
                } else if tr.is_empty() && next_nonempty_is(&inner[idx + 1..], is_codex_hunk_header) {
                    idx += 1;
                    break;
                } else {
                    return Err(format!("invalid hunk at line {}, expected '+' line in Add File hunk", idx + 2));
                }
            }
            hunks.push(CodexHunk::AddFile { path, contents });
        } else if let Some(rest) = trimmed.strip_prefix("*** Delete File: ") {
            hunks.push(CodexHunk::DeleteFile { path: parse_codex_path(rest, line_number, "delete file")? });
            idx += 1;
        } else if let Some(rest) = trimmed.strip_prefix("*** Update File: ") {
            let path = parse_codex_path(rest, line_number, "update file")?;
            idx += 1;
            let move_path = match inner.get(idx).and_then(|l| l.trim().strip_prefix("*** Move to: ")) {
                Some(mv) => { let clean = parse_codex_path(mv, idx + 2, "move target")?; idx += 1; Some(clean) }
                None => None,
            };
            let mut chunks = Vec::new();
            while idx < inner.len() {
                let (raw, tr) = (inner[idx], inner[idx].trim());
                if is_codex_hunk_header(tr) { break; }
                if tr.is_empty() { idx += 1; continue; }
                let change_context = if tr == "@@" {
                    idx += 1; None
                } else if let Some(ctx_text) = tr.strip_prefix("@@ ") {
                    idx += 1; Some(ctx_text.to_string())
                } else if chunks.is_empty() && (raw.starts_with(' ') || raw.starts_with('-') || raw.starts_with('+')) {
                    None
                } else {
                    return Err(format!("invalid hunk at line {}, expected '@@' context header", idx + 2));
                };
                let mut chunk = CodexUpdateChunk { change_context, ..Default::default() };
                while idx < inner.len() {
                    let (cline, ctr) = (inner[idx], inner[idx].trim());
                    if ctr == "*** End of File" { chunk.is_end_of_file = true; idx += 1; break; }
                    if is_codex_chunk_boundary(ctr) { break; }
                    if let Some(s) = cline.strip_prefix(' ') {
                        chunk.old_lines.push(s.to_string());
                        chunk.new_lines.push(s.to_string());
                    } else if let Some(s) = cline.strip_prefix('-') {
                        chunk.old_lines.push(s.to_string());
                    } else if let Some(s) = cline.strip_prefix('+') {
                        chunk.new_lines.push(s.to_string());
                    } else if cline.is_empty() {
                        if next_nonempty_is(&inner[idx + 1..], is_codex_chunk_boundary) { idx += 1; break; }
                        chunk.old_lines.push(String::new());
                        chunk.new_lines.push(String::new());
                    } else {
                        return Err(format!("invalid hunk at line {}, unexpected line in Update File chunk", idx + 2));
                    }
                    idx += 1;
                }
                if !chunk.old_lines.is_empty() || !chunk.new_lines.is_empty() || chunk.is_end_of_file {
                    chunks.push(chunk);
                }
            }
            if chunks.is_empty() { return Err(format!("Update file hunk for path '{path}' is empty")); }
            hunks.push(CodexHunk::UpdateFile { path, move_path, chunks });
        } else {
            return Err(format!("invalid hunk at line {line_number}, '{trimmed}' is not a valid hunk header"));
        }
    }
    Ok(ParsedCodexPatch { hunks, environment_id })
}

fn normalize_unicode_punctuation(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{2018}'..='\u{201B}' => '\'',
            '\u{201C}'..='\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

fn seek_codex_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() { return Some(start.min(lines.len())); }
    if pattern.len() > lines.len() { return None; }
    let search_start = if eof && lines.len() >= pattern.len() { lines.len() - pattern.len() } else { start };
    let max_start = lines.len() - pattern.len();
    let matchers: [fn(&str, &str) -> bool; 4] = [
        |a, b| a == b,
        |a, b| a.trim_end() == b.trim_end(),
        |a, b| a.trim() == b.trim(),
        |a, b| normalize_unicode_punctuation(a) == normalize_unicode_punctuation(b),
    ];
    for eq in matchers {
        if let Some(i) = (search_start..=max_start).find(|&i| lines_match(&lines[i..i + pattern.len()], pattern, eq)) {
            return Some(i);
        }
    }
    (eof && search_start > start).then(|| seek_codex_sequence(lines, pattern, start, false)).flatten()
}

/// Apply Codex update chunks to `original`, returning `(updated_content, touched_1based_ranges)`.
fn apply_codex_chunks(original: &str, chunks: &[CodexUpdateChunk]) -> Result<(String, Vec<(usize, usize)>), String> {
    let line_ending = if original.contains("\r\n") { "\r\n" } else { "\n" };
    let had_trailing_newline = original.is_empty() || original.ends_with('\n');
    let orig_lines: Vec<String> = if original.is_empty() { Vec::new() } else { original.lines().map(ToString::to_string).collect() };

    let (mut cursor, mut replacements, mut touched_ranges) = (0usize, Vec::with_capacity(chunks.len()), Vec::new());
    for chunk in chunks {
        if let Some(ctx_line) = &chunk.change_context {
            let found_ctx = seek_codex_sequence(&orig_lines, std::slice::from_ref(ctx_line), cursor, false)
                .ok_or_else(|| format!("failed to find context line '{ctx_line}'"))?;
            cursor = found_ctx + 1;
        }
        if chunk.old_lines.is_empty() {
            let insert_at = if chunk.is_end_of_file { orig_lines.len() } else { cursor.min(orig_lines.len()) };
            replacements.push((insert_at, 0, chunk.new_lines.clone()));
            continue;
        }
        let found = seek_codex_sequence(&orig_lines, &chunk.old_lines, cursor, chunk.is_end_of_file)
            .ok_or_else(|| format!("failed to find expected lines starting with '{}'", chunk.old_lines.first().map(String::as_str).unwrap_or("")))?;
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

fn execute_codex_patch(ctx: &ToolContext, patch: &str, dry_run: bool) -> ToolResult<ToolExecutionResult> {
    let parsed = match parse_codex_patch(patch) {
        Ok(p) if !p.hunks.is_empty() => p,
        Ok(_) => return Err(err_res("empty_patch", "no file hunks found in patch")),
        Err(e) => return Err(err_res("invalid_patch", e)),
    };

    let mut unique_targets = BTreeSet::new();
    let mut add_target = |p: &str| {
        unique_targets.insert(canonicalize_nearest_ancestor(&resolve_path(&ctx.workspace_root, p)));
    };
    for hunk in &parsed.hunks {
        match hunk {
            CodexHunk::AddFile { path, .. } | CodexHunk::DeleteFile { path } => add_target(path),
            CodexHunk::UpdateFile { path, move_path, .. } => {
                add_target(path);
                if let Some(mv) = move_path {
                    add_target(mv);
                }
            }
        }
    }
    let lock_arcs = lock_paths_sorted(ctx, unique_targets);
    let _guards: Vec<_> = lock_arcs.iter().map(|a| a.lock().unwrap()).collect();

    let (mut planned, mut dry_run_files) = (Vec::new(), Vec::new());
    for hunk in &parsed.hunks {
        match hunk {
            CodexHunk::AddFile { path, contents } => {
                let target = resolve_patch_target(ctx, path, "patch target")?;
                if target.exists() { check_observed_regular_file(ctx, &target)?; }
                dry_run_files.push(target.display().to_string());
                planned.push(PlannedPatchOp::Write(target, contents.clone(), ResourceOperation::Create));
            }
            CodexHunk::DeleteFile { path } => {
                let target = resolve_patch_target(ctx, path, "patch target")?;
                plan_delete_op(ctx, target, &mut dry_run_files, &mut planned)?;
            }
            CodexHunk::UpdateFile { path, move_path, chunks } => {
                let source = resolve_patch_target(ctx, path, "patch target")?;
                if !source.exists() {
                    return Err(err_res("patch_target_missing", format!("cannot update missing file {}", source.display())));
                }
                let (original, current_sha) = read_observed_regular_string(ctx, &source)?;
                let (updated, touched_ranges) = apply_codex_chunks(&original, chunks)
                    .map_err(|e| err_res("hunk_apply_failed", format!("{}: {e}", source.display())))?;
                check_patch_ranges(ctx, &source, &current_sha, touched_ranges)?;
                if let Some(mv) = move_path {
                    let dest = resolve_patch_target(ctx, mv, "patch move target")?;
                    let same_file = canonicalize_nearest_ancestor(&source) == canonicalize_nearest_ancestor(&dest);
                    if !same_file && dest.exists() { check_observed_regular_file(ctx, &dest)?; }
                    dry_run_files.push(dest.display().to_string());
                    planned.push(PlannedPatchOp::Write(dest, updated, ResourceOperation::Edit));
                    if !same_file { planned.push(PlannedPatchOp::Delete(source)); }
                } else {
                    dry_run_files.push(source.display().to_string());
                    planned.push(PlannedPatchOp::Write(source, updated, ResourceOperation::Edit));
                }
            }
        }
    }
    Ok(commit_planned_patch(ctx, planned, dry_run, dry_run_files))
}

// --- 5. delete_file ---

pub struct DeleteFileTool;

impl ToolHandler for DeleteFileTool {
    fn spec(&self) -> ToolSpec {
        core_spec(
            "delete_file",
            "Delete a file and return its authoritative pre-delete SHA-256 transition.",
            CapabilityDomain::FilesWrite,
            false,
            json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let raw_path = match req_str(&args, "path", "missing required 'path'") {
            Ok(p) => p,
            Err(e) => return e,
        };
        let path = resolve_path(&ctx.workspace_root, raw_path);
        let path_lock = ctx.file_locks.lock_for(&path);
        let _guard = path_lock.lock().unwrap();
        match FileMutationPipeline::delete_file(ctx, &path) {
            Ok(effect) => ToolExecutionResult::ok_structured(
                json!({"path": path.display().to_string(), "transition": effect.transition}),
                format!("Deleted {}", path.display()),
            )
            .with_effects(vec![effect]),
            Err(e) => err_res("delete_error", e),
        }
    }
}
