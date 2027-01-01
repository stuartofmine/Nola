// SPDX-License-Identifier: AGPL-3.0-only
//! DataSources registry, real bounded connection probing, RAG indexing, and usage provenance tracking.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use nola_store::{DocChunkRecord, SourceDocument, Store, StoreError, StoreTx};
use nola_tools::web::{decode_web_text, extract_html_text, fetch_public, FetchedPage};
use nola_tools::{parse_document, SourceReader, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, sha256_hex, CapabilityDomain, DataSourceRecord, ToolExecutionResult, ToolSpec,
};
use serde_json::{json, Value};

use crate::tool_helpers::{deferred_spec, err_tool, ok_json, unsupported_action, Args};
use crate::ModulesSuite;

pub const SOURCE_PATH_MISSING: &str = "Check that the selected file or folder still exists and choose it again.";
pub const SOURCE_READ_DENIED: &str = "Could not read the source. Check access permissions and retry.";

pub const KIND_DATA_SOURCE: &str = "data_source";
pub const KIND_DATA_SOURCE_USAGE: &str = "data_source_usage";

/// Retire the ID referenced by grants, Bots and automation definitions.
/// Keep no path, name, connector configuration, credentials or indexed text.
pub fn delete_source_record(tx: &StoreTx<'_>, id: &str, record: &Value) -> Result<(), StoreError> {
    let mut retired = json!({
        "id": id, "deleted_at_ms": now_ms(),
        "revision": record["revision"].as_u64().unwrap_or(1),
    });
    // Built-in and packaged connectors have stable identities across reinstalls.
    if let Some(plugin) = record["plugin_id"].as_str() {
        retired["plugin_id"] = json!(plugin);
    } else if record["kind"] == "platform" && id.starts_with("platform:") {
        retired["kind"] = json!("platform");
    }
    crate::source_access::forget_source(tx, id)?;
    tx.put_module_record(KIND_DATA_SOURCE, id, &retired)?;
    tx.delete_source_chunks(id)?;
    Ok(())
}

const MAX_HTTP_PROBE_BYTES: u64 = 64 * 1024;
const MAX_HTTP_INDEX_BYTES: u64 = 24 * 1024 * 1024;
const MAX_LOCAL_PREVIEW_BYTES: usize = 4 * 1024;
const MAX_DIR_ENTRIES_SCAN: usize = 200;
pub const MAX_INDEX_FILES: usize = 10_000;
pub const MAX_INDEX_FILE_BYTES: u64 = 24 * 1024 * 1024;
/// About 25,000 pages.
const MAX_INDEX_CHUNKS: i64 = 50_000;
const MAX_SQLITE_TABLES_SCAN: usize = 100;
const MAX_SQLITE_INDEX_TABLES: usize = 50;
const MAX_SQLITE_INDEX_ROWS_PER_TABLE: usize = 1_000;
const MAX_SQLITE_INDEX_CELL_CHARS: usize = 2_000;
const MAX_SQLITE_INDEX_TABLE_CHARS: usize = 400_000;
const MAX_RSS_INDEX_ITEMS: usize = 100;
const DEFAULT_CHUNK_CHARS: usize = 1_200;
const DEFAULT_CHUNK_OVERLAP_CHARS: usize = 200;
const SKIP_INDEX_DIRS: &[&str] = &[".git", "node_modules", "target", "build", "dist", "__pycache__"];
const SENSITIVE_DIR_NAMES: &[&str] = &[".ssh", ".aws", ".gnupg", ".kube", ".docker", ".azure", ".gcloud"];
const SENSITIVE_FILE_NAMES: &[&str] = &[
    ".env", ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".pgpass", ".my.cnf",
    "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_ed25519_sk", "id_ecdsa_sk",
    "authorized_keys", "known_hosts", "vault.json", "vault.enc", "vault.db", "vault.key",
    "master.key", "credentials", "credentials.json", "secrets.json", "secrets.yaml",
    "secrets.yml", "shadow", "gshadow", "master.passwd", "mobile-access-token",
];
const SENSITIVE_EXTENSIONS: &[&str] = &["env", "pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "ovpn"];

fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(c) = fs::canonicalize(path) { return Some(c); }
    let (mut missing_tail, mut cur) = (Vec::new(), path.to_path_buf());
    while !cur.exists() {
        missing_tail.push(cur.file_name()?.to_os_string());
        if !cur.pop() { return None; }
    }
    let mut base = fs::canonicalize(&cur).ok()?;
    for seg in missing_tail.into_iter().rev() { base.push(seg); }
    Some(base)
}

fn check_single_path_sensitive(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let trimmed = norm.trim_end_matches('/');
    const SYSTEM_SENSITIVE_PREFIXES: &[&str] = &[
        "/etc/passwd", "/etc/shadow", "/etc/gshadow", "/etc/sudoers", "/etc/sudoers.d", "/etc/master.passwd",
        "/private/etc/passwd", "/private/etc/shadow", "/private/etc/gshadow", "/private/etc/sudoers", "/private/etc/sudoers.d", "/private/etc/master.passwd",
    ];
    if SYSTEM_SENSITIVE_PREFIXES.iter().any(|p| trimmed == *p || trimmed.starts_with(&format!("{p}/"))) {
        return true;
    }
    let components: Vec<String> = path.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    }).collect();
    for (idx, seg) in components.iter().enumerate() {
        if SENSITIVE_DIR_NAMES.contains(&seg.as_str()) { return true; }
        let next = components.get(idx + 1).map(String::as_str);
        if seg == ".nola" && next.is_some_and(|n| n.starts_with("vault") || n.starts_with("nola.db-") || matches!(n, "master.key" | "secrets" | "credentials" | "nola.db")) {
            return true;
        }
        if seg == ".config" && next.is_some_and(|n| matches!(n, "gcloud" | "gh" | "aws" | "kube")) { return true; }
        if seg == "library" && next.is_some_and(|n| matches!(n, "keychains" | "messages" | "mail" | "cookies" | "safari")) {
            return true;
        }
        if seg == "google" && next == Some("chrome") { return true; }
        if seg == "firefox" && next == Some("profiles") { return true; }
    }
    if let Some(file_name) = components.last() {
        let is_env_template = matches!(file_name.as_str(), ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.schema");
        if SENSITIVE_FILE_NAMES.contains(&file_name.as_str())
            || (file_name.starts_with(".env.") && !is_env_template)
            || file_name.starts_with("vault.") || file_name.starts_with("id_rsa.") || file_name.starts_with("id_ed25519.")
            || file_name.rsplit_once('.').is_some_and(|(_, ext)| SENSITIVE_EXTENSIONS.contains(&ext))
        {
            return true;
        }
    }
    false
}

pub fn is_sensitive_local_path(path: &Path) -> bool {
    check_single_path_sensitive(path)
        || canonicalize_best_effort(path).is_some_and(|c| check_single_path_sensitive(&c))
}

pub fn data_source_vault_key(source_id: &str) -> String { format!("data_source_secret:{source_id}") }

pub fn forget_source_secret(store: &Store, id: &str) -> Result<(), StoreError> {
    if let Some(vault) = crate::scheduler::open_store_vault(store) {
        vault.delete_secret(&data_source_vault_key(id))?;
    }
    Ok(())
}

fn load_data_source_secret_from_store(store: &Store, source_id: &str) -> Option<String> {
    crate::scheduler::open_store_vault(store)?
        .get_secret(&data_source_vault_key(source_id))
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
}

