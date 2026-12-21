// SPDX-License-Identifier: Apache-2.0
//! MCP JSON-RPC 2.0 transports: `Stdio`, `StreamableHttp`, and `ServerSentEvents`
//! with finite timeouts, dedicated reader threads, proper `notifications/initialized`,
//! `nextCursor` pagination, resources/prompts RPCs, `notifications/*/list_changed`
//! cache invalidation, progress & cancellation support, dynamic OAuth bearer lookup,
//! and non-fatal per-request error isolation.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::ops::ControlFlow;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use nola_types::{McpServerConfig, McpTransport};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::common::{
    is_loopback_url, non_empty_str, read_bounded_json, read_error_snippet, trim_non_empty,
};
use crate::oauth::McpOAuthManager;
use crate::McpError;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const SSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SSE_READ_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const SSE_HTTPS_READ_POLL_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_MCP_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_LIST_PAGES: usize = 32;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;

/// Callback invoked when an MCP server emits `notifications/progress` for an active request.
/// Arguments: `(progress, total, message)`.
pub type ProgressCallback = Arc<dyn Fn(f64, Option<f64>, Option<&str>) + Send + Sync>;

/// Metadata describing an MCP resource returned by `resources/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

/// Metadata describing a parameterized MCP resource template returned by `resources/templates/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResourceTemplate {
    pub uri_template: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

/// Content item returned by `resources/read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResourceContent {
    pub uri: String,
    pub mime_type: Option<String>,
    pub text: Option<String>,
    pub blob: Option<String>,
}

/// Prompt argument metadata returned inside `prompts/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPromptArgument {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
}

/// Metadata describing an MCP prompt template returned by `prompts/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPrompt {
    pub name: String,
    pub description: Option<String>,
    pub arguments: Vec<McpPromptArgument>,
}

/// Rendered message item returned by `prompts/get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpPromptMessage {
    pub role: String,
    pub content: Value,
}

/// Explicit allowlist of safe environment variables inherited by stdio MCP child processes.
/// Prevents parent API keys (e.g. `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`) from leaking.
const SAFE_STDIO_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "SHELL",
    "TERM",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "XDG_RUNTIME_DIR",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PATHEXT",
    "TEMP",
    "TMP",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMDATA",
    "HOMEDRIVE",
    "HOMEPATH",
];

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Resolve bare stdio MCP commands (e.g. `npx`, `uvx`, `node`) when `PATH` is minimal
/// (such as macOS GUI apps inheriting `/usr/bin:/bin:/usr/sbin:/sbin`).
/// Returns `(resolved_executable, optional_augmented_PATH)` so shebangs like
/// `#!/usr/bin/env node` also resolve in the spawned child environment.
fn resolve_stdio_command(
    cmd_name: &str,
    configured_path: Option<&str>,
) -> (std::path::PathBuf, Option<String>) {
    use std::path::{Path, PathBuf};

    if cmd_name.contains('/') || (cfg!(windows) && cmd_name.contains('\\')) {
        return (PathBuf::from(cmd_name), None);
    }

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !search_dirs.contains(&dir) {
            search_dirs.push(dir);
        }
    };

    if let Some(p) = configured_path {
        for dir in std::env::split_paths(p) {
            push_unique(dir);
        }
    }
    if let Some(p) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&p) {
            push_unique(dir);
        }
    }

    #[cfg(unix)]
    {
        for sys in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/local/sbin"] {
            push_unique(PathBuf::from(sys));
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for rel in [
                ".local/bin",
                ".cargo/bin",
                ".bun/bin",
                ".volta/bin",
                ".asdf/shims",
                ".local/share/mise/shims",
                ".npm-global/bin",
                ".fnm/aliases/default/bin",
            ] {
                push_unique(home.join(rel));
            }
            let nvm_dir = home.join(".nvm/versions/node");
            if let Ok(entries) = std::fs::read_dir(&nvm_dir) {
                let mut versions: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                for ver in versions {
                    push_unique(ver.join("bin"));
                }
            }
        }
    }

    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            push_unique(profile.join(".cargo").join("bin"));
            push_unique(profile.join(".bun").join("bin"));
            push_unique(profile.join(".local").join("bin"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            push_unique(appdata.join("npm"));
        }
    }

    let probe_dir = |dir: &Path| -> Option<PathBuf> {
        #[cfg(windows)]
        {
            if Path::new(cmd_name).extension().is_none() {
                for ext in ["exe", "com", "cmd", "bat"] {
                    let with_ext = dir.join(format!("{cmd_name}.{ext}"));
                    if is_executable_file(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
        let direct = dir.join(cmd_name);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        None
    };

    for dir in &search_dirs {
        if let Some(found) = probe_dir(dir) {
            let mut path_dirs = Vec::with_capacity(search_dirs.len() + 1);
            if let Some(parent) = found.parent() {
                path_dirs.push(parent.to_path_buf());
            }
            for d in &search_dirs {
                if !path_dirs.contains(d) {
                    path_dirs.push(d.clone());
                }
            }
            let augmented = std::env::join_paths(&path_dirs)
                .ok()
                .and_then(|os| os.into_string().ok());
            return (found, augmented);
        }
    }

    (PathBuf::from(cmd_name), None)
}

fn build_mcp_http_client(
    url: &str,
    timeout: Option<Duration>,
    connect_timeout: Option<Duration>,
) -> Result<Client, McpError> {
    let mut builder = Client::builder().redirect(reqwest::redirect::Policy::none());
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(ct) = connect_timeout {
        builder = builder.connect_timeout(ct);
    }
    if is_loopback_url(url) {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| McpError::Transport(e.to_string()))
}

type PendingMap = Arc<Mutex<BTreeMap<u64, mpsc::Sender<Result<Value, McpError>>>>>;
type ProgressMap = Arc<Mutex<BTreeMap<String, ProgressCallback>>>;

pub(crate) struct ListChangedFlags {
    pub tools_dirty: AtomicBool,
    pub resources_dirty: AtomicBool,
    pub resource_templates_dirty: AtomicBool,
    pub prompts_dirty: AtomicBool,
}

impl ListChangedFlags {
    fn new_dirty() -> Self {
        Self {
            tools_dirty: AtomicBool::new(true),
            resources_dirty: AtomicBool::new(true),
            resource_templates_dirty: AtomicBool::new(true),
            prompts_dirty: AtomicBool::new(true),
        }
    }
}

struct ProgressGuard {
    map: ProgressMap,
    token: String,
}

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.token);
        }
    }
}

enum TransportBackend {
    Stdio(StdioState),
    StreamableHttp(HttpState),
    ServerSentEvents(SseState),
}

