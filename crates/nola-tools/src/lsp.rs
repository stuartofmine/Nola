// SPDX-License-Identifier: AGPL-3.0-only
//! Real JSON-RPC 2.0 Language Server Protocol (LSP) client pool + diagnostics/navigation tool:
//! - Dedicated background reader thread with finite `recv_timeout(10s)` (never blocks forever!)
//! - Caches push `textDocument/publishDiagnostics` notifications
//! - Strictly rejects reverse server-initiated edit/command requests with JSON-RPC `-32601`
//! - Properly kills & reaps LSP child processes on `Drop` and evicts dead/timed-out sessions
//! - Enforces 8 MiB `Content-Length` cap, 8 KiB header cap, and rejects duplicate `Content-Length`
//! - Session-isolated pool keyed by `(session_id, workspace_root, language_id)`
//! - Built-in servers for Rust, Python, TypeScript/JS, Go, C/C++, Swift (`sourcekit-lsp`),
//!   and Kotlin (`kotlin-language-server`), plus `NOLA_LSP_SERVERS_JSON` env override
//! - Returns explicit structured errors when LSP servers are unavailable (no silent fallbacks!)

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use nola_types::{now_ms, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use crate::file_pipeline::{path_within_workspace, resolve_path};
use crate::process_util::configure_process_group;
use crate::{ToolContext, ToolHandler};

const LSP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LSP_POOL_SESSIONS: usize = 8;
const MAX_PUBLISHED_DIAGNOSTIC_URIS: usize = 256;
pub(crate) const MAX_LSP_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_LSP_HEADER_BYTES: usize = 8 * 1024;

fn record_published_diagnostics(
    cache: &mut BTreeMap<String, Vec<Value>>,
    uri: String,
    diagnostics: Vec<Value>,
    max_uris: usize,
) {
    if !cache.contains_key(&uri) && cache.len() >= max_uris {
        if let Some(evict_key) = cache.keys().next().cloned() {
            cache.remove(&evict_key);
        }
    }
    cache.insert(uri, diagnostics);
}

#[derive(Debug, Clone)]
struct LspServerSpec {
    language_id: String,
    bin: String,
    args: Vec<String>,
    extensions: Vec<String>,
    source: &'static str,
}

fn builtin_lsp_servers() -> Vec<LspServerSpec> {
    const BUILTINS: &[(&str, &str, &[&str], &[&str])] = &[
        ("rust", "rust-analyzer", &[], &["rs"]),
        ("python", "pyright-langserver", &["--stdio"], &["py"]),
        ("typescript", "typescript-language-server", &["--stdio"], &["ts", "tsx", "js", "jsx"]),
        ("go", "gopls", &[], &["go"]),
        ("cpp", "clangd", &[], &["c", "cc", "cpp", "h", "hpp"]),
        ("swift", "sourcekit-lsp", &[], &["swift"]),
        ("kotlin", "kotlin-language-server", &[], &["kt", "kts"]),
    ];
    BUILTINS
        .iter()
        .map(|&(lang, bin, args, exts)| LspServerSpec {
            language_id: lang.into(),
            bin: bin.into(),
            args: args.iter().map(|s| (*s).into()).collect(),
            extensions: exts.iter().map(|s| (*s).into()).collect(),
            source: "builtin",
        })
        .collect()
}

fn parse_env_lsp_overrides(raw: &str) -> Vec<LspServerSpec> {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut overrides = Vec::new();
    let parse_obj = |obj: &serde_json::Map<String, Value>, fallback_lang: Option<&str>| -> Option<LspServerSpec> {
        let bin = obj.get("bin").or_else(|| obj.get("command")).and_then(|v| v.as_str())?.trim();
        if bin.is_empty() {
            return None;
        }
        let language_id = obj
            .get("language_id")
            .and_then(|v| v.as_str())
            .or(fallback_lang)
            .unwrap_or("custom")
            .trim()
            .to_ascii_lowercase();
        let args: Vec<String> = obj
            .get("args")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut extensions: Vec<String> = obj
            .get("extensions")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| {
                        v.as_str()
                            .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                    })
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if extensions.is_empty() {
            if let Some(ext) = fallback_lang.map(|s| s.trim_start_matches('.').to_ascii_lowercase()) {
                extensions.push(ext);
            }
        }
        Some(LspServerSpec {
            language_id,
            bin: bin.to_string(),
            args,
            extensions,
            source: "env",
        })
    };

    match val {
        Value::Array(arr) => {
            for item in arr {
                if let Some(obj) = item.as_object() {
                    if let Some(spec) = parse_obj(obj, None) {
                        overrides.push(spec);
                    }
                }
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                if let Some(obj) = v.as_object() {
                    if let Some(spec) = parse_obj(obj, Some(&k)) {
                        overrides.push(spec);
                    }
                }
            }
        }
        _ => {}
    }
    overrides
}