// A packaged source can be replaced between installation and a later validation
// or index pass. Recheck its canonical location before either read.
fn packaged_file_allowed(record: &Value, path: &Path) -> bool {
    let Some(owner) = record["plugin_id"].as_str() else { return true };
    let root = Path::new(".nola/plugins").join(owner);
    path.ancestors().skip(1).any(|base| base.ends_with(&root))
        && path.canonicalize().is_ok_and(|actual| actual == path)
        && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

pub fn test_data_source_connection(record: &Value) -> Value { test_data_source_connection_with_secret(record, None) }

pub fn test_data_source_connection_with_secret(record: &Value, secret: Option<&str>) -> Value {
    let start = Instant::now();
    let kind_raw = Args(record).str_any(&["kind", "type"]).unwrap_or("").trim();
    let kind = connector_kind(kind_raw);
    let location = source_location(record);
    let fail = |error: String| json!({
        "status": "failed", "ok": false, "kind": kind_raw, "location": location,
        "latencyMs": start.elapsed().as_millis() as u64, "error": error
    });
    if location.is_empty() { return fail("missing data source location/path/url".into()); }

    match kind {
        "localFile" => {
            let path = Path::new(location);
            if !packaged_file_allowed(record, path) || is_sensitive_local_path(path) { return fail(format!("refused to access sensitive local path: {location}")); }
            if !path.exists() { return fail(SOURCE_PATH_MISSING.into()); }
            if !path.is_file() { return fail(format!("path is not a regular file: {location}")); }
            let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match File::open(path) {
                Ok(mut f) => {
                    let mut buf = vec![0u8; MAX_LOCAL_PREVIEW_BYTES];
                    match f.read(&mut buf) {
                        Ok(n) => {
                            buf.truncate(n);
                            let preview: String = String::from_utf8_lossy(&buf).chars().take(512).collect();
                            json!({
                                "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                                "sizeBytes": size_bytes, "preview": preview, "latencyMs": start.elapsed().as_millis() as u64
                            })
                        }
                        Err(_) => fail(SOURCE_READ_DENIED.into()),
                    }
                }
                Err(_) => fail(SOURCE_READ_DENIED.into()),
            }
        }
        "localFolder" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) { return fail(format!("refused to access sensitive local path: {location}")); }
            if !path.exists() { return fail(SOURCE_PATH_MISSING.into()); }
            if !path.is_dir() { return fail(format!("path is not a directory: {location}")); }
            match fs::read_dir(path) {
                Ok(entries) => {
                    let (mut count, mut sample) = (0usize, Vec::new());
                    for entry in entries.flatten().take(MAX_DIR_ENTRIES_SCAN) {
                        count += 1;
                        if sample.len() < 10 { sample.push(entry.file_name().to_string_lossy().into_owned()); }
                    }
                    json!({
                        "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                        "entryCount": count, "sampleEntries": sample, "latencyMs": start.elapsed().as_millis() as u64
                    })
                }
                Err(_) => fail(SOURCE_READ_DENIED.into()),
            }
        }
        "http" => {
            match fetch_public(location, &extract_custom_http_headers(record), MAX_HTTP_PROBE_BYTES, None) {
                Ok(page) => {
                    let ok = (200..300).contains(&page.status);
                    json!({
                        "status": if ok { "verified" } else { "failed" }, "ok": ok, "kind": kind_raw, "location": location,
                        "httpStatus": page.status, "contentType": page.content_type, "bytesRead": page.bytes.len(),
                        "latencyMs": start.elapsed().as_millis() as u64,
                        "error": if ok { Value::Null } else { json!(format!("HTTP {}", page.status)) }
                    })
                }
                Err(e) => fail(e.message),
            }
        }
        "rss" => match read_public_page(location, record, None) {
            Ok(page) => {
                let xml = decode_web_text(&page.bytes, &page.content_type);
                let items = parse_feed_items(&xml, MAX_RSS_INDEX_ITEMS);
                if items.is_empty() && !xml.contains("<rss") && !xml.contains("<feed") {
                    return fail("response does not appear to be a valid RSS or Atom feed".into());
                }
                let sample_titles: Vec<_> = items.iter().take(10).map(|i| i.title.clone()).collect();
                json!({
                    "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                    "httpStatus": page.status, "itemCount": items.len(), "sampleTitles": sample_titles,
                    "latencyMs": start.elapsed().as_millis() as u64
                })
            }
            Err(e) => fail(e),
        },
        "sqlite" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) { return fail(format!("refused to access sensitive local path: {location}")); }
            if !path.exists() { return fail(SOURCE_PATH_MISSING.into()); }
            if !path.is_file() { return fail(format!("path is not a regular file: {location}")); }
            let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match probe_sqlite_readonly(path) {
                Ok(tables) => json!({
                    "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                    "sizeBytes": size_bytes, "tableCount": tables.len(),
                    "tables": tables.iter().take(20).cloned().collect::<Vec<_>>(),
                    "latencyMs": start.elapsed().as_millis() as u64
                }),
                Err(e) => fail(e),
            }
        }
        "git" => {
            let path = Path::new(location);
            if is_sensitive_local_path(path) { return fail(format!("refused to access sensitive local path: {location}")); }
            if !path.exists() || !path.is_dir() { return fail(SOURCE_PATH_MISSING.into()); }
            if !path.join(".git").exists() { return fail(format!("directory is not a git repository (missing .git): {location}")); }
            match probe_git_repo(path) {
                Ok((branch, commits)) => json!({
                    "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                    "branch": branch, "recentCommits": commits, "latencyMs": start.elapsed().as_millis() as u64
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
                    "status": "verified", "ok": true, "kind": kind_raw, "location": location,
                    "host": res.host, "port": res.port, "mailbox": res.mailbox,
                    "messageCount": res.message_count, "latencyMs": start.elapsed().as_millis() as u64
                }),
                Err(e) => fail(e),
            }
        }
        _ => fail(format!("unsupported data source kind '{kind_raw}' for connection probe")),
    }
}

fn extract_custom_http_headers(record: &Value) -> Vec<(String, String)> {
    let Some(map) = record.pointer("/metadata/headers").and_then(Value::as_object) else { return Vec::new() };
    map.iter().filter_map(|(k, v)| {
        let key = k.trim();
        let lower = key.to_ascii_lowercase();
        if key.is_empty() || matches!(lower.as_str(), "host" | "content-length" | "transfer-encoding" | "connection" | "proxy-authorization") {
            return None;
        }
        Some((key.to_string(), v.as_str()?.trim().to_string())).filter(|(_, val)| !val.is_empty())
    }).collect()
}

fn read_public_page(location: &str, record: &Value, cancel: Option<&Arc<AtomicBool>>) -> Result<FetchedPage, String> {
    let page = fetch_public(location, &extract_custom_http_headers(record), MAX_HTTP_INDEX_BYTES + 1, cancel).map_err(|e| e.message)?;
    if !(200..300).contains(&page.status) { return Err(format!("HTTP {}", page.status)); }
    if page.bytes.len() as u64 > MAX_HTTP_INDEX_BYTES { return Err(format!("the page is larger than {} MB", MAX_HTTP_INDEX_BYTES >> 20)); }
    Ok(page)
}

struct FeedItem { title: String, link: String, published: String, summary: String }

/// Feeds carry HTML inside XML, either in CDATA or with its signs escaped.
fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r"(?is)<{tag}(?:\s[^>]*)?>(.*?)</{tag}>")).ok()?;
    let raw = re.captures(block)?.get(1)?.as_str().trim();
    let html = match raw.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>")) {
        Some(html) => html.to_owned(),
        None => raw.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"),
    };
    Some(extract_html_text(&html)).filter(|text| !text.is_empty())
}