struct StdioState {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: PendingMap,
    closed: Arc<AtomicBool>,
}

impl StdioState {
    fn write_payload(&self, payload: &Value) -> Result<(), McpError> {
        let mut g = self.stdin.lock().unwrap();
        let Some(stdin) = g.as_mut() else {
            return Err(McpError::Transport("mcp stdio closed".into()));
        };
        writeln!(stdin, "{}", serde_json::to_string(payload)?)?;
        stdin.flush()?;
        Ok(())
    }
}

impl Drop for StdioState {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() {
            let _ = stdin.take();
        }
        if let Ok(mut child) = self.child.lock() {
            #[cfg(unix)]
            {
                let pgid = child.id() as libc::pid_t;
                if pgid > 0 {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
            #[cfg(windows)]
            {
                nola_tools::process_util::kill_windows_process_tree(child.id());
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct HttpState {
    client: Client,
    server_id: String,
    url: String,
    headers: BTreeMap<String, String>,
    oauth: Option<Arc<McpOAuthManager>>,
    session_id: Arc<Mutex<Option<String>>>,
}

impl HttpState {
    fn request_headers(&self) -> Result<HeaderMap, McpError> {
        let bearer = resolve_bearer(&self.oauth, &self.server_id, &self.url)?;
        let sid = self.session_id.lock().unwrap().clone();
        Ok(build_headers(
            &[
                ("content-type", "application/json"),
                ("accept", "application/json, text/event-stream"),
            ],
            &self.headers,
            bearer.as_deref(),
            sid.as_deref(),
        ))
    }
}

struct SseShutdownHandle(Mutex<Option<TcpStream>>);

impl SseShutdownHandle {
    fn shutdown(&self) {
        if let Ok(mut guard) = self.0.lock() {
            if let Some(stream) = guard.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}

struct SseState {
    client: Client,
    server_id: String,
    server_url: String,
    post_url: Arc<Mutex<String>>,
    headers: BTreeMap<String, String>,
    oauth: Option<Arc<McpOAuthManager>>,
    pending: PendingMap,
    closed: Arc<AtomicBool>,
    shutdown_handle: Option<Arc<SseShutdownHandle>>,
}

impl SseState {
    fn post_target_and_headers(&self) -> Result<(String, HeaderMap), McpError> {
        let bearer = resolve_bearer(&self.oauth, &self.server_id, &self.server_url)?;
        let target = self.post_url.lock().unwrap().clone();
        let hmap = build_headers(
            &[("content-type", "application/json")],
            &self.headers,
            bearer.as_deref(),
            None,
        );
        Ok((target, hmap))
    }
}

impl Drop for SseState {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(handle) = &self.shutdown_handle {
            handle.shutdown();
        }
        fail_all_pending(&self.pending, "mcp sse connection closed");
    }
}

/// Active JSON-RPC 2.0 connection to a single MCP server.
pub struct McpConnection {
    next_id: AtomicU64,
    backend: TransportBackend,
    flags: Arc<ListChangedFlags>,
    progress_handlers: ProgressMap,
    server_capabilities: Mutex<Value>,
    tools_cache: Mutex<Option<Vec<Value>>>,
    resources_cache: Mutex<Option<Vec<McpResource>>>,
    resource_templates_cache: Mutex<Option<Vec<McpResourceTemplate>>>,
    prompts_cache: Mutex<Option<Vec<McpPrompt>>>,
}

impl McpConnection {
    pub fn open(
        cfg: &McpServerConfig,
        oauth: Option<Arc<McpOAuthManager>>,
    ) -> Result<Self, McpError> {
        let flags = Arc::new(ListChangedFlags::new_dirty());
        let progress_handlers: ProgressMap = Arc::new(Mutex::new(BTreeMap::new()));

        let backend = match cfg.transport {
            McpTransport::Stdio => {
                let cmd_name = trim_non_empty(cfg.command.as_deref())
                    .ok_or_else(|| McpError::Transport("stdio mcp server missing command".into()))?;
                let (resolved_cmd, augmented_path) =
                    resolve_stdio_command(cmd_name, cfg.env.get("PATH").map(String::as_str));
                let mut cmd = Command::new(&resolved_cmd);
                cmd.env_clear();
                for key in SAFE_STDIO_ENV_ALLOWLIST {
                    if let Some(val) = std::env::var_os(key) {
                        cmd.env(key, val);
                    }
                }
                if let Some(path_val) = augmented_path {
                    cmd.env("PATH", path_val);
                }
                cmd.args(&cfg.args)
                    .envs(&cfg.env)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                nola_tools::process_util::configure_process_group(&mut cmd);
                let mut child = cmd.spawn()?;
                let stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| McpError::Transport("failed to open child stdin".into()))?;
                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| McpError::Transport("failed to open child stdout".into()))?;

                let pending: PendingMap = Arc::new(Mutex::new(BTreeMap::new()));
                let closed = Arc::new(AtomicBool::new(false));
                let pending_bg = Arc::clone(&pending);
                let closed_bg = Arc::clone(&closed);
                let flags_bg = Arc::clone(&flags);
                let progress_bg = Arc::clone(&progress_handlers);
                thread::spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let mut close_reason = "mcp stdio closed";
                    loop {
                        match read_bounded_line(&mut reader, &mut line, MAX_MCP_FRAME_BYTES) {
                            BoundedLine::Eof | BoundedLine::Error => break,
                            BoundedLine::TooLarge => {
                                close_reason = "mcp stdio frame exceeded 16 MiB limit";
                                break;
                            }
                            BoundedLine::TimedOut => continue,
                            BoundedLine::Line => {
                                if let Ok(val) = serde_json::from_str::<Value>(line.trim()) {
                                    dispatch_rpc_frame(&pending_bg, &flags_bg, &progress_bg, val);
                                }
                                line.clear();
                            }
                        }
                    }
                    closed_bg.store(true, Ordering::SeqCst);
                    fail_all_pending(&pending_bg, close_reason);
                });

                TransportBackend::Stdio(StdioState {
                    child: Mutex::new(child),
                    stdin: Mutex::new(Some(stdin)),
                    pending,
                    closed,
                })
            }
            McpTransport::StreamableHttp => {
                let url = trim_non_empty(cfg.url.as_deref())
                    .ok_or_else(|| {
                        McpError::Transport("streamable_http server missing url".into())
                    })?
                    .to_string();
                let client = build_mcp_http_client(&url, Some(RPC_TIMEOUT), None)?;
                TransportBackend::StreamableHttp(HttpState {
                    client,
                    server_id: cfg.id.clone(),
                    url,
                    headers: cfg.headers.clone(),
                    oauth,
                    session_id: Arc::new(Mutex::new(None)),
                })
            }
            McpTransport::ServerSentEvents => {
                let url = trim_non_empty(cfg.url.as_deref())
                    .ok_or_else(|| McpError::Transport("sse server missing url".into()))?
                    .to_string();
                let client = build_mcp_http_client(&url, Some(RPC_TIMEOUT), None)?;
                let pending: PendingMap = Arc::new(Mutex::new(BTreeMap::new()));
                let post_url = Arc::new(Mutex::new(url.clone()));
                let closed = Arc::new(AtomicBool::new(false));

                let bearer = resolve_bearer(&oauth, &cfg.id, &url)?;
                let hmap = build_headers(
                    &[("accept", "text/event-stream")],
                    &cfg.headers,
                    bearer.as_deref(),
                    None,
                );
                let (mut sse_reader, shutdown_handle): (
                    Box<dyn BufRead + Send>,
                    Option<Arc<SseShutdownHandle>>,
                ) = if url.starts_with("http://") {
                    let (reader, handle) = open_plain_http_sse(&url, &hmap)?;
                    (reader, Some(handle))
                } else {
                    // Long-lived HTTPS SSE stream: use a finite per-read timeout so
                    // `consume_sse_stream` wakes periodically to check `closed_bg` and
                    // cleanly drops the TLS socket on disconnect/eviction/drop/timeout,
                    // while keeping active sessions open indefinitely by looping on timeout.
                    let sse_client = build_mcp_http_client(
                        &url,
                        Some(SSE_HTTPS_READ_POLL_TIMEOUT),
                        Some(Duration::from_secs(10)),
                    )?;
                    let resp = sse_client
                        .get(&url)
                        .headers(hmap)
                        .send()
                        .map_err(|e| McpError::Transport(e.to_string()))?;
                    if !resp.status().is_success() {
                        return Err(McpError::Transport(format!(
                            "mcp sse GET returned HTTP {}",
                            resp.status()
                        )));
                    }
                    (Box::new(BufReader::new(resp)), None)
                };

                let (ep_tx, ep_rx) = mpsc::channel::<Result<String, String>>();
                let pending_bg = Arc::clone(&pending);
                let post_url_bg = Arc::clone(&post_url);
                let closed_bg = Arc::clone(&closed);
                let flags_bg = Arc::clone(&flags);
                let progress_bg = Arc::clone(&progress_handlers);
                let base_url = url.clone();
                thread::spawn(move || {
                    let mut ep_tx = Some(ep_tx);
                    let mut close_reason = String::from("mcp sse stream closed");

                    if let Err(limit_msg) =
                        consume_sse_stream(&mut sse_reader, Some(&closed_bg), false, |ev, d| {
                            if closed_bg.load(Ordering::SeqCst) {
                                return ControlFlow::Break(());
                            }
                            if ev == "endpoint" && !d.is_empty() {
                                match resolve_same_origin_sse_endpoint(&base_url, d) {
                                    Ok(resolved_str) => {
                                        *post_url_bg.lock().unwrap() = resolved_str.clone();
                                        if let Some(tx) = ep_tx.take() {
                                            let _ = tx.send(Ok(resolved_str));
                                        }
                                    }
                                    Err(err_msg) => {
                                        if let Some(tx) = ep_tx.take() {
                                            let _ = tx.send(Err(err_msg));
                                        }
                                        return ControlFlow::Break(());
                                    }
                                }
                            } else if let Ok(val) = serde_json::from_str::<Value>(d) {
                                dispatch_rpc_frame(&pending_bg, &flags_bg, &progress_bg, val);
                            }
                            ControlFlow::Continue(())
                        })
                    {
                        close_reason = format!("mcp sse {limit_msg}");
                        if let Some(tx) = ep_tx.take() {
                            let _ = tx.send(Err(close_reason.clone()));
                        }
                    }

                    drop(sse_reader);
                    if let Some(tx) = ep_tx.take() {
                        let _ = tx.send(Err("sse stream closed before endpoint event".into()));
                    }
                    closed_bg.store(true, Ordering::SeqCst);
                    fail_all_pending(&pending_bg, &close_reason);
                });

                // Wait for the mandatory `event: endpoint` handshake frame!
                let handshake_err = match ep_rx.recv_timeout(SSE_HANDSHAKE_TIMEOUT) {
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => Some(e),
                    Err(_) => Some("timed out waiting for MCP SSE endpoint event".into()),
                };
                if let Some(err_msg) = handshake_err {
                    closed.store(true, Ordering::SeqCst);
                    if let Some(handle) = &shutdown_handle {
                        handle.shutdown();
                    }
                    fail_all_pending(&pending, &err_msg);
                    return Err(McpError::Transport(err_msg));
                }

                TransportBackend::ServerSentEvents(SseState {
                    client,
                    server_id: cfg.id.clone(),
                    server_url: url,
                    post_url,
                    headers: cfg.headers.clone(),
                    oauth,
                    pending,
                    closed,
                    shutdown_handle,
                })
            }
        };

        Ok(Self {
            next_id: AtomicU64::new(1),
            backend,
            flags,
            progress_handlers,
            server_capabilities: Mutex::new(Value::Null),
            tools_cache: Mutex::new(None),
            resources_cache: Mutex::new(None),
            resource_templates_cache: Mutex::new(None),
            prompts_cache: Mutex::new(None),
        })
    }

    pub fn is_healthy(&self) -> bool {
        match &self.backend {
            TransportBackend::Stdio(s) => !s.closed.load(Ordering::SeqCst),
            TransportBackend::ServerSentEvents(s) => !s.closed.load(Ordering::SeqCst),
            TransportBackend::StreamableHttp(_) => true,
        }
    }

    fn supports_capability(&self, key: &str) -> bool {
        self.server_capabilities
            .lock()
            .unwrap()
            .get(key)
            .is_some_and(|v| !v.is_null())
    }

    /// Returns whether the server declared `capabilities.resources` during `initialize`.
    pub fn supports_resources(&self) -> bool {
        self.supports_capability("resources")
    }

    /// Returns whether the server declared `capabilities.prompts` during `initialize`.
    pub fn supports_prompts(&self) -> bool {
        self.supports_capability("prompts")
    }

    /// Returns true if a `notifications/tools/list_changed` notification has invalidated the cache.
    pub fn tools_list_dirty(&self) -> bool {
        self.flags.tools_dirty.load(Ordering::SeqCst)
    }

    /// Returns true if a `notifications/resources/list_changed` notification has invalidated the cache.
    pub fn resources_list_dirty(&self) -> bool {
        self.flags.resources_dirty.load(Ordering::SeqCst)
    }

    /// Returns true if a `notifications/prompts/list_changed` notification has invalidated the cache.
    pub fn prompts_list_dirty(&self) -> bool {
        self.flags.prompts_dirty.load(Ordering::SeqCst)
    }

    /// Explicitly marks all cached capability lists dirty so the next list calls re-fetch.
    pub fn invalidate_caches(&self) {
        self.flags.tools_dirty.store(true, Ordering::SeqCst);
        self.flags.resources_dirty.store(true, Ordering::SeqCst);
        self.flags
            .resource_templates_dirty
            .store(true, Ordering::SeqCst);
        self.flags.prompts_dirty.store(true, Ordering::SeqCst);
    }

    pub fn initialize(&self) -> Result<Value, McpError> {
        self.initialize_inner(true)
    }

    fn initialize_inner(&self, allow_404_retry: bool) -> Result<Value, McpError> {
        let res = self.request_inner(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "nola-v2", "version": "2.0.0"}
            }),
            allow_404_retry,
            None,
            None,
        )?;
        if let Some(caps) = res.get("capabilities") {
            *self.server_capabilities.lock().unwrap() = caps.clone();
        }
        // Mandatory MCP handshake notification
        let _ = self.notify("notifications/initialized", json!({}));
        Ok(res)
    }

    fn list_paginated(
        &self,
        method: &str,
        field: &str,
        optional: bool,
    ) -> Result<Vec<Value>, McpError> {
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = BTreeSet::new();

        for _ in 0..MAX_LIST_PAGES {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let res = match self.request(method, params) {
                Ok(v) => v,
                Err(McpError::Rpc {
                    code: JSONRPC_METHOD_NOT_FOUND,
                    ..
                }) if optional => return Ok(items),
                Err(e) => return Err(e),
            };
            if let Some(arr) = res.get(field).and_then(Value::as_array) {
                items.extend(arr.iter().cloned());
            }
            match non_empty_str(&res, "nextCursor") {
                Some(next_cursor) if seen_cursors.insert(next_cursor.clone()) => {
                    cursor = Some(next_cursor);
                }
                _ => break,
            }
        }
        Ok(items)
    }

    fn cached_list<T: Clone>(
        &self,
        dirty: &AtomicBool,
        cache: &Mutex<Option<Vec<T>>>,
        method: &str,
        field: &str,
        optional: bool,
        decode: impl FnMut(Value) -> Option<T>,
    ) -> Result<Vec<T>, McpError> {
        if !dirty.load(Ordering::SeqCst) {
            if let Some(cached) = cache.lock().unwrap().as_ref() {
                return Ok(cached.clone());
            }
        }
        dirty.store(false, Ordering::SeqCst);
        match self.list_paginated(method, field, optional) {
            Ok(raw) => {
                let parsed: Vec<T> = raw.into_iter().filter_map(decode).collect();
                *cache.lock().unwrap() = Some(parsed.clone());
                Ok(parsed)
            }
            Err(e) => {
                dirty.store(true, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    /// List all tools across `nextCursor` pages. Automatically refreshes after
    /// `notifications/tools/list_changed`.
    pub fn list_tools(&self) -> Result<Vec<Value>, McpError> {
        self.cached_list(
            &self.flags.tools_dirty,
            &self.tools_cache,
            "tools/list",
            "tools",
            false,
            Some,
        )
    }

    /// List all resources across `nextCursor` pages. Automatically refreshes after
    /// `notifications/resources/list_changed`.
    pub fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        self.cached_list(
            &self.flags.resources_dirty,
            &self.resources_cache,
            "resources/list",
            "resources",
            true,
            decode_resource,
        )
    }

    /// List all resource templates across `nextCursor` pages. Automatically refreshes after
    /// `notifications/resources/list_changed`.
    pub fn list_resource_templates(&self) -> Result<Vec<McpResourceTemplate>, McpError> {
        self.cached_list(
            &self.flags.resource_templates_dirty,
            &self.resource_templates_cache,
            "resources/templates/list",
            "resourceTemplates",
            true,
            decode_resource_template,
        )
    }

    /// Read the contents of a specific resource URI via `resources/read`.
    pub fn read_resource(&self, uri: &str) -> Result<Vec<McpResourceContent>, McpError> {
        let res = self.request("resources/read", json!({ "uri": uri }))?;
        let contents = res
            .get("contents")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| decode_resource_content(item, uri))
                    .collect()
            })
            .unwrap_or_default();
        Ok(contents)
    }

    /// List all prompt templates across `nextCursor` pages. Automatically refreshes after
    /// `notifications/prompts/list_changed`.
    pub fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        self.cached_list(
            &self.flags.prompts_dirty,
            &self.prompts_cache,
            "prompts/list",
            "prompts",
            true,
            decode_prompt,
        )
    }

    /// Render a prompt template via `prompts/get`.
    pub fn get_prompt(
        &self,
        name: &str,
        arguments: Option<BTreeMap<String, String>>,
    ) -> Result<Vec<McpPromptMessage>, McpError> {
        let params = match arguments {
            Some(args) if !args.is_empty() => json!({ "name": name, "arguments": args }),
            _ => json!({ "name": name }),
        };
        let res = self.request("prompts/get", params)?;
        let messages = res
            .get("messages")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(decode_prompt_message).collect())
            .unwrap_or_default();
        Ok(messages)
    }

    pub fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, McpError> {
        self.call_tool_with_options(name, arguments, None, None)
    }

    /// Invoke an MCP tool with optional cancellation flag and progress callback.
    /// Attaches `_meta.progressToken` when `on_progress` is supplied, dispatches
    /// `notifications/progress` frames, and sends `notifications/cancelled`
    /// (`{requestId, reason}`) when `cancel` transitions to `true`.
    pub fn call_tool_with_options(
        &self,
        name: &str,
        arguments: Value,
        cancel: Option<Arc<AtomicBool>>,
        on_progress: Option<ProgressCallback>,
    ) -> Result<Value, McpError> {
        self.request_inner(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
            true,
            cancel,
            on_progress,
        )
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        match &self.backend {
            TransportBackend::Stdio(s) => s.write_payload(&payload),
            TransportBackend::StreamableHttp(http) => {
                let hmap = http.request_headers()?;
                let _ = http.client.post(&http.url).headers(hmap).json(&payload).send();
                Ok(())
            }
            TransportBackend::ServerSentEvents(sse) => {
                let (target, hmap) = sse.post_target_and_headers()?;
                let _ = sse.client.post(&target).headers(hmap).json(&payload).send();
                Ok(())
            }
        }
    }

    pub fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        self.request_inner(method, params, true, None, None)
    }

    fn send_cancelled(&self, request_id: u64) {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {
                "requestId": request_id,
                "reason": "Cancelled by caller"
            }
        });
        // Best-effort non-blocking cancellation notice: never stall caller cancellation
        // for 30s+ when the remote MCP server or child stdin pipe is wedged.
        match &self.backend {
            TransportBackend::Stdio(s) => {
                if let Ok(mut guard) = s.stdin.try_lock() {
                    if let Some(stdin) = guard.as_mut() {
                        if let Ok(line) = serde_json::to_string(&payload) {
                            let _ = writeln!(stdin, "{line}");
                            let _ = stdin.flush();
                        }
                    }
                }
            }
            TransportBackend::StreamableHttp(http) => {
                let url = http.url.clone();
                let client = http.client.clone();
                let hmap = http.request_headers().ok();
                std::thread::spawn(move || {
                    if let Some(hmap) = hmap {
                        let _ = client
                            .post(&url)
                            .timeout(Duration::from_secs(2))
                            .headers(hmap)
                            .json(&payload)
                            .send();
                    }
                });
            }
            TransportBackend::ServerSentEvents(sse) => {
                let target_and_headers = sse.post_target_and_headers().ok();
                let client = sse.client.clone();
                std::thread::spawn(move || {
                    if let Some((target, hmap)) = target_and_headers {
                        let _ = client
                            .post(&target)
                            .timeout(Duration::from_secs(2))
                            .headers(hmap)
                            .json(&payload)
                            .send();
                    }
                });
            }
        }
    }

    fn request_inner(
        &self,
        method: &str,
        mut params: Value,
        allow_404_retry: bool,
        cancel: Option<Arc<AtomicBool>>,
        on_progress: Option<ProgressCallback>,
    ) -> Result<Value, McpError> {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(McpError::Cancelled(
                "mcp request cancelled before send".into(),
            ));
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _progress_guard = if let Some(cb) = on_progress.as_ref() {
            let token = format!("nola-progress-{id}");
            attach_progress_token(&mut params, &token);
            self.progress_handlers
                .lock()
                .unwrap()
                .insert(token.clone(), Arc::clone(cb));
            Some(ProgressGuard {
                map: Arc::clone(&self.progress_handlers),
                token,
            })
        } else {
            None
        };

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": &params
        });

        match &self.backend {
            TransportBackend::Stdio(s) => {
                let (tx, rx) = mpsc::channel();
                {
                    let mut pending = s.pending.lock().unwrap();
                    if s.closed.load(Ordering::SeqCst) {
                        return Err(McpError::Transport(
                            "mcp stdio process already exited".into(),
                        ));
                    }
                    pending.insert(id, tx);
                }
                if let Err(e) = s.write_payload(&payload) {
                    s.pending.lock().unwrap().remove(&id);
                    return Err(e);
                }
                self.wait_for_pending_reply(&s.pending, id, rx, cancel.as_deref(), "stdio")
            }
            TransportBackend::StreamableHttp(http) => {
                let hmap = http.request_headers()?;
                let execute_http = {
                    let client = http.client.clone();
                    let url = http.url.clone();
                    let session_id = Arc::clone(&http.session_id);
                    let flags = Arc::clone(&self.flags);
                    let progress_map = Arc::clone(&self.progress_handlers);
                    move || -> Result<HttpRpcOutcome, McpError> {
                        send_streamable_http_request(
                            &client,
                            &url,
                            hmap,
                            &payload,
                            id,
                            &session_id,
                            &flags,
                            &progress_map,
                        )
                    }
                };

                let outcome = if let Some(cancel_flag) = cancel.as_deref() {
                    let (tx, rx) = mpsc::channel();
                    thread::spawn(move || {
                        let _ = tx.send(execute_http());
                    });
                    self.wait_with_cancel(
                        rx,
                        id,
                        Some(cancel_flag),
                        "http",
                        "mcp http worker disconnected",
                        || {},
                    )??
                } else {
                    execute_http()?
                };

                match outcome {
                    HttpRpcOutcome::Reply(res) => res,
                    HttpRpcOutcome::SessionExpired => {
                        *http.session_id.lock().unwrap() = None;
                        if allow_404_retry && method != "initialize" {
                            let _ = self.initialize_inner(false)?;
                            return self.request_inner(method, params, false, cancel, on_progress);
                        }
                        Err(McpError::Transport("mcp http status 404 Not Found".into()))
                    }
                }
            }
            TransportBackend::ServerSentEvents(sse) => {
                if sse.closed.load(Ordering::SeqCst) {
                    return Err(McpError::Transport("mcp sse stream already closed".into()));
                }
                let (target, hmap) = sse.post_target_and_headers()?;
                let (tx, rx) = mpsc::channel();
                {
                    let mut pending = sse.pending.lock().unwrap();
                    if sse.closed.load(Ordering::SeqCst) {
                        return Err(McpError::Transport("mcp sse stream already closed".into()));
                    }
                    pending.insert(id, tx);
                }
                match sse.client.post(&target).headers(hmap).json(&payload).send() {
                    Ok(resp) if !resp.status().is_success() => {
                        sse.pending.lock().unwrap().remove(&id);
                        return Err(McpError::Transport(format!(
                            "mcp sse POST returned HTTP {}",
                            resp.status()
                        )));
                    }
                    Err(e) => {
                        sse.pending.lock().unwrap().remove(&id);
                        return Err(McpError::Transport(e.to_string()));
                    }
                    Ok(_) => {}
                }
                self.wait_for_pending_reply(&sse.pending, id, rx, cancel.as_deref(), "sse")
            }
        }
    }

    fn wait_for_pending_reply(
        &self,
        pending: &PendingMap,
        id: u64,
        rx: mpsc::Receiver<Result<Value, McpError>>,
        cancel: Option<&AtomicBool>,
        label: &str,
    ) -> Result<Value, McpError> {
        self.wait_with_cancel(
            rx,
            id,
            cancel,
            label,
            &format!("mcp {label} stream closed"),
            || {
                pending.lock().unwrap().remove(&id);
            },
        )?
    }

    fn wait_with_cancel<T>(
        &self,
        rx: mpsc::Receiver<T>,
        id: u64,
        cancel: Option<&AtomicBool>,
        label: &str,
        disconnect_msg: &str,
        on_abort: impl FnOnce(),
    ) -> Result<T, McpError> {
        let deadline = Instant::now() + RPC_TIMEOUT;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                on_abort();
                self.send_cancelled(id);
                return Err(McpError::Cancelled(format!(
                    "mcp {label} request {id} cancelled"
                )));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                on_abort();
                return Err(McpError::Transport(format!(
                    "mcp {label} request {id} timed out after {}s",
                    RPC_TIMEOUT.as_secs()
                )));
            }
            let step = if cancel.is_some() {
                remaining.min(CANCEL_POLL_INTERVAL)
            } else {
                remaining
            };
            match rx.recv_timeout(step) {
                Ok(res) => return Ok(res),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    on_abort();
                    return Err(McpError::Transport(disconnect_msg.to_string()));
                }
            }
        }
    }
}