fn configured_lsp_servers() -> Vec<LspServerSpec> {
    let mut specs = builtin_lsp_servers();
    if let Ok(raw) = std::env::var("NOLA_LSP_SERVERS_JSON") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let env_specs = parse_env_lsp_overrides(trimmed);
            for ov in env_specs {
                if let Some(existing) = specs
                    .iter_mut()
                    .find(|s| s.language_id == ov.language_id)
                {
                    *existing = ov;
                } else {
                    specs.push(ov);
                }
            }
        }
    }
    specs
}

fn detect_lsp_server(ext: &str) -> Option<LspServerSpec> {
    let norm = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if norm.is_empty() {
        return None;
    }
    // Check env overrides first so custom entries take precedence even if extension overlaps.
    let specs = configured_lsp_servers();
    specs
        .iter()
        .find(|s| s.source == "env" && s.extensions.iter().any(|e| e == &norm))
        .or_else(|| {
            specs
                .iter()
                .find(|s| s.extensions.iter().any(|e| e == &norm))
        })
        .cloned()
}

fn lsp_search_path() -> Option<std::ffi::OsString> {
    let real_home = crate::runtime_manager::RuntimeManager::real_user_home();
    crate::runtime_manager::RuntimeManager::augmented_path(real_home.as_deref(), &[])
        .or_else(|| std::env::var_os("PATH"))
}

fn is_binary_available(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.components().count() > 1 {
        return p.is_file();
    }
    if let Some(path_var) = lsp_search_path() {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(bin);
            if cand.is_file() {
                return true;
            }
            #[cfg(target_os = "windows")]
            {
                for ext in ["exe", "cmd", "bat"] {
                    if dir.join(format!("{bin}.{ext}")).is_file() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn path_to_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file://{}", path.display()))
}

/// Build the JSON-RPC 2.0 reply to a server-to-client request.
/// Only `workspace/configuration` is allowed (`result: []`); `workspace/applyEdit`,
/// `workspace/executeCommand`, and all unknown methods are rejected with `-32601`.
pub(crate) fn build_reverse_request_reply(req_id: Value, method: &str) -> Value {
    if method == "workspace/configuration" {
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": []
        })
    } else {
        json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": "client does not allow server-initiated edits or commands"
            }
        })
    }
}

type PendingLspResponses = Arc<Mutex<BTreeMap<u64, mpsc::Sender<Result<Value, String>>>>>;

struct LspSession {
    workspace_root: PathBuf,
    child: Mutex<Child>,
    writer_tx: Mutex<Option<mpsc::Sender<Value>>>,
    next_id: AtomicU64,
    pending: PendingLspResponses,
    published_diagnostics: Arc<Mutex<BTreeMap<String, Vec<Value>>>>,
    opened_docs: Mutex<BTreeMap<PathBuf, i32>>,
    supports_pull_diagnostics: AtomicBool,
    closed: Arc<AtomicBool>,
    last_used_ms: AtomicI64,
}