fn extract_atom_link(block: &str) -> Option<String> {
    let re = regex::Regex::new(r#"(?is)<link\b[^>]*href=["']([^"']+)["']"#).ok()?;
    re.captures(block)?.get(1).map(|m| m.as_str().trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_feed_items(xml: &str, limit: usize) -> Vec<FeedItem> {
    let Ok(re) = regex::Regex::new(r"(?is)<item\b[^>]*>(.*?)</item>|<entry\b[^>]*>(.*?)</entry>") else { return Vec::new() };
    re.captures_iter(xml).take(limit).filter_map(|cap| {
        let body = cap.get(1).or_else(|| cap.get(2)).map_or("", |m| m.as_str());
        let title = extract_xml_tag(body, "title").unwrap_or_default();
        let link = extract_xml_tag(body, "link").or_else(|| extract_atom_link(body)).unwrap_or_default();
        let published = extract_xml_tag(body, "pubDate").or_else(|| extract_xml_tag(body, "published")).or_else(|| extract_xml_tag(body, "updated")).unwrap_or_default();
        let summary = ["content:encoded", "content", "description", "summary"].iter().find_map(|tag| extract_xml_tag(body, tag)).unwrap_or_default();
        (!title.is_empty() || !summary.is_empty()).then_some(FeedItem { title, link, published, summary })
    }).collect()
}

fn open_sqlite_readonly(path: &Path) -> Result<rusqlite::Connection, String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    rusqlite::Connection::open_with_flags(path, flags).map_err(|e| format!("failed to open SQLite database read-only: {e}"))
}

fn probe_sqlite_readonly(path: &Path) -> Result<Vec<String>, String> {
    let conn = open_sqlite_readonly(path)?;
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT ?1")
        .map_err(|e| format!("failed to query sqlite_master: {e}"))?;
    let rows = stmt.query_map([MAX_SQLITE_TABLES_SCAN as i64], |r| r.get::<_, String>(0))
        .map_err(|e| format!("failed to read table list: {e}"))?;
    Ok(rows.flatten().collect())
}

/// The tables as text, each with whether rows or cells of it are left out.
fn extract_sqlite_documents(path: &Path) -> Result<Vec<(String, String, bool)>, String> {
    let conn = open_sqlite_readonly(path)?;
    let mut stmt = conn.prepare("SELECT name, COALESCE(sql, '') FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name LIMIT ?1")
        .map_err(|e| format!("failed to query sqlite_master: {e}"))?;
    let tables: Vec<(String, String)> = stmt.query_map([MAX_SQLITE_INDEX_TABLES as i64], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| format!("failed to read sqlite schema: {e}"))?.flatten().collect();
    Ok(tables.into_iter().map(|(name, schema)| {
        let mut content = format!("# Table: {name}\n\nSchema:\n{schema}\n\n");
        let cut = append_sqlite_rows(&conn, &name, &mut content).unwrap_or(false);
        (format!("sqlite/{name}.md"), content, cut)
    }).collect())
}

fn append_sqlite_rows(conn: &rusqlite::Connection, table: &str, content: &mut String) -> rusqlite::Result<bool> {
    let from = format!("SELECT * FROM \"{}\"", table.replace('"', "\"\""));
    let limit = MAX_SQLITE_INDEX_ROWS_PER_TABLE + 1;
    // The newest rows count most. Views and some tables have no rowid.
    let mut query = conn.prepare(&format!("{from} ORDER BY rowid DESC LIMIT {limit}")).or_else(|_| conn.prepare(&format!("{from} LIMIT {limit}")))?;
    let columns: Vec<String> = query.column_names().iter().map(|s| s.to_string()).collect();
    if !columns.is_empty() { content.push_str(&format!("Columns: {}\n", columns.join(" | "))); }
    let (mut rows, mut read, mut size, mut cut) = (query.query([])?, 0usize, 0usize, false);
    while let Some(row) = rows.next()? {
        if read == MAX_SQLITE_INDEX_ROWS_PER_TABLE || size >= MAX_SQLITE_INDEX_TABLE_CHARS { return Ok(true); }
        read += 1;
        let cells: Vec<String> = (0..columns.len()).map(|i| match row.get_ref(i) {
            Ok(rusqlite::types::ValueRef::Null) => "NULL".into(),
            Ok(rusqlite::types::ValueRef::Integer(n)) => n.to_string(),
            Ok(rusqlite::types::ValueRef::Real(f)) => f.to_string(),
            Ok(rusqlite::types::ValueRef::Text(b)) => {
                let mut text = String::from_utf8_lossy(b).into_owned();
                if let Some((end, _)) = text.char_indices().nth(MAX_SQLITE_INDEX_CELL_CHARS) { text.truncate(end); cut = true; }
                text
            }
            Ok(rusqlite::types::ValueRef::Blob(b)) => format!("<blob {}B>", b.len()),
            Err(_) => String::new(),
        }).collect();
        let line = format!("Row {read}: {}\n", cells.join(" | "));
        size += line.len();
        content.push_str(&line);
    }
    Ok(cut)
}

fn git_output(path: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = std::process::Command::new("git");
    crate::local_models_plugins::hide_console_window(&mut cmd);
    cmd.arg("-C").arg(path).args(args).output()
}

fn probe_git_repo(path: &Path) -> Result<(String, Vec<String>), String> {
    let branch_out = git_output(path, &["rev-parse", "--abbrev-ref", "HEAD"]).map_err(|e| format!("failed to run git: {e}"))?;
    if !branch_out.status.success() {
        return Err(format!("git rev-parse failed: {}", String::from_utf8_lossy(&branch_out.stderr).trim()));
    }
    let branch = String::from_utf8_lossy(&branch_out.stdout).trim().to_string();
    let commits = git_output(path, &["log", "-n", "5", "--oneline"]).ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default();
    Ok((branch, commits))
}

fn extract_git_history_doc(path: &Path) -> Option<(String, String)> {
    let out = git_output(path, &["log", "-n", "50", "--date=short", "--format=%h %ad %an: %s"]).ok()?;
    if !out.status.success() { return None; }
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!body.is_empty()).then(|| ("git-history.md".into(), format!("# Recent Git Commits\n\n{body}\n")))
}

/// Adds one reading of a source to the list of recent uses. `title` is only for sources that a device
/// provides itself, such as the calendar. A use without a conversation is one by an automation.
pub fn record_data_source_usage(
    store: &Store, source_id: &str, title: Option<&str>, conversation: Option<&str>, disclosed_to_cloud: bool,
) -> Result<(), nola_store::StoreError> {
    const REPEATED_WITHIN_MS: i64 = 30_000;
    const KEPT: usize = 500;
    let lineage = conversation.map(str::trim).filter(|id| !id.is_empty())
        .map(|id| nola_store::conversation_access::lineage(store, id)).transpose()?;
    let conversation = lineage.as_ref().and_then(|owners| owners.last()).map(String::as_str);
    let now = now_ms();
    store.with_write_tx(|tx| {
        let automation = match conversation {
            None => true,
            Some(id) => id.starts_with("automation:") || tx.get_kv(&format!("scheduled_sources:{id}"))?.is_some()
                || tx.get_kv(&format!("conv_meta:{id}"))?.is_some_and(|m| m["origin"] == "automation"),
        };
        let mut rows: Vec<Value> = tx.list_module_records(KIND_DATA_SOURCE_USAGE)?;
        rows.sort_by_key(|row| std::cmp::Reverse(row["used_at_ms"].as_i64().unwrap_or(0)));
        // Several searches for one answer are one use.
        if rows.iter().take_while(|row| now - row["used_at_ms"].as_i64().unwrap_or(0) < REPEATED_WITHIN_MS).any(|row| {
            row["source_id"] == source_id && row["conversation_id"].as_str() == conversation && row["disclosed_to_cloud"] == disclosed_to_cloud
        }) { return Ok(()); }
        for row in rows.iter().skip(KEPT - 1) {
            if let Some(id) = row["id"].as_str() { tx.delete_module_record(KIND_DATA_SOURCE_USAGE, id)?; }
        }
        let id = new_id();
        tx.put_module_record(KIND_DATA_SOURCE_USAGE, &id, &json!({
            "id": id, "source_id": source_id, "source_title": title, "consumer": if automation { "automation" } else { "chat" },
            "conversation_id": conversation, "disclosed_to_cloud": disclosed_to_cloud, "used_at_ms": now,
        }))
    })
}

/// The recent uses, newest first. Sources show the name they have now, and a deleted source is not listed.
/// `disclosed_to_cloud` is null for old records that did not say.
pub fn list_data_source_usage(store: &Store) -> Result<Vec<Value>, nola_store::StoreError> {
    let sources: std::collections::HashMap<String, Value> = store.list_module_records::<Value>(KIND_DATA_SOURCE)?.into_iter()
        .filter_map(|source| Some((source["id"].as_str()?.to_owned(), source))).collect();
    let mut rows: Vec<Value> = store.list_module_records::<Value>(KIND_DATA_SOURCE_USAGE)?.into_iter().filter_map(|row| {
        let source_id = row["source_id"].as_str()?;
        let source = sources.get(source_id);
        if source.is_some_and(|source| !source["deleted_at_ms"].is_null()) { return None; }
        let title = source.and_then(|source| Args(source).str_any(&["title", "name"]))
            .or(row["source_title"].as_str()).map(str::trim).filter(|title| !title.is_empty()).unwrap_or(source_id);
        Some(json!({
            "id": row["id"], "source_id": source_id, "source_title": title,
            "consumer": if row["consumer"] == "automation" { "automation" } else { "chat" },
            "conversation_id": row["conversation_id"].as_str().filter(|id| !id.is_empty()),
            "disclosed_to_cloud": row["disclosed_to_cloud"].as_bool(), "used_at_ms": row["used_at_ms"].as_i64().unwrap_or(0),
        }))
    }).collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row["used_at_ms"].as_i64()));
    Ok(rows)
}