fn resolve_same_origin_sse_endpoint(base_url: &str, raw_endpoint: &str) -> Result<String, String> {
    let base = url::Url::parse(base_url)
        .map_err(|e| format!("invalid MCP SSE endpoint '{raw_endpoint}': {e}"))?;
    let resolved = base
        .join(raw_endpoint)
        .map_err(|e| format!("invalid MCP SSE endpoint '{raw_endpoint}': {e}"))?;
    let same_origin = resolved.scheme() == base.scheme()
        && resolved.host_str() == base.host_str()
        && resolved.port_or_known_default() == base.port_or_known_default();
    if !same_origin {
        return Err(format!("rejected cross-origin MCP SSE endpoint '{resolved}'"));
    }
    Ok(resolved.to_string())
}

fn consume_sse_stream<R: BufRead>(
    reader: &mut R,
    stop: Option<&AtomicBool>,
    flush_on_error: bool,
    mut on_event: impl FnMut(&str, &str) -> ControlFlow<()>,
) -> Result<(), &'static str> {
    let mut line = String::new();
    let mut current_event = String::new();
    let mut data_lines: Vec<String> = Vec::new();
    let mut event_data_bytes: usize = 0;

    let mut flush = |ev: &mut String, data: &mut Vec<String>, bytes: &mut usize| -> bool {
        *bytes = 0;
        if data.is_empty() {
            ev.clear();
            return true;
        }
        let joined = data.join("\n");
        let cont = on_event(ev, joined.trim()).is_continue();
        ev.clear();
        data.clear();
        cont
    };

    while !stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        match read_bounded_line(reader, &mut line, MAX_MCP_FRAME_BYTES) {
            BoundedLine::TimedOut => {
                if stop.is_some() {
                    continue;
                }
                if flush_on_error {
                    let _ = flush(&mut current_event, &mut data_lines, &mut event_data_bytes);
                }
                break;
            }
            BoundedLine::TooLarge => return Err("frame exceeded 16 MiB limit"),
            BoundedLine::Eof => {
                let _ = flush(&mut current_event, &mut data_lines, &mut event_data_bytes);
                break;
            }
            BoundedLine::Error => {
                if flush_on_error {
                    let _ = flush(&mut current_event, &mut data_lines, &mut event_data_bytes);
                }
                break;
            }
            BoundedLine::Line => {
                if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                    break;
                }
                let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                if trimmed.is_empty() {
                    if !flush(&mut current_event, &mut data_lines, &mut event_data_bytes) {
                        break;
                    }
                } else if let Some(ev) = trimmed.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                } else if let Some(data) = trimmed.strip_prefix("data:") {
                    let piece = data.strip_prefix(' ').unwrap_or(data);
                    event_data_bytes =
                        event_data_bytes.saturating_add(piece.len().saturating_add(1));
                    if event_data_bytes > MAX_MCP_FRAME_BYTES {
                        return Err("event exceeded 16 MiB limit");
                    }
                    data_lines.push(piece.to_string());
                }
                line.clear();
            }
        }
    }
    Ok(())
}