impl Drop for LspSession {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut tx) = self.writer_tx.lock() {
            let _ = tx.take();
        }
        if let Ok(mut ch) = self.child.lock() {
            #[cfg(unix)]
            {
                let pid = ch.id() as libc::pid_t;
                if pid > 0 {
                    // SAFETY: Child was spawned with process_group(0), so its pgid equals its pid.
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
            }
            #[cfg(windows)]
            {
                crate::process_util::kill_windows_process_tree(ch.id());
            }
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

#[cfg(windows)]
fn resolve_lsp_binary(bin: &str) -> PathBuf {
    if bin.contains('/') || bin.contains('\\') {
        return PathBuf::from(bin);
    }
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        search_dirs.extend(std::env::split_paths(&path_var));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        search_dirs.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let root = PathBuf::from(profile);
        search_dirs.push(root.join(".cargo").join("bin"));
        search_dirs.push(root.join(".local").join("bin"));
    }
    let has_ext = Path::new(bin).extension().is_some();
    for dir in search_dirs {
        if !has_ext {
            for ext in ["exe", "cmd", "bat"] {
                let cand = dir.join(format!("{bin}.{ext}"));
                if cand.is_file() {
                    return cand;
                }
            }
        }
        let direct = dir.join(bin);
        if direct.is_file() {
            return direct;
        }
    }
    PathBuf::from(bin)
}

#[cfg(not(windows))]
fn resolve_lsp_binary(bin: &str) -> PathBuf {
    if bin.contains('/') {
        return PathBuf::from(bin);
    }
    if let Some(path_var) = lsp_search_path() {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(bin);
            if cand.is_file() {
                return cand;
            }
        }
    }
    PathBuf::from(bin)
}

impl LspSession {
    fn spawn(spec: &LspServerSpec, workspace_root: &Path) -> Result<Self, String> {
        let resolved_bin = resolve_lsp_binary(&spec.bin);
        let mut cmd = Command::new(&resolved_bin);
        if let Some(path_var) = lsp_search_path() {
            cmd.env("PATH", path_var);
        }
        cmd.args(&spec.args)
            .current_dir(workspace_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        configure_process_group(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{} unavailable: {e}", spec.bin))?;
        let mut stdin_raw = child.stdin.take().ok_or("missing lsp stdin")?;
        let stdout_raw = child.stdout.take().ok_or("missing lsp stdout")?;

        let (writer_tx, writer_rx) = mpsc::channel::<Value>();
        let pending: PendingLspResponses = Arc::new(Mutex::new(BTreeMap::new()));
        let published_diagnostics: Arc<Mutex<BTreeMap<String, Vec<Value>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let closed = Arc::new(AtomicBool::new(false));

        // Dedicated non-blocking writer thread so stdout reader reverse-request replies
        // can NEVER deadlock on a full stdin pipe buffer!
        let closed_writer = Arc::clone(&closed);
        thread::spawn(move || {
            while let Ok(msg) = writer_rx.recv() {
                let Ok(body) = serde_json::to_vec(&msg) else {
                    continue;
                };
                let ok = write!(stdin_raw, "Content-Length: {}\r\n\r\n", body.len())
                    .and_then(|_| stdin_raw.write_all(&body))
                    .and_then(|_| stdin_raw.flush())
                    .is_ok();
                if !ok {
                    closed_writer.store(true, Ordering::SeqCst);
                    break;
                }
            }
        });

        let reply_tx = writer_tx.clone();
        let pending_bg = Arc::clone(&pending);
        let diags_bg = Arc::clone(&published_diagnostics);
        let closed_bg = Arc::clone(&closed);
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout_raw);
            while let Ok(frame) = read_lsp_frame(&mut reader) {
                let has_method = frame.get("method").and_then(|v| v.as_str());
                let has_id = frame.get("id").cloned();
                match (has_id, has_method) {
                    // Server-to-client request: allow only workspace/configuration, reject all others!
                    (Some(req_id), Some(method)) => {
                        let reply = build_reverse_request_reply(req_id, method);
                        let _ = reply_tx.send(reply);
                    }
                    // Notification: cache `textDocument/publishDiagnostics`
                    (None, Some("textDocument/publishDiagnostics")) => {
                        if let Some(params) = frame.get("params") {
                            if let Some(uri) = params.get("uri").and_then(|v| v.as_str()) {
                                let list = params
                                    .get("diagnostics")
                                    .and_then(|v| v.as_array())
                                    .cloned()
                                    .unwrap_or_default();
                                record_published_diagnostics(
                                    &mut diags_bg.lock().unwrap(),
                                    uri.to_string(),
                                    list,
                                    MAX_PUBLISHED_DIAGNOSTIC_URIS,
                                );
                            }
                        }
                    }
                    // Response to our request
                    (Some(id_val), None) => {
                        if let Some(id) = id_val.as_u64() {
                            if let Some(tx) = pending_bg.lock().unwrap().remove(&id) {
                                let res =
                                    if let Some(err) = frame.get("error").filter(|v| !v.is_null()) {
                                        Err(err.to_string())
                                    } else {
                                        Ok(frame.get("result").cloned().unwrap_or(Value::Null))
                                    };
                                let _ = tx.send(res);
                            }
                        }
                    }
                    _ => {}
                }
            }
            closed_bg.store(true, Ordering::SeqCst);
            let waiters = std::mem::take(&mut *pending_bg.lock().unwrap());
            for (_, tx) in waiters {
                let _ = tx.send(Err("lsp server closed stdout".into()));
            }
        });