pub fn split_text_into_chunks(text: &str, chunk_chars: usize, overlap_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() { return Vec::new(); }
    let size = chunk_chars.max(100);
    let overlap = overlap_chars.min(size / 2);
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= size { return vec![trimmed.to_string()]; }
    let (mut chunks, mut start) = (Vec::new(), 0usize);
    while start < chars.len() {
        let mut end = (start + size).min(chars.len());
        if end < chars.len() {
            let floor = start + (size * 2 / 3);
            if let Some(rel) = chars[floor..end].iter().rposition(|&c| c == '\n')
                .or_else(|| chars[floor..end].iter().rposition(|&c| c.is_whitespace()))
            {
                end = floor + rel + 1;
            }
        }
        let cleaned = chars[start..end].iter().collect::<String>();
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() { chunks.push(cleaned.to_string()); }
        if end >= chars.len() { break; }
        let next = end.saturating_sub(overlap);
        start = if next <= start { end } else { next };
    }
    chunks
}

struct LocalFile { rel: String, path: PathBuf, stamp: String, size: u64 }

fn file_stamp(meta: &fs::Metadata) -> String {
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    format!("{}:{modified}", meta.len())
}

/// The files of a source, and whether there are more than the index takes.
fn local_files(kind: &str, location: &Path) -> Result<(Vec<LocalFile>, bool), String> {
    if is_sensitive_local_path(location) { return Err(format!("refused to index sensitive local path: {}", location.display())); }
    let mut files = Vec::new();
    if kind == "localFile" {
        let meta = fs::symlink_metadata(location).ok().filter(fs::Metadata::is_file)
            .ok_or_else(|| format!("data source file does not exist or is not a file: {}", location.display()))?;
        let rel = location.file_name().and_then(|s| s.to_str()).unwrap_or("document").to_string();
        files.push(LocalFile { rel, path: location.to_path_buf(), stamp: file_stamp(&meta), size: meta.len() });
        return Ok((files, false));
    }
    if !location.is_dir() { return Err(format!("data source folder does not exist or is not a directory: {}", location.display())); }
    // Links are not followed, so with the folder itself resolved every name below it is the real one.
    let root = fs::canonicalize(location).map_err(|e| e.to_string())?;
    let mut walk = WalkBuilder::new(&root);
    walk.hidden(false).git_ignore(true).git_global(false).git_exclude(true).follow_links(false).sort_by_file_name(std::cmp::Ord::cmp);
    walk.filter_entry(|entry| entry.depth() == 0 || !entry.file_type().is_some_and(|t| t.is_dir())
        || !entry.file_name().to_str().is_some_and(|name| SKIP_INDEX_DIRS.contains(&name)));
    for entry in walk.build().flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) || check_single_path_sensitive(entry.path()) { continue; }
        if files.len() == MAX_INDEX_FILES { return Ok((files, true)); }
        let Ok(meta) = entry.metadata() else { continue };
        let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path()).to_string_lossy().replace('\\', "/");
        files.push(LocalFile { rel, stamp: file_stamp(&meta), size: meta.len(), path: entry.into_path() });
    }
    Ok((files, false))
}

/// Identifies what a local source holds now, from file metadata alone.
fn local_source_version(kind: &str, location: &Path) -> Option<String> {
    let mut seen = String::new();
    match kind {
        "localFile" | "localFolder" | "git" => {
            for file in local_files(kind, location).ok()?.0 { seen.push_str(&format!("{}\0{}\n", file.rel, file.stamp)); }
            if kind == "git" {
                if let Ok(head) = git_output(location, &["rev-parse", "HEAD"]) { seen.push_str(&String::from_utf8_lossy(&head.stdout)); }
            }
        }
        "sqlite" => {
            seen = file_stamp(&fs::metadata(location).ok().filter(fs::Metadata::is_file)?);
            // Commits stay in the WAL until a checkpoint.
            let mut wal = location.as_os_str().to_owned();
            wal.push("-wal");
            if let Ok(meta) = fs::metadata(Path::new(&wal)) { seen.push_str(&file_stamp(&meta)); }
        }
        _ => return None,
    }
    Some(sha256_hex(seen.as_bytes())[..16].to_owned())
}

const REMOTE_REFRESH_RETRY: Duration = Duration::from_secs(60);

/// Raise it when documents are read or stored in another way: every index is then built
/// anew. Before 3, mails could hold sign-in codes and Chinese words were not found.
const INDEX_FORMAT: u32 = 3;

fn index_mark(built_at: &Value) -> String { format!("{INDEX_FORMAT}:{built_at}") }

/// Whether the index is one that this version wrote. An older Nola on the same data keeps
/// the mark but sets another time.
fn index_is_ours(metadata: &Value) -> bool { metadata["index_mark"] == index_mark(&metadata["indexed_at_ms"]) }

pub fn is_indexable_kind(kind: &str) -> bool {
    is_local_source_kind(kind) || matches!(connector_kind(kind), "http" | "rss" | "imap")
}

/// Bring an index up to date before it is read, or build the first one. Local sources
/// are compared with their files; remote ones follow their freshness policy.
/// `Ok(Some(reason))` means the older index is still usable, but is not current.
fn refresh_index(store: &Store, record: &Value, network_allowed: bool, cancel: Option<&Arc<AtomicBool>>) -> Result<Option<String>, String> {
    static FAILED: std::sync::Mutex<std::collections::BTreeMap<(u64, String), (Instant, String)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let Some(id) = record["id"].as_str() else { return Ok(None) };
    let kind = connector_kind(record["kind"].as_str().unwrap_or_default());
    if !is_indexable_kind(kind) { return Err("this kind of source has no searchable index".into()); }
    let ours = index_is_ours(&record["metadata"]);
    let indexed_at = record["metadata"]["indexed_at_ms"].as_i64().filter(|_| ours || kind != "imap");
    let policy = &record["freshness_policy"];
    let outcome = if is_local_source_kind(kind) {
        let current = local_source_version(kind, Path::new(source_location(record)));
        if ours && current.is_some() && current.as_deref() == record["metadata"]["index_version"].as_str() { return Ok(None); }
        build_index(store, id, None, false, cancel)
    } else {
        let age = policy["maximum_age_minutes"].as_i64().unwrap_or(60).max(1);
        if ours && indexed_at.is_some_and(|at| now_ms().saturating_sub(at) <= age.saturating_mul(60_000)) { return Ok(None); }
        let key = (store.instance_id(), id.to_owned());
        let recent = FAILED.lock().unwrap_or_else(|e| e.into_inner()).get(&key)
            .filter(|(at, _)| at.elapsed() < REMOTE_REFRESH_RETRY).map(|(_, error)| error.clone());
        if !network_allowed {
            Err("network access is disabled for this conversation".into())
        } else if let Some(error) = recent {
            Err(error)
        } else {
            let result = build_index(store, id, None, false, cancel);
            let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
            match &result {
                Err(error) if error != "revision_conflict" && error != STOPPED => { failed.insert(key, (Instant::now(), error.clone())); }
                _ => { failed.remove(&key); }
            }
            result
        }
    };
    match outcome {
        Ok(_) => Ok(None),
        // Another search or an edit committed first; its index is the newer one.
        Err(error) if error == "revision_conflict" => Ok(None),
        Err(error) if indexed_at.is_none() || policy["allow_stale_fallback"] == false => Err(error),
        Err(error) => Ok(Some(error)),
    }
}

/// A configured sync still refreshes on schedule, without changing any
/// conversation switches or adding connector errors to the user's message.
pub fn refresh_for_automation(
    store: &Store, conversation: &str, source_id: &str, network_allowed: bool, cloud: bool,
    cancel: Option<&Arc<AtomicBool>>,
) -> &'static str {
    let Ok(Some(record)) = store.get_module_record::<Value>(KIND_DATA_SOURCE, source_id) else {
        return "The scheduled source is unavailable.";
    };
    let kind = record["kind"].as_str().unwrap_or_default();
    if !crate::source_access::conversation_source_allowed(store, conversation, source_id, cloud).unwrap_or(false)
        || !is_indexable_kind(kind) {
        return "The scheduled source is unavailable.";
    }
    if !network_allowed && !is_local_source_kind(kind) {
        return "Source sync skipped because network access is disabled.";
    }
    match build_index(store, source_id, record["revision"].as_u64(), false, cancel) {
        Ok(_) => "Source sync completed. Use document_search to inspect its contents.",
        Err(_) => "Source sync failed. Do not describe an older index as current.",
    }
}