enum HttpRpcOutcome {
    Reply(Result<Value, McpError>),
    SessionExpired,
}

#[allow(clippy::too_many_arguments)]
fn send_streamable_http_request(
    client: &Client,
    url: &str,
    hmap: HeaderMap,
    payload: &Value,
    id: u64,
    session_id: &Arc<Mutex<Option<String>>>,
    flags: &ListChangedFlags,
    progress_handlers: &ProgressMap,
) -> Result<HttpRpcOutcome, McpError> {
    let resp = client
        .post(url)
        .headers(hmap)
        .json(payload)
        .send()
        .map_err(|e| McpError::Transport(e.to_string()))?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Ok(HttpRpcOutcome::SessionExpired);
    }
    if !status.is_success() {
        let snippet = read_error_snippet(resp, MAX_MCP_FRAME_BYTES as u64, 300);
        return Err(McpError::Transport(format!(
            "mcp http status {status}: {snippet}"
        )));
    }
    if let Some(new_sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        *session_id.lock().unwrap() = Some(new_sid.to_string());
    }
    let is_sse = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false);
    if is_sse {
        let mut reader = BufReader::new(resp);
        let mut matched: Option<Result<Value, McpError>> = None;
        consume_sse_stream(&mut reader, None, true, |_ev, data| {
            if let Ok(val) = serde_json::from_str::<Value>(data) {
                dispatch_inline_notifications(&val, flags, progress_handlers);
                if let Some(res) = match_rpc_reply(&val, id) {
                    matched = Some(res);
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        })
        .map_err(|reason| McpError::Transport(format!("streamable_http SSE {reason}")))?;
        return matched.map(HttpRpcOutcome::Reply).ok_or_else(|| {
            McpError::Transport(
                "streamable_http SSE response lacked matching JSON-RPC reply".into(),
            )
        });
    }
    let val = read_bounded_json(
        resp,
        MAX_MCP_FRAME_BYTES as u64,
        "streamable_http",
        McpError::Transport,
    )?;
    dispatch_inline_notifications(&val, flags, progress_handlers);
    let reply = match_rpc_reply(&val, id)
        .ok_or_else(|| McpError::Transport("streamable_http JSON lacked matching id".into()))?;
    Ok(HttpRpcOutcome::Reply(reply))
}

fn attach_progress_token(params: &mut Value, token: &str) {
    if let Some(obj) = params.as_object_mut() {
        let meta = obj.entry("_meta").or_insert_with(|| json!({}));
        if let Some(meta_obj) = meta.as_object_mut() {
            meta_obj.insert("progressToken".into(), Value::String(token.to_string()));
        } else {
            *meta = json!({ "progressToken": token });
        }
    }
}

fn decode_resource(val: Value) -> Option<McpResource> {
    let uri = non_empty_str(&val, "uri")?;
    let name = non_empty_str(&val, "name").unwrap_or_else(|| uri.clone());
    Some(McpResource {
        uri,
        name,
        description: non_empty_str(&val, "description"),
        mime_type: non_empty_str(&val, "mimeType"),
    })
}

fn decode_resource_template(val: Value) -> Option<McpResourceTemplate> {
    let uri_template = non_empty_str(&val, "uriTemplate")?;
    let name = non_empty_str(&val, "name").unwrap_or_else(|| uri_template.clone());
    Some(McpResourceTemplate {
        uri_template,
        name,
        description: non_empty_str(&val, "description"),
        mime_type: non_empty_str(&val, "mimeType"),
    })
}

fn decode_resource_content(val: &Value, fallback_uri: &str) -> Option<McpResourceContent> {
    let uri = non_empty_str(val, "uri").unwrap_or_else(|| fallback_uri.to_string());
    let text = val.get("text").and_then(Value::as_str).map(ToString::to_string);
    let blob = val.get("blob").and_then(Value::as_str).map(ToString::to_string);
    if text.is_none() && blob.is_none() {
        return None;
    }
    Some(McpResourceContent {
        uri,
        mime_type: non_empty_str(val, "mimeType"),
        text,
        blob,
    })
}

fn decode_prompt(val: Value) -> Option<McpPrompt> {
    let name = non_empty_str(&val, "name")?;
    let arguments = val
        .get("arguments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|arg| {
            let arg_name = non_empty_str(arg, "name")?;
            Some(McpPromptArgument {
                name: arg_name,
                description: non_empty_str(arg, "description"),
                required: arg.get("required").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    Some(McpPrompt {
        name,
        description: non_empty_str(&val, "description"),
        arguments,
    })
}

fn decode_prompt_message(val: &Value) -> Option<McpPromptMessage> {
    let role = non_empty_str(val, "role")?;
    let content = val.get("content")?.clone();
    Some(McpPromptMessage { role, content })
}

enum BoundedLine {
    Eof,
    Line,
    TooLarge,
    TimedOut,
    Error,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    max_bytes: usize,
) -> BoundedLine {
    let remaining = max_bytes.saturating_sub(buf.len());
    match reader
        .by_ref()
        .take((remaining as u64).saturating_add(1))
        .read_line(buf)
    {
        Ok(0) => {
            if buf.is_empty() {
                BoundedLine::Eof
            } else {
                BoundedLine::Line
            }
        }
        Ok(_) => {
            if buf.len() > max_bytes || (!buf.ends_with('\n') && buf.len() >= max_bytes) {
                BoundedLine::TooLarge
            } else {
                BoundedLine::Line
            }
        }
        Err(e) if is_read_timeout(&e) => {
            if buf.len() > max_bytes {
                BoundedLine::TooLarge
            } else {
                BoundedLine::TimedOut
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => BoundedLine::TimedOut,
        Err(_) => BoundedLine::Error,
    }
}

fn is_read_timeout(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) || err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
        .is_some_and(|re| re.is_timeout())
}

struct ChunkedBodyReader<R: BufRead> {
    inner: R,
    remaining_in_chunk: usize,
    need_crlf: bool,
    eof: bool,
    size_line: String,
}

impl<R: BufRead> ChunkedBodyReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            remaining_in_chunk: 0,
            need_crlf: false,
            eof: false,
            size_line: String::new(),
        }
    }
}

impl<R: BufRead> Read for ChunkedBodyReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.eof || out.is_empty() {
            return Ok(0);
        }
        loop {
            if self.need_crlf {
                let mut crlf = String::new();
                let n = self.inner.by_ref().take(64).read_line(&mut crlf)?;
                if n == 0 {
                    self.eof = true;
                    return Ok(0);
                }
                self.need_crlf = false;
            }
            if self.remaining_in_chunk == 0 {
                let n = self.inner.by_ref().take(256).read_line(&mut self.size_line)?;
                if n == 0 {
                    self.eof = true;
                    return Ok(0);
                }
                if !self.size_line.ends_with('\n') {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "oversized chunk header",
                    ));
                }
                let raw = self
                    .size_line
                    .trim()
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim();
                let size = usize::from_str_radix(raw, 16).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size")
                })?;
                self.size_line.clear();
                if size == 0 {
                    self.eof = true;
                    return Ok(0);
                }
                self.remaining_in_chunk = size;
            }
            let want = out.len().min(self.remaining_in_chunk);
            let n = self.inner.read(&mut out[..want])?;
            if n == 0 {
                self.eof = true;
                return Ok(0);
            }
            self.remaining_in_chunk -= n;
            if self.remaining_in_chunk == 0 {
                self.need_crlf = true;
            }
            return Ok(n);
        }
    }
}

