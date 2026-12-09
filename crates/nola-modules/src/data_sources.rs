// SPDX-License-Identifier: Apache-2.0
//! DataSources registry, real bounded connection probing, and usage provenance tracking.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use nola_store::{DocChunkRecord, Store};
use nola_tools::web::resolve_and_validate_public_url;
use nola_tools::{extract_document_text_from_bytes, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, CapabilityDomain, DataSourceRecord, ToolExecutionResult, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tool_helpers::{deferred_spec, err_tool, ok_json, ok_val, unsupported_action, Args};
use crate::ModulesSuite;

pub const KIND_DATA_SOURCE: &str = "data_source";
pub const KIND_DATA_SOURCE_USAGE: &str = "data_source_usage";

const MAX_HTTP_PROBE_BYTES: u64 = 64 * 1024;
const MAX_LOCAL_PREVIEW_BYTES: usize = 4 * 1024;
const MAX_DIR_ENTRIES_SCAN: usize = 200;
const MAX_INDEX_FILES: usize = 2_000;
const MAX_INDEX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const DEFAULT_CHUNK_CHARS: usize = 1_200;
const DEFAULT_CHUNK_OVERLAP_CHARS: usize = 200;
const SKIP_INDEX_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "build",
    "dist",
    "__pycache__",
];

const SENSITIVE_DIR_NAMES: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".azure",
    ".gcloud",
];

const SENSITIVE_FILE_NAMES: &[&str] = &[
    ".env",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".pgpass",
    ".my.cnf",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_ed25519_sk",
    "id_ecdsa_sk",
    "authorized_keys",
    "known_hosts",
    "vault.json",
    "vault.enc",
    "vault.db",
    "vault.key",
    "master.key",
    "credentials",
    "credentials.json",
    "secrets.json",
    "secrets.yaml",
    "secrets.yml",
    "shadow",
    "gshadow",
    "master.passwd",
];

const SENSITIVE_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "ovpn",
];

fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = fs::canonicalize(path) {
        return Some(c);
    }
    let mut missing_tail = Vec::new();
    let mut cur = path.to_path_buf();
    while !cur.exists() {
        let name = cur.file_name()?.to_os_string();
        missing_tail.push(name);
        if !cur.pop() {
            return None;
        }
    }
    let mut base = fs::canonicalize(&cur).ok()?;
    for seg in missing_tail.into_iter().rev() {
        base.push(seg);
    }
    Some(base)
}

fn check_single_path_sensitive(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let trimmed = norm.trim_end_matches('/');
    const SYSTEM_SENSITIVE_PREFIXES: &[&str] = &[
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/sudoers",
        "/etc/sudoers.d",
        "/etc/master.passwd",
        "/private/etc/shadow",
        "/private/etc/gshadow",
        "/private/etc/sudoers",
        "/private/etc/sudoers.d",
        "/private/etc/master.passwd",
    ];
    if SYSTEM_SENSITIVE_PREFIXES
        .iter()
        .any(|p| trimmed == *p || trimmed.starts_with(&format!("{p}/")))
    {
        return true;
    }

    let components: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();

    for (idx, seg) in components.iter().enumerate() {
        if SENSITIVE_DIR_NAMES.contains(&seg.as_str()) {
            return true;
        }
        if seg == ".nola" {
            if let Some(next) = components.get(idx + 1) {
                if next.starts_with("vault")
                    || next == "master.key"
                    || next == "secrets"
                    || next == "credentials"
                {
                    return true;
                }
            }
        }
        if seg == ".config" {
            if let Some(next) = components.get(idx + 1) {
                if matches!(next.as_str(), "gcloud" | "gh" | "aws" | "kube") {
                    return true;
                }
            }
        }
        if seg == "library" {
            if let Some(next) = components.get(idx + 1) {
                if next == "keychains" {
                    return true;
                }
            }
        }
    }

    if let Some(file_name) = components.last() {
        let is_env_template = matches!(
            file_name.as_str(),
            ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.schema"
        );
        if SENSITIVE_FILE_NAMES.contains(&file_name.as_str())
            || (file_name.starts_with(".env.") && !is_env_template)
            || file_name.starts_with("vault.")
            || file_name.starts_with("id_rsa.")
            || file_name.starts_with("id_ed25519.")
        {
            return true;
        }
        if let Some((_, ext)) = file_name.rsplit_once('.') {
            if SENSITIVE_EXTENSIONS.contains(&ext) {
                return true;
            }
        }
    }

    false
}