pub fn index_data_source(store: &Store, source_id: &str) -> Result<usize, String> {
    build_index(store, source_id, None, false, None)
}

/// Read everything again, also what looks unchanged. For people who ask for it.
pub fn index_source_revision(store: &Store, source_id: &str, expected: Option<u64>) -> Result<usize, String> {
    build_index(store, source_id, expected, true, None)
}

const STOPPED: &str = "stopped";

/// Writes an index in steps, so that nobody waits long for the database and a first run
/// that was stopped goes on where it was.
struct IndexRun<'a> {
    store: &'a Store,
    raw: &'a Value,
    source_id: &'a str,
    cancel: Option<&'a Arc<AtomicBool>>,
    now: i64,
    /// What the index has already. Kept even during full re-index (`everything == true`) so
    /// intermediate batches never wipe the prior valid index before completion.
    known: Option<std::collections::HashMap<String, SourceDocument>>,
    everything: bool,
    seen: std::collections::HashSet<String>,
    batch: Vec<(SourceDocument, Vec<DocChunkRecord>)>,
    batch_bytes: usize,
    files: usize,
    chunks: i64,
    limits: std::collections::BTreeMap<String, u64>,
}

impl IndexRun<'_> {
    fn stopped(&self) -> bool { self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) }

    /// Whether this document has to be read. The index keeps one with the same stamp.
    fn wants(&mut self, path: &str, stamp: &str) -> Result<bool, String> {
        if self.stopped() { return Err(STOPPED.into()); }
        if self.seen.contains(path) { return Ok(false); }
        if self.chunks >= MAX_INDEX_CHUNKS {
            self.limit("left_out");
            return Ok(false);
        }
        if !self.everything {
            if let Some(known) = self.known.as_ref().and_then(|known| known.get(path)).filter(|known| known.stamp == stamp).cloned() {
                self.count(&known);
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn limit(&mut self, reason: &str) { *self.limits.entry(reason.to_owned()).or_default() += 1; }

    fn count(&mut self, document: &SourceDocument) {
        self.seen.insert(document.path.clone());
        self.files += usize::from(document.chunks > 0);
        self.chunks += document.chunks;
        if let Some(note) = &document.note { self.limit(note); }
    }

    fn put(&mut self, path: &str, stamp: &str, text: &str, note: Option<&str>) -> Result<(), String> {
        let parts = split_text_into_chunks(text, DEFAULT_CHUNK_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS);
        if self.chunks + parts.len() as i64 > MAX_INDEX_CHUNKS {
            self.limit("left_out");
            return Ok(());
        }
        let chunks: Vec<_> = parts.into_iter().enumerate().map(|(index, content)| DocChunkRecord {
            id: format!("{}:{path}:{index}", self.source_id), source_id: self.source_id.to_owned(), path: path.to_owned(),
            chunk_index: index as i64, sha256: sha256_hex(content.as_bytes()), content, updated_at_ms: self.now,
        }).collect();
        let document = SourceDocument { path: path.to_owned(), stamp: stamp.to_owned(), chunks: chunks.len() as i64, note: note.map(str::to_owned) };
        self.count(&document);
        self.batch_bytes += text.len();
        self.batch.push((document, chunks));
        if self.batch_bytes >= 1024 * 1024 || self.batch.len() >= 500 { self.write(None)?; }
        Ok(())
    }

    /// A document that has no file times: its text tells whether it changed.
    fn put_text(&mut self, path: &str, text: &str, note: Option<&str>) -> Result<(), String> {
        let stamp = sha256_hex(text.as_bytes());
        if self.wants(path, &stamp)? { self.put(path, &stamp, text, note)?; }
        Ok(())
    }

    /// Commit what was read. With `metadata` the index is complete: what the source no longer has goes.
    fn write(&mut self, metadata: Option<serde_json::Map<String, Value>>) -> Result<(), String> {
        let gone: Vec<&str> = match (&metadata, &self.known) {
            (Some(_), Some(known)) => known.keys().map(String::as_str).filter(|path| !self.seen.contains(*path)).collect(),
            _ => Vec::new(),
        };
        let written = self.store.with_write_tx(|tx| {
            let Some(mut record) = tx.get_module_record::<Value>(KIND_DATA_SOURCE, self.source_id)? else { return Ok(false) };
            if !record["deleted_at_ms"].is_null() || record["deleted"] == true
                || ["revision", "created_at_ms", "kind", "configuration", "location", "metadata"].iter().any(|k| record[*k] != self.raw[*k])
            {
                return Ok(false);
            }
            if metadata.is_some() && self.known.is_none() { tx.delete_source_chunks(self.source_id)?; }
            tx.put_source_documents(self.source_id, &self.batch)?;
            let Some(metadata) = metadata else { return Ok(true) };
            tx.delete_source_documents(self.source_id, &gone)?;
            match record["metadata"].as_object_mut() {
                Some(kept) => kept.extend(metadata),
                None => record["metadata"] = Value::Object(metadata),
            }
            tx.put_module_record(KIND_DATA_SOURCE, self.source_id, &record)?;
            // Another process can have built the same index at the same time.
            if tx.source_document_count(self.source_id)? != self.seen.len() { return Err(nola_store::StoreError::Other("revision_conflict".into())); }
            Ok(true)
        });
        match written {
            Ok(true) => {}
            Ok(false) => return Err("revision_conflict".into()),
            Err(nola_store::StoreError::Other(reason)) => return Err(reason),
            Err(e) => return Err(e.to_string()),
        }
        self.known.get_or_insert_default();
        self.batch.clear();
        self.batch_bytes = 0;
        Ok(())
    }
}

/// What the index leaves out, for the model. `None` when it has everything.
pub fn index_gaps(metadata: &Value) -> Option<String> {
    let limits = metadata["index_limits"].as_object()?;
    let gaps: Vec<String> = [
        ("more_files", format!("only the first {MAX_INDEX_FILES} files are indexed")),
        ("too_large", format!("{{n}} file(s) larger than {} MB are left out", MAX_INDEX_FILE_BYTES >> 20)),
        ("cut", "{n} document(s) or table(s) are so long that only a part is indexed".into()),
        ("unreadable", "{n} file(s) have no text that could be read".into()),
        ("left_out", "{n} document(s) are left out because the index of this source is full".into()),
    ].into_iter().filter_map(|(key, text)| Some(text.replace("{n}", &limits.get(key)?.as_u64()?.to_string()))).collect();
    (!gaps.is_empty()).then(|| gaps.join("; "))
}

/// One reader at a time per source. Whoever waited takes over the index that was built meanwhile.
fn build_index(store: &Store, source_id: &str, expected: Option<u64>, everything: bool, cancel: Option<&Arc<AtomicBool>>) -> Result<usize, String> {
    type Turns = std::collections::BTreeMap<(u64, String), std::sync::Weak<std::sync::Mutex<()>>>;
    static TURNS: std::sync::Mutex<Turns> = std::sync::Mutex::new(Turns::new());
    let turn = {
        let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        turns.retain(|_, turn| turn.strong_count() > 0);
        let slot = turns.entry((store.instance_id(), source_id.to_owned())).or_default();
        slot.upgrade().unwrap_or_else(|| { let turn = Arc::default(); *slot = Arc::downgrade(&turn); turn })
    };
    let asked_at = now_ms();
    let mut waited = false;
    let _turn = loop {
        match turn.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) => return Err(STOPPED.into()),
            Err(std::sync::TryLockError::WouldBlock) => { waited = true; std::thread::sleep(Duration::from_millis(50)); }
        }
    };
    let raw = store.get_module_record::<Value>(KIND_DATA_SOURCE, source_id)
        .map_err(|e| e.to_string())?.ok_or_else(|| format!("data source '{source_id}' not found"))?;
    if !raw["deleted_at_ms"].is_null() || raw["deleted"] == true {
        return Err(format!("data source '{source_id}' has been deleted"));
    }
    if expected.is_some_and(|rev| rev != raw["revision"].as_u64().unwrap_or(1)) { return Err("revision_conflict".into()); }
    if waited && raw["metadata"]["indexed_at_ms"].as_i64().is_some_and(|at| at >= asked_at) {
        return Ok(raw["metadata"]["indexed_chunks"].as_u64().unwrap_or(0) as usize);
    }
    let kind_norm = connector_kind(raw["kind"].as_str().unwrap_or_default());
    let location_str = source_location(&raw);
    let mut stats = serde_json::Map::new();
    if location_str.is_empty() || (is_local_source_kind(kind_norm) && is_sensitive_local_path(Path::new(location_str))) {
        return Err("invalid_source_location".to_owned());
    }
    let location = Path::new(location_str);
    if is_local_source_kind(kind_norm) && !packaged_file_allowed(&raw, location) {
        return Err("invalid_source_location".into());
    }
    // Taken before reading: an edit made during indexing triggers another pass.
    if let Some(version) = local_source_version(kind_norm, location) { stats.insert("index_version".into(), json!(version)); }
    let metadata = &raw["metadata"];
    let rebuild_all = everything || !(index_is_ours(metadata) || metadata["indexed_at_ms"].is_null());
    let known = store.source_documents(source_id).map_err(|e| e.to_string())?
        .map(|documents| documents.into_iter().map(|document| (document.path.clone(), document)).collect());
    let mut run = IndexRun {
        store, raw: &raw, source_id, cancel, now: now_ms(), known, everything: rebuild_all, seen: Default::default(), batch: Vec::new(), batch_bytes: 0,
        files: 0, chunks: 0, limits: Default::default(),
    };

    match kind_norm {
        "localFile" | "localFolder" | "git" => {
            if kind_norm == "git" && !location.join(".git").exists() {
                return Err(format!("directory is not a git repository (missing .git): {location_str}"));
            }
            let (files, more) = local_files(kind_norm, location)?;
            if more { run.limit("more_files"); }
            for file in files {
                let stamp = format!("{INDEX_FORMAT}:{}", file.stamp);
                if !run.wants(&file.rel, &stamp)? { continue; }
                if file.size > MAX_INDEX_FILE_BYTES { run.put(&file.rel, &stamp, "", Some("too_large"))?; continue; }
                // Read via O_NONBLOCK + fstat regular-file bounded reader so FIFOs cannot hang and growing files cannot OOM.
                let Ok((_, bytes)) = nola_tools::file_pipeline::read_regular_file_bounded(&file.path, MAX_INDEX_FILE_BYTES) else { run.limit("unreadable"); continue };
                let name = file.path.file_name().and_then(|s| s.to_str()).unwrap_or(&file.rel);
                let read = parse_document(name, "", &bytes);
                let note = match read.status {
                    "ok" => read.truncated.then_some("cut"),
                    "empty" | "media" | "unsupported" => None,
                    _ => Some("unreadable"),
                };
                run.put(&file.rel, &stamp, if read.status == "ok" { &read.text } else { "" }, note)?;
            }
            if kind_norm == "git" {
                if let Some((rel, doc)) = extract_git_history_doc(location) { run.put_text(&rel, &doc, None)?; }
            }
        }
        "sqlite" => {
            if !location.is_file() { return Err(format!("SQLite database file does not exist or is not a file: {location_str}")); }
            for (rel, doc, cut) in extract_sqlite_documents(location)? { run.put_text(&rel, &doc, cut.then_some("cut"))?; }
        }
        "rss" => {
            let page = read_public_page(location_str, &raw, cancel)?;
            for (idx, item) in parse_feed_items(&decode_web_text(&page.bytes, &page.content_type), MAX_RSS_INDEX_ITEMS).into_iter().enumerate() {
                run.put_text(&format!("feed/item-{idx}.md"), &format!("# {}\nPublished: {}\nLink: {}\n\n{}", item.title, item.published, item.link, item.summary), None)?;
            }
        }
        "http" => {
            let page = read_public_page(location_str, &raw, cancel)?;
            let (text, cut) = web_page_text(&page);
            if text.trim().is_empty() { return Err("the page has no text that can be read".into()); }
            run.put_text(location_str, &text, cut.then_some("cut"))?;
        }
        "imap" => {
            let secret = load_data_source_secret_from_store(store, source_id);
            let meta = if raw["metadata"].as_object().is_some_and(|m| !m.is_empty()) {
                &raw["metadata"]
            } else {
                raw.pointer("/configuration/parameters").unwrap_or(&raw["metadata"])
            };
            let spec = crate::imap_source::parse_imap_spec(location_str, meta, secret.as_deref())?;
            let fetched = crate::imap_source::fetch_recent_imap_messages(&spec)?;
            for msg in &fetched.messages {
                let doc = format!("# {}\nFrom: {}\nTo: {}\nDate: {}\nMailbox: {}\n\n{}", msg.subject, msg.from, msg.to, msg.date, fetched.mailbox, msg.body);
                run.put_text(&format!("email/msg-{}.md", msg.seq), &doc, None)?;
            }
            stats.insert("redacted_security_emails".into(), json!(fetched.redacted_security_emails));
            stats.insert("total_messages".into(), json!(fetched.total_messages));
        }
        other => return Err(format!("data source kind '{other}' does not support RAG indexing")),
    }

    let built_at = json!(run.now);
    stats.insert("indexed_files".into(), json!(run.files));
    stats.insert("indexed_chunks".into(), json!(run.chunks));
    stats.insert("index_limits".into(), json!(run.limits));
    stats.insert("index_mark".into(), json!(index_mark(&built_at)));
    stats.insert("indexed_at_ms".into(), built_at);
    run.write(Some(stats))?;
    Ok(run.chunks as usize)
}

