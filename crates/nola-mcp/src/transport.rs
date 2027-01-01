// SPDX-License-Identifier: AGPL-3.0-only
//! MCP JSON-RPC 2.0 transports: `Stdio`, `StreamableHttp`, and `ServerSentEvents`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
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

use crate::common::{is_loopback_url, non_empty_str, read_bounded_json, read_error_snippet, trim_non_empty};
use crate::oauth::McpOAuthManager;
use crate::McpError;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// A tool may search, build or browse for minutes. The person can stop it at any time.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
/// The newest version whose messages this client understands. A server answers with the one it will use.
const PROTOCOL_VERSION: &str = "2025-06-18";
/// A server behind plain HTTP cannot announce new tools between requests, so its list is read again after this time.
const HTTP_LIST_AGE: Duration = Duration::from_secs(60);
const STDERR_TAIL_BYTES: usize = 2048;
const SSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SSE_READ_POLL_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_MCP_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_LIST_PAGES: usize = 32;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;

pub type ProgressCallback = Arc<dyn Fn(f64, Option<f64>, Option<&str>) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResource {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResourceTemplate {
    pub uri_template: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResourceContent {
    pub uri: String,
    pub mime_type: Option<String>,
    pub text: Option<String>,
    pub blob: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPromptArgument {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPrompt {
    pub name: String,
    pub description: Option<String>,
    pub arguments: Vec<McpPromptArgument>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpPromptMessage {
    pub role: String,
    pub content: Value,
}

const SAFE_STDIO_ENV_ALLOWLIST: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "TMPDIR", "SHELL", "TERM",
    "SSL_CERT_FILE", "SSL_CERT_DIR", "XDG_RUNTIME_DIR", "SYSTEMROOT", "WINDIR", "COMSPEC",
    "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PATHEXT", "TEMP", "TMP",
    "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMDATA", "HOMEDRIVE", "HOMEPATH",
];

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() { return false; }
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; meta.permissions().mode() & 0o111 != 0 }
    #[cfg(not(unix))]
    { true }
}

fn resolve_stdio_command(cmd_name: &str, configured_path: Option<&str>) -> (PathBuf, Option<String>) {
    if cmd_name.contains('/') || (cfg!(windows) && cmd_name.contains('\\')) {
        return (PathBuf::from(cmd_name), None);
    }
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !search_dirs.contains(&dir) { search_dirs.push(dir); }
    };
    if let Some(p) = configured_path { for d in std::env::split_paths(p) { push_unique(d); } }
    if let Some(p) = std::env::var_os("PATH") { for d in std::env::split_paths(&p) { push_unique(d); } }

    #[cfg(unix)]
    {
        for sys in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/local/sbin"] {
            push_unique(PathBuf::from(sys));
        }
        if let Some(home) = nola_tools::RuntimeManager::real_user_home()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        {
            for rel in [
                ".local/bin", ".cargo/bin", ".bun/bin", ".volta/bin", ".asdf/shims",
                ".mise/shims", ".local/share/mise/shims", ".npm-global/bin", ".fnm/aliases/default/bin",
            ] {
                push_unique(home.join(rel));
            }
            if let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) {
                let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                versions.sort();
                versions.reverse();
                for ver in versions { push_unique(ver.join("bin")); }
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            for rel in [".cargo/bin", ".bun/bin", ".local/bin"] { push_unique(profile.join(rel)); }
        }
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) { push_unique(appdata.join("npm")); }
    }

    let probe_dir = |dir: &Path| -> Option<PathBuf> {
        #[cfg(windows)]
        if Path::new(cmd_name).extension().is_none() {
            for ext in ["exe", "com", "cmd", "bat"] {
                let with_ext = dir.join(format!("{cmd_name}.{ext}"));
                if is_executable_file(&with_ext) { return Some(with_ext); }
            }
        }
        let direct = dir.join(cmd_name);
        is_executable_file(&direct).then_some(direct)
    };

    for dir in &search_dirs {
        if let Some(found) = probe_dir(dir) {
            let mut path_dirs = Vec::with_capacity(search_dirs.len() + 1);
            if let Some(parent) = found.parent() { path_dirs.push(parent.to_path_buf()); }
            for d in &search_dirs { if !path_dirs.contains(d) { path_dirs.push(d.clone()); } }
            let augmented = std::env::join_paths(&path_dirs).ok().and_then(|os| os.into_string().ok());
            return (found, augmented);
        }
    }
    (PathBuf::from(cmd_name), None)
}

fn build_mcp_http_client(
    url: &str, timeout: Option<Duration>, connect_timeout: Option<Duration>,
) -> Result<Client, McpError> {
    let mut builder = Client::builder().redirect(reqwest::redirect::Policy::none());
    if let Some(t) = timeout { builder = builder.timeout(t); }
    if let Some(ct) = connect_timeout { builder = builder.connect_timeout(ct); }
    if is_loopback_url(url) { builder = builder.no_proxy(); }
    builder.build().map_err(|e| McpError::Transport(e.to_string()))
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
            tools_dirty: AtomicBool::new(true), resources_dirty: AtomicBool::new(true),
            resource_templates_dirty: AtomicBool::new(true), prompts_dirty: AtomicBool::new(true),
        }
    }
}

struct ProgressGuard { map: ProgressMap, token: String }
impl Drop for ProgressGuard {
    fn drop(&mut self) { if let Ok(mut g) = self.map.lock() { g.remove(&self.token); } }
}

enum TransportBackend {
    Stdio(StdioState),
    StreamableHttp(HttpState),
    ServerSentEvents(SseState),
}

type SharedStdin = Arc<Mutex<Option<ChildStdin>>>;

fn write_line(stdin: &SharedStdin, payload: &Value) -> Result<(), McpError> {
    let mut g = stdin.lock().unwrap();
    let stdin = g.as_mut().ok_or_else(|| McpError::Transport("mcp stdio closed".into()))?;
    writeln!(stdin, "{}", serde_json::to_string(payload)?)?;
    stdin.flush()?;
    Ok(())
}

/// Reads to the end, so that a server which logs a lot never blocks, and keeps the last part.
fn keep_tail(mut from: impl Read, tail: &Mutex<Vec<u8>>) {
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = from.read(&mut chunk) {
        let mut tail = tail.lock().unwrap();
        tail.extend_from_slice(&chunk[..n]);
        let extra = tail.len().saturating_sub(STDERR_TAIL_BYTES);
        tail.drain(..extra);
    }
}

struct StdioState {
    child: Arc<Mutex<(Child, bool)>>,
    stdin: SharedStdin,
    pending: PendingMap,
    closed: Arc<AtomicBool>,
}

impl Drop for StdioState {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() { let _ = stdin.take(); }
        if let Ok(mut guard) = self.child.lock() {
            let (child, reaped) = &mut *guard;
            if !*reaped {
                #[cfg(unix)]
                {
                    let pgid = child.id() as libc::pid_t;
                    if pgid > 0 { unsafe { libc::kill(-pgid, libc::SIGKILL); } }
                }
                #[cfg(windows)]
                nola_tools::process_util::kill_windows_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                *reaped = true;
            }
        }
    }
}