        let session = Self {
            workspace_root: workspace_root.to_path_buf(),
            child: Mutex::new(child),
            writer_tx: Mutex::new(Some(writer_tx)),
            next_id: AtomicU64::new(1),
            pending,
            published_diagnostics,
            opened_docs: Mutex::new(BTreeMap::new()),
            supports_pull_diagnostics: AtomicBool::new(false),
            closed,
            last_used_ms: AtomicI64::new(now_ms()),
        };
        let root_uri = path_to_uri(workspace_root);
        let init_res = session.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "capabilities": {
                    "textDocument": {
                        "hover": {"contentFormat": ["markdown", "plaintext"]},
                        "definition": {"linkSupport": true},
                        "implementation": {"linkSupport": true},
                        "documentSymbol": {},
                        "publishDiagnostics": {}
                    }
                }
            }),
        )?;
        let pull_ok = init_res
            .get("capabilities")
            .and_then(|c| c.get("diagnosticProvider"))
            .is_some();
        session
            .supports_pull_diagnostics
            .store(pull_ok, Ordering::SeqCst);
        session.notify("initialized", json!({}))?;
        Ok(session)
    }

    fn is_healthy(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    fn touch(&self) {
        self.last_used_ms.store(now_ms(), Ordering::Relaxed);
    }

    fn is_idle(&self) -> bool {
        self.pending.lock().map(|p| p.is_empty()).unwrap_or(true)
    }

    fn enqueue_write(&self, msg: Value) -> Result<(), String> {
        let guard = self.writer_tx.lock().unwrap();
        let Some(tx) = guard.as_ref() else {
            return Err("lsp stdin closed".into());
        };
        tx.send(msg).map_err(|_| "lsp writer closed".to_string())
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.touch();
        self.enqueue_write(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        if !self.is_healthy() {
            return Err("lsp session closed".into());
        }
        self.touch();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(e) = self.enqueue_write(
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        ) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(LSP_TIMEOUT) {
            Ok(res) => res,
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                self.closed.store(true, Ordering::SeqCst);
                Err(format!(
                    "lsp request '{method}' timed out after {}s",
                    LSP_TIMEOUT.as_secs()
                ))
            }
        }
    }

    fn sync_document(&self, path: &Path, language_id: &str) -> Result<String, String> {
        if !path_within_workspace(&self.workspace_root, path) {
            return Err(format!("path '{}' escapes workspace root", path.display()));
        }
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
        if !meta.file_type().is_file() {
            return Err(format!(
                "refusing to read non-regular file '{}'",
                path.display()
            ));
        }
        let (_, raw_bytes) = crate::file_pipeline::read_regular_file_bounded(
            path,
            crate::file_pipeline::MAX_READ_TEXT_BYTES,
        )
        .map_err(|e| e.into_message())?;
        let text = String::from_utf8(raw_bytes).map_err(|e| e.to_string())?;
        let uri = path_to_uri(path);
        let current_ver = self
            .opened_docs
            .lock()
            .unwrap()
            .get(path)
            .copied()
            .unwrap_or(0);
        let next_ver = current_ver + 1;
        if next_ver == 1 {
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": language_id,
                        "version": next_ver,
                        "text": text
                    }
                }),
            )?;
        } else {
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": {"uri": uri, "version": next_ver},
                    "contentChanges": [{"text": text}]
                }),
            )?;
        }
        self.opened_docs
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), next_ver);
        Ok(uri)
    }
}