/// The text of a web page, PDF or data file, and whether it was cut.
fn web_page_text(page: &FetchedPage) -> (String, bool) {
    let kind = page.content_type.to_ascii_lowercase();
    if kind.contains("json") {
        let text = decode_web_text(&page.bytes, &page.content_type);
        let pretty = serde_json::from_str::<Value>(&text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok());
        return (pretty.unwrap_or_else(|| text.into_owned()), false);
    }
    let read = parse_document(page.url.path(), &page.content_type, &page.bytes);
    if read.status == "ok" && read.format != "text" { return (read.text, read.truncated); }
    let text = decode_web_text(&page.bytes, &page.content_type);
    if read.status != "ok" && !kind.starts_with("text/") { return (String::new(), false); }
    // Some servers send pages without saying that they are HTML.
    if text.trim_start().starts_with('<') { (extract_html_text(&text), false) } else { (text.into_owned(), false) }
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    register_source_tools(suite, registry, true);
}

/// Mobile files, connectors and health data always require the owning device
/// adapter. This also applies when a background worker restores its registry.
pub fn register_source_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry, management: bool) {
    if cfg!(any(target_os = "ios", target_os = "android")) { return; }
    if management { registry.register(Arc::new(DataSourceManageTool { suite: Arc::clone(suite) })); }
    registry.register(Arc::new(DocumentSearchTool::new(Arc::clone(suite))));
}

#[derive(Default)]
pub struct SourceSearch {
    pub hits: Vec<nola_store::DocChunkHit>,
    pub searched: usize,
    /// Sources whose index could not be brought up to date, and why.
    pub not_current: Vec<Value>,
    pub in_part: Vec<Value>,
}

/// Bring the index of these sources up to date and search it. Chats, the panel of the
/// Web app and the terminal all search this way.
pub fn search_sources(
    store: &Store, sources: &[Value], query: &str, limit: usize, network_allowed: bool, cancel: Option<&Arc<AtomicBool>>,
) -> Result<SourceSearch, String> {
    let (mut found, mut current) = (SourceSearch::default(), Vec::new());
    for source in sources {
        let Some(id) = source["id"].as_str() else { continue };
        let refreshed = refresh_index(store, source, network_allowed, cancel);
        if let Ok(Some(reason)) | Err(reason) = &refreshed {
            found.not_current.push(json!({"source_id": id, "searched": refreshed.is_ok(), "reason": reason}));
        }
        if refreshed.is_err() { continue; }
        current.push(id.to_owned());
        let record = store.get_module_record::<Value>(KIND_DATA_SOURCE, id).map_err(|e| e.to_string())?.unwrap_or_default();
        if let Some(missing) = index_gaps(&record["metadata"]) { found.in_part.push(json!({"source_id": id, "missing": missing})); }
    }
    found.searched = current.len();
    // Never let an empty authorized set mean "search the entire index".
    if current.is_empty() { return Ok(found); }
    // One long document must not hide the others.
    const HITS_PER_DOCUMENT: usize = 3;
    let mut per_document = std::collections::HashMap::new();
    let (mut hits, rest): (Vec<_>, Vec<_>) = store.search_doc_chunks(Some(&current), query, limit * 4).map_err(|e| e.to_string())?.into_iter().partition(|hit| {
        let seen = per_document.entry((hit.source_id.clone(), hit.path.clone())).or_insert(0);
        *seen += 1;
        *seen <= HITS_PER_DOCUMENT
    });
    hits.extend(rest);
    hits.truncate(limit);
    found.hits = hits;
    Ok(found)
}