fn is_blocked_mcp_metadata_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_unspecified()
                || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_unspecified()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6 == std::net::Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
                || v6.to_ipv4_mapped().is_some_and(|v4| {
                    v4.is_link_local()
                        || v4.is_unspecified()
                        || v4 == std::net::Ipv4Addr::new(100, 100, 100, 200)
                })
        }
    }
}

fn validate_mcp_remote_url(raw: &str) -> Result<url::Url, McpError> {
    let parsed = url::Url::parse(raw)
        .map_err(|e| McpError::Transport(format!("invalid MCP server URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(McpError::Transport(format!(
            "unsupported MCP server URL scheme '{}': only http:// and https:// are allowed",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(McpError::Transport(
            "MCP server URL must not contain embedded userinfo credentials".into(),
        ));
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| McpError::Transport("MCP server URL missing host".into()))?;
    let clean_host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    let low = clean_host.to_ascii_lowercase();
    if matches!(
        low.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "instance-data"
            | "169.254.169.254"
            | "100.100.100.200"
            | "metadata.tencentyun.com"
            | "metadata.azure.com"
            | "metadata.packet.net"
    ) || low.ends_with(".metadata.google.internal")
    {
        return Err(McpError::Transport(format!(
            "MCP server URL targets blocked cloud metadata host '{host}'"
        )));
    }
    if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        if is_blocked_mcp_metadata_ip(ip) {
            return Err(McpError::Transport(format!(
                "MCP server URL targets blocked metadata/link-local/unspecified address '{ip}'"
            )));
        }
    } else {
        let port = parsed.port_or_known_default().unwrap_or(80);
        if let Ok(addrs) = (clean_host, port).to_socket_addrs() {
            for sa in addrs {
                if is_blocked_mcp_metadata_ip(sa.ip()) {
                    return Err(McpError::Transport(format!(
                        "MCP server host '{host}' resolves to blocked metadata/link-local/unspecified address '{}'",
                        sa.ip()
                    )));
                }
            }
        }
    }
    Ok(parsed)
}

struct HttpState {
    client: Client,
    server_id: String,
    url: String,
    headers: BTreeMap<String, String>,
    oauth: Option<Arc<McpOAuthManager>>,
    session_id: Arc<Mutex<Option<String>>>,
    /// The version that the server chose. It belongs on every request after the first one.
    version: Mutex<Option<String>>,
}

impl HttpState {
    fn request_headers(&self) -> Result<HeaderMap, McpError> {
        let bearer = resolve_bearer(&self.oauth, &self.server_id, &self.url)?;
        let sid = self.session_id.lock().unwrap().clone();
        let version = self.version.lock().unwrap().clone();
        let mut fixed = vec![("content-type", "application/json"), ("accept", "application/json, text/event-stream")];
        if let Some(version) = version.as_deref() { fixed.push(("mcp-protocol-version", version)); }
        Ok(build_headers(&fixed, &self.headers, bearer.as_deref(), sid.as_deref()))
    }
}

struct SseShutdownHandle(Mutex<Option<TcpStream>>);
impl SseShutdownHandle {
    fn shutdown(&self) {
        if let Ok(mut g) = self.0.lock() {
            if let Some(s) = g.take() { let _ = s.shutdown(Shutdown::Both); }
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

/// The reading side of the older transport: one long GET, answers as events.
struct SseEvents {
    pending: PendingMap,
    post_url: Arc<Mutex<String>>,
    closed: Arc<AtomicBool>,
    flags: Arc<ListChangedFlags>,
    progress: ProgressMap,
    base_url: String,
    client: Client,
    headers: HeaderMap,
    /// Told once: where to post, or why there is no connection.
    ready: Option<mpsc::Sender<Result<(), McpError>>>,
}

impl SseEvents {
    fn read(&mut self, reader: &mut impl BufRead) {
        let closed = Arc::clone(&self.closed);
        let mut refused = None;
        let end = consume_sse_stream(reader, Some(&closed), false, |event, data| {
            if closed.load(Ordering::SeqCst) { return ControlFlow::Break(()); }
            if event == "endpoint" && !data.is_empty() {
                match resolve_same_origin_sse_endpoint(&self.base_url, data) {
                    Ok(resolved) => {
                        *self.post_url.lock().unwrap() = resolved;
                        if let Some(tx) = self.ready.take() { let _ = tx.send(Ok(())); }
                    }
                    Err(message) => { refused = Some(message); return ControlFlow::Break(()); }
                }
            } else if let Ok(val) = serde_json::from_str::<Value>(data) {
                dispatch_rpc_frame(&self.pending, &self.flags, &self.progress, val, &|reply| {
                    let target = self.post_url.lock().unwrap().clone();
                    let _ = self.client.post(&target).headers(self.headers.clone()).timeout(SSE_HANDSHAKE_TIMEOUT).json(&reply).send();
                });
            }
            ControlFlow::Continue(())
        });
        let reason = refused.or_else(|| end.err().map(|limit| format!("mcp sse {limit}"))).unwrap_or_else(|| "mcp sse stream closed".into());
        self.end(McpError::Transport(reason));
    }

    fn end(&mut self, error: McpError) {
        self.closed.store(true, Ordering::SeqCst);
        fail_all_pending(&self.pending, &error.to_string());
        if let Some(tx) = self.ready.take() { let _ = tx.send(Err(error)); }
    }
}

/// The innermost cause says it in one sentence; the layers above only repeat the address.
fn unreachable_server(error: &reqwest::Error) -> McpError {
    if error.is_timeout() { return McpError::Transport("the server did not answer in time".into()); }
    let mut cause: &dyn std::error::Error = error;
    while let Some(next) = cause.source() { cause = next; }
    McpError::Transport(cause.to_string())
}

fn sse_open_error(status: u16, own_headers: &BTreeMap<String, String>) -> McpError {
    let message = format!("mcp sse GET returned HTTP {status}");
    if status == 401 { sign_in_error(own_headers, message) } else { McpError::Transport(message) }
}

impl SseState {
    fn post_target_and_headers(&self) -> Result<(String, HeaderMap), McpError> {
        let bearer = resolve_bearer(&self.oauth, &self.server_id, &self.server_url)?;
        let target = self.post_url.lock().unwrap().clone();
        let hmap = build_headers(&[("content-type", "application/json")], &self.headers, bearer.as_deref(), None);
        Ok((target, hmap))
    }
}

impl Drop for SseState {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(h) = &self.shutdown_handle { h.shutdown(); }
        fail_all_pending(&self.pending, "mcp sse connection closed");
    }
}

/// Active JSON-RPC 2.0 connection to a single MCP server.
pub struct McpConnection {
    next_id: AtomicU64,
    backend: TransportBackend,
    flags: Arc<ListChangedFlags>,
    progress_handlers: ProgressMap,
    call_timeout: Duration,
    /// What the server said about itself when the connection opened.
    server: Mutex<Value>,
    tools_read: Mutex<Instant>,
    tools_cache: Mutex<Option<Vec<Value>>>,
    resources_cache: Mutex<Option<Vec<McpResource>>>,
    resource_templates_cache: Mutex<Option<Vec<McpResourceTemplate>>>,
    prompts_cache: Mutex<Option<Vec<McpPrompt>>>,
}

impl McpConnection {
    pub fn open(cfg: &McpServerConfig, oauth: Option<Arc<McpOAuthManager>>) -> Result<Self, McpError> {
        let used = (cfg.transport == McpTransport::ServerSentEvents)
            .then(|| resolve_bearer(&oauth, &cfg.id, cfg.url.as_deref().unwrap_or_default())).transpose()?.flatten()
            .and_then(|token| HeaderValue::from_str(&format!("Bearer {token}")).ok());
        match Self::open_once(cfg, oauth.clone()) {
            Err(McpError::SignInNeeded(_)) if renew_bearer(&oauth, &cfg.id, cfg.url.as_deref().unwrap_or_default(), used.as_ref())? => Self::open_once(cfg, oauth),
            opened => opened,
        }
    }

    fn open_once(cfg: &McpServerConfig, oauth: Option<Arc<McpOAuthManager>>) -> Result<Self, McpError> {
        let flags = Arc::new(ListChangedFlags::new_dirty());
        let progress_handlers: ProgressMap = Arc::new(Mutex::new(BTreeMap::new()));

        let backend = match cfg.transport {
            McpTransport::Stdio => {
                let cmd_name = trim_non_empty(cfg.command.as_deref())
                    .ok_or_else(|| McpError::Transport("stdio mcp server missing command".into()))?;
                let (resolved_cmd, augmented_path) = resolve_stdio_command(cmd_name, cfg.env.get("PATH").map(String::as_str));
                let mut cmd = Command::new(&resolved_cmd);
                cmd.env_clear();
                for key in SAFE_STDIO_ENV_ALLOWLIST {
                    if let Some(val) = std::env::var_os(key) { cmd.env(key, val); }
                }
                cmd.args(&cfg.args).envs(&cfg.env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
                // Apply augmented PATH after cfg.env so a user-supplied PATH entry does not clobber resolved tool paths.
                if let Some(path_val) = augmented_path { cmd.env("PATH", path_val); }
                nola_tools::process_util::configure_process_group(&mut cmd);
                let mut child = cmd.spawn()?;
                let stdin = child.stdin.take().ok_or_else(|| McpError::Transport("failed to open child stdin".into()))?;
                let stdout = child.stdout.take().ok_or_else(|| McpError::Transport("failed to open child stdout".into()))?;
                let (stdin, said) = (Arc::new(Mutex::new(Some(stdin))), Arc::new(Mutex::new(Vec::new())));
                let log = child.stderr.take().map(|stderr| {
                    let said = Arc::clone(&said);
                    thread::spawn(move || keep_tail(stderr, &said))
                });

                let pending: PendingMap = Arc::new(Mutex::new(BTreeMap::new()));
                let closed = Arc::new(AtomicBool::new(false));
                let child_shared = Arc::new(Mutex::new((child, false)));
                let (p_bg, c_bg, f_bg, pr_bg, ch_bg, in_bg) = (
                    Arc::clone(&pending), Arc::clone(&closed), Arc::clone(&flags),
                    Arc::clone(&progress_handlers), Arc::clone(&child_shared), Arc::clone(&stdin),
                );
                thread::spawn(move || {
                    let (mut reader, mut raw_line, mut reason) = (BufReader::new(stdout), Vec::new(), "mcp stdio closed");
                    loop {
                        match read_bounded_line(&mut reader, &mut raw_line, MAX_MCP_FRAME_BYTES) {
                            BoundedLine::Eof | BoundedLine::Error => break,
                            BoundedLine::TooLarge => { reason = "mcp stdio frame exceeded 16 MiB limit"; break; }
                            BoundedLine::TimedOut => continue,
                            BoundedLine::Line => {
                                let line = String::from_utf8_lossy(&raw_line);
                                if let Ok(val) = serde_json::from_str::<Value>(line.trim()) {
                                    dispatch_rpc_frame(&p_bg, &f_bg, &pr_bg, val, &|reply| { let _ = write_line(&in_bg, &reply); });
                                }
                                raw_line.clear();
                            }
                        }
                    }
                    c_bg.store(true, Ordering::SeqCst);
                    // Reap exited child immediately on EOF to prevent <defunct> zombies.
                    if let Ok(mut guard) = ch_bg.lock() {
                        let (child, reaped) = &mut *guard;
                        if !*reaped && child.try_wait().ok().flatten().is_some() {
                            *reaped = true;
                        }
                    }
                    // What the program said last is the only hint why it ended: a missing key, an unknown package.
                    let waited = Instant::now();
                    while log.as_ref().is_some_and(|log| !log.is_finished()) && waited.elapsed() < Duration::from_millis(300) {
                        thread::sleep(Duration::from_millis(10));
                    }
                    let said = String::from_utf8_lossy(&said.lock().unwrap()).trim().to_owned();
                    fail_all_pending(&p_bg, &if said.is_empty() { reason.to_owned() } else { format!("{reason}: {said}") });
                });
                TransportBackend::Stdio(StdioState { child: child_shared, stdin, pending, closed })
            }
            McpTransport::StreamableHttp => {
                let url = trim_non_empty(cfg.url.as_deref())
                    .ok_or_else(|| McpError::Transport("streamable_http server missing url".into()))?.to_string();
                validate_mcp_remote_url(&url)?;
                let client = build_mcp_http_client(&url, Some(RPC_TIMEOUT), None)?;
                TransportBackend::StreamableHttp(HttpState {
                    client, server_id: cfg.id.clone(), url, headers: cfg.headers.clone(),
                    oauth, session_id: Arc::new(Mutex::new(None)), version: Mutex::new(None),
                })
            }
            McpTransport::ServerSentEvents => {
                let url = trim_non_empty(cfg.url.as_deref())
                    .ok_or_else(|| McpError::Transport("sse server missing url".into()))?.to_string();
                let parsed_url = validate_mcp_remote_url(&url)?;
                let client = build_mcp_http_client(&url, Some(RPC_TIMEOUT), None)?;
                let (pending, post_url, closed) = (
                    Arc::new(Mutex::new(BTreeMap::new())), Arc::new(Mutex::new(url.clone())), Arc::new(AtomicBool::new(false)),
                );
                let bearer = resolve_bearer(&oauth, &cfg.id, &url)?;
                let accept = build_headers(&[("accept", "text/event-stream")], &cfg.headers, bearer.as_deref(), None);
                let (ready, opened) = mpsc::channel();
                let mut events = SseEvents {
                    pending: Arc::clone(&pending), post_url: Arc::clone(&post_url), closed: Arc::clone(&closed),
                    flags: Arc::clone(&flags), progress: Arc::clone(&progress_handlers), base_url: url.clone(), client: client.clone(),
                    headers: build_headers(&[("content-type", "application/json")], &cfg.headers, bearer.as_deref(), None), ready: Some(ready),
                };
                let shutdown_handle = if parsed_url.scheme().eq_ignore_ascii_case("http") {
                    let (mut reader, handle) = open_plain_http_sse(&url, &accept, &cfg.headers)?;
                    thread::spawn(move || events.read(&mut reader));
                    Some(handle)
                } else {
                    // The GET and the wait for its headers run in the thread, so that
                    // `SSE_HANDSHAKE_TIMEOUT` also bounds a TLS handshake that hangs.
                    let mut stream = Client::builder().redirect(reqwest::redirect::Policy::none())
                        .connect_timeout(Duration::from_secs(10)).tcp_keepalive(Some(Duration::from_secs(15)));
                    if is_loopback_url(&url) { stream = stream.no_proxy(); }
                    let stream = stream.build().map_err(|e| McpError::Transport(e.to_string()))?;
                    let (address, own_headers) = (url.clone(), cfg.headers.clone());
                    thread::spawn(move || match stream.get(&address).headers(accept).send() {
                        Ok(resp) if resp.status().is_success() => events.read(&mut BufReader::new(resp)),
                        Ok(resp) => events.end(sse_open_error(resp.status().as_u16(), &own_headers)),
                        Err(e) => events.end(unreachable_server(&e)),
                    });
                    None
                };
                let handshake = opened.recv_timeout(SSE_HANDSHAKE_TIMEOUT)
                    .unwrap_or_else(|_| Err(McpError::Transport("timed out waiting for MCP SSE endpoint event".into())));
                if let Err(err) = handshake {
                    closed.store(true, Ordering::SeqCst);
                    if let Some(h) = &shutdown_handle { h.shutdown(); }
                    return Err(err);
                }
                TransportBackend::ServerSentEvents(SseState {
                    client, server_id: cfg.id.clone(), server_url: url, post_url,
                    headers: cfg.headers.clone(), oauth, pending, closed, shutdown_handle,
                })
            }
        };

        Ok(Self {
            next_id: AtomicU64::new(1), backend, flags, progress_handlers,
            call_timeout: cfg.timeout_ms.filter(|ms| *ms > 0).map_or(CALL_TIMEOUT, Duration::from_millis),
            server: Mutex::new(Value::Null), tools_read: Mutex::new(Instant::now()),
            tools_cache: Mutex::new(None), resources_cache: Mutex::new(None),
            resource_templates_cache: Mutex::new(None), prompts_cache: Mutex::new(None),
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
        self.server.lock().unwrap()["capabilities"].get(key).is_some_and(|v| !v.is_null())
    }

    pub fn protocol_version(&self) -> Option<String> { non_empty_str(&self.server.lock().unwrap(), "protocolVersion") }

    pub fn supports_resources(&self) -> bool { self.supports_capability("resources") }
    pub fn supports_prompts(&self) -> bool { self.supports_capability("prompts") }

    pub fn initialize(&self) -> Result<Value, McpError> { self.initialize_inner(true) }

    fn initialize_inner(&self, allow_404_retry: bool) -> Result<Value, McpError> {
        let res = self.request_inner("initialize", json!({
            "protocolVersion": PROTOCOL_VERSION, "capabilities": {},
            "clientInfo": {"name": "nola-v2", "version": env!("CARGO_PKG_VERSION")}
        }), allow_404_retry, None, None)?;
        if let TransportBackend::StreamableHttp(http) = &self.backend {
            *http.version.lock().unwrap() = non_empty_str(&res, "protocolVersion");
        }
        *self.server.lock().unwrap() = res.clone();
        let _ = self.notify("notifications/initialized", json!({}));
        Ok(res)
    }

    fn list_paginated(&self, method: &str, field: &str, optional: bool) -> Result<Vec<Value>, McpError> {
        let (mut items, mut cursor, mut seen) = (Vec::new(), None::<String>, BTreeSet::new());
        for _ in 0..MAX_LIST_PAGES {
            let params = cursor.as_ref().map_or_else(|| json!({}), |c| json!({"cursor": c}));
            let res = match self.request(method, params) {
                Ok(v) => v,
                Err(McpError::Rpc { code: JSONRPC_METHOD_NOT_FOUND, .. }) if optional => return Ok(items),
                Err(e) => return Err(e),
            };
            if let Some(arr) = res.get(field).and_then(Value::as_array) { items.extend(arr.iter().cloned()); }
            match non_empty_str(&res, "nextCursor") {
                Some(next) if seen.insert(next.clone()) => cursor = Some(next),
                _ => break,
            }
        }
        Ok(items)
    }

    fn cached_list<T: Clone>(
        &self, dirty: &AtomicBool, cache: &Mutex<Option<Vec<T>>>,
        method: &str, field: &str, optional: bool, decode: impl FnMut(Value) -> Option<T>,
    ) -> Result<Vec<T>, McpError> {
        if !dirty.load(Ordering::SeqCst) {
            if let Some(cached) = cache.lock().unwrap().as_ref() { return Ok(cached.clone()); }
        }
        dirty.store(false, Ordering::SeqCst);
        match self.list_paginated(method, field, optional) {
            Ok(raw) => {
                let parsed: Vec<T> = raw.into_iter().filter_map(decode).collect();
                *cache.lock().unwrap() = Some(parsed.clone());
                Ok(parsed)
            }
            Err(e) => { dirty.store(true, Ordering::SeqCst); Err(e) }
        }
    }

    pub fn list_tools(&self) -> Result<Vec<Value>, McpError> {
        let aged = matches!(self.backend, TransportBackend::StreamableHttp(_)) && !self.flags.tools_dirty.load(Ordering::SeqCst)
            && self.tools_read.lock().unwrap().elapsed() >= HTTP_LIST_AGE;
        if aged { self.flags.tools_dirty.store(true, Ordering::SeqCst); }
        let fresh = !self.flags.tools_dirty.load(Ordering::SeqCst);
        let list = self.cached_list(&self.flags.tools_dirty, &self.tools_cache, "tools/list", "tools", false, Some);
        if !fresh && list.is_ok() { *self.tools_read.lock().unwrap() = Instant::now(); }
        list
    }

    pub fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        self.cached_list(&self.flags.resources_dirty, &self.resources_cache, "resources/list", "resources", true, decode_resource)
    }

    pub fn list_resource_templates(&self) -> Result<Vec<McpResourceTemplate>, McpError> {
        self.cached_list(&self.flags.resource_templates_dirty, &self.resource_templates_cache, "resources/templates/list", "resourceTemplates", true, decode_resource_template)
    }

    pub fn read_resource(&self, uri: &str) -> Result<Vec<McpResourceContent>, McpError> {
        let res = self.request("resources/read", json!({"uri": uri}))?;
        Ok(res.get("contents").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|item| decode_resource_content(item, uri)).collect())
    }

    pub fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        self.cached_list(&self.flags.prompts_dirty, &self.prompts_cache, "prompts/list", "prompts", true, decode_prompt)
    }

    pub fn get_prompt(&self, name: &str, arguments: Option<BTreeMap<String, String>>) -> Result<Vec<McpPromptMessage>, McpError> {
        let params = match arguments {
            Some(args) if !args.is_empty() => json!({"name": name, "arguments": args}),
            _ => json!({"name": name}),
        };
        let res = self.request("prompts/get", params)?;
        Ok(res.get("messages").and_then(Value::as_array).into_iter().flatten().filter_map(decode_prompt_message).collect())
    }

    pub fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, McpError> {
        self.call_tool_with_options(name, arguments, None, None)
    }

    pub fn call_tool_with_options(
        &self, name: &str, arguments: Value, cancel: Option<Arc<AtomicBool>>, on_progress: Option<ProgressCallback>,
    ) -> Result<Value, McpError> {
        self.request_inner("tools/call", json!({"name": name, "arguments": arguments}), true, cancel, on_progress)
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        let payload = json!({"jsonrpc": "2.0", "method": method, "params": params});
        match &self.backend {
            TransportBackend::Stdio(s) => write_line(&s.stdin, &payload),
            TransportBackend::StreamableHttp(http) => {
                let _ = http.client.post(&http.url).headers(http.request_headers()?).json(&payload).send();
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
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": request_id, "reason": "Cancelled by caller"}
        });
        let spawn_post = |client: Client, target: Option<(String, HeaderMap)>, body: Value| {
            if let Some((url, hmap)) = target {
                thread::spawn(move || {
                    let _ = client.post(&url).timeout(Duration::from_secs(2)).headers(hmap).json(&body).send();
                });
            }
        };
        match &self.backend {
            TransportBackend::Stdio(s) => {
                // Another writer may hold a full pipe. A cancellation never waits for it.
                let free = s.stdin.try_lock().is_ok();
                if free { let _ = write_line(&s.stdin, &payload); }
            }
            TransportBackend::StreamableHttp(http) => {
                spawn_post(http.client.clone(), http.request_headers().ok().map(|h| (http.url.clone(), h)), payload);
            }
            TransportBackend::ServerSentEvents(sse) => {
                spawn_post(sse.client.clone(), sse.post_target_and_headers().ok(), payload);
            }
        }
    }

    fn request_inner(
        &self, method: &str, mut params: Value, allow_404_retry: bool,
        cancel: Option<Arc<AtomicBool>>, on_progress: Option<ProgressCallback>,
    ) -> Result<Value, McpError> {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(McpError::Cancelled("mcp request cancelled before send".into()));
        }
        let limit = if method == "tools/call" { self.call_timeout } else { RPC_TIMEOUT };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _progress_guard = on_progress.as_ref().map(|cb| {
            let token = format!("nola-progress-{id}");
            attach_progress_token(&mut params, &token);
            self.progress_handlers.lock().unwrap().insert(token.clone(), Arc::clone(cb));
            ProgressGuard { map: Arc::clone(&self.progress_handlers), token }
        });
        let payload = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": &params});

        match &self.backend {
            TransportBackend::Stdio(s) => {
                let (tx, rx) = mpsc::channel();
                {
                    let mut pending = s.pending.lock().unwrap();
                    if s.closed.load(Ordering::SeqCst) {
                        return Err(McpError::Transport("mcp stdio process already exited".into()));
                    }
                    pending.insert(id, tx);
                }
                if let Err(e) = write_line(&s.stdin, &payload) { s.pending.lock().unwrap().remove(&id); return Err(e); }
                self.wait_for_pending_reply(&s.pending, id, rx, cancel.as_deref(), "stdio", limit)
            }
            TransportBackend::StreamableHttp(http) => {
                let hmap = http.request_headers()?;
                let (client, url, sid, flags, prog) = (
                    http.client.clone(), http.url.clone(), Arc::clone(&http.session_id),
                    Arc::clone(&self.flags), Arc::clone(&self.progress_handlers),
                );
                let used = hmap.get("authorization").cloned();
                let execute_http = move || send_streamable_http_request(&client, &url, hmap, &payload, id, limit, &sid, &flags, &prog);
                let outcome = if let Some(cancel_flag) = cancel.as_deref() {
                    let (tx, rx) = mpsc::channel();
                    thread::spawn(move || { let _ = tx.send(execute_http()); });
                    self.wait_with_cancel(rx, id, Some(cancel_flag), "http", "mcp http worker disconnected", limit, || {})??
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
                    HttpRpcOutcome::Unauthorized(detail) => {
                        // The server did no work, so the same request may go out again with a new token.
                        if allow_404_retry && renew_bearer(&http.oauth, &http.server_id, &http.url, used.as_ref())? {
                            return self.request_inner(method, params, method != "initialize", cancel, on_progress);
                        }
                        Err(sign_in_error(&http.headers, format!("mcp http status 401 Unauthorized: {detail}")))
                    }
                }
            }
            TransportBackend::ServerSentEvents(sse) => {
                if sse.closed.load(Ordering::SeqCst) { return Err(McpError::Transport("mcp sse stream already closed".into())); }
                let (target, hmap) = sse.post_target_and_headers()?;
                let (tx, rx) = mpsc::channel();
                {
                    let mut pending = sse.pending.lock().unwrap();
                    if sse.closed.load(Ordering::SeqCst) { return Err(McpError::Transport("mcp sse stream already closed".into())); }
                    pending.insert(id, tx);
                }
                let used = hmap.get("authorization").cloned();
                match sse.client.post(&target).headers(hmap).json(&payload).send() {
                    Ok(resp) if !resp.status().is_success() => {
                        sse.pending.lock().unwrap().remove(&id);
                        let message = format!("mcp sse POST returned HTTP {}", resp.status());
                        if resp.status().as_u16() != 401 { return Err(McpError::Transport(message)); }
                        if allow_404_retry && renew_bearer(&sse.oauth, &sse.server_id, &sse.server_url, used.as_ref())? {
                            return self.request_inner(method, params, false, cancel, on_progress);
                        }
                        return Err(sign_in_error(&sse.headers, message));
                    }
                    Err(e) => { sse.pending.lock().unwrap().remove(&id); return Err(unreachable_server(&e)); }
                    Ok(_) => {}
                }
                self.wait_for_pending_reply(&sse.pending, id, rx, cancel.as_deref(), "sse", limit)
            }
        }
    }

    fn wait_for_pending_reply(
        &self, pending: &PendingMap, id: u64, rx: mpsc::Receiver<Result<Value, McpError>>,
        cancel: Option<&AtomicBool>, label: &str, limit: Duration,
    ) -> Result<Value, McpError> {
        self.wait_with_cancel(rx, id, cancel, label, &format!("mcp {label} stream closed"), limit, || {
            pending.lock().unwrap().remove(&id);
        })?
    }

    fn wait_with_cancel<T>(
        &self, rx: mpsc::Receiver<T>, id: u64, cancel: Option<&AtomicBool>,
        label: &str, disconnect_msg: &str, limit: Duration, on_abort: impl FnOnce(),
    ) -> Result<T, McpError> {
        let deadline = Instant::now() + limit;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                on_abort();
                self.send_cancelled(id);
                return Err(McpError::Cancelled(format!("mcp {label} request {id} cancelled")));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                on_abort();
                self.send_cancelled(id);
                return Err(McpError::Transport(format!("mcp {label} request {id} timed out after {}s", limit.as_secs())));
            }
            let step = if cancel.is_some() { remaining.min(CANCEL_POLL_INTERVAL) } else { remaining };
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
    let base = url::Url::parse(base_url).map_err(|e| format!("invalid MCP SSE endpoint '{raw_endpoint}': {e}"))?;
    let resolved = base.join(raw_endpoint).map_err(|e| format!("invalid MCP SSE endpoint '{raw_endpoint}': {e}"))?;
    if !resolved.username().is_empty() || resolved.password().is_some() {
        return Err(format!("rejected MCP SSE endpoint with embedded credentials '{resolved}'"));
    }
    if resolved.scheme() != base.scheme() || resolved.host_str() != base.host_str()
        || resolved.port_or_known_default() != base.port_or_known_default()
    {
        return Err(format!("rejected cross-origin MCP SSE endpoint '{resolved}'"));
    }
    Ok(resolved.to_string())
}

fn consume_sse_stream<R: BufRead>(
    reader: &mut R, stop: Option<&AtomicBool>, flush_on_error: bool,
    mut on_event: impl FnMut(&str, &str) -> ControlFlow<()>,
) -> Result<(), &'static str> {
    let (mut raw_line, mut current_event, mut data_lines, mut event_bytes) = (Vec::new(), String::new(), Vec::new(), 0usize);
    let mut flush = |ev: &mut String, data: &mut Vec<String>, bytes: &mut usize| -> bool {
        *bytes = 0;
        if data.is_empty() { ev.clear(); return true; }
        let cont = on_event(ev, data.join("\n").trim()).is_continue();
        ev.clear();
        data.clear();
        cont
    };
    while !stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        match read_bounded_line(reader, &mut raw_line, MAX_MCP_FRAME_BYTES) {
            BoundedLine::TimedOut if stop.is_some() => continue,
            BoundedLine::TimedOut | BoundedLine::Error => {
                if flush_on_error { let _ = flush(&mut current_event, &mut data_lines, &mut event_bytes); }
                break;
            }
            BoundedLine::TooLarge => return Err("frame exceeded 16 MiB limit"),
            BoundedLine::Eof => { let _ = flush(&mut current_event, &mut data_lines, &mut event_bytes); break; }
            BoundedLine::Line => {
                if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) { break; }
                let decoded = String::from_utf8_lossy(&raw_line);
                let trimmed = decoded.trim_end_matches(&['\r', '\n'][..]);
                if trimmed.is_empty() {
                    if !flush(&mut current_event, &mut data_lines, &mut event_bytes) { break; }
                } else if let Some(ev) = trimmed.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                } else if let Some(data) = trimmed.strip_prefix("data:") {
                    let piece = data.strip_prefix(' ').unwrap_or(data);
                    event_bytes = event_bytes.saturating_add(piece.len().saturating_add(1));
                    if event_bytes > MAX_MCP_FRAME_BYTES { return Err("event exceeded 16 MiB limit"); }
                    data_lines.push(piece.to_string());
                }
                raw_line.clear();
            }
        }
    }
    Ok(())
}