fn read_sse_header_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    max_bytes: usize,
    deadline: Instant,
    shutdown_handle: &SseShutdownHandle,
    label: &str,
) -> Result<(), McpError> {
    loop {
        if Instant::now() >= deadline {
            shutdown_handle.shutdown();
            return Err(McpError::Transport(format!(
                "timed out waiting for MCP SSE HTTP {label}"
            )));
        }
        match read_bounded_line(reader, buf, max_bytes) {
            BoundedLine::TimedOut => continue,
            BoundedLine::TooLarge => {
                shutdown_handle.shutdown();
                return Err(McpError::Transport(format!(
                    "mcp sse HTTP {label} exceeded header limit"
                )));
            }
            BoundedLine::Eof | BoundedLine::Error => {
                shutdown_handle.shutdown();
                return Err(McpError::Transport(format!(
                    "mcp sse connection closed before HTTP {label}"
                )));
            }
            BoundedLine::Line => return Ok(()),
        }
    }
}

fn open_plain_http_sse(
    raw_url: &str,
    headers: &HeaderMap,
) -> Result<(Box<dyn BufRead + Send>, Arc<SseShutdownHandle>), McpError> {
    let parsed = url::Url::parse(raw_url).map_err(|e| McpError::Transport(e.to_string()))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| McpError::Transport("sse url missing host".into()))?;
    let port = parsed.port_or_known_default().unwrap_or(80);
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| McpError::Transport(e.to_string()))?
        .collect();
    let mut last_err = None;
    let mut stream_opt = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream_opt.ok_or_else(|| {
        McpError::Transport(
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "failed to connect to sse server".into()),
        )
    })?;
    stream
        .set_read_timeout(Some(SSE_READ_POLL_TIMEOUT))
        .map_err(McpError::Io)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(McpError::Io)?;

    let shutdown_clone = stream.try_clone().map_err(McpError::Io)?;
    let shutdown_handle = Arc::new(SseShutdownHandle(Mutex::new(Some(shutdown_clone))));

    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };
    let host_header = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    let mut req = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n"
    );
    for (k, v) in headers {
        if let Ok(vs) = v.to_str() {
            if !vs.contains('\r') && !vs.contains('\n') {
                req.push_str(&format!("{}: {}\r\n", k.as_str(), vs));
            }
        }
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).map_err(McpError::Io)?;
    stream.flush().map_err(McpError::Io)?;

    let mut reader = BufReader::new(stream);
    let header_deadline = Instant::now() + SSE_HANDSHAKE_TIMEOUT;
    let mut status_line = String::new();
    read_sse_header_line(
        &mut reader,
        &mut status_line,
        MAX_HTTP_HEADER_BYTES,
        header_deadline,
        &shutdown_handle,
        "status line",
    )?;
    let mut header_bytes = status_line.len();
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            shutdown_handle.shutdown();
            McpError::Transport(format!("invalid mcp sse HTTP status line: {}", status_line.trim()))
        })?;
    if !(200..300).contains(&status_code) {
        shutdown_handle.shutdown();
        return Err(McpError::Transport(format!(
            "mcp sse GET returned HTTP {status_code}"
        )));
    }

    let mut is_chunked = false;
    let mut hdr_line = String::new();
    loop {
        let max_rem = MAX_HTTP_HEADER_BYTES.saturating_sub(header_bytes);
        read_sse_header_line(
            &mut reader,
            &mut hdr_line,
            max_rem,
            header_deadline,
            &shutdown_handle,
            "response headers",
        )?;
        header_bytes = header_bytes.saturating_add(hdr_line.len());
        let trimmed = hdr_line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
        hdr_line.clear();
    }

    let body_reader: Box<dyn BufRead + Send> = if is_chunked {
        Box::new(BufReader::new(ChunkedBodyReader::new(reader)))
    } else {
        Box::new(reader)
    };
    Ok((body_reader, shutdown_handle))
}