/// Every source that a person can search, for the places where they search themselves.
pub fn searchable_sources(store: &Store) -> Result<Vec<Value>, String> {
    let mut sources = store.list_module_records::<Value>(KIND_DATA_SOURCE).map_err(|e| e.to_string())?;
    sources.retain(|record| record["deleted_at_ms"].is_null() && is_indexable_kind(record["kind"].as_str().unwrap_or_default())
        && crate::source_access::source_validation_ready(record));
    Ok(sources)
}

pub struct DocumentSearchTool { suite: Arc<ModulesSuite> }

impl DocumentSearchTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self { Self { suite } }
}

/// Check IDs from the actual rows, including partial-index notices. A search
/// with no explicit ID can return rows from several independently revoked sources.
fn result_allowed(store: &Store, owner: &str, cloud: bool, result: Option<(&Value, &Value)>) -> bool {
    let Some((args, data)) = result else { return true };
    let mut ids = std::collections::BTreeSet::new();
    for field in ["hits", "not_current", "indexed_in_part", "usage", "data_sources"] {
        if let Some(items) = data[field].as_array() {
            for item in items {
                let Some(id) = item[if field == "data_sources" { "id" } else { "source_id" }].as_str() else { return false };
                ids.insert(id);
            }
        }
    }
    if matches!(args["action"].as_str(), Some("test" | "touch" | "index")) {
        let Some(id) = args["id"].as_str() else { return false };
        ids.insert(id);
    }
    let ids = ids.into_iter().collect::<Vec<_>>();
    crate::source_access::readable_ids(store, owner, cloud, &ids)
        .is_ok_and(|allowed| allowed.len() == ids.len())
}

impl SourceReader for DocumentSearchTool {
    fn permits(&self, owner: &str, cloud: bool, result: Option<(&Value, &Value)>) -> bool {
        result_allowed(&self.suite.store, owner, cloud, result)
    }

    fn permitted_context(&self, owner: &str, cloud: bool, ids: &[&str]) -> std::collections::BTreeSet<String> {
        crate::source_access::readable_ids(&self.suite.store, owner, cloud, ids).unwrap_or_default()
    }

    fn context(&self, session: &str, cloud: bool) -> Vec<nola_types::FrozenSystemBlock> {
        crate::source_access::conversation_source_blocks(&self.suite.store, session, cloud)
    }
}

impl ToolHandler for DocumentSearchTool {
    fn source_reader(&self) -> Option<&dyn SourceReader> { Some(self) }

    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "document_search",
            "Search indexed DataSource document chunks (UTF-8, PDF, DOCX, XLSX) using SQLite FTS5 BM25 ranking.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "maxLength": 512, "description": "Search query" },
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
        let Some(query) = a.str_trimmed("query") else { return err_tool("missing_param", "missing non-empty 'query'"); };
        if query.chars().count() > 512 { return err_tool("invalid_source_arguments", "Keep the search query within 512 characters."); }
        let limit = a.usize("limit", 10).clamp(1, 50);
        let mut source_ids = a.str_list_trimmed("source_ids");
        if let Some(single) = a.str_trimmed("source_id") {
            if !source_ids.iter().any(|s| s == single) { source_ids.push(single.to_string()); }
        }
        let explicit = args.get("source_ids").is_some() || args.get("source_id").is_some();
        let search = || -> Result<_, String> {
            if ctx.session_id.is_empty() { return Ok(SourceSearch::default()); }
            let ids = source_ids.iter().map(String::as_str).collect::<Vec<_>>();
            let mut chosen = crate::source_access::readable_sources(
                &self.suite.store, &ctx.session_id, ctx.model_discloses_externally(), explicit.then_some(ids.as_slice()),
            ).map_err(|e| e.to_string())?;
            chosen.retain(|record| is_indexable_kind(record["kind"].as_str().unwrap_or_default()));
            let found = search_sources(&self.suite.store, &chosen, query, limit, ctx.network_allowed, ctx.cancel.as_ref())?;
            // Refresh can involve network I/O. Authorization may have changed
            // during it, before usage is recorded or data reaches the agent.
            let ids = chosen.iter().filter_map(|s| s["id"].as_str()).collect::<Vec<_>>();
            if !crate::source_access::readable_ids(&self.suite.store, &ctx.session_id, ctx.model_discloses_externally(), &ids)
                .is_ok_and(|allowed| allowed.len() == ids.len()) {
                return Err("source_revoked".into());
            }
            for id in found.hits.iter().map(|hit| hit.source_id.as_str()).collect::<std::collections::BTreeSet<_>>() {
                record_data_source_usage(&self.suite.store, id, None, Some(&ctx.session_id), ctx.model_discloses_externally()).map_err(|e| e.to_string())?;
            }
            Ok(found)
        };
        match search() {
            Ok(found) => {
                let mut remaining = nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES - 512 - json!(query).to_string().len();
                let mut out = json!({"query": query, "searched_sources": found.searched});
                if found.searched == 0 && found.not_current.is_empty() {
                    out["note"] = json!("No indexable source is enabled for this search.");
                }
                // Charge serialized bytes, including escaped content. Keep connector
                // URLs, absolute locations and refresh diagnostics out of model input.
                let mut bounded_rows = |field: &str, rows: &mut dyn Iterator<Item = Value>| {
                    let mut items = Vec::new();
                    for row in rows {
                        let size = row.to_string().len() + 1;
                        if size > remaining {
                            out["more"] = json!("Results omitted for length. Ask a narrower question.");
                            break;
                        }
                        remaining -= size;
                        items.push(row);
                    }
                    if !items.is_empty() || field == "hits" { out[field] = Value::Array(items); }
                };
                bounded_rows("hits", &mut found.hits.into_iter().map(|hit| {
                    let path = if hit.path.contains("://") || Path::new(&hit.path).is_absolute() {
                        "source"
                    } else { hit.path.as_str() };
                    json!({"source_id":hit.source_id, "path":path, "chunk_index":hit.chunk_index,
                        "content":hit.content, "score":hit.score, "updated_at_ms":hit.updated_at_ms})
                }));
                bounded_rows("not_current", &mut found.not_current.into_iter().map(|note|
                    json!({"source_id":note["source_id"], "searched":note["searched"], "reason":"refresh_failed"})));
                bounded_rows("indexed_in_part", &mut found.in_part.into_iter());
                let count = out["hits"].as_array().map_or(0, Vec::len);
                out["count"] = json!(count);
                ok_json(out, format!("Found {count} matching document chunk(s)"))
            }
            Err(e) if e == "source_revoked" => err_tool("source_revoked", "Source access changed. Check current access."),
            Err(_) => err_tool("ds_search_error", "Could not search the current sources."),
        }
    }
}

pub fn source_location(record: &Value) -> &str {
    record.pointer("/configuration/location").and_then(Value::as_str)
        .or_else(|| Args(record).str_any(&["location", "path", "url", "endpoint"])).unwrap_or("").trim()
}

pub fn connector_kind(raw: &str) -> &str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" | "localfile" | "local_file" | "file" => "localFile",
        "localfolder" | "local_folder" | "local_dir" | "localdirectory" | "local_directory" | "folder" | "dir" | "directory" => "localFolder",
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