enum HttpRpcOutcome { Reply(Result<Value, McpError>), SessionExpired, Unauthorized(String) }

#[allow(clippy::too_many_arguments)]
fn send_streamable_http_request(
    client: &Client, url: &str, hmap: HeaderMap, payload: &Value, id: u64, limit: Duration,
    session_id: &Arc<Mutex<Option<String>>>, flags: &ListChangedFlags, progress_handlers: &ProgressMap,
) -> Result<HttpRpcOutcome, McpError> {
    let resp = client.post(url).headers(hmap.clone()).timeout(limit).json(payload).send().map_err(|e| unreachable_server(&e))?;
    let status = resp.status();
    if status.as_u16() == 404 { return Ok(HttpRpcOutcome::SessionExpired); }
    if !status.is_success() {
        let snippet = read_error_snippet(resp, MAX_MCP_FRAME_BYTES as u64, 300);
        if status.as_u16() == 401 { return Ok(HttpRpcOutcome::Unauthorized(snippet)); }
        return Err(McpError::Transport(format!("mcp http status {status}: {snippet}")));
    }
    if let Some(new_sid) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
        *session_id.lock().unwrap() = Some(new_sid.to_string());
    }
    let is_sse = resp.headers().get("content-type").and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
    if is_sse {
        let (mut reader, mut matched) = (BufReader::new(resp), None);
        consume_sse_stream(&mut reader, None, true, |_ev, data| {
            if let Ok(val) = serde_json::from_str::<Value>(data) {
                dispatch_inline_notifications(&val, flags, progress_handlers);
                if let Some(reply) = reply_to_server(&val) {
                    let _ = client.post(url).headers(hmap.clone()).timeout(SSE_HANDSHAKE_TIMEOUT).json(&reply).send();
                }
                if let Some(res) = match_rpc_reply(&val, id) {
                    matched = Some(res);
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        }).map_err(|reason| McpError::Transport(format!("streamable_http SSE {reason}")))?;
        return matched.map(HttpRpcOutcome::Reply)
            .ok_or_else(|| McpError::Transport("streamable_http SSE response lacked matching JSON-RPC reply".into()));
    }
    let val = read_bounded_json(resp, MAX_MCP_FRAME_BYTES as u64, "streamable_http", McpError::Transport)?;
    dispatch_inline_notifications(&val, flags, progress_handlers);
    let reply = match_rpc_reply(&val, id)
        .ok_or_else(|| McpError::Transport("streamable_http JSON lacked matching id".into()))?;
    Ok(HttpRpcOutcome::Reply(reply))
}

fn attach_progress_token(params: &mut Value, token: &str) {
    if let Some(obj) = params.as_object_mut() {
        let meta = obj.entry("_meta").or_insert_with(|| json!({}));
        match meta.as_object_mut() {
            Some(m) => { m.insert("progressToken".into(), Value::String(token.to_string())); }
            None => *meta = json!({"progressToken": token}),
        }
    }
}

fn decode_resource(val: Value) -> Option<McpResource> {
    let uri = non_empty_str(&val, "uri")?;
    Some(McpResource {
        name: non_empty_str(&val, "name").unwrap_or_else(|| uri.clone()), uri,
        description: non_empty_str(&val, "description"), mime_type: non_empty_str(&val, "mimeType"),
    })
}

fn decode_resource_template(val: Value) -> Option<McpResourceTemplate> {
    let uri_template = non_empty_str(&val, "uriTemplate")?;
    Some(McpResourceTemplate {
        name: non_empty_str(&val, "name").unwrap_or_else(|| uri_template.clone()), uri_template,
        description: non_empty_str(&val, "description"), mime_type: non_empty_str(&val, "mimeType"),
    })
}

fn decode_resource_content(val: &Value, fallback_uri: &str) -> Option<McpResourceContent> {
    let text = val.get("text").and_then(Value::as_str).map(ToString::to_string);
    let blob = val.get("blob").and_then(Value::as_str).map(ToString::to_string);
    if text.is_none() && blob.is_none() { return None; }
    Some(McpResourceContent {
        uri: non_empty_str(val, "uri").unwrap_or_else(|| fallback_uri.to_string()),
        mime_type: non_empty_str(val, "mimeType"), text, blob,
    })
}

fn decode_prompt(val: Value) -> Option<McpPrompt> {
    let name = non_empty_str(&val, "name")?;
    let arguments = val.get("arguments").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|arg| Some(McpPromptArgument {
            name: non_empty_str(arg, "name")?,
            description: non_empty_str(arg, "description"),
            required: arg.get("required").and_then(Value::as_bool).unwrap_or(false),
        })).collect();
    Some(McpPrompt { name, description: non_empty_str(&val, "description"), arguments })
}