fn resolve_bearer(
    oauth: &Option<Arc<McpOAuthManager>>,
    server_id: &str,
    server_url: &str,
) -> Result<Option<String>, McpError> {
    match oauth {
        Some(mgr) => mgr.valid_access_token_with_policy(server_id, Some(is_loopback_url(server_url))),
        None => Ok(None),
    }
}

fn build_headers(
    defaults: &[(&str, &str)],
    custom: &BTreeMap<String, String>,
    bearer: Option<&str>,
    session_id: Option<&str>,
) -> HeaderMap {
    let mut map = HeaderMap::new();
    let pairs = defaults
        .iter()
        .map(|&(k, v)| (k, v))
        .chain(custom.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    for (k, v) in pairs {
        if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v))
        {
            map.insert(name, val);
        }
    }
    if let Some(tok) = bearer {
        if let Ok(val) = HeaderValue::from_str(&format!("Bearer {tok}")) {
            map.insert(HeaderName::from_static("authorization"), val);
        }
    }
    if let Some(sid) = session_id {
        if let Ok(val) = HeaderValue::from_str(sid) {
            map.insert(HeaderName::from_static("mcp-session-id"), val);
        }
    }
    map
}

fn is_rpc_reply_for_id(val: &Value, expected_id: u64) -> bool {
    val.get("method").is_none() && val.get("id").and_then(|v| v.as_u64()) == Some(expected_id)
}

