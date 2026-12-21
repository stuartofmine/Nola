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
const MAX_HTTP_INDEX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LOCAL_PREVIEW_BYTES: usize = 4 * 1024;
const MAX_DIR_ENTRIES_SCAN: usize = 200;
const MAX_INDEX_FILES: usize = 2_000;
const MAX_INDEX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SQLITE_TABLES_SCAN: usize = 100;
const MAX_SQLITE_INDEX_TABLES: usize = 50;
const MAX_SQLITE_INDEX_ROWS_PER_TABLE: usize = 50;
const MAX_RSS_INDEX_ITEMS: usize = 100;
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
    "mobile-access-token",
];

const SENSITIVE_EXTENSIONS: &[&str] = &[
    "env",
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
                    || next == "nola.db"
                    || next.starts_with("nola.db-")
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

/// Vault secret key name for a DataSource's encrypted credential (e.g., IMAP app password).
pub fn data_source_vault_key(source_id: &str) -> String {
    format!("data_source_secret:{source_id}")
}

fn load_data_source_secret_from_store(store: &Store, source_id: &str) -> Option<String> {
    let vault_path = store
        .get_kv("nola_vault_path")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from))
        .or_else(|| {
            std::env::var("NOLA_VAULT_PATH")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            store
                .database_path()
                .ok()
                .flatten()
                .and_then(|p| p.parent().map(|d| d.join("vault.enc")))
        })?;
    let vault = nola_store::Vault::open(vault_path).ok()?;
    vault
        .get_secret(&data_source_vault_key(source_id))
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

/// Perform real bounded read-only connection validation for a configured DataSource record.
/// NEVER fabricates `"verified"` — returns `"failed"` with a concrete error on any failure.
pub fn test_data_source_connection(record: &Value) -> Value {
    test_data_source_connection_with_secret(record, None)
}

/// Perform real bounded read-only connection validation with an optional Vault-hydrated secret
/// (used for `imap` / Gmail email connectors).
pub fn test_data_source_connection_with_secret(record: &Value, secret: Option<&str>) -> Value {
    let start = Instant::now();
    let a = Args(record);
    let kind_raw = a.str_any(&["kind", "type"]).unwrap_or("").trim();
    let kind = connector_kind(kind_raw);
    let location = source_location(record);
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

    match kind {
        "localFile" => {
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
        "localFolder" => {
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
        "http" => {
            let headers = extract_custom_http_headers(record);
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

            let mut head_req = client.head(parsed.clone());
            for (k, v) in &headers {
                head_req = head_req.header(k.as_str(), v.as_str());
            }
            let resp = match head_req.send() {
                Ok(r) if matches!(r.status().as_u16(), 405 | 501) => {
                    let mut get_req = client.get(parsed);
                    for (k, v) in &headers {
                        get_req = get_req.header(k.as_str(), v.as_str());
                    }
                    get_req.send()
                }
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
        "rss" => {
            let headers = extract_custom_http_headers(record);
            match fetch_http_body_bounded(location, &headers, MAX_HTTP_INDEX_BYTES) {
                Ok((status_code, _content_type, body)) => {
                    let xml = String::from_utf8_lossy(&body);
                    let items = parse_feed_items(&xml, MAX_RSS_INDEX_ITEMS);
                    if items.is_empty() && !xml.contains("<rss") && !xml.contains("<feed") {
                        return fail("response does not appear to be a valid RSS or Atom feed".into());
                    }
                    let sample_titles: Vec<String> = items
                        .iter()
                        .take(10)
                        .map(|item| item.title.clone())
                        .collect();
                    json!({
                        "status": "verified",
                        "ok": true,
                        "kind": kind_raw,
                        "location": location,
                        "httpStatus": status_code,
                        "itemCount": items.len(),
                        "sampleTitles": sample_titles,
                        "latencyMs": start.elapsed().as_millis() as u64
                    })
                }
                Err(e) => fail(e),
            }
        }
        "sqlite" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) {
                return fail(format!("refused to access sensitive local path: {location}"));
            }
            if !path.exists() {
                return fail(format!("SQLite database file does not exist: {location}"));
            }
            if !path.is_file() {
                return fail(format!("path is not a regular file: {location}"));
            }
            let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match probe_sqlite_readonly(path) {
                Ok(tables) => json!({
                    "status": "verified",
                    "ok": true,
                    "kind": kind_raw,
                    "location": location,
                    "sizeBytes": size_bytes,
                    "tableCount": tables.len(),
                    "tables": tables.iter().take(20).cloned().collect::<Vec<_>>(),
                    "latencyMs": start.elapsed().as_millis() as u64
                }),
                Err(e) => fail(e),
            }
        }
        "git" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) {
                return fail(format!("refused to access sensitive local path: {location}"));
            }
            if !path.exists() || !path.is_dir() {
                return fail(format!("git repository directory does not exist: {location}"));
            }
            if !path.join(".git").exists() {
                return fail(format!("directory is not a git repository (missing .git): {location}"));
            }
            match probe_git_repo(path) {
                Ok((branch, commits)) => json!({
                    "status": "verified",
                    "ok": true,
                    "kind": kind_raw,
                    "location": location,
                    "branch": branch,
                    "recentCommits": commits,
                    "latencyMs": start.elapsed().as_millis() as u64
                }),
                Err(e) => fail(e),
            }
        }
        "imap" => {
            let metadata = record.get("metadata").cloned().unwrap_or_else(|| json!({}));
            match crate::imap_source::parse_imap_spec(location, &metadata, secret)
                .and_then(|spec| crate::imap_source::probe_imap_mailbox(&spec))
            {
                Ok(res) => json!({
                    "status": "verified",
                    "ok": true,
                    "kind": kind_raw,
                    "location": location,
                    "host": res.host,
                    "port": res.port,
                    "mailbox": res.mailbox,
                    "messageCount": res.message_count,
                    "latencyMs": start.elapsed().as_millis() as u64
                }),
                Err(e) => fail(e),
            }
        }
        _ => fail(format!("unsupported data source kind '{kind_raw}' for connection probe")),
    }
}