fn decode_prompt_message(val: &Value) -> Option<McpPromptMessage> {
    Some(McpPromptMessage { role: non_empty_str(val, "role")?, content: val.get("content")?.clone() })
}

enum BoundedLine { Eof, Line, TooLarge, TimedOut, Error }

fn read_bounded_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>, max_bytes: usize) -> BoundedLine {
    let remaining = max_bytes.saturating_sub(buf.len());
    match reader.by_ref().take((remaining as u64).saturating_add(1)).read_until(b'\n', buf) {
        Ok(0) => if buf.is_empty() { BoundedLine::Eof } else { BoundedLine::Line },
        Ok(_) => if buf.len() > max_bytes || (!buf.ends_with(b"\n") && buf.len() >= max_bytes) {
            BoundedLine::TooLarge
        } else {
            BoundedLine::Line
        },
        Err(e) if is_read_timeout(&e) => if buf.len() > max_bytes { BoundedLine::TooLarge } else { BoundedLine::TimedOut },
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => BoundedLine::TimedOut,
        Err(_) => BoundedLine::Error,
    }
}

fn is_read_timeout(err: &std::io::Error) -> bool {
    matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)
        || err.get_ref().and_then(|i| i.downcast_ref::<reqwest::Error>()).is_some_and(|re| re.is_timeout())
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
        Self { inner, remaining_in_chunk: 0, need_crlf: false, eof: false, size_line: String::new() }
    }
}