/// Returns `true` if `path` (or its canonicalized target, preventing symlink escapes)
/// points to a sensitive local credential/secret path that must never be indexed or exposed.
pub fn is_sensitive_local_path(path: &Path) -> bool {
    if check_single_path_sensitive(path) {
        return true;
    }
    if let Some(canon) = canonicalize_best_effort(path) {
        if check_single_path_sensitive(&canon) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceUsageRecord {
    pub id: String,
    pub conversation_id: String,
    pub source_id: String,
    pub summary: String,
    pub used_at_ms: i64,
}

/// Perform real bounded read-only connection validation for a configured DataSource record.
/// NEVER fabricates `"verified"` — returns `"failed"` with a concrete error on any failure.
pub fn test_data_source_connection(record: &Value) -> Value {
    let start = Instant::now();
    let a = Args(record);
    let kind_raw = a.str_any(&["kind", "type"]).unwrap_or("").trim();
    let kind = kind_raw.to_ascii_lowercase();
    let location = a.str_any(&["location", "path", "url", "endpoint"]).unwrap_or("").trim();
    let fail = |error: String| {
        json!({
            "status": "failed",
            "ok": false,
            "kind": kind_raw,
            "location": location,
            "latencyMs": start.elapsed().as_millis() as u64,
            "error": error
        })
    };

    if location.is_empty() {
        return fail("missing data source location/path/url".into());
    }

    match kind.as_str() {
        "localfile" | "local_file" | "file" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) {
                return fail(format!("refused to access sensitive local path: {location}"));
            }
            if !path.exists() {
                return fail(format!("file does not exist: {location}"));
            }
            if !path.is_file() {
                return fail(format!("path is not a regular file: {location}"));
            }
            let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match File::open(path) {
                Ok(mut f) => {
                    let mut buf = vec![0u8; MAX_LOCAL_PREVIEW_BYTES];
                    match f.read(&mut buf) {
                        Ok(n) => {
                            buf.truncate(n);
                            let preview: String = String::from_utf8_lossy(&buf).chars().take(512).collect();
                            json!({
                                "status": "verified", "ok": true, "kind": kind_raw,
                                "location": location, "sizeBytes": size_bytes, "preview": preview,
                                "latencyMs": start.elapsed().as_millis() as u64
                            })
                        }
                        Err(e) => fail(format!("file unreadable: {e}")),
                    }
                }
                Err(e) => fail(format!("failed to open file: {e}")),
            }
        }
        "localfolder" | "local_folder" | "localdirectory" | "local_directory" | "folder"
        | "dir" | "directory" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) {
                return fail(format!("refused to access sensitive local path: {location}"));
            }
            if !path.exists() {
                return fail(format!("directory does not exist: {location}"));
            }
            if !path.is_dir() {
                return fail(format!("path is not a directory: {location}"));
            }
            match fs::read_dir(path) {
                Ok(entries) => {
                    let mut count = 0usize;
                    let mut sample = Vec::new();
                    for entry in entries.flatten().take(MAX_DIR_ENTRIES_SCAN) {
                        count += 1;
                        if sample.len() < 10 {
                            sample.push(entry.file_name().to_string_lossy().into_owned());
                        }
                    }
                    json!({
                        "status": "verified", "ok": true, "kind": kind_raw,
                        "location": location, "entryCount": count, "sampleEntries": sample,
                        "latencyMs": start.elapsed().as_millis() as u64
                    })
                }
                Err(e) => fail(format!("directory unreadable: {e}")),
            }
        }
        "http" | "https" | "url" | "api" | "rest" | "feed" => {
            let (parsed, host, addrs) = match resolve_and_validate_public_url(location) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let client = match reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&host, &addrs)
                .user_agent("Nola/2.0")
                .build()
            {
                Ok(c) => c,
                Err(e) => return fail(e.to_string()),
            };

            let resp = match client.head(parsed.clone()).send() {
                Ok(r) if matches!(r.status().as_u16(), 405 | 501) => client.get(parsed).send(),
                other => other,
            };

            match resp {
                Ok(r) => {
                    let status_code = r.status().as_u16();
                    let ok = r.status().is_success();
                    let content_type = r
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let mut body = Vec::new();
                    let _ = r.take(MAX_HTTP_PROBE_BYTES).read_to_end(&mut body);
                    json!({
                        "status": if ok { "verified" } else { "failed" },
                        "ok": ok, "kind": kind_raw, "location": location,
                        "httpStatus": status_code, "contentType": content_type,
                        "bytesRead": body.len(), "latencyMs": start.elapsed().as_millis() as u64,
                        "error": if ok { Value::Null } else { json!(format!("HTTP {status_code}")) }
                    })
                }
                Err(e) => fail(e.to_string()),
            }
        }
        _ => fail(format!("unsupported data source kind '{kind_raw}' for connection probe")),
    }
}