fn match_rpc_reply(val: &Value, expected_id: u64) -> Option<Result<Value, McpError>> {
    match val {
        Value::Array(items) => items
            .iter()
            .find(|item| is_rpc_reply_for_id(item, expected_id))
            .map(|item| extract_rpc_result(item.clone())),
        Value::Object(_) => {
            if is_rpc_reply_for_id(val, expected_id) {
                Some(extract_rpc_result(val.clone()))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn dispatch_inline_notifications(
    val: &Value,
    flags: &ListChangedFlags,
    progress_handlers: &ProgressMap,
) {
    match val {
        Value::Array(items) => {
            for item in items {
                dispatch_inline_notifications(item, flags, progress_handlers);
            }
        }
        Value::Object(_) if val.get("id").is_none() => {
            handle_server_notification(val, flags, progress_handlers);
        }
        _ => {}
    }
}

fn handle_server_notification(
    val: &Value,
    flags: &ListChangedFlags,
    progress_handlers: &ProgressMap,
) {
    let Some(method) = val.get("method").and_then(Value::as_str) else {
        return;
    };
    match method {
        "notifications/tools/list_changed" => {
            flags.tools_dirty.store(true, Ordering::SeqCst);
        }
        "notifications/resources/list_changed" => {
            flags.resources_dirty.store(true, Ordering::SeqCst);
            flags
                .resource_templates_dirty
                .store(true, Ordering::SeqCst);
        }
        "notifications/prompts/list_changed" => {
            flags.prompts_dirty.store(true, Ordering::SeqCst);
        }
        "notifications/progress" => {
            if let Some(params) = val.get("params") {
                dispatch_progress_params(params, progress_handlers);
            }
        }
        _ => {}
    }
}

fn dispatch_progress_params(params: &Value, progress_handlers: &ProgressMap) {
    let token = match params.get("progressToken") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return,
    };
    let Some(progress) = params.get("progress").and_then(Value::as_f64) else {
        return;
    };
    let total = params.get("total").and_then(Value::as_f64);
    let message = params.get("message").and_then(Value::as_str);

    let cb = progress_handlers.lock().unwrap().get(&token).cloned();
    if let Some(callback) = cb {
        callback(progress, total, message);
    }
}

pub(crate) fn dispatch_rpc_frame(
    pending: &PendingMap,
    flags: &ListChangedFlags,
    progress_handlers: &ProgressMap,
    val: Value,
) {
    if let Value::Array(items) = val {
        for item in items {
            dispatch_rpc_frame(pending, flags, progress_handlers, item);
        }
        return;
    }
    // Server-initiated JSON-RPC frames carry "method": notifications have no "id",
    // while server-initiated requests carry both "method" and "id" and must NEVER
    // be matched against in-flight client RPC waiters.
    if val.get("method").is_some() {
        if val.get("id").is_none() {
            handle_server_notification(&val, flags, progress_handlers);
        }
        return;
    }
    let Some(id) = val.get("id").and_then(|v| v.as_u64()) else {
        return;
    };
    if let Some(tx) = pending.lock().unwrap().remove(&id) {
        let _ = tx.send(extract_rpc_result(val));
    }
}

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    let waiters = std::mem::take(&mut *pending.lock().unwrap());
    for (_, tx) in waiters {
        let _ = tx.send(Err(McpError::Transport(reason.to_string())));
    }
}

fn extract_rpc_result(val: Value) -> Result<Value, McpError> {
    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
        let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(-32000);
        let message = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown json-rpc error")
            .to_string();
        return Err(McpError::Rpc { code, message });
    }
    if let Some(res) = val.get("result") {
        return Ok(res.clone());
    }
    Err(McpError::Transport(
        "json-rpc reply missing both 'result' and 'error'".into(),
    ))
}