impl<R: BufRead> Read for ChunkedBodyReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.eof || out.is_empty() { return Ok(0); }
        loop {
            if self.need_crlf {
                let mut crlf = String::new();
                if self.inner.by_ref().take(64).read_line(&mut crlf)? == 0 { self.eof = true; return Ok(0); }
                self.need_crlf = false;
            }
            if self.remaining_in_chunk == 0 {
                if self.inner.by_ref().take(256).read_line(&mut self.size_line)? == 0 { self.eof = true; return Ok(0); }
                if !self.size_line.ends_with('\n') {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "oversized chunk header"));
                }
                let raw = self.size_line.trim().split(';').next().unwrap_or("").trim();
                let size = usize::from_str_radix(raw, 16)
                    .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid chunk size"))?;
                self.size_line.clear();
                if size == 0 { self.eof = true; return Ok(0); }
                self.remaining_in_chunk = size;
            }
            let want = out.len().min(self.remaining_in_chunk);
            let n = self.inner.read(&mut out[..want])?;
            if n == 0 { self.eof = true; return Ok(0); }
            self.remaining_in_chunk -= n;
            if self.remaining_in_chunk == 0 { self.need_crlf = true; }
            return Ok(n);
        }
    }
}

fn read_sse_header_line<R: BufRead>(
    reader: &mut R, buf: &mut String, max_bytes: usize,
    deadline: Instant, shutdown_handle: &SseShutdownHandle, label: &str,
) -> Result<(), McpError> {
    let mut raw = Vec::new();
    loop {
        if Instant::now() >= deadline {
            shutdown_handle.shutdown();
            return Err(McpError::Transport(format!("timed out waiting for MCP SSE HTTP {label}")));
        }
        match read_bounded_line(reader, &mut raw, max_bytes) {
            BoundedLine::TimedOut => continue,
            BoundedLine::TooLarge => {
                shutdown_handle.shutdown();
                return Err(McpError::Transport(format!("mcp sse HTTP {label} exceeded header limit")));
            }
            BoundedLine::Eof | BoundedLine::Error => {
                shutdown_handle.shutdown();
                return Err(McpError::Transport(format!("mcp sse connection closed before HTTP {label}")));
            }
            BoundedLine::Line => {
                buf.push_str(&String::from_utf8_lossy(&raw));
                return Ok(());
            }
        }
    }
}