fn increment_source_usage(
    store: &Store,
    id: &str,
) -> Result<Option<Value>, nola_store::StoreError> {
    store.update_module_record(KIND_DATA_SOURCE, id, |record: &mut Value| {
        if !record.is_object() {
            return false;
        }
        record["usage_count"] = json!(record["usage_count"]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(1));
        record["updated_at_ms"] = json!(now_ms());
        true
    })
}

/// Record a provenance entry when a conversation uses a DataSource.
pub fn record_data_source_usage(
    store: &Store,
    conv_id: &str,
    source_id: &str,
    summary: &str,
) -> Result<Value, String> {
    let rec = DataSourceUsageRecord {
        id: new_id(),
        conversation_id: conv_id.to_string(),
        source_id: source_id.to_string(),
        summary: summary.chars().take(512).collect(),
        used_at_ms: now_ms(),
    };
    store
        .put_module_record(KIND_DATA_SOURCE_USAGE, &rec.id, &rec)
        .map_err(|e| e.to_string())?;

    increment_source_usage(store, source_id).map_err(|e| e.to_string())?;

    serde_json::to_value(&rec).map_err(|e| e.to_string())
}

/// List recorded DataSource usage provenance entries sorted newest-first.
pub fn list_data_source_usage(store: &Store) -> Vec<Value> {
    let mut items: Vec<DataSourceUsageRecord> = store
        .list_module_records(KIND_DATA_SOURCE_USAGE)
        .unwrap_or_default();
    items.sort_by_key(|item| std::cmp::Reverse(item.used_at_ms));
    items
        .into_iter()
        .filter_map(|item| serde_json::to_value(item).ok())
        .collect()
}

/// Split extracted text into overlapping UTF-8-safe chunks (~1,200 chars, ~200-char overlap).
pub fn split_text_into_chunks(
    text: &str,
    chunk_chars: usize,
    overlap_chars: usize,
) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let size = chunk_chars.max(100);
    let overlap = overlap_chars.min(size / 2);
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= size {
        return vec![trimmed.to_string()];
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let mut end = (start + size).min(chars.len());
        if end < chars.len() {
            let search_floor = start + (size * 2 / 3);
            if let Some(rel_nl) = chars[search_floor..end].iter().rposition(|&c| c == '\n') {
                end = search_floor + rel_nl + 1;
            } else if let Some(rel_sp) = chars[search_floor..end]
                .iter()
                .rposition(|&c| c.is_whitespace())
            {
                end = search_floor + rel_sp + 1;
            }
        }
        let slice: String = chars[start..end].iter().collect();
        let cleaned = slice.trim();
        if !cleaned.is_empty() {
            chunks.push(cleaned.to_string());
        }
        if end >= chars.len() {
            break;
        }
        let next_start = end.saturating_sub(overlap);
        start = if next_start <= start { end } else { next_start };
    }
    chunks
}

fn should_skip_index_path(rel_path: &Path) -> bool {
    rel_path.components().any(|c| {
        matches!(c, Component::Normal(name) if name
            .to_str()
            .is_some_and(|s| SKIP_INDEX_DIRS.contains(&s)))
    })
}

fn collect_source_files(kind: &str, location: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    match kind {
        "localfile" | "local_file" | "file" => {
            if is_sensitive_local_path(location) {
                return Err(format!(
                    "refused to index sensitive local path: {}",
                    location.display()
                ));
            }
            if !location.is_file() {
                return Err(format!(
                    "data source file does not exist or is not a file: {}",
                    location.display()
                ));
            }
            let name = location
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string();
            Ok(vec![(name, location.to_path_buf())])
        }
        "localfolder" | "local_folder" | "localdirectory" | "local_directory" | "folder"
        | "dir" | "directory" => {
            if is_sensitive_local_path(location) {
                return Err(format!(
                    "refused to index sensitive local path: {}",
                    location.display()
                ));
            }
            if !location.is_dir() {
                return Err(format!(
                    "data source folder does not exist or is not a directory: {}",
                    location.display()
                ));
            }
            let mut out = Vec::new();
            let mut builder = WalkBuilder::new(location);
            builder
                .hidden(false)
                .git_ignore(true)
                .git_global(false)
                .git_exclude(true)
                .follow_links(false);
            for entry in builder.build().flatten() {
                if out.len() >= MAX_INDEX_FILES {
                    break;
                }
                let path = entry.path();
                if entry
                    .file_type()
                    .is_some_and(|ft| ft.is_symlink())
                {
                    continue;
                }
                if !path.is_file() {
                    continue;
                }
                if is_sensitive_local_path(path) {
                    continue;
                }
                let rel = path.strip_prefix(location).unwrap_or(path);
                if should_skip_index_path(rel) {
                    continue;
                }
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                out.push((rel_str, path.to_path_buf()));
            }
            out.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(out)
        }
        other => Err(format!(
            "data source kind '{other}' does not support local RAG indexing"
        )),
    }
}