pub(crate) fn read_lsp_frame(reader: &mut dyn BufRead) -> Result<Value, String> {
    let mut content_length: Option<usize> = None;
    let mut header_bytes = 0usize;
    let mut line = Vec::new();
    loop {
        line.clear();
        loop {
            let avail = reader.fill_buf().map_err(|e| e.to_string())?;
            if avail.is_empty() {
                return Err("lsp stdout EOF".into());
            }
            if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
                let take = nl + 1;
                header_bytes += take;
                if header_bytes > MAX_LSP_HEADER_BYTES {
                    return Err(format!(
                        "lsp header exceeds {MAX_LSP_HEADER_BYTES} bytes"
                    ));
                }
                line.extend_from_slice(&avail[..take]);
                reader.consume(take);
                break;
            } else {
                let take = avail.len();
                header_bytes += take;
                if header_bytes > MAX_LSP_HEADER_BYTES {
                    return Err(format!(
                        "lsp header exceeds {MAX_LSP_HEADER_BYTES} bytes"
                    ));
                }
                line.extend_from_slice(avail);
                reader.consume(take);
            }
        }
        let line_str = std::str::from_utf8(&line)
            .map_err(|_| "invalid UTF-8 in lsp header".to_string())?;
        let trimmed = line_str.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if content_length.is_some() {
                    return Err("duplicate Content-Length header in lsp frame".into());
                }
                let parsed = v
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("invalid lsp Content-Length: '{}'", v.trim()))?;
                content_length = Some(parsed);
            }
        }
    }
    let len = content_length.ok_or_else(|| "missing lsp Content-Length header".to_string())?;
    if len == 0 || len > MAX_LSP_FRAME_BYTES {
        return Err(format!("invalid lsp Content-Length: {len}"));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
    serde_json::from_slice(&buf).map_err(|e| e.to_string())
}

type LspPoolKey = (String, PathBuf, String);

/// Per-(session, workspace, language) LSP pool so sessions never share mutable open-document
/// state and dead/timed-out sessions are automatically evicted.
#[derive(Default)]
pub struct LspPool {
    sessions: Mutex<BTreeMap<LspPoolKey, Arc<LspSession>>>,
    spawn_locks: Mutex<BTreeMap<LspPoolKey, Arc<Mutex<()>>>>,
}

impl LspPool {
    /// Terminate and evict all LSP servers owned by `session_id` (e.g. on conversation delete or subagent completion).
    pub fn close_for_conversation(&self, session_id: &str) {
        let mut evicted: Vec<Arc<LspSession>> = Vec::new();
        {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<LspPoolKey> = guard
                .keys()
                .filter(|(sid, _, _)| sid == session_id)
                .cloned()
                .collect();
            for k in keys {
                if let Some(old) = guard.remove(&k) {
                    evicted.push(old);
                }
            }
        }
        drop(evicted);
    }

    pub fn list_servers(&self) -> Vec<Value> {
        configured_lsp_servers()
            .into_iter()
            .map(|s| {
                let available = is_binary_available(&s.bin);
                json!({
                    "language_id": s.language_id,
                    "bin": s.bin,
                    "args": s.args,
                    "extensions": s.extensions,
                    "available": available,
                    "source": s.source
                })
            })
            .collect()
    }