fn open_plain_http_sse(
    raw_url: &str, headers: &HeaderMap, own_headers: &BTreeMap<String, String>,
) -> Result<(Box<dyn BufRead + Send>, Arc<SseShutdownHandle>), McpError> {
    let parsed = url::Url::parse(raw_url).map_err(|e| McpError::Transport(e.to_string()))?;
    let host = parsed.host_str().ok_or_else(|| McpError::Transport("sse url missing host".into()))?;
    let port = parsed.port_or_known_default().unwrap_or(80);
    let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|e| McpError::Transport(e.to_string()))?.collect();
    let mut last_err = None;
    let mut stream = addrs.into_iter().find_map(|addr| {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
            Ok(s) => Some(s),
            Err(e) => { last_err = Some(e); None }
        }
    }).ok_or_else(|| McpError::Transport(
        last_err.map(|e| e.to_string()).unwrap_or_else(|| "failed to connect to sse server".into()),
    ))?;
    stream.set_read_timeout(Some(SSE_READ_POLL_TIMEOUT)).map_err(McpError::Io)?;
    stream.set_write_timeout(Some(Duration::from_secs(10))).map_err(McpError::Io)?;
    let shutdown_handle = Arc::new(SseShutdownHandle(Mutex::new(Some(stream.try_clone().map_err(McpError::Io)?))));

    let path_and_query = parsed.query().map_or_else(|| parsed.path().to_string(), |q| format!("{}?{q}", parsed.path()));
    let host_header = parsed.port().map_or_else(|| host.to_string(), |p| format!("{host}:{p}"));
    let mut req = format!("GET {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n");
    for (k, v) in headers {
        if let Ok(vs) = v.to_str() {
            if !vs.contains('\r') && !vs.contains('\n') { req.push_str(&format!("{}: {vs}\r\n", k.as_str())); }
        }
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).map_err(McpError::Io)?;
    stream.flush().map_err(McpError::Io)?;

    let mut reader = BufReader::new(stream);
    let header_deadline = Instant::now() + SSE_HANDSHAKE_TIMEOUT;
    let mut status_line = String::new();
    read_sse_header_line(&mut reader, &mut status_line, MAX_HTTP_HEADER_BYTES, header_deadline, &shutdown_handle, "status line")?;
    let mut header_bytes = status_line.len();
    let status_code = status_line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or_else(|| {
        shutdown_handle.shutdown();
        McpError::Transport(format!("invalid mcp sse HTTP status line: {}", status_line.trim()))
    })?;
    if !(200..300).contains(&status_code) {
        shutdown_handle.shutdown();
        return Err(sse_open_error(status_code, own_headers));
    }

    let (mut is_chunked, mut hdr_line) = (false, String::new());
    loop {
        read_sse_header_line(
            &mut reader, &mut hdr_line, MAX_HTTP_HEADER_BYTES.saturating_sub(header_bytes),
            header_deadline, &shutdown_handle, "response headers",
        )?;
        header_bytes = header_bytes.saturating_add(hdr_line.len());
        let trimmed = hdr_line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() { break; }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("transfer-encoding") && val.to_ascii_lowercase().contains("chunked") {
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

/// `true` when the sign-in could be renewed after the server refused `used`.
fn renew_bearer(oauth: &Option<Arc<McpOAuthManager>>, server_id: &str, server_url: &str, used: Option<&HeaderValue>) -> Result<bool, McpError> {
    let refused = used.and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer "));
    match (oauth, refused) {
        (Some(mgr), Some(refused)) => mgr.renew_refused(server_id, refused, is_loopback_url(server_url)),
        _ => Ok(false),
    }
}

/// A key that the person typed into the headers is not replaced by a sign-in.
fn sign_in_error(headers: &BTreeMap<String, String>, message: String) -> McpError {
    if headers.keys().any(|name| name.eq_ignore_ascii_case("authorization")) { McpError::Transport(message) } else { McpError::SignInNeeded(message) }
}

fn resolve_bearer(oauth: &Option<Arc<McpOAuthManager>>, server_id: &str, server_url: &str) -> Result<Option<String>, McpError> {
    match oauth {
        Some(mgr) => mgr.valid_access_token_with_policy(server_id, Some(is_loopback_url(server_url))),
        None => Ok(None),
    }
}

fn build_headers(
    defaults: &[(&str, &str)], custom: &BTreeMap<String, String>, bearer: Option<&str>, session_id: Option<&str>,
) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in defaults.iter().copied().chain(custom.iter().map(|(k, v)| (k.as_str(), v.as_str()))) {
        if let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            map.insert(name, val);
        }
    }
    if let Some(val) = bearer.and_then(|t| HeaderValue::from_str(&format!("Bearer {t}")).ok()) {
        map.insert(HeaderName::from_static("authorization"), val);
    }
    if let Some(val) = session_id.and_then(|s| HeaderValue::from_str(s).ok()) {
        map.insert(HeaderName::from_static("mcp-session-id"), val);
    }
    map
}