/// Index a configured `localFile` or `localFolder` DataSource into SQLite FTS5 `doc_chunks`.
/// Extracts UTF-8, PDF, DOCX, and XLSX via `nola_tools::extract_document_text_from_bytes`,
/// splits into overlapping ~1,200-char chunks, and replaces chunks atomically in `Store`.
pub fn index_data_source(store: &Store, source_id: &str) -> Result<usize, String> {
    let raw = store
        .get_module_record::<Value>(KIND_DATA_SOURCE, source_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("data source '{source_id}' not found"))?;
    let is_deleted = raw
        .get("deleted_at_ms")
        .or_else(|| raw.get("deletedAtMs"))
        .and_then(|v| v.as_i64())
        .is_some_and(|ts| ts > 0)
        || raw
            .get("deleted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    if is_deleted {
        return Err(format!("data source '{source_id}' has been deleted"));
    }
    let ds: DataSourceRecord = serde_json::from_value(raw)
        .map_err(|e| format!("invalid data source record '{source_id}': {e}"))?;
    let kind_norm = ds.kind.trim().to_ascii_lowercase();
    let location = Path::new(ds.location.trim());
    let files = collect_source_files(&kind_norm, location)?;

    let ts = now_ms();
    let mut chunks = Vec::new();
    let mut indexed_files = 0usize;

    for (rel_path, abs_path) in files {
        if is_sensitive_local_path(&abs_path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&abs_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_INDEX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        let file_name = abs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&rel_path);
        let Some(text) = extract_document_text_from_bytes(file_name, "", &bytes) else {
            continue;
        };
        let parts = split_text_into_chunks(&text, DEFAULT_CHUNK_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS);
        if parts.is_empty() {
            continue;
        }
        indexed_files += 1;
        for (idx, content) in parts.into_iter().enumerate() {
            let chunk_sha = sha256_hex(content.as_bytes());
            chunks.push(DocChunkRecord {
                id: format!("{source_id}:{rel_path}:{idx}"),
                source_id: source_id.to_string(),
                path: rel_path.clone(),
                chunk_index: idx as i64,
                content,
                sha256: chunk_sha,
                updated_at_ms: ts,
            });
        }
    }

    let chunk_count = store
        .replace_source_chunks(source_id, &chunks)
        .map_err(|e| e.to_string())?;

    store
        .update_module_record(KIND_DATA_SOURCE, source_id, |record: &mut Value| {
            if !record.is_object() {
                return false;
            }
            if !record["metadata"].is_object() {
                record["metadata"] = json!({});
            }
            record["metadata"]["indexed_files"] = json!(indexed_files);
            record["metadata"]["indexed_chunks"] = json!(chunk_count);
            record["metadata"]["indexed_at_ms"] = json!(ts);
            record["updated_at_ms"] = json!(ts);
            true
        })
        .map_err(|e| e.to_string())?;
    Ok(chunk_count)
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(DataSourceManageTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(DocumentSearchTool {
        suite: Arc::clone(suite),
    }));
}

/// Full-text RAG search over indexed DataSource document chunks (`doc_chunks_fts`).
pub struct DocumentSearchTool {
    suite: Arc<ModulesSuite>,
}

impl DocumentSearchTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self {
        Self { suite }
    }
}