fn extract_custom_http_headers(record: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(map) = record
        .get("metadata")
        .and_then(|m| m.get("headers"))
        .and_then(|h| h.as_object())
    else {
        return out;
    };
    for (k, v) in map {
        let key = k.trim();
        let lower = key.to_ascii_lowercase();
        if key.is_empty()
            || matches!(
                lower.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection" | "proxy-authorization"
            )
        {
            continue;
        }
        if let Some(val) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push((key.to_string(), val.to_string()));
        }
    }
    out
}

fn fetch_http_body_bounded(
    location: &str,
    headers: &[(String, String)],
    max_bytes: u64,
) -> Result<(u16, String, Vec<u8>), String> {
    let (parsed, host, addrs) = resolve_and_validate_public_url(location)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs)
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(parsed);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let resp = req.send().map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut body = Vec::new();
    resp.take(max_bytes)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    Ok((status.as_u16(), content_type, body))
}

struct FeedItem {
    title: String,
    link: String,
    published: String,
    summary: String,
}

fn strip_html_tags_basic(input: &str) -> String {
    let without_scripts = regex::Regex::new(
        r"(?is)<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>|<noscript\b[^>]*>.*?</noscript>",
    )
    .map(|re| re.replace_all(input, " ").into_owned())
    .unwrap_or_else(|_| input.to_string());
    let without_tags = regex::Regex::new(r"(?s)<[^>]+>")
        .map(|re| re.replace_all(&without_scripts, " ").into_owned())
        .unwrap_or(without_scripts);
    let unescaped = without_tags
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    regex::Regex::new(r"[ \t\r]+")
        .map(|re| re.replace_all(&unescaped, " ").into_owned())
        .unwrap_or(unescaped)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
    let re = regex::Regex::new(&pattern).ok()?;
    let raw = re.captures(block)?.get(1)?.as_str().trim();
    let cleaned = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(raw);
    let text = strip_html_tags_basic(cleaned);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn extract_atom_link(block: &str) -> Option<String> {
    let re = regex::Regex::new(r#"(?is)<link\b[^>]*href=["']([^"']+)["']"#).ok()?;
    re.captures(block)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_feed_items(xml: &str, limit: usize) -> Vec<FeedItem> {
    let mut items = Vec::new();
    let item_re =
        regex::Regex::new(r"(?is)<item\b[^>]*>(.*?)</item>|<entry\b[^>]*>(.*?)</entry>").ok();
    let Some(re) = item_re else {
        return items;
    };
    for cap in re.captures_iter(xml).take(limit) {
        let body = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        let title = extract_xml_tag(body, "title").unwrap_or_default();
        let link = extract_xml_tag(body, "link")
            .or_else(|| extract_atom_link(body))
            .unwrap_or_default();
        let published = extract_xml_tag(body, "pubDate")
            .or_else(|| extract_xml_tag(body, "published"))
            .or_else(|| extract_xml_tag(body, "updated"))
            .unwrap_or_default();
        let summary = extract_xml_tag(body, "description")
            .or_else(|| extract_xml_tag(body, "summary"))
            .or_else(|| extract_xml_tag(body, "content"))
            .unwrap_or_default();
        if !title.is_empty() || !summary.is_empty() {
            items.push(FeedItem {
                title,
                link,
                published,
                summary,
            });
        }
    }
    items
}

fn probe_sqlite_readonly(path: &Path) -> Result<Vec<String>, String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags)
        .map_err(|e| format!("failed to open SQLite database read-only: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT ?1",
        )
        .map_err(|e| format!("failed to query sqlite_master: {e}"))?;
    let rows = stmt
        .query_map([MAX_SQLITE_TABLES_SCAN as i64], |r| r.get::<_, String>(0))
        .map_err(|e| format!("failed to read table list: {e}"))?;
    let mut tables = Vec::new();
    for row in rows.flatten() {
        tables.push(row);
    }
    Ok(tables)
}

fn extract_sqlite_documents(path: &Path) -> Result<Vec<(String, String)>, String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags)
        .map_err(|e| format!("failed to open SQLite database read-only: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT name, COALESCE(sql, '') FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT ?1",
        )
        .map_err(|e| format!("failed to query sqlite_master: {e}"))?;
    let tables: Vec<(String, String)> = stmt
        .query_map([MAX_SQLITE_INDEX_TABLES as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| format!("failed to read sqlite schema: {e}"))?
        .flatten()
        .collect();

    let mut docs = Vec::new();
    for (table_name, schema_sql) in tables {
        let escaped = table_name.replace('"', "\"\"");
        let query = format!(
            "SELECT * FROM \"{escaped}\" LIMIT {MAX_SQLITE_INDEX_ROWS_PER_TABLE}"
        );
        let mut content = format!("# Table: {table_name}\n\nSchema:\n{schema_sql}\n\n");
        if let Ok(mut q) = conn.prepare(&query) {
            let col_names: Vec<String> = q.column_names().iter().map(|s| s.to_string()).collect();
            if !col_names.is_empty() {
                content.push_str("Columns: ");
                content.push_str(&col_names.join(" | "));
                content.push('\n');
            }
            if let Ok(mut rows) = q.query([]) {
                let mut row_idx = 0usize;
                while let Ok(Some(row)) = rows.next() {
                    row_idx += 1;
                    let mut cells = Vec::with_capacity(col_names.len());
                    for i in 0..col_names.len() {
                        let cell = match row.get_ref(i) {
                            Ok(rusqlite::types::ValueRef::Null) => "NULL".to_string(),
                            Ok(rusqlite::types::ValueRef::Integer(n)) => n.to_string(),
                            Ok(rusqlite::types::ValueRef::Real(f)) => f.to_string(),
                            Ok(rusqlite::types::ValueRef::Text(b)) => {
                                String::from_utf8_lossy(b).chars().take(240).collect()
                            }
                            Ok(rusqlite::types::ValueRef::Blob(b)) => format!("<blob {}B>", b.len()),
                            Err(_) => String::new(),
                        };
                        cells.push(cell);
                    }
                    content.push_str(&format!("Row {row_idx}: {}\n", cells.join(" | ")));
                }
            }
        }
        docs.push((format!("sqlite/{table_name}.md"), content));
    }
    Ok(docs)
}

fn probe_git_repo(path: &Path) -> Result<(String, Vec<String>), String> {
    let mut branch_cmd = std::process::Command::new("git");
    crate::local_models_plugins::hide_console_window(&mut branch_cmd);
    let branch_out = branch_cmd
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !branch_out.status.success() {
        return Err(format!(
            "git rev-parse failed: {}",
            String::from_utf8_lossy(&branch_out.stderr).trim()
        ));
    }
    let branch = String::from_utf8_lossy(&branch_out.stdout).trim().to_string();
    let mut log_cmd = std::process::Command::new("git");
    crate::local_models_plugins::hide_console_window(&mut log_cmd);
    let log_out = log_cmd
        .arg("-C")
        .arg(path)
        .args(["log", "-n", "5", "--oneline"])
        .output()
        .ok();
    let commits = log_out
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok((branch, commits))
}

fn extract_git_history_doc(path: &Path) -> Option<(String, String)> {
    let mut cmd = std::process::Command::new("git");
    crate::local_models_plugins::hide_console_window(&mut cmd);
    let out = cmd
        .arg("-C")
        .arg(path)
        .args(["log", "-n", "50", "--date=short", "--format=%h %ad %an: %s"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if body.is_empty() {
        return None;
    }
    Some((
        "git-history.md".to_string(),
        format!("# Recent Git Commits\n\n{body}\n"),
    ))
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
        "localFile" => {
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
        "localFolder" => {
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
    index_source_revision(store, source_id, None)
}

pub fn index_source_revision(store: &Store, source_id: &str, expected: Option<u64>) -> Result<usize, String> {
    let raw = store
        .get_module_record::<Value>(KIND_DATA_SOURCE, source_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("data source '{source_id}' not found"))?;
    if !raw["deleted_at_ms"].is_null() || raw["deleted"] == true {
        return Err(format!("data source '{source_id}' has been deleted"));
    }
    if expected.is_some_and(|rev| rev != raw["revision"].as_u64().unwrap_or(1)) {
        return Err("revision_conflict".into());
    }
    let kind_norm = connector_kind(raw["kind"].as_str().unwrap_or_default());
    let location_str = source_location(&raw);
    let mut stats = serde_json::Map::new();
    if location_str.is_empty() || (is_local_source_kind(kind_norm) && is_sensitive_local_path(Path::new(location_str))) {
        return Err("invalid_source_location".to_owned());
    }
    let location = Path::new(location_str);

    let ts = now_ms();
    let mut chunks = Vec::new();
    let mut indexed_files = 0usize;

    let mut push_doc_chunks = |rel_path: String, text: &str| {
        let parts = split_text_into_chunks(text, DEFAULT_CHUNK_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS);
        if parts.is_empty() {
            return;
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
    };

    match kind_norm {
        "localFile" | "localFolder" | "git" => {
            let walk_kind = if kind_norm == "git" {
                if !location.join(".git").exists() {
                    return Err(format!(
                        "directory is not a git repository (missing .git): {location_str}"
                    ));
                }
                "localFolder"
            } else {
                kind_norm
            };
            let files = collect_source_files(walk_kind, location)?;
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
                push_doc_chunks(rel_path, &text);
            }
            if kind_norm == "git" {
                if let Some((rel, history_doc)) = extract_git_history_doc(location) {
                    push_doc_chunks(rel, &history_doc);
                }
            }
        }
        "sqlite" => {
            if is_sensitive_local_path(location) {
                return Err(format!("refused to index sensitive local path: {location_str}"));
            }
            if !location.is_file() {
                return Err(format!(
                    "SQLite database file does not exist or is not a file: {location_str}"
                ));
            }
            for (rel, doc) in extract_sqlite_documents(location)? {
                push_doc_chunks(rel, &doc);
            }
        }
        "rss" => {
            let headers = extract_custom_http_headers(&raw);
            let (_status, _ct, body) =
                fetch_http_body_bounded(location_str, &headers, MAX_HTTP_INDEX_BYTES)?;
            let xml = String::from_utf8_lossy(&body);
            let items = parse_feed_items(&xml, MAX_RSS_INDEX_ITEMS);
            for (idx, item) in items.into_iter().enumerate() {
                let doc = format!(
                    "# {}\nPublished: {}\nLink: {}\n\n{}",
                    item.title, item.published, item.link, item.summary
                );
                push_doc_chunks(format!("feed/item-{idx}.md"), &doc);
            }
        }
        "http" => {
            let headers = extract_custom_http_headers(&raw);
            let (_status, content_type, body) =
                fetch_http_body_bounded(location_str, &headers, MAX_HTTP_INDEX_BYTES)?;
            let ct_lower = content_type.to_ascii_lowercase();
            let raw_text = String::from_utf8_lossy(&body);
            let text = if ct_lower.contains("html") || raw_text.trim_start().starts_with('<') {
                strip_html_tags_basic(&raw_text)
            } else if ct_lower.contains("json") {
                serde_json::from_str::<Value>(&raw_text)
                    .ok()
                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                    .unwrap_or_else(|| raw_text.into_owned())
            } else {
                raw_text.into_owned()
            };
            push_doc_chunks(location_str.to_string(), &text);
        }
        "imap" => {
            let secret = load_data_source_secret_from_store(store, source_id);
            let spec =
                crate::imap_source::parse_imap_spec(location_str, &raw["metadata"], secret.as_deref())?;
            let fetched = crate::imap_source::fetch_recent_imap_messages(&spec)?;
            for msg in &fetched.messages {
                let doc = format!(
                    "# {}\nFrom: {}\nTo: {}\nDate: {}\nMailbox: {}\n\n{}",
                    msg.subject, msg.from, msg.to, msg.date, fetched.mailbox, msg.body
                );
                push_doc_chunks(format!("email/msg-{}.md", msg.seq), &doc);
            }
            stats.insert("redacted_security_emails".into(), json!(fetched.redacted_security_emails));
            stats.insert("total_messages".into(), json!(fetched.total_messages));
        }
        other => {
            return Err(format!(
                "data source kind '{other}' does not support RAG indexing"
            ));
        }
    }

    // The slow fetch stays outside SQLite. Publish content, FTS and statistics
    // together only if the source still describes the input we fetched.
    store.with_write_tx(|tx| {
        let Some(mut record) = tx.get_module_record::<Value>(KIND_DATA_SOURCE, source_id)? else {
            return Ok(None);
        };
        if !record["deleted_at_ms"].is_null() || record["deleted"] == true ||
            ["revision", "created_at_ms", "kind", "configuration", "location", "metadata"]
                .iter().any(|key| record[*key] != raw[*key]) {
            return Ok(None);
        }
        let count = tx.replace_source_chunks(source_id, &chunks)?;
        stats.insert("indexed_files".into(), json!(indexed_files));
        stats.insert("indexed_chunks".into(), json!(count));
        stats.insert("indexed_at_ms".into(), json!(ts));
        match record["metadata"].as_object_mut() {
            Some(metadata) => metadata.extend(stats),
            None => record["metadata"] = Value::Object(stats),
        }
        tx.put_module_record(KIND_DATA_SOURCE, source_id, &record)?;
        Ok(Some(count))
    }).map_err(|e| e.to_string())?.ok_or_else(|| "revision_conflict".to_owned())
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

pub fn source_location(record: &Value) -> &str {
    record.pointer("/configuration/location").and_then(Value::as_str)
        .or_else(|| Args(record).str_any(&["location", "path", "url", "endpoint"]))
        .unwrap_or("").trim()
}

/// Resolve a connector once for probing, indexing, local access checks and Web projection.
/// Preserve provider-defined names so unknown connectors never become local readers.
pub fn connector_kind(raw: &str) -> &str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" | "localfile" | "local_file" | "file" => "localFile",
        "localfolder" | "local_folder" | "local_dir" | "localdirectory" | "local_directory" | "folder"
        | "dir" | "directory" => "localFolder",
        "http" | "https" | "url" | "api" | "rest" | "webpage" => "http",
        "rss" | "atom" | "feed" => "rss",
        "sqlite" | "sqlite3" | "db" | "database" => "sqlite",
        "git" | "git_repo" | "gitrepo" | "repository" => "git",
        "imap" | "imaps" | "gmail" | "email" => "imap",
        _ => raw,
    }
}

pub fn is_local_source_kind(kind: &str) -> bool {
    matches!(connector_kind(kind), "localFile" | "localFolder" | "sqlite" | "git")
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
                    "kind": { "type": "string", "description": "Data source kind: localFile, localFolder, http, rss, sqlite, git, or imap (Gmail/Email)." },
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
                            .filter_map(|mut r| {
                                r["location"] = json!(source_location(&r));
                                serde_json::from_value(r).ok()
                            })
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
                let secret = load_data_source_secret_from_store(&self.suite.store, id);
                let probe = test_data_source_connection_with_secret(&record, secret.as_deref());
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
                match self.suite.store.with_write_tx(|tx| {
                    let Some(mut record) = tx.get_module_record::<Value>(KIND_DATA_SOURCE, id)? else {
                        return Ok(false);
                    };
                    record["deleted_at_ms"] = json!(now_ms());
                    tx.put_module_record(KIND_DATA_SOURCE, id, &record)?;
                    tx.delete_source_chunks(id)?;
                    Ok(true)
                }) {
                    Ok(deleted) => ok_json(json!({"id": id, "deleted": deleted}), format!("Deleted data source '{id}'")),
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            other => unsupported_action("data_source", other),
        }
    }
}