fn is_rpc_reply_for_id(val: &Value, expected_id: u64) -> bool {
    val.get("method").is_none() && val.get("id").and_then(Value::as_u64) == Some(expected_id)
}

fn match_rpc_reply(val: &Value, expected_id: u64) -> Option<Result<Value, McpError>> {
    match val {
        Value::Array(items) => items.iter().find(|i| is_rpc_reply_for_id(i, expected_id)).map(|i| extract_rpc_result(i.clone())),
        Value::Object(_) if is_rpc_reply_for_id(val, expected_id) => Some(extract_rpc_result(val.clone())),
        _ => None,
    }
}

fn dispatch_inline_notifications(val: &Value, flags: &ListChangedFlags, progress_handlers: &ProgressMap) {
    match val {
        Value::Array(items) => for item in items { dispatch_inline_notifications(item, flags, progress_handlers); },
        Value::Object(_) if val.get("id").is_none() => handle_server_notification(val, flags, progress_handlers),
        _ => {}
    }
}

fn handle_server_notification(val: &Value, flags: &ListChangedFlags, progress_handlers: &ProgressMap) {
    match val.get("method").and_then(Value::as_str) {
        Some("notifications/tools/list_changed") => flags.tools_dirty.store(true, Ordering::SeqCst),
        Some("notifications/resources/list_changed") => {
            flags.resources_dirty.store(true, Ordering::SeqCst);
            flags.resource_templates_dirty.store(true, Ordering::SeqCst);
        }
        Some("notifications/prompts/list_changed") => flags.prompts_dirty.store(true, Ordering::SeqCst),
        Some("notifications/progress") => if let Some(params) = val.get("params") {
            let token = match params.get("progressToken") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return,
            };
            if let Some(progress) = params.get("progress").and_then(Value::as_f64) {
                if let Some(cb) = progress_handlers.lock().unwrap().get(&token).cloned() {
                    cb(progress, params.get("total").and_then(Value::as_f64), params.get("message").and_then(Value::as_str));
                }
            }
        },
        _ => {}
    }
}