impl ToolHandler for DocumentSearchTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "document_search",
            "Search indexed DataSource document chunks (UTF-8, PDF, DOCX, XLSX) using SQLite FTS5 BM25 ranking.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query" },
                    "source_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional list of DataSource IDs to filter" },
                    "source_id": { "type": "string", "description": "Optional single DataSource ID shorthand" },
                    "limit": { "type": "integer", "description": "Maximum ranked chunks to return (default 10, max 50)" }
                },
                "required": ["query"]
            }),
            CapabilityDomain::System,
            true,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let Some(query) = a.str_trimmed("query") else {
            return err_tool("missing_param", "missing non-empty 'query'");
        };
        let limit = a.usize("limit", 10).clamp(1, 50);
        let mut source_ids = a.str_list_trimmed("source_ids");
        if let Some(single) = a.str_trimmed("source_id") {
            if !source_ids.iter().any(|s| s == single) {
                source_ids.push(single.to_string());
            }
        }
        let explicit = args.get("source_ids").is_some() || args.get("source_id").is_some();
        let search = || -> Result<_, String> {
            if ctx.session_id.is_empty() {
                return Ok(Vec::new());
            }
            let access = crate::source_access::SourceAccess::load(
                &self.suite.store,
                Some(&ctx.session_id),
                ctx.model_discloses_externally(),
            )
            .map_err(|(_, message)| message)?;
            let records = self
                .suite
                .list_records::<Value>(KIND_DATA_SOURCE)
                .map_err(|e| e.to_string())?;
            let mut eligible = Vec::new();
            for record in &records {
                let Some(id) = record["id"].as_str() else {
                    continue;
                };
                if (!explicit || source_ids.iter().any(|requested| requested == id))
                    && crate::source_access::source_validation_ready(record)
                    && access.disabled_reason(record).map_err(|(_, m)| m)?.is_none()
                {
                    eligible.push(id.to_owned());
                }
            }
            self.suite
                .store
                .search_doc_chunks(Some(&eligible), query, limit)
                .map_err(|e| e.to_string())
        };
        match search() {
            Ok(hits) => {
                let count = hits.len();
                let results: Vec<Value> = hits
                    .into_iter()
                    .map(|h| {
                        let snippet: String = h.content.chars().take(400).collect();
                        json!({
                            "id": h.id, "source_id": h.source_id, "path": h.path,
                            "chunk_index": h.chunk_index, "score": h.score,
                            "snippet": snippet, "content": h.content,
                            "sha256": h.sha256, "updated_at_ms": h.updated_at_ms
                        })
                    })
                    .collect();
                ok_json(
                    json!({"query": query, "count": count, "hits": results}),
                    format!("Found {count} matching document chunk(s) for '{query}'"),
                )
            }
            Err(e) => err_tool("ds_search_error", e),
        }
    }
}

fn is_local_source_kind(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "localfile" | "local_file" | "file" | "localfolder" | "local_folder"
            | "localdirectory" | "local_directory" | "folder" | "dir" | "directory"
    )
}