/// Do not spill private records into the general-purpose tool output store.
fn source_page(key: &str, rows: impl Iterator<Item = Value>, args: &Value) -> ToolExecutionResult {
    let offset = Args(args).usize("offset", 0);
    let limit = Args(args).usize("limit", 20).clamp(1, 50);
    let mut items = Vec::new();
    let mut more = false;
    let mut remaining = nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES - 512;
    for row in rows.skip(offset) {
        let bytes = row.to_string().len() + 1;
        if items.len() == limit || bytes > remaining {
            more = true;
            break;
        }
        remaining -= bytes;
        items.push(row);
    }
    let count = items.len();
    if more && count == 0 { return err_tool("source_result_too_large", "This source record exceeds the page size."); }
    let mut out = json!({"count":count, (key):items});
    if more { out["next_offset"] = json!(offset.saturating_add(count)); }
    ok_json(out, format!("Listed {count} source record(s)"))
}

struct DataSourceManageTool { suite: Arc<ModulesSuite> }

impl SourceReader for DataSourceManageTool {
    fn permits(&self, owner: &str, cloud: bool, result: Option<(&Value, &Value)>) -> bool {
        result_allowed(&self.suite.store, owner, cloud, result)
    }
}

impl ToolHandler for DataSourceManageTool {
    fn source_reader(&self) -> Option<&dyn SourceReader> { Some(self) }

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
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "offset": { "type": "integer", "minimum": 0, "description": "For list and usage use next_offset from the previous page." },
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
            let Some(id) = a.str_trimmed("id") else { return err_tool("missing_param", "missing 'id'"); };
            if !crate::source_access::conversation_source_allowed(&self.suite.store, &ctx.session_id, id, ctx.model_discloses_externally()).unwrap_or(false) {
                return err_tool("source_access_denied", "Choose a registered source enabled for this conversation.");
            }
        }
        match action {
            "create" => {
                let mut rec = DataSourceRecord {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_or("name", "DataSource").to_string(),
                    kind: a.str_or("kind", "directory").to_string(),
                    location: a.str_or("location", "").to_string(),
                    metadata: args.get("metadata").cloned().unwrap_or_else(|| json!({})),
                    usage_count: 0, updated_at_ms: now_ms(),
                };
                if is_local_source_kind(&rec.kind) {
                    if rec.location.trim().is_empty() { return err_tool("missing_param", "missing 'location'"); }
                    let candidate = ctx.workspace_root.join(rec.location.trim());
                    if is_sensitive_local_path(&candidate) {
                        return err_tool("sensitive_path_denied", "Cannot register a sensitive local path.");
                    }
                    let (Ok(ws), Ok(target)) = (ctx.workspace_root.canonicalize(), candidate.canonicalize()) else {
                        return err_tool("invalid_source_location", "Cannot resolve the local path.");
                    };
                    if !target.starts_with(&ws) {
                        return err_tool("workspace_boundary_denied", "Cannot register a path outside the workspace.");
                    }
                    let directory = matches!(connector_kind(&rec.kind), "localFolder" | "git");
                    if !candidate.symlink_metadata().is_ok_and(|meta| if directory { meta.is_dir() } else { meta.is_file() }) {
                        return err_tool("invalid_source_location", "Check the source type and local path.");
                    }
                    // Indexing can happen in another process with a different working directory.
                    rec.location = target.to_string_lossy().into_owned();
                }
                match crate::source_access::register_for_turn(
                    &self.suite, &ctx.session_id, &rec, ctx.model_discloses_externally(),
                ) {
                    Ok(()) => ok_json(json!({"id":rec.id,"name":rec.name,"kind":rec.kind}), "Registered data source"),
                    Err((code, reason)) => err_tool(code, reason),
                }
            }
            "list" => {
                let records = match crate::source_access::readable_sources(
                    &self.suite.store, &ctx.session_id, ctx.model_discloses_externally(), None,
                ) {
                    Ok(records) => records,
                    Err(_) => return err_tool("ds_error", "Could not read the source directory."),
                };
                let items = records.into_iter().map(|r| json!({
                    "id": r["id"], "name": r.get("name").unwrap_or(&r["title"]),
                    "kind": r["kind"], "updated_at_ms": r["updated_at_ms"],
                }));
                source_page("data_sources", items, &args)
            }
            "index" => {
                let id = match a.req_str("id") { Ok(v) => v, Err(e) => return e };
                if let Ok(Some(record)) = self.suite.get_record::<Value>(KIND_DATA_SOURCE, id) {
                    let kind_norm = connector_kind(record["kind"].as_str().unwrap_or_default());
                    if matches!(kind_norm, "http" | "rss" | "imap") && !ctx.network_allowed {
                        return err_tool("network_denied", "Network access is disabled for this conversation; cannot index remote data source.");
                    }
                }
                match build_index(&self.suite.store, id, None, false, ctx.cancel.as_ref()) {
                    Ok(n) => ok_json(json!({"id": id, "indexed": true, "chunk_count": n}), format!("Indexed data source '{id}' ({n} chunk(s))")),
                    Err(_) => err_tool("ds_index_error", "Source indexing failed. Check the connector in Data Center."),
                }
            }
            "search" => {
                let mut search_args = args.clone();
                if let Some(id) = a.str("id") {
                    if let Some(obj) = search_args.as_object_mut() { obj.entry("source_id").or_insert_with(|| json!(id)); }
                }
                DocumentSearchTool::new(Arc::clone(&self.suite)).execute(ctx, search_args)
            }
            "test" => {
                let id = a.str_or("id", "");
                let Ok(Some(record)) = self.suite.get_record::<Value>(KIND_DATA_SOURCE, id) else {
                    return err_tool("not_found", "Data source not found");
                };
                let kind_norm = connector_kind(record["kind"].as_str().unwrap_or_default());
                if matches!(kind_norm, "http" | "rss" | "imap") && !ctx.network_allowed {
                    return err_tool("network_denied", "Network access is disabled for this conversation; cannot test remote data source.");
                }
                let probe = test_data_source_connection_with_secret(&record, load_data_source_secret_from_store(&self.suite.store, id).as_deref());
                if probe["ok"].as_bool() == Some(true) {
                    ok_json(json!({"ok":true,"source_id":id}), "Data source connection verified")
                } else {
                    err_tool("ds_probe_failed", "Source connection failed. Check the connector in Data Center.")
                }
            }
            "touch" => {
                let id = match a.req_str("id") { Ok(v) => v, Err(e) => return e };
                match record_data_source_usage(&self.suite.store, id, None, Some(&ctx.session_id), ctx.model_discloses_externally()) {
                    Ok(()) => ok_json(json!({"id": id, "recorded": true}), format!("Recorded a use of '{id}'")),
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            "usage" => {
                let usage = match list_data_source_usage(&self.suite.store) { Ok(usage) => usage, Err(e) => return err_tool("ds_error", e.to_string()) };
                let visible: Vec<_> = usage.into_iter().filter(|v| v["conversation_id"] == ctx.session_id).collect();
                let ids = visible.iter().filter_map(|v| v["source_id"].as_str()).collect::<Vec<_>>();
                let allowed = match crate::source_access::readable_ids(
                    &self.suite.store, &ctx.session_id, ctx.model_discloses_externally(), &ids,
                ) {
                    Ok(allowed) => allowed,
                    Err(_) => return err_tool("ds_error", "Could not read the source directory."),
                };
                let usage = visible.into_iter().filter(|v| v["source_id"].as_str().is_some_and(|id| allowed.contains(id)));
                source_page("usage", usage, &args)
            }
            "delete" => {
                let id = match a.req_str("id") { Ok(v) => v, Err(e) => return e };
                match self.suite.store.with_write_tx(|tx| {
                    if let Err(error) = crate::source_access::authorize_change(
                        tx, &ctx.session_id, self.suite.turn_claim.as_ref(),
                    )? {
                        return Ok(Err(error));
                    }
                    let Some(record) = tx.get_module_record::<Value>(KIND_DATA_SOURCE, id)? else { return Ok(Ok(false)) };
                    if !record["deleted_at_ms"].is_null() { return Ok(Ok(false)); }
                    delete_source_record(tx, id, &record)?;
                    Ok(Ok(true))
                }) {
                    Ok(Err((code, reason))) => err_tool(code, reason),
                    Ok(Ok(deleted)) => {
                        if deleted {
                            if let Err(e) = forget_source_secret(&self.suite.store, id) {
                                return err_tool("ds_error", e.to_string());
                            }
                        }
                        ok_json(json!({"id": id, "deleted": deleted}), format!("Deleted data source '{id}'"))
                    }
                    Err(e) => err_tool("ds_error", e.to_string()),
                }
            }
            other => unsupported_action("data_source", other),
        }
    }
}