/// A server may ask as well. `ping` keeps the connection alive; this client offers nothing else.
fn reply_to_server(val: &Value) -> Option<Value> {
    let (id, method) = (val.get("id").filter(|id| !id.is_null())?, val.get("method")?.as_str()?);
    Some(if method == "ping" { json!({"jsonrpc": "2.0", "id": id, "result": {}}) }
        else { json!({"jsonrpc": "2.0", "id": id, "error": {"code": JSONRPC_METHOD_NOT_FOUND, "message": "method not supported by this client"}}) })
}

fn dispatch_rpc_frame(
    pending: &PendingMap, flags: &ListChangedFlags, progress_handlers: &ProgressMap, val: Value, send: &dyn Fn(Value),
) {
    if let Value::Array(items) = val {
        for item in items { dispatch_rpc_frame(pending, flags, progress_handlers, item, send); }
        return;
    }
    if val.get("method").is_some() {
        if let Some(reply) = reply_to_server(&val) { send(reply); } else { handle_server_notification(&val, flags, progress_handlers); }
        return;
    }
    if let Some(id) = val.get("id").and_then(Value::as_u64) {
        if let Some(tx) = pending.lock().unwrap().remove(&id) {
            let _ = tx.send(extract_rpc_result(val));
        }
    }
}

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    for (_, tx) in std::mem::take(&mut *pending.lock().unwrap()) {
        let _ = tx.send(Err(McpError::Transport(reason.to_string())));
    }
}

fn extract_rpc_result(val: Value) -> Result<Value, McpError> {
    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
        return Err(McpError::Rpc {
            code: err.get("code").and_then(Value::as_i64).unwrap_or(-32000),
            message: err.get("message").and_then(Value::as_str).unwrap_or("unknown json-rpc error").to_string(),
        });
    }
    val.get("result").cloned().ok_or_else(|| McpError::Transport("json-rpc reply missing both 'result' and 'error'".into()))
}