    fn get_or_spawn(
        &self,
        session_id: &str,
        workspace_root: &Path,
        spec: &LspServerSpec,
    ) -> Result<Arc<LspSession>, String> {
        let key: LspPoolKey = (
            session_id.to_string(),
            workspace_root.to_path_buf(),
            spec.language_id.clone(),
        );
        if let Some(existing) = self.sessions.lock().unwrap().get(&key).cloned() {
            if existing.is_healthy() {
                existing.touch();
                return Ok(existing);
            }
        }

        // Single-flight guard per (session_id, workspace_root, language_id) so concurrent callers
        // do not spawn duplicate LSP servers for the same key.
        let key_lock = {
            let mut locks = self.spawn_locks.lock().unwrap_or_else(|e| e.into_inner());
            locks
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _single_flight = key_lock.lock().unwrap_or_else(|e| e.into_inner());

        if let Some(existing) = self.sessions.lock().unwrap().get(&key).cloned() {
            if existing.is_healthy() {
                existing.touch();
                return Ok(existing);
            }
        }

        let session = Arc::new(LspSession::spawn(spec, workspace_root)?);
        let mut evicted: Vec<Arc<LspSession>> = Vec::new();
        {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            const LSP_IDLE_TTL_MS: i64 = 15 * 60 * 1000;
            let now = nola_types::now_ms();
            let stale_keys: Vec<_> = guard
                .iter()
                .filter(|(_, s)| {
                    !s.is_healthy()
                        || (s.is_idle()
                            && now.saturating_sub(s.last_used_ms.load(Ordering::Relaxed)) > LSP_IDLE_TTL_MS)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in stale_keys {
                if let Some(old) = guard.remove(&k) {
                    evicted.push(old);
                }
            }
            if let Some(old) = guard.insert(key, Arc::clone(&session)) {
                evicted.push(old);
            }
            while guard.len() > MAX_LSP_POOL_SESSIONS {
                let victim = guard
                    .iter()
                    .filter(|(_, s)| s.is_idle())
                    .min_by_key(|(_, s)| s.last_used_ms.load(Ordering::Relaxed))
                    .or_else(|| {
                        guard
                            .iter()
                            .min_by_key(|(_, s)| s.last_used_ms.load(Ordering::Relaxed))
                    })
                    .map(|(k, _)| k.clone());
                if let Some(k) = victim {
                    if let Some(old) = guard.remove(&k) {
                        evicted.push(old);
                    }
                } else {
                    break;
                }
            }
        }
        drop(evicted);
        drop(_single_flight);
        drop(key_lock);
        if let Ok(mut locks) = self.spawn_locks.lock() {
            if locks.len() > MAX_LSP_POOL_SESSIONS * 2 {
                locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
        }
        Ok(session)
    }

    pub fn query(
        &self,
        workspace_root: &Path,
        path: &Path,
        action: &str,
        line: u32,
        character: u32,
        query: Option<&str>,
    ) -> Result<Value, String> {
        self.query_scoped("default", workspace_root, path, action, line, character, query)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn query_scoped(
        &self,
        session_id: &str,
        workspace_root: &Path,
        path: &Path,
        action: &str,
        line: u32,
        character: u32,
        query: Option<&str>,
    ) -> Result<Value, String> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let Some(spec) = detect_lsp_server(&ext) else {
            return Err(format!("no LSP server mapping for '.{ext}'"));
        };
        let session = self.get_or_spawn(session_id, workspace_root, &spec)?;
        let res = (|| -> Result<Value, String> {
            if action == "workspace_symbols" {
                return session.request("workspace/symbol", json!({"query": query.unwrap_or("")}));
            }
            let uri = session.sync_document(path, &spec.language_id)?;
            match action {
                "hover" | "definition" | "implementation" => session.request(
                    &format!("textDocument/{action}"),
                    json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}}),
                ),
                "references" => session.request(
                    "textDocument/references",
                    json!({
                        "textDocument": {"uri": uri},
                        "position": {"line": line, "character": character},
                        "context": {"includeDeclaration": true}
                    }),
                ),
                "document_symbols" => session.request(
                    "textDocument/documentSymbol",
                    json!({"textDocument": {"uri": uri}}),
                ),
                "diagnostics" => {
                    if session.supports_pull_diagnostics.load(Ordering::SeqCst) {
                        session.request(
                            "textDocument/diagnostic",
                            json!({"textDocument": {"uri": uri}}),
                        )
                    } else {
                        // Brief settle wait for push `publishDiagnostics` notification
                        std::thread::sleep(Duration::from_millis(250));
                        let list = session
                            .published_diagnostics
                            .lock()
                            .unwrap()
                            .get(&uri)
                            .cloned()
                            .unwrap_or_default();
                        Ok(json!({"items": list}))
                    }
                }
                other => Err(format!("unsupported lsp action '{other}'")),
            }
        })();

        if res.is_err() && !session.is_healthy() {
            let key: LspPoolKey = (
                session_id.to_string(),
                workspace_root.to_path_buf(),
                spec.language_id,
            );
            self.sessions.lock().unwrap().remove(&key);
        }
        res
    }
}

pub struct LspDiagnosticsTool;

impl ToolHandler for LspDiagnosticsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "lsp".into(),
                description: "Query Language Server Protocol (list_servers, diagnostics, definition, implementation, references, hover, document_symbols, workspace_symbols). Spawns external LSP servers under Process permission admission.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "list_servers",
                                "diagnostics",
                                "definition",
                                "implementation",
                                "references",
                                "hover",
                                "document_symbols",
                                "workspace_symbols"
                            ],
                            "description": "Default 'diagnostics'"
                        },
                        "path": { "type": "string", "description": "Target file path (required for all actions except list_servers)" },
                        "line": { "type": "integer", "description": "0-based line number" },
                        "character": { "type": "integer", "description": "0-based character column" },
                        "query": { "type": "string", "description": "Query string for workspace_symbols" }
                    }
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("diagnostics");

        if action == "list_servers" {
            let servers = ctx.lsp.list_servers();
            let available_count = servers
                .iter()
                .filter(|s| s["available"].as_bool() == Some(true))
                .count();
            return ToolExecutionResult::ok_structured(
                json!({
                    "action": "list_servers",
                    "count": servers.len(),
                    "available_count": available_count,
                    "servers": servers
                }),
                format!(
                    "Listed {} configured LSP server(s) ({available_count} available on host)",
                    servers.len()
                ),
            );
        }

        let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'path'", None);
        };
        let line = args.get("line").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let character = args.get("character").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let query = args.get("query").and_then(|v| v.as_str());
        let path = resolve_path(&ctx.workspace_root, raw_path);
        if !path_within_workspace(&ctx.workspace_root, &path) {
            return ToolExecutionResult::err_structured(
                "path_outside_workspace",
                format!("path '{}' escapes workspace root", path.display()),
                None,
            );
        }
        if action != "workspace_symbols" {
            if let Err(reason) = crate::file_pipeline::ensure_regular_file(&path) {
                return ToolExecutionResult::err_structured(
                    "invalid_file_type",
                    reason,
                    None,
                );
            }
        }

        match ctx.lsp.query_scoped(
            &ctx.session_id,
            &ctx.workspace_root,
            &path,
            action,
            line,
            character,
            query,
        ) {
            Ok(result) => ToolExecutionResult::ok_structured(
                json!({
                    "backend": "lsp",
                    "action": action,
                    "path": path.display().to_string(),
                    "result": result
                }),
                format!("LSP {action} succeeded for {}", path.display()),
            ),
            Err(e) => ToolExecutionResult::err_structured(
                "lsp_unavailable",
                format!("LSP server unavailable for '{}': {e}", path.display()),
                Some(json!({
                    "action": action,
                    "path": path.display().to_string(),
                    "reason": e
                })),
            ),
        }
    }
}