struct DataSourceManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for DataSourceManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "data_source_manage",
            "Register, list, test, index for RAG, search chunks, record usage, or delete configured DataSources.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "touch", "test", "index", "search", "usage", "delete"] },
                    "id": { "type": "string", "description": "Single registered source ID. Required for test, index, touch and delete." },
                    "name": { "type": "string" },
                    "kind": { "type": "string" },
                    "location": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer" },
                    "source_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional list of source IDs for the search action only." },
                    "conversation_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "metadata": { "type": "object" }
                },
                "required": ["action"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let action = a.action();
        if matches!(action, "test" | "index" | "touch" | "delete") {
            let Some(id) = a.str_trimmed("id") else {
                return err_tool("missing_param", "missing 'id'");
            };
            let allowed = crate::source_access::conversation_source_allowed(
                &self.suite.store,
                &ctx.session_id,
                id,
                ctx.model_discloses_externally(),
            )
            .unwrap_or(false);
            if !allowed {
                return err_tool("source_access_denied", "Choose a registered source enabled for this conversation.");
            }
        }
        match action {
            "create" => {
                let rec = DataSourceRecord {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_or("name", "DataSource").to_string(),
                    kind: a.str_or("kind", "directory").to_string(),
                    location: a.str_or("location", "").to_string(),
                    metadata: args.get("metadata").cloned().unwrap_or_else(|| json!({})),
                    usage_count: 0,
                    updated_at_ms: now_ms(),
                };
                if is_local_source_kind(&rec.kind)
                    && !rec.location.trim().is_empty()
                    && is_sensitive_local_path(Path::new(rec.location.trim()))
                {
                    return err_tool("sensitive_path_denied", format!("refused to register sensitive local path: {}", rec.location));
                }
                match self.suite.store.insert_module_record(KIND_DATA_SOURCE, &rec.id, &rec) {
                    Ok(false) => err_tool("conflict", "Source ID already exists"),
                    Ok(true) => {
                        if !ctx.session_id.trim().is_empty() {
                            let _ = crate::source_access::set_conversation_override(
                                &self.suite.store, &ctx.session_id, &rec.id, &json!("enabled"),
                            );
                        }
                        ok_val(&rec, format!("Registered data source '{}'", rec.name))
                    }
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            "list" => {
                let access = match crate::source_access::SourceAccess::load(
                    &self.suite.store, Some(&ctx.session_id), ctx.model_discloses_externally(),
                ) {
                    Ok(access) => access,
                    Err((code, message)) => return err_tool(code, message),
                };
                match self.suite.list_records::<Value>(KIND_DATA_SOURCE) {
                    Ok(records) => {
                        let items: Vec<DataSourceRecord> = records
                            .into_iter()
                            .filter(|r| matches!(access.disabled_reason(r), Ok(None)))
                            .filter_map(|r| serde_json::from_value(r).ok())
                            .collect();
                        let count = items.len();
                        ok_json(json!({"count": count, "data_sources": items}), format!("Listed {count} data source(s)"))
                    }
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            "index" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match index_data_source(&self.suite.store, id) {
                    Ok(chunk_count) => ok_json(
                        json!({"id": id, "indexed": true, "chunk_count": chunk_count}),
                        format!("Indexed data source '{id}' ({chunk_count} chunk(s))"),
                    ),
                    Err(e) => err_tool("ds_index_error", e),
                }
            }
            "search" => {
                let mut search_args = args.clone();
                if let Some(id) = a.str("id") {
                    if let Some(obj) = search_args.as_object_mut() {
                        obj.entry("source_id").or_insert_with(|| json!(id));
                    }
                }
                DocumentSearchTool::new(Arc::clone(&self.suite)).execute(ctx, search_args)
            }
            "test" => {
                let id = a.str_or("id", "");
                let Ok(Some(record)) = self.suite.get_record::<Value>(KIND_DATA_SOURCE, id) else {
                    return err_tool("not_found", "Data source not found");
                };
                let probe = test_data_source_connection(&record);
                if probe["ok"].as_bool() == Some(true) {
                    ok_json(probe, "Data source connection verified")
                } else {
                    let msg = probe["error"].as_str().unwrap_or("data source probe failed").to_string();
                    ToolExecutionResult::err_structured("ds_probe_failed", msg, Some(probe))
                }
            }
            "touch" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let updated = if args.get("conversation_id").is_some() {
                    record_data_source_usage(&self.suite.store, &ctx.session_id, id, a.str_or("summary", "Accessed data source"))
                        .and_then(|_| self.suite.get_record::<Value>(KIND_DATA_SOURCE, id).map_err(|e| e.to_string()))
                } else {
                    increment_source_usage(&self.suite.store, id).map_err(|e| e.to_string())
                };
                match updated {
                    Ok(Some(record)) => ok_json(json!({"id": id, "usage_count": record["usage_count"]}), format!("Incremented usage count for '{id}'")),
                    Ok(None) => err_tool("not_found", format!("data source '{id}' not found")),
                    Err(e) => err_tool("ds_error", e),
                }
            }
            "usage" => {
                let usage: Vec<_> = list_data_source_usage(&self.suite.store)
                    .into_iter()
                    .filter(|v| {
                        v["conversation_id"] == ctx.session_id
                            && v["source_id"].as_str().is_some_and(|id| {
                                crate::source_access::conversation_source_allowed(
                                    &self.suite.store, &ctx.session_id, id, ctx.model_discloses_externally(),
                                )
                                .unwrap_or(false)
                            })
                    })
                    .collect();
                let count = usage.len();
                ok_json(json!({"count": count, "usage": usage}), format!("Listed {count} data source usage record(s)"))
            }
            "delete" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let deleted = self.suite.store.update_module_record(KIND_DATA_SOURCE, id, |r: &mut Value| {
                    r["deleted_at_ms"] = json!(now_ms());
                    true
                });
                match deleted
                    .map(|record| record.is_some())
                    .and_then(|found| self.suite.store.delete_source_chunks(id).map(|_| found))
                {
                    Ok(deleted) => ok_json(json!({"id": id, "deleted": deleted}), format!("Deleted data source '{id}'")),
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            other => unsupported_action("data_source", other),
        }
    }
}
