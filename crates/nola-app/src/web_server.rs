// SPDX-License-Identifier: AGPL-3.0-only
//! Full-Capability Secure HTTP + SSE WebHost (`tiny_http`) for Web, iOS, macOS, Android & Windows clients:
//! - Strict same-origin CSRF (`Origin == Host` + `Sec-Fetch-Site != cross-site`)
//! - O(1) bounded replay-nonce cache
//! - Persistent 0600 mobile access token + session cookies + HMAC-SHA256 mobile auth + AES-256-GCM mobile crypto
//! - Live streaming SSE chat endpoint (`POST /api/chat/conversations/<id>/messages`) with real media attachments
//! - Active-run cancellation, session-scoped permissions, real compaction, MCP tool wiring, and background scheduler
//! - Complete business module REST endpoints aligned with `apps/web/frontend`, iOS, macOS & Android
//! - Safe static asset & SPA serving (`/ui/*`, `/static/*`, and SPA fallback).

use crate::json_args::{JsonValueExt};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::{
    compact_session_now, is_plan_mode, load_session_plan, load_session_todos, AgentEngine,
    AgentRunConfig, EffectivePolicy, ForceToolSet, ModelCaller,
    SubagentManager,
};
use nola_llm::LlmClient;
use nola_mcp::McpManager;
use nola_modules::a2ui::{
    commit_ui_submission, UiDraftPreviewInput, UiInteraction, UiSurfaceIdentity,
    UiSurfaceRevisionRef,
};
use nola_modules::automations_messaging::handle_inbound_webhook_turn_with_secret;
use nola_modules::im_gateway::ImIngress;
use nola_modules::{
    cancel_managed_engine_setup,
    current_engine_setup_status, effective_mcp_servers,
    install_plugin_package, list_data_source_usage, list_harness_plugins,
    parse_inbound_webhook_payload, probe_engine_status, probe_hardware,
    read_plugin_page_asset, reconcile_enabled_plugins, remove_managed_engine_runtime,
    run_engine_setup_with_opt_in_and_variant, search_hub_models, spawn_background_goal_worker,
    start_managed_engine_setup_async, verify_inbound_webhook_token,
    AutomationScheduler, GoalWorker, LocalModelProcessManager, ModelDownloadManager, ModulesSuite,
    RoomRuntime,
};
use nola_store::{EventPage, Store, Vault};
use nola_tools::{ BrowserManager, NativeBrowserBridge, PtyManager, ShellExecutionPipeline, ToolContext, };
use nola_types::presentation::ConversationShelf;
use nola_types::{
    new_id, now_ms, sha256_hex, HostCapabilities, PermissionProfile,
    PluginRecord, Session,
};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::config::{
    build_frozen_system_blocks, default_home_dir, load_active_config,
    resolve_model_route, resolve_vault_path_for_store,
    DefaultModelSelection,
};
use crate::web_api::{
    build_agent_settings_snapshot, build_dashboard_snapshot, build_model_profiles_response,
    build_workspace_review,
    conversation_configuration_json,
    ensure_source_store_epoch,
    normalize_data_source_record,
    host_skills, list_messaging_channels, normalize_messaging_channel, reconstruct_v2_messages,
    session_meta_key,
    session_to_conversation_json, session_usage_json,
    sync_web_model_profiles_cache,
};

mod activity;
pub(crate) use activity::parse_message_boundary;
mod attachments;
pub(crate) mod auth;
pub(crate) mod chat_sse;
pub(super) use crate::model_control::chatgpt_plan;
mod gateway;
mod helpers;
mod interactions;
mod model_inventory;
mod network_guard;
mod queue_runner;
mod workers;
mod worker_tls;
fn paired_ui_queue_key(conversation: &str, client: &str) -> String { format!("ui_queue:{}", json!([conversation, client])) }

/// Dispatch a canonical daemon command over HTTP, mapping daemon error codes to HTTP status codes.
fn dispatch_daemon_http(store: &Store, suite: &ModulesSuite, command: &str, args: &Value) -> (u16, Value) {
    match crate::daemon::dispatch_command(store, suite, command, args) {
        Ok(result) => (200, result),
        Err((code, message)) => {
            (code_http_status(code), json!({"ok": false, "code": code, "error": code, "message": message}))
        }
    }
}

/// Preserve the v2 relay "error" text for older clients. Modern clients use
/// the same stable code as the daemon and native command handlers.
fn reply_relay_error(req: Request, code: &str, message: String, token: Option<&str>) {
    let payload = json!({"ok": false, "code": code, "error": message, "message": message});
    let _ = respond_api_json(req, code_http_status(code), &payload, token);
}

fn code_http_status(code: &str) -> u16 {
    match code {
        "storage_error" | "internal_error" => 500,
        "forbidden" | "bot_paused" | "sensitive_workspace_path" | "workspace_outside_shared_roots" => 403,
        "not_found" | "conversation_not_found" | "workspace_not_found" => 404,
        "host_identity_mismatch" | "source_store_epoch_mismatch"
        | "revision_conflict" | "conflict" | "conversation_exists" | "queued_message_stale" | "orchestration_error"
        | "conversation_busy" | "conversation_locked" | "handoff_expired" | "side_question_busy" | "stale_run" => 409,
        "side_question_unavailable" => 422,
        "side_question_failed" => 502,
        _ => 400,
    }
}

/// Dispatch a canonical daemon command whose HTTP error envelope uses `{error: code, message}`.
fn dispatch_daemon_err_msg(store: &Store, suite: &ModulesSuite, command: &str, args: &Value) -> Result<Value, (u16, &'static str, String)> {
    crate::daemon::dispatch_command(store, suite, command, args).map_err(|(code, message)| (code_http_status(code), code, message))
}

fn hdr(name: &[u8], value: &[u8]) -> Header { Header::from_bytes(name, value).unwrap() }

fn query_flag(query: &str, key: &str) -> bool { parse_query_str(query, key).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) }

fn is_mobile_bot_client(req: &Request, is_relay_ingress: bool) -> bool {
    is_relay_ingress
        || header_value(req, "x-nola-mobile-auth").is_some()
        || req.headers().iter().any(|header| {
            let name = header.field.as_str().as_str();
            let value = header.value.as_str().trim();
            (name.eq_ignore_ascii_case("x-nola-client-platform")
                && ["ios", "android", "mobile"].iter().any(|p| p.eq_ignore_ascii_case(value)))
                || (name.eq_ignore_ascii_case("x-nola-mobile-client")
                    && (value == "1" || value.eq_ignore_ascii_case("true")))
        })
}

fn with_body_field(body: &Value, key: &str, value: Value) -> Value {
    let mut args = body.clone(); if let Some(obj) = args.as_object_mut() { obj.insert(key.into(), value); args } else { json!({ key: value }) }
}

fn strip_id(path: &str, prefix: &str, suffix: &str) -> String {
    percent_decode_path(path.trim_start_matches(prefix).trim_end_matches(suffix).trim_matches('/'))
}

fn conv_path_id(path: &str, suffix: &str) -> String { strip_id(path, "/api/chat/conversations/", suffix) }

fn paired_inactive_perm_cfg(id: &str, rev: i64, perm: &str, settings: Value) -> Value {
    json!({
        "conversation_id": id,
        "configuration_revision": rev,
        "permission_profile": perm,
        "settings": settings,
        "active_run_id": Value::Null,
        "active_policy": Value::Null,
        "owner": {
            "kind": "inactive",
            "run_id": Value::Null,
            "assistant_message_id": Value::Null,
            "identity": Value::Null
        },
        "state": "inactive"
    })
}

fn wrap_or_key(store: &Store, host_id: &str, paired: bool, key: &str, inner: Value) -> Value {
    if paired { wrap_paired_envelope(store, host_id, inner) } else { json!({ key: inner }) }
}

fn query_or_body_str(query: &str, body: &Value, key: &str) -> Option<String> {
    parse_query_str(query, key).or_else(|| body.str_any(&[key]).map(ToString::to_string)).filter(|s| !s.trim().is_empty())
}

fn run_with_cautious_model_runner<T, F>(store: &Store, suite: &ModulesSuite, f: F) -> Result<T, String>
where
    F: FnOnce(Arc<dyn ModelCaller>, nola_types::ModelRouteConfig, EffectivePolicy) -> Result<T, String>,
{
    let cfg = load_active_config(store);
    resolve_model_route(&cfg).and_then(|mut route| {
        crate::config::ensure_fresh_route_credentials(store, &mut route);
        let caller: Arc<dyn ModelCaller> = Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
        let policy = nola_modules::tool_policy::unattended(store, &suite.workspace_root, suite.user_home.as_deref());
        f(caller, route, policy)
    })
}

mod paired;
mod static_assets;
mod tailcat;
pub(crate) mod tailcat_client;

pub(crate) fn verified_tailcat_command_pub(
    program: &std::path::Path,
    expected_sha256: Option<&str>,
) -> Result<std::process::Command, String> {
    tailcat::verified_tailcat_command(program, expected_sha256)
}

pub use auth::{validate_same_origin, BoundedNonceCache};

use activity::*;
use attachments::*;
use crate::source_write::SourceWrite;
use auth::*;
use chat_sse::*;

use gateway::*;
use helpers::*;
use interactions::*;
use model_inventory::*;
use network_guard::*;
use paired::*;
pub(crate) use paired::{is_paired_pin_read, is_replayable_journal_read};
use static_assets::*;
use tailcat::*;

/// The language of the person who asked.
fn reader_locale(req: &Request) -> crate::tui::i18n::TuiLocale {
    let wanted = req.headers().iter().find(|h| h.field.equiv("Accept-Language")).map(|h| nola_modules::normalize_locale(Some(h.value.as_str())));
    crate::tui::i18n::TuiLocale::from_lang_str(wanted.unwrap_or_else(|| crate::tui::tool_locale(None)))
}

const MAX_CONCURRENT_SSE_REQUESTS: usize = 32;
const MAX_CONCURRENT_API_REQUESTS: usize = 64;
const MAX_CONCURRENT_FEED_REQUESTS: usize = 64;
const MAX_CONCURRENT_CONTROL_REQUESTS: usize = 32;

struct WebServerState {
    worker_tls: worker_tls::Listener,
    store: Store,
    suite: Arc<ModulesSuite>,
    ui_dir: PathBuf,
    static_dir: PathBuf,
    loopback: bool,
    env_token_override: bool,
    host_id: String,
    access_token: String,
    sessions: Arc<Mutex<BTreeMap<String, i64>>>,
    handoffs: Arc<Mutex<HashMap<String, HandoffGrant>>>,
    nonces: Arc<Mutex<BoundedNonceCache>>,
    conversation_runtime: Arc<nola_engine::ConversationRuntime>,
    native_browser: Arc<NativeBrowserBridge>,
    browser_manager: Arc<BrowserManager>,
    tool_plans: ToolPlans,
    mcp_manager: Arc<McpManager>,
    pty_manager: Arc<PtyManager>,
    shell_pipeline: Arc<ShellExecutionPipeline>,
    subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>>,
    tailcat: TailcatConfig,
    tailcat_leases: Arc<TailcatLeaseManager>,
    relay_bridge: Arc<crate::relay::desktop_bridge::DesktopRelayBridge>,
    messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    lan_host: Option<crate::lan_discovery::LanHostAnnouncement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestPool {
    Control,
    Sse,
    Feed,
    Api,
}

fn classify_request_pool(method: &Method, url: &str, accept_header: Option<&str>) -> RequestPool {
    let raw_path = url.split('?').next().unwrap_or(url);
    let normalized = raw_path.strip_prefix("/api/mobile/").map(|rest| format!("/api/{rest}"));
    let path = normalized.as_deref().unwrap_or(raw_path);
    // Every open client parks one request here. It must never starve chat streams, reads or controls.
    if path == "/api/changes" || parse_query_str(url.split_once('?').map_or("", |(_, query)| query), "follow").is_some() {
        return RequestPool::Feed;
    }
    if path == "/api/health" || path == "/api/chat/slash-commands" || path == "/api/chat/slash-commands/execute" || path.ends_with("/cancel")
    || path == "/api/chat/agent/v2/device-tool"
    || (path.starts_with("/api/chat/conversations/") && (path.ends_with("/runtime-state") || path.ends_with("/runtime-snapshot") || path.ends_with("/handoff")
    || path.ends_with("/permission") || path.ends_with("/user-input") || path.ends_with("/device-tool")
    || path.contains("/approvals/") || path.contains("/questions/"))) { return RequestPool::Control; }
    let accepts_sse = accept_header.is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    let is_chat_turn_post = *method == Method::Post
        && path.starts_with("/api/chat/conversations/")
        && path.ends_with("/messages");
    if accepts_sse || is_chat_turn_post || (*method == Method::Get && (path == "/api/native-browser/host/poll" || (path.starts_with("/api/chat/conversations/")
    && path.ends_with("/tasks/events")))) { return RequestPool::Sse; } RequestPool::Api
}

struct RequestLimiter {
    sse: AtomicUsize,
    api: AtomicUsize,
    control: AtomicUsize,
    feed: AtomicUsize,
    max_sse: usize,
    max_api: usize,
    max_control: usize,
}

impl RequestLimiter {
    fn new(max_sse: usize, max_api: usize, max_control: usize) -> Arc<Self> {
        Arc::new(Self { sse: AtomicUsize::new(0), api: AtomicUsize::new(0), control: AtomicUsize::new(0), feed: AtomicUsize::new(0), max_sse, max_api, max_control, })
    }

    fn default_limits() -> Arc<Self> { Self::new(MAX_CONCURRENT_SSE_REQUESTS, MAX_CONCURRENT_API_REQUESTS, MAX_CONCURRENT_CONTROL_REQUESTS) }

    fn counter_and_limit(&self, pool: RequestPool) -> (&AtomicUsize, usize) {
        match pool {
            RequestPool::Sse => (&self.sse, self.max_sse),
            RequestPool::Feed => (&self.feed, MAX_CONCURRENT_FEED_REQUESTS),
            RequestPool::Api => (&self.api, self.max_api),
            RequestPool::Control => (&self.control, self.max_control),
        }
    }

    fn try_acquire(self: &Arc<Self>, pool: RequestPool) -> Option<RequestSlotGuard> {
        let (counter, limit) = self.counter_and_limit(pool);
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= limit { return None; }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => { return Some(RequestSlotGuard { limiter: Arc::clone(self), pool, }); }
                Err(actual) => cur = actual,
            }
        }
    }
}

struct RequestSlotGuard {
    limiter: Arc<RequestLimiter>,
    pool: RequestPool,
}

impl Drop for RequestSlotGuard {
    fn drop(&mut self) {
        let (counter, _) = self.limiter.counter_and_limit(self.pool);
        counter.fetch_sub(1, Ordering::Release);
    }
}

fn stdin_is_pipe() -> bool {
    #[cfg(unix)]
    {
        // P0 macOS fix: `MacManagedNolaServer` launches `nola server --json` with stdin=/dev/null
        // (S_IFCHR). Only monitor stdin EOF when stdin is a real pipe or socketpair (S_IFIFO /
        // S_IFSOCK, e.g. Tauri/Node/Swift Pipe), never /dev/null, TTYs, or regular files.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::fstat(0, &mut st) } == 0;
        let kind = st.st_mode & libc::S_IFMT;
        ok && (kind == libc::S_IFIFO || kind == libc::S_IFSOCK)
    }
    #[cfg(windows)]
    {
        const STD_INPUT_HANDLE: i32 = -10;
        const FILE_TYPE_PIPE: u32 = 3;
        extern "system" {
            fn GetStdHandle(nStdHandle: i32) -> *mut std::ffi::c_void;
            fn GetFileType(hFile: *mut std::ffi::c_void) -> u32;
        }
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            !h.is_null() && h != (-1isize as *mut std::ffi::c_void) && GetFileType(h) == FILE_TYPE_PIPE
        }
    }
    #[cfg(not(any(unix, windows)))]
    { false }
}

pub fn run_web_server(store: Store, suite: Arc<ModulesSuite>, args: &[String], mut json_mode: bool) -> Result<u8, String> {
    let mut host = "127.0.0.1".to_string();
    let mut port: u16 = 5001;
    let mut explicit_port = false;
    let mut web_root: Option<PathBuf> = None;
    let mut assets_override: Option<PathBuf> = None;
    let mut tailcat_ingress = false;
    let mut tailcat_helper: Option<PathBuf> = None;
    let mut tailcat_helper_sha256: Option<String> = None;
    let mut relay_enable_flag = false;
    let mut relay_urls_override: Option<Vec<String>> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (flag, inline) = arg.split_once('=').map(|(k, v)| (k, Some(v))).unwrap_or((arg, None));
        let mut take_opt = |name: &str| -> Result<Option<String>, String> {
            if let Some(v) = inline { return Ok(Some(v.to_string())); }
            i += 1;
            Ok(args.get(i).cloned().or_else(|| { let _ = name; None }))
        };
        match flag {
            "--host" => if let Some(h) = take_opt("--host")? { host = h; },
            "--port" => {
                let raw = take_opt("--port")?.ok_or_else(|| "missing value for --port".to_string())?;
                port = raw.parse::<u16>().map_err(|_| format!("invalid --port value: '{raw}'"))?;
                explicit_port = true;
            }
            "--web-root" => if let Some(r) = take_opt("--web-root")? { web_root = Some(PathBuf::from(r)); },
            "--assets" => if let Some(a) = take_opt("--assets")? { assets_override = Some(PathBuf::from(a)); },
            "--tailcat-ingress" => {
                let val = inline.map(ToString::to_string).or_else(|| {
                    args.get(i + 1).filter(|s| !s.starts_with("--")).cloned().inspect(|_| i += 1)
                });
                tailcat_ingress = match val {
                    Some(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off" | ""),
                    None => true,
                };
            }
            "--tailcat-helper" => {
                let val = match inline {
                    Some(v) => v.trim().to_string(),
                    None => {
                        i += 1;
                        args.get(i).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                            .ok_or_else(|| "missing value for --tailcat-helper".to_string())?
                    }
                };
                if !val.is_empty() { tailcat_helper = Some(PathBuf::from(val)); }
            }
            "--tailcat-helper-sha256" => {
                let val = match inline {
                    Some(v) => v.trim().to_string(),
                    None => {
                        i += 1;
                        args.get(i).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                            .ok_or_else(|| "missing value for --tailcat-helper-sha256".to_string())? }
                };
                if !val.is_empty() { tailcat_helper_sha256 = Some(val); }
            }
            "--relay" => {
                let val = inline.map(ToString::to_string).or_else(|| {
                    args.get(i + 1).filter(|s| !s.starts_with("--")).cloned().inspect(|_| i += 1)
                });
                relay_enable_flag = match val {
                    Some(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off" | ""),
                    None => true,
                };
            }
            "--relays" => {
                let raw = take_opt("--relays")?.ok_or_else(|| "missing value for --relays".to_string())?;
                let items: Vec<String> = raw.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                relay_urls_override = Some(crate::relay::nats_ws::validate_relay_list(&items)?);
            }
            "--archive-incompatible-store" => {
                // Already handled by the CLI entrypoint before opening the store.
                let _ = take_opt("--archive-incompatible-store")?;
            }
            "--json" if inline.is_none() => json_mode = true,
            _ => return Err(format!("nola web: {arg} (nola web --help)")),
        }
        i += 1;
    }

    if let Some(ref helper_path) = tailcat_helper {
        let _ = verified_tailcat_command(helper_path, tailcat_helper_sha256.as_deref())?;
        // Tailcat helper proxies remote peers over 127.0.0.1, so ingress isolation MUST stay enabled
        // whenever a helper is configured (prevents remote peers from inheriting local_trust or hitting /api/relay/* admin routes).
        tailcat_ingress = true;
    } else if tailcat_helper_sha256.is_some() {
        return Err("--tailcat-helper-sha256 requires --tailcat-helper".into());
    }

    let (ui_dir, static_dir) = if let Some(root) = web_root {
        let ui = root.join("app/static/ui");
        let st = root.join("app/static");
        if ui.is_dir() {
            (ui, st)
        } else { (root.clone(), root) }
    } else if let Some(assets) = assets_override {
        (assets.clone(), assets)
    } else {
        let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        let exe_ui = exe_dir.as_ref().map(|d| d.join("web/app/static/ui"));
        let exe_st = exe_dir.as_ref().map(|d| d.join("web/app/static"));
        let cwd_ui = suite.workspace_root.join("web/app/static/ui");
        let cwd_st = suite.workspace_root.join("web/app/static");
        let built_ui = suite.workspace_root.join("apps/web/app/static/ui");
        let dist_ui = suite.workspace_root.join("apps/web/frontend/dist");
        if built_ui.is_dir() {
            (built_ui, suite.workspace_root.join("apps/web/app/static"))
        } else if exe_ui.as_ref().is_some_and(|p| p.is_dir()) {
            (exe_ui.unwrap(), exe_st.unwrap())
        } else if cwd_ui.is_dir() {
            (cwd_ui, cwd_st)
        } else { (dist_ui, suite.workspace_root.join("apps/web/app/static")) }
    };

    let port_in_use = |candidate: u16| -> bool {
        if candidate == 0 { return false; }
        let timeout = Duration::from_millis(60);
        let v4 = std::net::SocketAddr::from(([127, 0, 0, 1], candidate));
        let v6 = std::net::SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], candidate));
        std::net::TcpStream::connect_timeout(&v4, timeout).is_ok() || std::net::TcpStream::connect_timeout(&v6, timeout).is_ok()
    };

    let server = if explicit_port {
        if port > 0 && port_in_use(port) {
            let suggested = port.saturating_add(1);
            return Err(format!(
                "Port {port} is already in use on this machine (for example, by Nola desktop Server Mode or another nola web process). Retry with --port {suggested} or omit --port to auto-select a free port."
            ));
        }
        let addr = format!("{host}:{port}");
        Arc::new(Server::http(&addr).map_err(|e| {
            let suggested = port.saturating_add(1);
            format!("Failed to bind {addr}: {e}. Retry with --port {suggested} or omit --port to auto-select a free port.")
        })?)
    } else {
        let mut bound: Option<Server> = None;
        let max_candidate = port.saturating_add(20);
        for candidate in port..=max_candidate {
            if port_in_use(candidate) { continue; }
            if let Ok(srv) = Server::http(format!("{host}:{candidate}")) {
                bound = Some(srv);
                break;
            }
        }
        let srv = match bound {
            Some(srv) => srv,
            None => Server::http(format!("{host}:0"))
                .map_err(|e| format!("failed to bind {host}:0 after probing {port}..={max_candidate}: {e}"))?,
        };
        Arc::new(srv)
    };
    let bound_port = server.server_addr().to_ip().map(|s| s.port()).unwrap_or(port);
    if !explicit_port && bound_port != port && !json_mode {
        eprintln!("Port {port} is already in use; listening on {host}:{bound_port} instead.");
    }
    let loopback = is_loopback_host(&host);
    let host_id = crate::web_api::initialize_host(&store)?;
    let token_path = mobile_access_token_path();
    let (access_token, env_token_override) = load_or_create_web_access_token();
    let tailcat = TailcatConfig {
        ingress: tailcat_ingress, helper_path: tailcat_helper, helper_sha256: tailcat_helper_sha256, web_port: bound_port,
    };
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    if json_mode && stdin_is_pipe() {
        let server_stdin = Arc::clone(&server);
        let flag_stdin = Arc::clone(&shutdown_flag);
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 256];
            loop { match stdin.read(&mut buf) { Ok(0) | Err(_) => break, Ok(_) => {} } }
            flag_stdin.store(true, Ordering::SeqCst);
            server_stdin.unblock();
        });
    }
    #[cfg(unix)]
    {
        if let Ok(mut signals) = signal_hook::iterator::Signals::new([signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM]) {
            let server_sig = Arc::clone(&server);
            let flag_sig = Arc::clone(&shutdown_flag);
            std::thread::spawn(move || {
                if signals.forever().next().is_some() {
                    flag_sig.store(true, Ordering::SeqCst);
                    server_sig.unblock();
                }
            });
        }
    }
    let sessions: Arc<Mutex<BTreeMap<String, i64>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let handoffs: Arc<Mutex<HashMap<String, HandoffGrant>>> = Arc::new(Mutex::new(HashMap::new()));
    let nonces = Arc::new(Mutex::new(BoundedNonceCache::default()));
    let conversation_runtime = crate::shared_conversation_runtime();
    let native_browser = Arc::new(NativeBrowserBridge::default());
    let browser_manager = Arc::new(BrowserManager::with_native_bridge(Arc::clone(&native_browser)));
    let tailcat_leases = Arc::new(TailcatLeaseManager::default());
    let messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));

    // Reconcile enabled harness plugins on startup so plugin MCP servers & skills are wired cleanly.
    let _ = reconcile_enabled_plugins(&store, &suite.workspace_root);

    let vault_arc = Vault::open(resolve_vault_path_for_store(&store)).ok().map(Arc::new);
    let mcp_manager = Arc::new(McpManager::new(vault_arc));
    let pty_manager = Arc::new(PtyManager::default());
    let shell_pipeline = Arc::new(ShellExecutionPipeline::default());
    let initial_subagents = crate::config::http_model_caller(300).ok().map(|caller| {
        let caller: Arc<dyn ModelCaller> = Arc::new(caller);
        crate::execution_backends::ensure_external_expert_runner_registered();
        crate::execution_backends::hydrate_external_provider_env_policies(&store);
        let mgr = Arc::new(SubagentManager::new(store.clone(), caller));
        let _ = mgr.reconcile_orphaned_tasks();
        mgr
    });
    let subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>> = Arc::new(Mutex::new(initial_subagents));

    // Spawn background automation scheduler so Web-created automations execute on schedule.
    let scheduler_stop = crate::daemon::start_host_scheduler(&suite, &store, 300);

    // Spawn durable background goal worker alongside the automation scheduler.
    let goal_worker_stop = Arc::new(AtomicBool::new(false));
    let store_for_goals = store.clone();
    let _goal_worker_handle = spawn_background_goal_worker(
        store.clone(),
        move || {
            let cfg = load_active_config(&store_for_goals);
            resolve_model_route(&cfg).ok()
        },
        suite.workspace_root.clone(),
        Arc::clone(&goal_worker_stop),
    );

    // Start messaging channel worker if enabled in persisted KV settings.
    let _ = reconcile_messaging_worker(&messaging_worker, &store, &suite.workspace_root);

    let lan_host = (!loopback).then(|| crate::lan_discovery::LanHostAnnouncement {
        host_id: host_id.clone(), name: crate::lan_discovery::local_host_display_name(), port: bound_port,
        bound: host.parse::<std::net::Ipv4Addr>().ok().filter(|ip| !ip.is_unspecified() && !ip.is_loopback()),
        version: env!("CARGO_PKG_VERSION").to_string(), tailcat: tailcat.ingress,
    });
    let lan_advertiser = lan_host.clone().map(crate::lan_discovery::LanDiscoveryAdvertiser::start);

    let (reconciled_runs, reconciled_tasks) = crate::daemon::reconcile_orphaned_runs_on_startup(&store);
    if reconciled_runs > 0 || reconciled_tasks > 0 {
        eprintln!("[nola-web] INFO reconciled {reconciled_runs} orphaned run(s) and {reconciled_tasks} task(s) on startup");
    }
    crate::continuity::finish_interrupted_turns(&store);
    let reconciled_orphans = reconcile_orphaned_paired_workers(&store);
    if reconciled_orphans > 0 {
        eprintln!("[nola-web] INFO reconciled {reconciled_orphans} orphaned paired run(s) from previous host process");
    }

    if json_mode {
        println!("{}", server_started_handshake_full(&host, bound_port, &host_id, &access_token, &token_path));
    } else {
        println!("Nola v2 WebHost listening on http://{host}:{bound_port}");
        if load_active_config(&store).llm.connections.is_empty() {
            let tip = crate::tui::i18n::TuiLocale::detect().pick([
                "Tip: No model is configured yet — open the URL above in your browser (or run `nola config`) to add your first model.",
                "提示：当前尚未配置模型 — 请在浏览器打开上方地址（或运行 `nola config`）完成首个模型配置。",
                "提示：目前尚未設定模型 — 請在瀏覽器開啟上方網址（或執行 `nola config`）完成首個模型設定。",
                "ヒント：モデルが未設定です — 上記 URL をブラウザで開くか `nola config` を実行して最初のモデルを設定してください。",
                "팁: 아직 설정된 모델이 없습니다 — 브라우저에서 위 주소를 열거나 `nola config`를 실행해 첫 모델을 설정하세요.",
                "Tipp: Noch kein Modell konfiguriert — öffne die URL oben im Browser (oder führe `nola config` aus).",
                "Consejo: Aún no hay modelos configurados — abre la URL anterior en tu navegador (o ejecuta `nola config`).",
                "Astuce : Aucun modèle configuré — ouvrez l’URL ci-dessus dans votre navigateur (ou lancez `nola config`).",
                "Совет: Модель ещё не настроена — откройте адрес выше в браузере (или запустите `nola config`).", "Dica: nenhum modelo está configurado ainda — abra a URL acima no navegador (ou execute `nola config`) para adicionar seu primeiro modelo.", "تلميح: لم يتم إعداد أي نموذج بعد — افتح عنوان URL أعلاه في متصفحك (أو شغّل `nola config`) لإضافة نموذجك الأول.", "Suggerimento: nessun modello è ancora configurato — apri l'URL sopra nel browser (o esegui `nola config`) per aggiungere il tuo primo modello.", "टिप: अभी कोई मॉडल कॉन्फ़िगर नहीं है — अपना पहला मॉडल जोड़ने के लिए ऊपर दिया गया URL अपने ब्राउज़र में खोलें (या `nola config` चलाएं)।", "Tips: Belum ada model yang dikonfigurasi — buka URL di atas di browser Anda (atau jalankan `nola config`) untuk menambahkan model pertama Anda.",
            ]);
            println!("{tip}");
        }
    }
    let _ = std::io::stdout().flush();

    if relay_enable_flag || relay_urls_override.is_some() || std::env::var("NOLA_RELAY_ENABLED").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
        let mut rcfg = crate::relay::load_relay_config(&store);
        if relay_enable_flag || std::env::var("NOLA_RELAY_ENABLED").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
            rcfg.enabled = true;
        }
        if let Some(urls) = relay_urls_override {
            rcfg.relays = urls;
        }
        let _ = crate::relay::save_relay_config(&store, &rcfg);
    }
    let relay_bridge = crate::relay::desktop_bridge::DesktopRelayBridge::new(
        crate::relay::desktop_bridge::DesktopRelayHostContext {
            store: store.clone(),
            host_id: host_id.clone(),
            web_port: bound_port,
            access_token: access_token.clone(),
            tailcat_helper: tailcat.helper_path.clone(),
            tailcat_helper_sha256: tailcat.helper_sha256.clone(),
        },
    );
    let _ = relay_bridge.reconcile();

    let state = Arc::new(WebServerState {
        worker_tls: worker_tls::Listener::new(server.server_addr().to_ip().ok_or("No web address")?, lan_host.clone(), shutdown_flag.clone(), &store),
        store,
        suite,
        ui_dir,
        static_dir,
        loopback,
        env_token_override,
        host_id,
        access_token,
        sessions,
        handoffs,
        nonces,
        conversation_runtime,
        native_browser,
        browser_manager,
        tool_plans: ToolPlans::default(),
        mcp_manager,
        pty_manager,
        shell_pipeline,
        subagent_manager,
        tailcat,
        tailcat_leases: Arc::clone(&tailcat_leases),
        relay_bridge: Arc::clone(&relay_bridge),
        messaging_worker: Arc::clone(&messaging_worker),
        lan_host,
    });
    queue_runner::take_over(&state);
    let request_limiter = RequestLimiter::default_limits();

    for req in server.incoming_requests() {
        if shutdown_flag.load(Ordering::SeqCst) { break; }
        let pool = classify_request_pool(req.method(), req.url(), header_value(&req, "accept"));
        let Some(slot) = request_limiter.try_acquire(pool) else {
            let _ = respond_json(
                req,
                503,
                &json!({
                    "ok": false,
                    "code": "server_busy",
                    "error": "server_busy",
                    "message": "Server is currently handling too many concurrent requests"
                }),
            );
            continue;
        };
        let st = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("nola-http-worker".into())
            .spawn(move || {
                let _slot_guard = slot;
                handle_http_request(req, st);
            });
    }

    drop(lan_advertiser);
    if let Some(stop) = scheduler_stop { stop.store(true, Ordering::Relaxed); }
    crate::orchestrator::ExternalAgentOrchestrator::global().close(&state.store);
    goal_worker_stop.store(true, Ordering::Relaxed);
    if let Ok(mut guard) = messaging_worker.lock() { if let Some(stop) = guard.take() { stop.store(true, Ordering::Relaxed); } }
    let mut cancel_convs: std::collections::BTreeSet<String> = state.conversation_runtime.active_conversation_ids().into_iter().collect();
    for pending in state.conversation_runtime.interactions().all_pending() { cancel_convs.insert(pending.conversation_id().to_string()); }
    for conv_id in cancel_convs {
        state.conversation_runtime.request_cancel(&conv_id);
        state.conversation_runtime.interactions().cancel_conversation(&conv_id, true);
    }
    state.pty_manager.close_all();
    relay_bridge.stop_current_generation();
    tailcat_leases.shutdown_all();
    Ok(0)
}

fn handle_http_request(mut req: Request, state: Arc<WebServerState>) {
    let store = state.store.clone();
    let suite = Arc::clone(&state.suite);
    let ui_dir = &state.ui_dir;
    let static_dir = &state.static_dir;
    let loopback = state.loopback;
    let env_token_override = state.env_token_override;
    let host_id = &state.host_id;
    let access_token = &state.access_token;
    let sessions = &state.sessions;
    let handoffs = &state.handoffs;
    let nonces = &state.nonces;
    let conversation_runtime = &state.conversation_runtime;
    let pending_interactions = conversation_runtime.interactions();
    let native_browser = &state.native_browser;
    let browser_manager = &state.browser_manager;
    let mcp_manager = &state.mcp_manager;
    let pty_manager = &state.pty_manager;
    let shell_pipeline = &state.shell_pipeline;
    let subagent_manager = &state.subagent_manager;
    let tailcat = &state.tailcat;
    let tailcat_leases = &state.tailcat_leases;
    let messaging_worker = &state.messaging_worker;

    let full_url = req.url().to_string();
    let (raw_path, query) = full_url.split_once('?').unwrap_or((full_url.as_str(), ""));
    let normalized_path = if let Some(rest) = raw_path.strip_prefix("/api/mobile/") {
        format!("/api/{rest}")
    } else if raw_path == "/api/mobile" {
        "/api".to_string()
    } else { raw_path.to_string() };
    let path = normalized_path.as_str();
    let method = req.method().clone();
    let method_str = method_as_str(&method);

    let is_gateway_route = path.starts_with("/gateway/v1/");
    let is_worker_route = path.starts_with("/api/workers/");
    let is_verify_control_route = path.starts_with("/api/verify/");
    let has_worker_bearer = workers::extract_worker_bearer(&req).is_some();
    let has_native_browser_token = header_value(&req, "x-nola-native-browser-token").is_some();
    let is_native_browser_host_route = matches!(path, "/api/native-browser/host/poll" | "/api/native-browser/host/result")
        || (has_native_browser_token && matches!(path, "/api/native-browser/status" | "/api/native-browser/command"));
    let is_inbound_webhook_route = is_inbound_webhook_path(path);

    if has_worker_bearer && !is_worker_route {
        let _ = respond_json(
            req,
            403,
            &json!({"ok": false, "error": "worker_token_scope_denied"}),
        );
        return;
    }

    if is_native_browser_host_route {
        if !validate_native_browser_token_with_store(&req, Some(&store)) {
            let _ = respond_json(
                req,
                401,
                &json!({"error": "unauthorized_native_browser_host"}),
            );
            return;
        }
    } else if !is_gateway_route && !is_inbound_webhook_route && !is_worker_route {
        if let Err(reason) = validate_same_origin(&req) {
            let _ = respond_json(
                req,
                403,
                &json!({"error": "csrf_blocked", "message": reason}),
            );
            return;
        }
    }

    let is_public_api = matches!(
        path,
        "/api/health" | "/api/web/session" | "/api/web/login" | "/api/login"
    ) || is_native_browser_host_route || is_inbound_webhook_route;

    // Pre-check auth headers before buffering up to 64 MiB HTTP bodies so unauthenticated peers
    // cannot force large memory allocations before being rejected with 401.
    let has_explicit_auth_header = header_value(&req, "x-nola-mobile-auth").is_some()
        || header_value(&req, "authorization").is_some();
    let is_loopback_host_header = header_value(&req, "host").is_some_and(chatgpt_plan::is_loopback_host);
    let pre_local_trust = !tailcat.ingress
        && header_value(&req, "x-nola-relay-ingress") != Some("1")
        && is_loopback_host_header
        && compute_local_trust(loopback, env_token_override, raw_path, has_explicit_auth_header);
    let has_cookie_header = header_value(&req, "cookie").is_some_and(|c| !c.trim().is_empty());
    if !pre_local_trust
        && path.starts_with("/api/")
        && !is_public_api
        && !is_worker_route
        && !has_explicit_auth_header
        && !has_cookie_header
    {
        let _ = respond_json(req, 401, &json!({"error": "unauthorized"}));
        return;
    }

    let raw_body = match read_raw_body(&mut req) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = respond_json(req, 413, &json!({"error": err}));
            return;
        }
    };

    if is_worker_route {
        workers::handle_worker_route(req, &store, &method, path, &raw_body,None);
        return;
    }

    let (req_authenticated, replayed_mobile_nonce) = authenticate_request(
        &req,
        method_str,
        &full_url,
        &raw_body,
        access_token,
        sessions,
        nonces,
    );
    if replayed_mobile_nonce {
        let _ = respond_json(req, 409, &json!({"error": "replayed_nonce"}));
        return;
    }

    // SEC-2: Implicit loopback trust applies ONLY to direct local Web UI requests on loopback
    // when NOLA_WEB_ACCESS_TOKEN is not set. Never bypass auth on `/api/mobile/*` or when
    // explicit auth credentials (`Authorization` / `X-Nola-Mobile-Auth`) were presented.
    let has_explicit_auth = header_value(&req, "x-nola-mobile-auth").is_some() || header_value(&req, "authorization").is_some();
    let is_relay_ingress = req.remote_addr().is_some_and(|a| a.ip().is_loopback())
        && req_authenticated
        && header_value(&req, "x-nola-relay-ingress") == Some("1");
    let is_loopback_host_header = header_value(&req, "host").is_some_and(chatgpt_plan::is_loopback_host);
    let local_trust = !tailcat.ingress
        && !is_relay_ingress
        && is_loopback_host_header
        && compute_local_trust(loopback, env_token_override, raw_path, has_explicit_auth);
    let plan_local_trust = local_trust;
    if !local_trust && path.starts_with("/api/") && !is_public_api && !req_authenticated {
        let _ = respond_json(req, 401, &json!({"error": "unauthorized"}));
        return;
    }

    // SEC-1: Check `x-nola-nonce` independently AFTER authentication succeeds and in its own
    // bounded bucket so unauthenticated flooding cannot evict mobile HMAC nonces.
    if req_authenticated || local_trust {
        if let Some(nonce) = header_value(&req, "x-nola-nonce").map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
        {
            if !nonces.lock().unwrap().record_header_if_fresh(format!("hdr:{nonce}"))
            {
                let _ = respond_json(req, 409, &json!({"error": "replayed_nonce"}));
                return;
            }
        }
    }

    let use_mobile_crypto = wants_mobile_crypto(&req);
    let crypto_tok = use_mobile_crypto.then_some(access_token.as_str());
    let body = if use_mobile_crypto && !raw_body.is_empty() {
        match maybe_decrypt_mobile_body(&raw_body, access_token) {
            Ok(v) => v,
            Err(e) => {
                let _ = respond_json(
                    req,
                    401,
                    &json!({"error": "invalid_mobile_crypto", "message": e}),
                );
                return;
            }
        }
    } else { parse_json_or_empty(&raw_body) };

    // --- Model Gateway Reverse Proxy (/gateway/v1/*) ---
    if is_gateway_route {
        handle_gateway_route(req, &store, &suite, &method, path, query, &raw_body);
        return;
    }

    // --- RFC-001 Heterogeneous Verification Control Plane (/api/verify/*) ---
    if is_verify_control_route {
        workers::handle_verify_control_route(req, &state, &method, path, &body, crypto_tok);
        return;
    }

    struct ReadCacheInvalidator(Option<u64>);
    impl Drop for ReadCacheInvalidator {
        fn drop(&mut self) { if let Some(id) = self.0 { crate::web_api::invalidate_read_caches(id); } }
    }
    // Same-origin autosaves only need the commit acknowledgement. Full snapshots
    // remain the default, including for paired / encrypted clients and older Web builds.
    let minimal_draft_patch = method == Method::Patch && crypto_tok.is_none()
        && path.starts_with("/api/chat/conversations/") && path.ends_with("/runtime-state")
        && header_value(&req, "prefer").is_some_and(|v| v.eq_ignore_ascii_case("return=minimal"))
        && body.as_object().is_some_and(|fields| {
            fields.get("draft_text").is_some_and(Value::is_string)
                && fields.keys().all(|k| matches!(k.as_str(), "draft_text" | "draft_attachments" | "draft_experts"))
                && ["draft_attachments", "draft_experts"].iter().all(|k| fields.get(*k).is_none_or(Value::is_array))
        });
    let conversation_route = path.strip_prefix("/api/chat/conversations/")
        .map(|rest| rest.split_once('/').unwrap_or((rest, "")));
    let chunk = conversation_route.filter(|_| method == Method::Post)
        .and_then(|(_, suffix)| suffix.strip_prefix("resources/")?.strip_suffix("/chunk"))
        .filter(|id| !id.is_empty() && !id.contains('/'));
    let _read_cache_invalidator = ReadCacheInvalidator(
        (!minimal_draft_patch && chunk.is_none() && !matches!(method, Method::Get | Method::Head | Method::Options))
            .then(|| store.instance_id()),
    );

    let reply = |request, status, payload: &Value| { let _ = respond_api_json(request, status, payload, crypto_tok); };
    let reply_cached_json = |request: Request, bytes: &[u8]| {
        if crypto_tok.is_some() {
            let val: Value = serde_json::from_slice(bytes).unwrap_or_else(|_| json!({}));
            let _ = respond_api_json(request, 200, &val, crypto_tok);
        } else {
            let ct = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
            let _ = request.respond(Response::from_data(bytes).with_status_code(StatusCode(200)).with_header(ct));
        }
    };
    let reply_pair = |request, (status, payload): (u16, Value)| reply(request, status, &payload);
    let reply_res = |request, res: Result<Value, (u16, Value)>| match res {
        Ok(p) => reply(request, 200, &p),
        Err((s, p)) => reply(request, s, &p),
    };
    let core_command = |request, command: &'static str, args: Value| {
        reply_pair(request, dispatch_daemon_http(&store, &suite, command, &args));
    };
    let core_err_msg = |request, command: &'static str, args: Value| {
        match dispatch_daemon_err_msg(&store, &suite, command, &args) {
            Ok(payload) => reply_ok(request, &payload, crypto_tok),
            Err((status, code, message)) => reply_err_msg(request, status, code, message, crypto_tok),
        }
    };
    let save_source = |request, operation| {
        let locale = reader_locale(&request);
        reply_pair(request, save_data_source(&suite, &body, operation, locale));
    };
    let conv_path_id = |p: &str, suffix: &str| {
        let raw = conv_path_id(p, suffix);
        crate::runtime_state::resolve_canonical_session_id(&store, &raw)
    };
    let turn_caller = |request: &Request| chat_sse::TurnCaller {
        crypto_tok: crypto_tok.map(ToString::to_string),
        // Native clients sign both the canonical and the /mobile alias routes, and
        // relay-bridged mobile clients arrive via authenticated loopback relay ingress.
        // A detached observer must not cancel a paired, Host-owned generation.
        paired_mobile: req_authenticated && (header_value(request, "x-nola-mobile-auth").is_some() || is_relay_ingress),
        local_trust: plan_local_trust,
        via_handoff: false,
        locale: reader_locale(request),
    };
    // With `host_send` the client leaves the message to the host. Otherwise it sends it by itself.
    let queue_command = |request: Request, kind: &str, id: &str, args: Value| {
        let host = (body["host_send"] == true).then(|| {
            let caller = turn_caller(&request);
            let via_handoff = crate::continuity::holds_active_handoff(&store, id);
            nola_engine::runtime::HostSend {
                locale: caller.locale.code().into(), paired_mobile: caller.paired_mobile, local_trust: caller.local_trust,
                via_handoff,
                execution_backend: (!via_handoff)
                    .then(|| body.str_non_empty(&["execution_backend"]).map(ToString::to_string))
                    .flatten(),
            }
        });
        let left_to_host = host.is_some();
        match crate::runtime_state::queue::command(&store, kind, &args, host) {
            Ok(payload) => {
                if left_to_host { queue_runner::wake(&state, id); }
                reply_ok(request, &payload, crypto_tok);
            }
            Err((code, message)) => reply_err_msg(request, code_http_status(code), code, message, crypto_tok),
        }
    };

    // `follow` is what the client showed last. The answer comes as soon as the reply moved on from it.
    let follow_live = |conversation: &str| {
        let seen = parse_query_str(query, "follow").filter(|raw| !raw.is_empty());
        let wait_ms = parse_query_i64(query, "wait_ms").unwrap_or(0).max(0) as u64;
        crate::change_feed::follow(&conversation_runtime, conversation, seen.as_deref(), wait_ms)
    };

    // The holder token is transport metadata. Do not merge it into prompts,
    // canonical request digests, saved commands or projection payloads.
    let handoff_key = header_value(&req, "x-nola-handoff-key");
    let _handoff_scope = crate::continuity::request_scope(handoff_key);
    let accepts_sse = header_value(&req, "accept").is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    if handoff_key.is_some()
        && (body.str_non_empty(&["expected_host_id"]).is_some_and(|v| v != host_id)
            || parse_query_str(query, "expected_host_id").is_some_and(|v| v != *host_id)) {
        return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
    }
    if matches!(path, "/api/chat/agent/v2/goal" | "/api/chat/agent/v2/device-tool")
        && matches!(method, Method::Post | Method::Put) {
        let id = if path.ends_with("/goal") {
            body.str_or(&["conversation_id", "conversationId"], "default")
        } else {
            body.str_or(&["conversation_id", "conversationId", "session_id"], "default")
        };
        if let Err((code, msg)) = crate::continuity::authorize(&store, id) {
            return reply_err_msg(req, code_http_status(code), code, msg, crypto_tok);
        }
    }
    if let Some((encoded, suffix)) = conversation_route {
        let id = percent_decode_path(encoded);
        if id.trim().is_empty() { return reply_err(req, 404, "not_found", crypto_tok); }
        let reference = matches!(suffix, "handoff" | "transcript" | "side-question" | "side-question/promote");
        let resource = suffix == "resources" || suffix.starts_with("resources/");
        if reference || resource || (method == Method::Get && matches!(suffix, "tasks" | "tasks/events")) {
            for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                if matches!(key.as_ref(), "expected_host_id" | "expected_source_store_epoch") {
                    if let Err(code) = crate::web_api::check_expected_source(&store, &json!({(key.as_ref()): value})) {
                        return reply_err(req, code_http_status(code), code, crypto_tok);
                    }
                }
            }
            // Encrypted downloads are read-only even during a handoff. The
            // shared daemon command validates the body on every chunk.
            if let Some(encoded_resource) = chunk {
                let resource = percent_decode_path(encoded_resource);
                if !body.is_object()
                    || body.get("conversation_id").is_some_and(|v| !v.as_str().is_some_and(|s| nola_types::same_session_id(s, &id)))
                    || body.get("resource_id").is_some_and(|v| v != &resource)
                {
                    return reply_err(req, 400, "invalid_argument", crypto_tok);
                }
                let mut args = body;
                args["conversation_id"] = json!(id);
                args["resource_id"] = json!(resource);
                args["locale"] = json!(reader_locale(&req).code());
                return core_command(req, "read_conversation_resource_chunk", args);
            }
            if let Err(code) = crate::web_api::check_expected_source(&store, &body) {
                return reply_err(req, code_http_status(code), code, crypto_tok);
            }
        }
        if reference {
            if encoded.is_empty() { return reply_err(req, 400, "invalid_argument", crypto_tok); }
            let reference = |request, kind, args: Value| {
                match dispatch_daemon_err_msg(&store, &suite, kind, &args) {
                    Ok(mut value) => {
                        value["source_host_id"] = json!(host_id);
                        reply_ok(request, &value, crypto_tok)
                    }
                    Err((_, code, msg)) => reply_err_msg(request, code_http_status(code), code, msg, crypto_tok),
                }
            };
            return match (&method, suffix) {
                (Method::Get, "handoff") => reference(req, "conversation_handoff_status", json!({"conversation_id":id})),
                (Method::Post, "handoff") => reference(req, "conversation_handoff", json!({"conversation_id":id,"action":body["action"]})),
                (Method::Post, "side-question") => reference(req, "conversation_side_question",
                    json!({"conversation_id":id,"question":body["question"],"locale":body["locale"]})),
                (Method::Post, "side-question/promote") => reference(req, "conversation_side_question_promote",
                    json!({"conversation_id":id,"question":body["question"],"answer":body["answer"],"locale":body["locale"]})),
                (Method::Get, "transcript") => {
                    let mut args = json!({"conversation_id":id,"locale":parse_query_str(query, "locale")});
                    for key in ["offset","limit","revision"] {
                        if let Some(field) = parse_query_str(query, key) {
                            let Ok(number) = field.parse::<u64>() else { return reply_err(req, 400, "invalid_argument", crypto_tok) };
                            args[key] = json!(number);
                        }
                    }
                    reference(req, "conversation_transcript", args)
                }
                _ => reply_err(req, 405, "method_not_allowed", crypto_tok)
            };
        }
        let read_post = method == Method::Post && match suffix {
            "messages" => is_messages_read_post_with_accept(&body, accepts_sse) && !is_task_guidance_post(&body, accepts_sse)
                && !is_assistant_journal_operation(&body),
            "events" | "tasks" | "ui-surface-preview" | "ui-surface-revision" | "ui-surface-changes" => true,
            "configuration" => body.str_any(&["operation"]) == Some("read") && has_expected_host_id(&body),
            "" => is_read_only_post(&body) && body.get("identity").is_none(),
            _ => false
        };
        if (!matches!(method, Method::Get | Method::Head | Method::Options) && !read_post) || suffix == "export" {
            if let Err((code, msg)) = crate::continuity::authorize(&store, &id) {
                return reply_err_msg(req, code_http_status(code), code, msg, crypto_tok);
            }
        }
    }

    match (method.clone(), path) {
        // --- Health, Session, Auth & Software Update ---
        (Method::Get, "/api/health") => reply(req, 200, &json!({
            "ok": true, "version": env!("CARGO_PKG_VERSION"), "service": "nola-v2", "mode": "web",
            "host": { "id": host_id, "permissionProtocolVersion": 1 }
        })),
        (Method::Get, "/api/lan/hosts") => {
            let hosts = crate::lan_discovery::merge_discovered_hosts(
                crate::lan_discovery::discover_lan_hosts(350),
                state.lan_host.as_ref().and_then(|host| host.to_discovered_host()),
            );
            reply(req, 200, &json!({"ok": true, "hosts": hosts}));
        }
        (Method::Get, "/api/me") => reply(req, 200, &json!({
            "authenticated": local_trust || req_authenticated, "hostId": host_id, "version": env!("CARGO_PKG_VERSION"),
            "workspaceRoot": suite.workspace_root.display().to_string()
        })),
        (Method::Get, "/api/web/session") => {
            let session_auth = is_valid_session_cookie(&req, sessions);
            let bearer_auth = !session_auth && req_authenticated;
            let desktop_platform = std::env::var("NOLA_DESKTOP_PLATFORM").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            reply(req, 200, &json!({
                "authenticated": session_auth || local_trust || bearer_auth,
                "sessionAuthenticated": session_auth, "bearerAuthenticated": bearer_auth,
                "localTrust": local_trust, "tailcatAvailable": tailcat.is_available(),
                "transportIngress": if is_relay_ingress { "relay" } else if tailcat.ingress { "tailcat" } else { "direct" },
                "desktopPlatform": desktop_platform, "hostId": host_id, "version": env!("CARGO_PKG_VERSION")
            }));
        }
        (Method::Get, "/api/relay/status") => {
            let live = state.relay_bridge.live_health_json();
            match crate::relay::cmd_relay_status(&store, Some(live)) {
                Ok(mut val) => {
                    val["traffic"] = state.relay_bridge.live_traffic_json();
                    val["tailcat_available"] = json!(tailcat.is_available() || crate::relay::default_tailcat_helper_path().is_some());
                    val["via_relay"] = json!(is_relay_ingress);
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
            }
        }
        // Local browser / local desktop app only. Never allow a paired phone, remote
        // LAN/Tailcat client, or relay peer to mutate host relay identity or pairings.
        (Method::Post, "/api/relay/account-link") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                let mode = body.get("mode").and_then(Value::as_str);
                let return_url = body.get("return_url").and_then(Value::as_str);
                match crate::relay::account_link_proof(&store, mode, return_url) {
                    Ok(value) => reply_ok(req, &value, crypto_tok),
                    Err(_) => reply_err(req, 500, "internal_error", crypto_tok),
                }
            }
        }
        (Method::Post, "/api/relay/account-link/complete") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                let nonce = body.get("nonce").and_then(Value::as_str);
                let label = body.get("account_label").and_then(Value::as_str);
                match crate::relay::confirm_account_link(&store, nonce, label) {
                    Ok(_) => {
                        let live = state.relay_bridge.live_health_json();
                        match crate::relay::cmd_relay_status(&store, Some(live)) {
                            Ok(mut val) => {
                                val["traffic"] = state.relay_bridge.live_traffic_json();
                                val["tailcat_available"] = json!(tailcat.is_available() || crate::relay::default_tailcat_helper_path().is_some());
                                val["via_relay"] = json!(is_relay_ingress);
                                reply_ok(req, &val, crypto_tok);
                            }
                            Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                        }
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, "/api/relay/account-link/clear") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                match crate::relay::clear_account_link(&store) {
                    Ok(()) => {
                        let live = state.relay_bridge.live_health_json();
                        match crate::relay::cmd_relay_status(&store, Some(live)) {
                            Ok(mut val) => {
                                val["traffic"] = state.relay_bridge.live_traffic_json();
                                val["tailcat_available"] = json!(tailcat.is_available() || crate::relay::default_tailcat_helper_path().is_some());
                                val["via_relay"] = json!(is_relay_ingress);
                                reply_ok(req, &val, crypto_tok);
                            }
                            Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                        }
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, "/api/relay/config") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                match crate::relay::cmd_relay_configure(&store, &body) {
                    Ok(mut val) => {
                        let _ = state.relay_bridge.reconcile();
                        val["relay_health"] = json!(state.relay_bridge.live_health_json());
                        val["traffic"] = state.relay_bridge.live_traffic_json();
                        reply_ok(req, &val, crypto_tok);
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, "/api/relay/pairings") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                match crate::relay::cmd_relay_pair_create(&store, &body) {
                    Ok(val) => {
                        let _ = state.relay_bridge.reconcile();
                        reply_ok(req, &val, crypto_tok);
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/relay/pairings/") && p.ends_with("/revoke") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                let device_id = strip_id(p, "/api/relay/pairings/", "/revoke");
                match crate::relay::cmd_relay_pair_revoke(&store, &json!({ "device_id": device_id })) {
                    Ok(val) => {
                        state.relay_bridge.invalidate_device(Some(&device_id));
                        reply_ok(req, &val, crypto_tok);
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, "/api/relay/rotate") => {
            if is_relay_ingress || tailcat.ingress || !is_loopback_host_header
                || !req.remote_addr().is_some_and(|addr| addr.ip().is_loopback())
            {
                reply_err(req, 403, "relay_admin_local_only", crypto_tok);
            } else {
                match crate::relay::cmd_relay_pair_revoke(&store, &json!({ "rotate_identity": true })) {
                    Ok(val) => {
                        state.relay_bridge.invalidate_device(None);
                        let _ = state.relay_bridge.reconcile();
                        reply_ok(req, &val, crypto_tok);
                    }
                    Err((code, msg)) => reply_relay_error(req, code, msg, crypto_tok),
                }
            }
        }
        (Method::Post, "/api/transport/tailcat") => {
            let owner_tok = extract_bearer_token(&req).map(ToString::to_string).or_else(|| extract_cookie_value(&req, "nola_session"))
                .unwrap_or_else(|| access_token.clone());
            let owner = sha256_hex(owner_tok.as_bytes());
            let result = match body.str_any(&["operation", "action"]).map(str::trim) {
                Some("connect" | "grant") => {
                    if body.str_any(&["expectedHostId", "expected_host_id"]).is_some_and(|exp| exp != host_id.as_str()) {
                        Err(TailcatLeaseError::new(409, "transport_host_identity_mismatch"))
                    } else if let Some(public) = body.str_any(&["clientPublicKey", "client_public_key"]) {
                        tailcat_leases.create_lease(tailcat, host_id, owner, public)
                    } else { Err(TailcatLeaseError::new(400, "client_public_key_required")) }
                }
                Some(op @ ("renew" | "close")) => body.str_any(&["leaseId", "lease_id"])
                    .ok_or_else(|| TailcatLeaseError::new(400, "transport_lease_required"))
                    .and_then(|id| if op == "renew" { tailcat_leases.renew_lease(&owner, id) } else { tailcat_leases.close_lease(&owner, id) }),
                _ => Err(TailcatLeaseError::new(400, "unknown_transport_operation")),
            };
            match result {
                Ok(value) => reply_ok(req, &value, crypto_tok),
                Err(err) => {
                    let mut payload = json!({"error": err.code, "code": err.code});
                    if let Some(detail) = err.detail { payload["detail"] = json!(detail); }
                    reply(req, err.status, &payload);
                }
            }
        }
        (Method::Post, "/api/web/login" | "/api/login") => {
            let authorized = match body.str_non_empty(&["token", "access_token", "accessToken", "password"]) {
                Some(tok) => ct_eq(tok, access_token),
                None => local_trust,
            };
            if !authorized {
                reply(req, 401, &json!({"authenticated": false, "sessionAuthenticated": false, "error": "invalid_token"}));
            } else {
                let session_tok = issue_browser_session(sessions);
                let set_cookie = hdr(b"Set-Cookie", format!("nola_session={session_tok}; HttpOnly; SameSite=Strict; Path=/").as_bytes());
                let payload = json!({
                    "authenticated": true, "sessionAuthenticated": true, "hostId": host_id,
                    "token": session_tok, "token_type": "Bearer", "expires_in": SESSION_TTL_MS / 1000
                });
                let _ = respond_api_json_with_headers(req, 200, &payload, vec![set_cookie], crypto_tok);
            }
        }
        (Method::Post, "/api/web/logout") => {
            {
                let mut map = sessions.lock().unwrap();
                if let Some(tok) = extract_cookie_value(&req, "nola_session") { map.remove(&tok); }
                if let Some(bearer) = extract_bearer_token(&req) { map.remove(bearer); }
            }
            let clear_cookie = hdr(b"Set-Cookie", b"nola_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
            let _ = respond_api_json_with_headers(req, 200, &json!({"authenticated": false, "sessionAuthenticated": false}), vec![clear_cookie], crypto_tok);
        }
        (Method::Get, "/api/software-update") => match crate::updater_control::get_cached_update_snapshot(&store) {
            Ok(report) => reply(req, 200, &report),
            Err(error) => reply(req, 500, &json!({"error": error})),
        },
        (Method::Post, "/api/software-update/check") => match crate::updater_control::check_and_cache_web_update(&store) {
            Ok(snapshot) => reply_ok(req, &snapshot, crypto_tok),
            Err((status, error)) => reply(req, status, &json!({"error": error})),
        },
        (Method::Get, "/api/software-update/package") => {
            let Some(release_id) = parse_query_str(query, "release_id").filter(|id| !id.trim().is_empty()) else {
                return reply_err(req, 400, "missing_release_id", crypto_tok);
            };
            let stage_dir = default_home_dir().join(".nola/updates").join(new_id());
            let _ = fs::create_dir_all(&stage_dir);
            let res = crate::updater_control::download_web_release_package(&release_id, &stage_dir);
            match res {
                Ok((file_path, disp_name)) => match fs::File::open(&file_path) {
                    Ok(file) => {
                        let resp = Response::from_file(file).with_status_code(StatusCode(200))
                            .with_header(hdr(b"Content-Type", b"application/octet-stream"))
                            .with_header(disposition_header(&disp_name, false));
                        let _ = req.respond(resp);
                        let _ = fs::remove_dir_all(&stage_dir);
                    }
                    Err(e) => {
                        let _ = fs::remove_dir_all(&stage_dir);
                        reply(req, 500, &json!({"ok": false, "error": format!("failed opening downloaded package: {e}")}));
                    }
                },
                Err((status, payload)) => {
                    let _ = fs::remove_dir_all(&stage_dir);
                    reply(req, status, &payload);
                }
            }
        }

        // --- iOS / macOS REST Parity: Tool Plan, Web Handoff, Attachments Parse ---
        (Method::Post, "/api/agent/tool-plan/prepare" | "/api/agent/tool-plan/read") => {
            if has_expected_host_id(&body) && body["expected_host_id"] != host_id.as_str() {
                return reply(req, 409, &json!({"error": "transport_host_identity_mismatch"}));
            }
            let plan = state.tool_plans.resolve(&suite, host_id, &body, path.ends_with("/read"));
            reply_ok(req, &wrap_paired_result(&store, host_id, &body, plan), crypto_tok);
        }
        (Method::Post, "/api/web-handoff") => {
            let (code, safe_path) = mint_web_handoff(handoffs, body.str_or(&["target"], "/settings"), Instant::now());
            reply(req, 200, &json!({
                "ok": true, "path": format!("/auth/mobile-handoff/{code}"), "code": code,
                "target": safe_path, "expiresIn": HANDOFF_TTL_SECS, "hostId": host_id
            }));
        }
        (Method::Get, p) if p.starts_with("/auth/mobile-handoff/") => {
            let no_store = hdr(b"Cache-Control", b"no-store");
            let mut resp = Response::empty(StatusCode(302)).with_header(no_store);
            if let Some(target) = consume_web_handoff(handoffs, p.trim_start_matches("/auth/mobile-handoff/"), Instant::now()) {
                let session_tok = issue_browser_session(sessions);
                let loc = Header::from_bytes(&b"Location"[..], safe_handoff_target(&target).as_bytes())
                    .unwrap_or_else(|_| hdr(b"Location", b"/settings"));
                resp = resp.with_header(loc).with_header(hdr(b"Set-Cookie", format!("nola_session={session_tok}; HttpOnly; SameSite=Strict; Path=/").as_bytes()));
            } else {
                resp = resp.with_header(hdr(b"Location", b"/login?error=expired_handoff"));
            }
            let _ = req.respond(resp);
        }
        (Method::Post, "/api/attachments/parse") => {
            let filename = body.str_or(&["filename", "name"], "attachment");
            let mime_type = body.str_or(&["mime_type", "mimeType"], "application/octet-stream");
            match base64_decode(body.str_or(&["data_base64", "dataBase64", "base64"], "")) {
                Ok(bytes) => reply_ok(req, &parse_attachment_payload(filename, mime_type, &bytes, body["operation"].as_str()), crypto_tok),
                Err(e) => reply_err_msg(req, 400, "invalid_base64", e, crypto_tok),
            }
        }

        // --- Dashboard, Home, Today, Activity, Results ---
        (Method::Get, "/api/changes") => {
            let cursor = parse_query_str(query, "cursor").map(|raw| percent_decode_path(&raw));
            let wait_ms = parse_query_i64(query, "wait_ms").unwrap_or(0).clamp(0, crate::change_feed::MAX_HTTP_WAIT_MS as i64) as u64;
            match crate::change_feed::wait(&store, &suite, &conversation_runtime, cursor.as_deref(), wait_ms, reader_locale(&req)) {
                Ok(answer) => reply(req, 200, &json!(answer)),
                Err(error) => reply(req, 500, &json!({"error": "change_feed_unavailable", "message": error.to_string()})),
            }
        }
        (Method::Get, "/api/home") => reply(req, 200, &build_dashboard_snapshot(&suite)),
        (Method::Get, "/api/workspace/today") => {
            let offset = parse_query_i64(query, "offset").unwrap_or(0).max(0) as usize;
            let sessions_list = store.list_root_sessions(50).unwrap_or_default();
            let active_ids: HashSet<String> = conversation_runtime.active_conversation_ids().into_iter().collect();
            let waiting = pending_interactions.waiting_conversation_ids();
            let to_fact = |s: &Session| {
                let needs_resp = waiting.contains(&s.id);
                let active_run = active_ids.contains(&s.id).then(|| json!({
                    "run_id": format!("run-{}", s.id), "assistant_message_id": format!("msg-active-{}", s.id),
                    "conversation_id": s.id, "status": if needs_resp { "waiting_for_input" } else { "running" }
                })).unwrap_or(Value::Null);
                json!({"conversation_id": s.id, "title": s.title, "updated_at_ms": s.updated_at_ms, "needs_response": needs_resp, "active_run": active_run})
            };
            let page_sessions: Vec<Value> = sessions_list.iter().skip(offset).take(20).map(to_fact).collect();
            let recent_sessions: Vec<Value> = sessions_list.iter().take(5).map(to_fact).collect();
            let has_more = sessions_list.len() > offset + page_sessions.len();
            reply(req, 200, &json!({
                "source_host_id": host_id, "snapshot": { "conversations": page_sessions, "recent_conversations": recent_sessions,
                "queued_instances": [], "needs_attention": !waiting.is_empty(),
                "unrepresented_expert_contexts": [], "has_more_conversations": has_more,
                "next_conversation_offset": if has_more { json!(offset + page_sessions.len()) } else { Value::Null },
                "has_more_queued_instances": false }
            }));
        }
        (Method::Post, "/api/activity") => core_command(req, "list_activity", body),
        (Method::Post, "/api/activity/detail") => core_command(req, "load_activity_detail", body),
        (Method::Get, "/api/results") => reply(req, 200, &json!({"results": suite.list_records::<Value>("automation_result").unwrap_or_default()})),
        (Method::Get, p) if p.strip_prefix("/api/results/").is_some_and(|r| !r.contains('/')) => {
            let id = percent_decode_path(p.trim_start_matches("/api/results/"));
            match suite.get_record::<Value>("automation_result", &id) {
                Ok(Some(rec)) => reply_ok(req, &rec, crypto_tok),
                _ => reply(req, 404, &json!({"error": "result_not_found"})),
            }
        }
        (Method::Get | Method::Post, "/api/documents/search") => {
            let (q, limit, source_ids) = if method == Method::Get {
                let q = parse_query_str(query, "q").or_else(|| parse_query_str(query, "query")).unwrap_or_default();
                let limit = parse_query_i64(query, "limit").unwrap_or(20).clamp(1, 100) as usize;
                let sids = parse_query_str(query, "sourceId").or_else(|| parse_query_str(query, "source_id"))
                .map(|s| s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(ToString::to_string).collect::<Vec<_>>())
                .filter(|v| !v.is_empty()); (q, limit, sids) } else { let q = body.str_or(&["query", "q"], "").to_string();
                let limit = body.u64_any(&["limit"]).unwrap_or(20).clamp(1, 100) as usize; let sids = body.arr_any(&["sourceIds", "source_ids"])
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect::<Vec<_>>())
                .filter(|v| !v.is_empty()).or_else(|| body.str_non_empty(&["sourceId", "source_id"]).map(|s| vec![s.to_string()]));
                (q, limit, sids)
            };
            reply_ok(req, &execute_documents_search(&store, &suite.workspace_root, &q, source_ids.as_deref(), limit), crypto_tok);
        }
        (Method::Get | Method::Post, p) if matches!(p, "/api/workspace/worktrees" | "/api/workspace/diff"
            | "/api/workspace/checkpoints" | "/api/workspace/checkpoints/restore" | "/api/workspace/undo" | "/api/workspace/redo")
            || p.starts_with("/api/chat/conversations/") && (p.ends_with("/workspace-review") || p.contains("/workspace/")) => {
            let (owner, resource) = if let Some(path) = p.strip_prefix("/api/chat/conversations/") {
                let (id, resource) = match path.strip_suffix("/workspace-review") {
                    Some(id) => (id, "diff"),
                    None => match path.rsplit_once("/workspace/") {
                        Some(v) => v,
                        None => return reply_err(req, 404, "not_found", crypto_tok),
                    },
                };
                (Some(percent_decode_path(id)), resource)
            } else {
                (None, p.trim_start_matches("/api/workspace/"))
            };
            let (id, root) = if let Some(owner) = owner {
                let session = match crate::runtime_state::get_session_case_insensitive(&store, &owner) {
                    Ok(Some(session)) => session,
                    Ok(None) => return reply_err(req, 404, "conversation_not_found", crypto_tok),
                    Err(error) => return reply_err_msg(req, 500, "storage_error", error.to_string(), crypto_tok),
                };
                let root = match crate::turn_context::checked_workspace(std::path::Path::new(&session.workspace_root)) {
                    Ok(path) => path,
                    Err((code, message)) => return reply_err_msg(req, 404, code, message, crypto_tok),
                };
                (session.id, root)
            } else {
                ("workspace".to_owned(), suite.workspace_root.clone())
            };
            if method == Method::Post && body.str_any(&["workspace_root", "workspaceRoot"])
                .is_some_and(|expected| std::path::Path::new(expected) != root) {
                return reply_err(req, 409, "workspace_head_changed", crypto_tok);
            }
            match (&method, resource) {
                (Method::Get | Method::Post, "worktrees") => {
                    reply_pair(req, handle_workspace_worktrees(&root, method == Method::Post, &body));
                }
                (Method::Get, "diff") => {
                    let locale = reader_locale(&req);
                    reply_ok(req, &build_workspace_review(host_id, &id, &root, locale), crypto_tok);
                }
                (Method::Get, "checkpoints") => match crate::web_api::list_workspace_checkpoints(&suite, &root) {
                    Ok(items) => reply(req, 200, &json!({"checkpoints": items})),
                    Err(error) => reply_err_msg(req, 500, "storage_error", error, crypto_tok),
                },
                (Method::Post, "checkpoints/restore") => {
                    let checkpoint_id = body.str_any(&["checkpoint_id", "checkpointId", "id"]).unwrap_or("");
                    match crate::web_api::restore_workspace_checkpoint(&root, checkpoint_id) {
                        Ok(result) => reply(req, 200, &result),
                        Err((status, error)) => reply(req, status, &json!({"ok": false, "error": error})),
                    }
                }
                (Method::Post, "undo" | "redo") => match crate::web_api::change_workspace(&root, resource == "redo") {
                    Ok(stdout) => reply(req, 200, &json!({"ok": true, "stdout": stdout})),
                    Err((status, error)) => reply(req, status, &json!({"ok": false, "error": error})),
                },
                _ => reply_err(req, 404, "not_found", crypto_tok),
            }
        }
        (Method::Post, "/api/harness-plugins") => {
            let action = body.str_or(&["action"], "library").trim();
            match action {
                "update" => {
                    let id = body.str_or(&["id"], "");
                    let previous = effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default();
                    match nola_modules::local_models_plugins::update_plugin_package(&store, &suite.workspace_root, id) {
                        Ok(rec) => {
                            let prefix = format!("plugin:{id}:");
                            for server in previous { if server.id.starts_with(&prefix) { mcp_manager.evict(&server.id); } }
                            crate::web_api::invalidate_read_caches(store.instance_id());
                            reply_ok(req, &json!({"ok":true,"installed":rec}), crypto_tok)
                        }
                        Err(e) => reply(req, 400, &json!({"ok":false,"error":e})),
                    }
                }
                "install" => {
                    let source = body.str_any(&["source", "path", "name"]).map(str::trim).unwrap_or("");
                    if source.is_empty() {
                        return reply(req, 400, &json!({"ok": false, "error": "missing_plugin_source"}));
                    }
                    let runtime = body.str_or(&["runtime"], "auto");
                    let default_profile = match runtime {
                        "auto" | "" => "",
                        "pi" => "pi",
                        "dsh" => "web",
                        _ => "native",
                    };
                    let profile = body.str_or(&["profile"], default_profile);
                    match install_plugin_package(&store, &suite.workspace_root, runtime, profile, source) {
                        Ok(rec) => {
                            crate::web_api::invalidate_read_caches(store.instance_id());
                            let reconciled = reconcile_enabled_plugins(&store, &suite.workspace_root);
                            let mut catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                            if let Some(obj) = catalog.as_object_mut() {
                                obj.insert("ok".into(), json!(true));
                                obj.insert("installed".into(), serde_json::to_value(&rec).unwrap_or(Value::Null));
                                obj.insert("reconciled".into(), serde_json::to_value(&reconciled).unwrap_or(Value::Null));
                            }
                            reply_ok(req, &catalog, crypto_tok);
                        }
                        Err(e) => reply(req, 400, &json!({"ok": false, "error": e})),
                    }
                }
                "enable" | "disable" | "toggle" | "remove" => {
                    let catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                    let target = body.str_or(&["id", "source", "name"], "");
                    let matches: Vec<_> = catalog["profiles"].as_array().into_iter().flatten()
                        .filter(|p| body["runtime"].as_str().is_none_or(|rt| p["runtime"] == rt)
                            && body["profile"].as_str().is_none_or(|profile| p["profile"] == profile))
                        .flat_map(|p| p["packages"].as_array().into_iter().flatten())
                        .filter(|pkg| pkg["id"] == target || pkg["source"] == target).collect();
                    let [package] = matches.as_slice() else {
                        return reply(req, if matches.is_empty() { 404 } else { 409 }, &json!({"error": "plugin_scope_mismatch"}));
                    };
                    let id = package["id"].as_str().unwrap_or("");
                    let active_servers = effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default();
                    let mut now_disabled = action == "remove";
                    let outcome = if action == "remove" {
                        nola_modules::local_models_plugins::remove_plugin_package(&suite, id)
                    } else {
                        store.with_write_tx(|tx| {
                            let mut rec = match tx.get_module_record::<PluginRecord>("plugin", id)? {
                                Some(existing) => existing,
                                None => PluginRecord {
                                    id: id.to_string(), name: package["name"].as_str().unwrap_or(id).to_string(),
                                    version: package["version"].as_str().unwrap_or("0.1.0").to_string(), entry_path: String::new(),
                                    enabled: package["enabled"].as_bool().unwrap_or(true), capabilities: vec!["runtime:nola".into(), "profile:native".into()],
                                },
                            };
                            rec.enabled = match action {
                                "enable" => true,
                                "disable" => false,
                                _ => body["enabled"].as_bool().unwrap_or(!rec.enabled),
                            };
                            now_disabled = !rec.enabled;
                            nola_modules::local_models_plugins::bundle::set_enabled(tx, &rec)?;
                            Ok(true)
                        })
                    };
                    match outcome {
                        Ok(true) => (),
                        Ok(false) => return reply_err(req, 404, "plugin_not_registered", crypto_tok),
                        Err(error) => return reply(req, 500, &json!({"error": error.to_string()})),
                    }
                    crate::web_api::invalidate_read_caches(store.instance_id());
                    if now_disabled && !id.is_empty() {
                        let prefix = format!("plugin:{id}:");
                        for srv in active_servers { if srv.id.starts_with(&prefix) { mcp_manager.disconnect(&srv.id); } }
                    }
                    let reconciled = reconcile_enabled_plugins(&store, &suite.workspace_root);
                    let mut catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                    if let Some(obj) = catalog.as_object_mut() {
                        obj.insert("ok".into(), json!(true));
                        obj.insert("reconciled".into(), serde_json::to_value(&reconciled).unwrap_or(Value::Null));
                    }
                    reply_ok(req, &catalog, crypto_tok);
                }
                _ => reply_ok(req, &list_harness_plugins(Some(&store), &suite.workspace_root), crypto_tok),
            }
        }
        (Method::Get, "/api/plugins/pages") => { if let Some(req_id) = parse_query_str(query, "id") {
                match crate::daemon::dispatch_command(&store, &suite, "plugin_page_read", &json!({"id": req_id})) {
                    Ok(doc) => reply_ok(req, &doc, crypto_tok),
                    Err((code, err)) => reply(req, if code == "not_found" { 404 } else { 400 }, &json!({"error": "plugin_page_not_found", "message": err, "id": req_id})),
                }
            } else { core_command(req, "plugin_pages_list", json!({})); }
        }
        (Method::Get, "/api/plugins/skills") => { core_command(req, "plugin_skills_list", json!({})); }
        (Method::Get, "/api/plugins/configuration") => { core_command(req, "plugin_configuration_get", json!({"plugin_id":parse_query_str(query, "plugin_id")})); }
        (Method::Post, "/api/plugins/configuration") => {
            let pid = body.str_any(&["plugin_id", "id"]).map(str::trim).unwrap_or("").to_string();
            match dispatch_daemon_err_msg(&store, &suite, "plugin_configuration_save", &body) {
                Ok(v) => {
                    if !pid.is_empty() {
                        mcp_manager.evict_prefix(&format!("plugin:{pid}:"));
                    }
                    crate::web_api::invalidate_read_caches(store.instance_id());
                    reply_ok(req, &v, crypto_tok);
                }
                Err((status, code, msg)) => reply_err_msg(req, status, code, msg, crypto_tok),
            }
        }
        (Method::Get, "/api/plugins/model-providers") => { core_command(req, "plugin_model_providers_list", json!({})); }
        (Method::Post, "/api/plugins/model-providers/activate") => { core_err_msg(req, "plugin_model_provider_activate", body); }
        (Method::Get, p) if p.starts_with("/api/plugins/") && p.contains("/pages/") && p.contains("/asset/") => {
            let parsed = p.trim_start_matches("/api/plugins/").split_once("/pages/")
                .and_then(|(raw_pid, after)| after.split_once("/asset/").map(|(raw_slug, raw_entry)| (raw_pid, raw_slug, raw_entry)));
            let Some((raw_pid, raw_slug, raw_entry)) = parsed else {
                return reply(req, 400, &json!({"ok": false, "error": "invalid_plugin_asset_route"}));
            };
            let decoded: Option<Vec<String>> = raw_entry.split('/').filter(|s| !s.is_empty()).map(|seg| {
                let dec = percent_decode_path(seg);
                (!dec.is_empty() && dec != "." && dec != ".." && !dec.contains(['/', '\\', '\0'])).then_some(dec)
            }).collect();
            let Some(segments) = decoded.filter(|v| !v.is_empty()) else {
                return reply(req, 400, &json!({"ok": false, "error": "invalid_plugin_asset_path"}));
            };
            match read_plugin_page_asset(&store, &suite.workspace_root, &percent_decode_path(raw_pid), &percent_decode_path(raw_slug), &segments.join("/")) {
                Ok((bytes, content_type)) => {
                    let mut resp = Response::from_data(bytes).with_status_code(StatusCode(200));
                    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()) { resp = resp.with_header(h); }
                    if let Ok(h) = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]) { resp = resp.with_header(h); }
                    let _ = req.respond(resp);
                }
                Err((status, err)) => reply(req, status, &json!({"ok": false, "error": err})),
            }
        }
        (Method::Patch, p) if p.starts_with("/api/plugins/pages/") && p.ends_with("/sidebar") => {
            core_command(req, "plugin_page_sidebar_patch", json!({
                "id": strip_id(p, "/api/plugins/pages/", "/sidebar"),
                "pinned": body.get("pinned"), "order": body.get("order"),
            }));
        }
        (Method::Post, p) if p.starts_with("/api/plugins/") && p.ends_with("/test") => {
            core_command(req, "plugin_test", json!({"id": strip_id(p, "/api/plugins/", "/test")}));
        }
        (Method::Post, p) if p.starts_with("/api/plugins/") && p.ends_with("/rpc") => {
            let plugin_id = strip_id(p, "/api/plugins/", "/rpc");
            let method = body.str_any(&["method", "action"]).unwrap_or("").trim();
            let params = body.get("params").unwrap_or(&body);
            let key = params.str_any(&["key"]).or_else(|| body.str_any(&["key"])).unwrap_or("");
            match method {
                "storage.get" => core_command(req, "plugin_storage_get", json!({"plugin_id": plugin_id, "key": key})),
                "storage.set" => {
                    let value = params.get("value").or_else(|| body.get("value")).cloned().unwrap_or(Value::Null);
                    core_command(req, "plugin_storage_set", json!({"plugin_id": plugin_id, "key": key, "value": value}));
                }
                "storage.delete" => core_command(req, "plugin_storage_delete", json!({"plugin_id": plugin_id, "key": key})),
                "context.get" => {
                    let kv_str = |k: &str, default: &str| store.get_kv(k).ok().flatten().and_then(|v| v.as_str().map(ToString::to_string)).unwrap_or_else(|| default.to_string());
                    let workspace_name = suite.workspace_root.file_name().and_then(|s| s.to_str()).unwrap_or("workspace");
                    reply_ok(req, &json!({
                        "ok": true,
                        "context": {"plugin_id": plugin_id, "workspace_name": workspace_name, "theme": kv_str("appearance", "system"), "locale": kv_str("locale", "en")}
                    }), crypto_tok);
                }
                _ => reply(req, 400, &json!({"ok": false, "error": "unsupported_plugin_rpc_method", "method": method})),
            }
        }

        // --- Conversations & Live Streaming Chat (v2 Native) ---
        (Method::Get, "/api/chat/conversations" | "/api/sessions") => {
            let is_sessions = path == "/api/sessions";
            if !is_sessions && query_flag(query, "handoff_only") {
                let args = json!({
                    "handoff_only": true, "locale": reader_locale(&req).code(), "limit": parse_query_i64(query, "limit").map(|n| n.clamp(1, 500)),
                    "offset": parse_query_i64(query, "offset").map(|n| n.max(0)),
                    "expected_host_id": parse_query_str(query, "expected_host_id"),
                    "expected_source_store_epoch": parse_query_str(query, "expected_source_store_epoch")
                });
                return core_err_msg(req, "list_root_conversations", args);
            }
            let header_only = parse_query_str(query, "header_only").as_deref() == Some("true");
            let limit = parse_query_i64(query, "limit").map(|n| n.clamp(1, 500) as usize).unwrap_or(200);
            match crate::web_api::build_conversations_list_cached_bytes(&store, is_sessions, header_only, limit) {
                Ok(bytes) => reply_cached_json(req, &bytes),
                Err(e) => reply(req, 500, &json!({"error": e})),
            }
        }
        (Method::Post, "/api/chat/conversations") => { if is_assistant_journal_operation(&body) {
                return match handle_assistant_journal_http(&store, &suite, host_id, &body, raw_path.starts_with("/api/mobile/")) {
                    Ok(payload) => reply_ok(req, &payload, crypto_tok),
                    Err((code, msg)) => reply(req, 400, &json!({"error": code, "message": msg})),
                };
            }
            if is_conversations_list_read_post(&body) {
                if body["handoff_only"] == true {
                    return match crate::continuity::handoff_directory(&store, &body) {
                        Ok(page) => reply_ok(req, &wrap_paired_result(&store, host_id, &body, page), crypto_tok),
                        Err((code, msg)) => reply_err_msg(req, code_http_status(code), code, msg, crypto_tok),
                    };
                }
                let limit = body.u64_any(&["limit"]).unwrap_or(200).clamp(1, 500) as usize;
                return match store.list_root_sessions(limit) {
                    Ok(list) => {
                        let mut conversations = crate::web_api::sessions_to_conversation_json(&store, &list);
                        crate::continuity::annotate_directory(&store, &mut conversations);
                        reply_ok(req, &wrap_paired_result(&store, host_id, &body, json!({"conversations": conversations, "sessions": list})), crypto_tok);
                    }
                    Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
                };
            }
            let perm_opt = match crate::runtime_state::request_permission_profile(&body) {
                Ok(profile) => profile,
                Err(err) => return reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok),
            };
            let resolved_workspace = if let Some(raw_ws) = body.str_non_empty(&["workspace_root"]) {
                match crate::web_api::validate_host_workspace_directory(&store, &suite, raw_ws) {
                    Ok(path) => path.display().to_string(),
                    Err((code, message)) => return reply(req, code_http_status(code), &json!({"error": code, "message": message})),
                }
            } else { crate::web_api::host_effective_default_workspace(&store, &suite).display().to_string() };
            let (id, ts) = (new_id(), now_ms());
            let sess = Session {
                id: id.clone(), title: body.str_or(&["title"], "").trim().to_owned(), workspace_root: resolved_workspace,
                model_connection: body.str_non_empty(&["selectedModelSource"]).map(ToString::to_string),
                model_id: body.str_non_empty(&["selectedModelId"]).map(ToString::to_string), created_at_ms: ts, updated_at_ms: ts,
            };
            let reasoning_opt = body.str_non_empty(&["reasoningEffort", "reasoning_effort"]);
            let backend = match body.get("executionBackend").or_else(|| body.get("execution_backend")) {
                None => None,
                Some(value) => match crate::runtime_state::parse_execution_backend(value) {
                    Some(id) => Some(id),
                    None => return reply_err(req, 400, "invalid_argument", crypto_tok),
                },
            };
            match store.with_write_tx(|tx| {
                if perm_opt.is_some() || reasoning_opt.is_some() || backend.is_some() {
                    let mut meta = json!({"isPinned": false, "revision": 1, "configurationRevision": 1});
                    if let Some(perm) = perm_opt { meta["permissionProfile"] = json!(perm.as_str()); }
                    if let Some(effort) = reasoning_opt { meta["reasoningEffort"] = json!(effort); }
                    if let Some(id) = backend { meta["executionBackend"] = json!(id); }
                    tx.set_kv(&session_meta_key(&id), &meta)?;
                }
                tx.upsert_session(&sess)
            }) {
                Ok(()) => reply_ok(req, &wrap_paired_result(&store, host_id, &body, session_to_conversation_json(&store, &sess)), crypto_tok),
                Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages") => {
            let id = conv_path_id(p, "/messages");
            if parse_query_str(query, "preview_only").as_deref() == Some("true") {
                let preview = crate::web_api::conversation_preview(&store, &id, Some(reader_locale(&req)));
                reply_ok(req, &preview, crypto_tok);
                return;
            }
            if parse_query_str(query, "window_only").as_deref() == Some("true") {
                let mut page = crate::web_api::conversation_message_window(
                    &store, &id, parse_query_i64(query, "before_ordinal"),
                    parse_query_i64(query, "from_ordinal"), parse_query_i64(query, "limit"),
                );
                if let Some(rows) = page["messages"].as_array_mut() {
                    let locale = reader_locale(&req);
                    for row in rows { crate::reasons::describe_failure(row, locale); }
                }
                reply_ok(req, &page, crypto_tok);
                return;
            }
            let (mut messages, events) = reconstruct_v2_messages(&store, &id);
            let locale = reader_locale(&req);
            for row in &mut messages { crate::reasons::describe_failure(row, locale); }
            let latest_seq = events.last().and_then(|e| e.i64_any(&["seq"])).unwrap_or(0);
            reply(req, 200, &json!({
                "conversationId": id, "messages": messages, "events": events,
                "usage": session_usage_json(&store, &id), "hasMore": false, "projectionRevision": 1, "eventSequence": latest_seq
            }));
        }
        (Method::Get, p) | (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/events")
                && !p.ends_with("/tasks/events") => {
            let id = conv_path_id(p, "/events");
            let after = parse_query_i64(query, "after_seq").or_else(|| body.i64_any(&["after_seq", "afterSeq"])).unwrap_or(0);
            let paired_events = has_expected_host_id(&body) || parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            let is_ui_queue_query = paired_events || (method == Method::Post
                    && (body.get("expected_source_store_epoch").is_some() || body.get("client_id").is_some()));
            if paired_events && method == Method::Post && body["expected_source_store_epoch"].is_string() && body["client_id"].is_string() {
                let client = body["client_id"].as_str().unwrap_or_default();
                let key = paired_ui_queue_key(&id, client);
                let state = store.with_kv_snapshot(|read| {
                    let queue = read(&key)?;
                    let mut view = json!({"head":null,"dispatch":null});
                    if let Some(head) = queue.as_ref().and_then(|q| q.get(0)) {
                        view["head"] = json!({"command_id":head["command_id"],"kind":head["kind"],
                            "user_message_id":head["user_message_id"],"submission_text":head["submission_text"]});
                        if let Some(command) = head["command_id"].as_str() {
                            view["dispatch"] = read(&format!("remote_sub_server_receipt:{id}:{command}"))?
                                .filter(|r| r["identity"]["client_id"] == client).unwrap_or(Value::Null);
                        }
                    }
                    Ok(view)
                });
                match state {
                    Ok(state) => reply(req, 200, &wrap_paired_envelope(&store, host_id, state)),
                    Err(e) => reply(req, 500, &json!({"error":e.to_string()})),
                }
                return;
            }
            match store.events_after(&id, after, 500) {
                Ok(page) => {
                    let mut inner = match page {
                        EventPage::Events(ev) => json!({"status": "ok", "events": ev}),
                        EventPage::ResyncRequired { earliest_retained_seq, latest_seq } => json!({
                            "status": "resync_required", "earliest_retained_seq": earliest_retained_seq, "latest_seq": latest_seq
                        }),
                    };
                    if is_ui_queue_query {
                        inner["head"] = Value::Null;
                        inner["dispatch"] = Value::Null;
                    }
                    let payload = if paired_events { wrap_paired_envelope(&store, host_id, inner) } else { inner };
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/export") => {
            let id = conv_path_id(p, "/export");
            let sess = match store.get_session(&id) {
                Ok(Some(s)) => s,
                Ok(None) => return reply(req, 404, &json!({"error": "not_found", "message": format!("conversation '{id}' not found")})),
                Err(e) => return reply(req, 500, &json!({"error": e.to_string()})),
            };
            let title = sess.title;
            if parse_query_str(query, "format").is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "txt" | "text")) {
                let mut bytes = Vec::new();
                let lang = crate::continuity::locale(parse_query_str(query, "locale").as_deref());
                if let Err((code, message)) = crate::continuity::export_text(&store, &id, lang, &mut bytes) {
                    return reply_err_msg(req, code_http_status(code), code, message, crypto_tok);
                }
                let filename = format!("nola-{}.txt",id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(96).collect::<String>());
                return reply(req, 200, &json!({"filename":filename,"mimeType":"text/plain; charset=utf-8","content":String::from_utf8_lossy(&bytes)}));
            }
            let (messages, _) = reconstruct_v2_messages(&store, &id);
            let sanitized: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            let safe_id = if sanitized.is_empty() { "conversation" } else { sanitized.as_str() };
            let (ext, mime, content) = if parse_query_str(query, "format").is_some_and(|f| f.trim().eq_ignore_ascii_case("json")) {
                let payload = json!({"conversationId": id, "title": title, "messages": messages});
                ("json", "application/json; charset=utf-8", serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into()))
            } else {
                let mut md = format!("# {title}\n\n");
                for m in &messages { md.push_str(&format!("## {}\n\n{}\n\n", m.str_or(&["role"], "unknown"), m.str_or(&["content"], ""))); }
                ("md", "text/markdown; charset=utf-8", md)
            };
            reply(req, 200, &json!({"filename": format!("nola-{safe_id}.{ext}"), "mimeType": mime, "content": content}));
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/configuration") => {
            let id = conv_path_id(p, "/configuration");
            let paired_q = parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            match crate::runtime_state::get_session_case_insensitive(&store, &id) {
                Ok(Some(sess)) => {
                    let conv = if !paired_q && parse_query_str(query, "header_only").as_deref() == Some("true") {
                        crate::web_api::session_header_json(&store, &sess)
                    } else { conversation_configuration_json(&store, &sess) };
                    let payload = if paired_q { wrap_paired_envelope(&store, host_id, conv) } else { conv };
                    reply_ok(req, &payload, crypto_tok);
                }
                Ok(None) => reply_err(req, 404, "conversation_not_found", crypto_tok),
                Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
            }
        }
        (Method::Patch | Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/configuration") => {
            let id = conv_path_id(p, "/configuration");
            let paired = has_expected_host_id(&body);
            let op = body.str_any(&["operation"]);
            if paired && body.str_any(&["expected_host_id"]) != Some(host_id) {
                return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
            }
            // A directory read is scoped to already-known conversations on this Host.
            if is_paired_pin_read(&body) {
                let Some(ids) = body.arr_any(&["pin_ids"]).filter(|ids| ids.len() <= 256) else {
                    return reply_err(req, 400, "invalid_pin_ids", crypto_tok);
                };
                let mut pins = serde_json::Map::new();
                for value in ids {
                    let Some(key) = value.as_str().filter(|k| !k.is_empty() && k.len() <= 256) else {
                        return reply_err(req, 400, "invalid_pin_ids", crypto_tok);
                    };
                    let created = match store.get_session(key) {
                        Ok(None) => continue,
                        Ok(Some(session)) => session.created_at_ms,
                        Err(_) => return reply_err(req, 500, "storage_error", crypto_tok),
                    };
                    let (Ok(meta), Ok(last_user)) = (store.get_kv(&session_meta_key(key)), store.last_user_message_at_ms(key)) else {
                        return reply_err(req, 500, "storage_error", crypto_tok);
                    };
                    let meta = meta.unwrap_or(Value::Null);
                    let shelf = ConversationShelf::read(&meta, last_user, created);
                    pins.insert(key.to_string(), json!({
                        "isPinned": shelf.pinned, "isArchived": shelf.archived, "idleSinceMs": shelf.idle_since_ms,
                        "configurationRevision": meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1)
                    }));
                }
                return reply_ok(req, &wrap_paired_result(&store, host_id, &body, json!({"pins": pins})), crypto_tok);
            }
            if let Some(act) = body.get("action").and_then(Value::as_object) {
                let apply_selection = |sess: &mut Session, sel: Option<&Value>| -> Value {
                    let Some(sel_obj) = sel.and_then(Value::as_object) else { return Value::Null; };
                    if sel_obj.str_or(&["kind"], "inherit") == "model" { if let Some(pid) = sel_obj.str_non_empty(&["profile_id"]) {
                    if let Some((ep, m)) = crate::conversation_model::Selections::default().route(&store, pid) {
                        sess.model_connection = Some(ep); sess.model_id = Some(m);
                    } else if let Some((ep, m)) = pid.split_once(':') { sess.model_connection = Some(ep.to_string());
                    sess.model_id = Some(m.to_string()); } else { sess.model_id = Some(pid.to_string()); }
                    return json!(format!("configured:{pid}")); } } sess.model_connection = None; sess.model_id = None; Value::Null
                };
                let res_inner = match act.str_or(&["type"], "read") {
                    "read" => match store.get_session(&id) {
                        Ok(Some(sess)) => {
                            let meta = store.get_kv(&session_meta_key(&id)).ok().flatten().unwrap_or_else(|| json!({}));
                            let rev = meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1);
                            let sel_id = meta.get("modelSelectionId").cloned().unwrap_or_else(|| match (sess.model_connection.as_deref(), sess.model_id.as_deref()) {
                                (Some(c), Some(m)) if !c.is_empty() && !m.is_empty() => json!(format!("configured:{c}:{m}")),
                                (_, Some(m)) if !m.is_empty() => json!(format!("configured:{m}")),
                                _ => Value::Null,
                            });
                            json!({"status": "read", "configuration_revision": rev, "model_selection_id": sel_id})
                        }
                        _ => json!({"status": "not_found"}),
                    },
                    "create" => {
                        let ts = now_ms();
                        let mut sess = Session {
                            id: id.clone(), title: act.str_non_empty(&["title"]).unwrap_or("Conversation").to_string(),
                            workspace_root: suite.workspace_root.display().to_string(),
                            model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
                        };
                        let sel_id = apply_selection(&mut sess, act.get("selection"));
                        let patch = json!({"selectedModelSource": sess.model_connection.as_deref().unwrap_or(""), "selectedModelId": sess.model_id, "modelSelectionId": sel_id});
                        match crate::runtime_state::configure_session(&store, conversation_runtime, &id, &patch, Some(sess)) {
                            Ok((_, revision)) => json!({"status": "created", "configuration_revision": revision, "model_selection_id": sel_id}),
                            Err((code, _)) => json!({"status": "rejected", "error": code}),
                        }
                    }
                    "select" => match store.get_session(&id) {
                        Ok(Some(mut sess)) => {
                            let sel_id = apply_selection(&mut sess, act.get("selection"));
                            let mut patch = json!({"selectedModelId": sess.model_id, "modelSelectionId": sel_id});
                            if sel_id.is_null() || act.get("selection").and_then(|v| v["profile_id"].as_str()).is_some_and(|v| v.contains(':')) {
                                patch["selectedModelSource"] = json!(sess.model_connection.as_deref().unwrap_or(""));
                            }
                            if let Some(expected) = act.i64_any(&["expected_revision", "expectedRevision"]) {
                                patch["expectedRevision"] = json!(expected);
                            }
                            match crate::runtime_state::configure_session(&store, conversation_runtime, &id, &patch, None) {
                                Ok((_, revision)) => json!({"status": "committed", "configuration_revision": revision, "model_selection_id": sel_id}),
                                Err(("revision_conflict", detail)) => serde_json::from_str(&detail).unwrap_or_else(|_| json!({"status": "conflict"})),
                                Err((code, _)) => json!({"status": "rejected", "error": code}),
                            }
                        }
                        Ok(None) => json!({"status": "not_found"}),
                        Err(_) => json!({"status": "rejected", "error": "storage_error"}),
                    },
                    _ => json!({"status": "not_found"}),
                };
                return reply(req, 200, &json!({
                    "source_host_id": host_id, "source_store_epoch": ensure_source_store_epoch(&store),
                    "conversation_id": id, "result": res_inner
                }));
            }
            if paired && method == Method::Post && op.is_none() {
                // Paired iOS/macOS frontier query: auto-synthesize frontier even for non-existent conversations!
                let client_id = body.str_or(&["client_id"], "nola-client");
                let (cfg_rev_val, parent_msg_val) = match store.get_session(&id) {
                    Ok(Some(_)) => {
                        let rev = store.get_kv(&session_meta_key(&id)).ok().flatten()
                            .and_then(|m| m.i64_any(&["configurationRevision"])).unwrap_or(1).max(1);
                        let (msgs, _) = reconstruct_v2_messages(&store, &id);
                        let last_msg = msgs.last();
                        let last_msg_id = last_msg.and_then(|m| m.str_any(&["id"])).map(ToString::to_string);
                        let paired_last_id = store.get_kv(&format!("paired_latest:{id}:{client_id}")).ok().flatten()
                            .and_then(|v| v.as_str().map(ToString::to_string)).and_then(|run_id| {
                                let seal = store.get_kv(&format!("run_terminal_seal:{id}:{run_id}")).ok().flatten()?;
                                (!seal.is_null()).then(|| store.get_kv(&format!("remote_sub_server_receipt:{id}:{run_id}")).ok().flatten())
                                    .flatten().and_then(|r| r.pointer("/identity/assistant_message_id").and_then(Value::as_str).map(ToString::to_string))
                            });
                        // Prefer canonical paired assistant_message_id over synthetic `msg-<seq>` for sealed turns.
                        let last_id = match (paired_last_id, last_msg_id) {
                            (Some(paired_id), Some(raw_id)) if raw_id.starts_with("msg-") && last_msg.and_then(|m| m.str_any(&["role"])) == Some("assistant") => json!(paired_id),
                            (Some(paired_id), None) => json!(paired_id),
                            (_, Some(raw_id)) => json!(raw_id),
                            (None, None) => Value::Null,
                        };
                        (json!(rev), last_id)
                    }
                    _ => (Value::Null, Value::Null),
                };
                let selected_model_val = store.get_kv(&session_meta_key(&id)).ok().flatten()
                    .and_then(|m| m.str_non_empty(&["selectedModelId"]).map(ToString::to_string))
                    .or_else(|| store.get_session(&id).ok().flatten().and_then(|s| s.model_id))
                    .filter(|s| !s.trim().is_empty())
                    .map(Value::String)
                    .unwrap_or(Value::Null);
                let frontier = json!({
                    "protocol_version": 1, "source_host_id": host_id, "client_id": client_id,
                    "conversation_id": id, "configuration_revision": cfg_rev_val, "parent_message_id": parent_msg_val,
                    "selected_model_id": selected_model_val
                });
                return reply_ok(req, &wrap_paired_result(&store, host_id, &body, frontier), crypto_tok);
            }
            if method == Method::Post && is_read_only_post(&body) {
                return match store.get_session(&id) {
                    Ok(Some(sess)) => {
                        let conv = conversation_configuration_json(&store, &sess);
                        let payload = if paired {
                            let rev = conv.i64_any(&["configurationRevision"]).unwrap_or(1).max(1);
                            let perm = conv.str_or(&["permissionProfile"], "workspace_auto");
                            wrap_paired_result(&store, host_id, &body, paired_inactive_perm_cfg(&id, rev, perm, build_agent_settings_snapshot(&store, &suite)))
                        } else { conv };
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Ok(None) if paired => reply_ok(req, &wrap_paired_result(&store, host_id, &body, paired_inactive_perm_cfg(&id, 1, "workspace_auto", build_agent_settings_snapshot(&store, &suite))), crypto_tok),
                    Ok(None) => reply_err(req, 404, "conversation_not_found", crypto_tok),
                    Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
                };
            }
            let mut config = body.clone();
            let create = (paired && matches!(store.get_session(&id), Ok(None))).then(|| {
                let ts = now_ms();
                Session {
                    id: id.clone(), title: "Conversation".into(), workspace_root: suite.workspace_root.display().to_string(),
                    model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
                }
            });
            if let Some(fields) = config.as_object_mut() { fields.remove("title"); fields.remove("modelSelectionId"); }
            match crate::runtime_state::configure_session(&store, conversation_runtime, &id, &config, create) {
                Ok((sess, next_cfg_rev)) => {
                    let snapshot = conversation_configuration_json(&store, &sess);
                    let resp_val = if paired && (body.get("isPinned").is_some() || body.get("isArchived").is_some()) {
                        wrap_paired_result(&store, host_id, &body, json!({"conversation_id": id, "configurationRevision": next_cfg_rev,
                            "isPinned": snapshot["isPinned"], "isArchived": snapshot["isArchived"], "idleSinceMs": snapshot["idleSinceMs"]}))
                    } else if paired {
                        let perm = snapshot.str_or(&["permissionProfile"], "workspace_auto");
                        wrap_paired_result(&store, host_id, &body, paired_inactive_perm_cfg(&id, next_cfg_rev, perm, build_agent_settings_snapshot(&store, &suite)))
                    } else { json!({"status": "committed", "snapshot": snapshot}) };
                    reply_ok(req, &resp_val, crypto_tok);
                }
                Err(("revision_conflict", message)) => {
                    let conflict = serde_json::from_str::<Value>(&message).unwrap_or_else(|_| json!({"status": "conflict"}));
                    reply(req, if paired { 409 } else { 200 }, &conflict);
                }
                Err(("conversation_not_found", _)) if !paired => reply(req, 200, &json!({"status": "not_found", "conversation_id": id})),
                Err((code, message)) => reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/branch") => {
            core_command(req, "branch_conversation", with_body_field(&body, "conversation_id", json!(conv_path_id(p, "/branch"))));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/cancel") => {
            let id = conv_path_id(p, "/cancel");
            if let Some(command_id) = body.str_non_empty(&["command_id", "commandId"]) {
                let cancelled = store.with_write_tx(|tx| {
                    if let Some(client) = body["client_id"].as_str() {
                        let queue_key = paired_ui_queue_key(&id, client);
                        if tx.get_kv(&queue_key)?.is_some_and(|q| q.as_array().is_some_and(|rows| rows.iter().any(|r| r["command_id"] == command_id))) {
                            let receipt = tx.get_kv(&format!("remote_sub_server_receipt:{id}:{command_id}"))?.unwrap_or(Value::Null);
                            if receipt["identity"]["client_id"] != client || receipt["identity"]["conversation_id"] != id
                                || receipt["identity"]["source_host_id"] != host_id.as_str() || !body["request_digest"].is_string()
                                || receipt["request_digest"] != body["request_digest"]
                                || !matches!(receipt["phase"].as_str(), Some("rejected" | "cancelled"))
                            { return Err(nola_store::StoreError::Other("queued action receipt mismatch".into())); }
                            nola_modules::a2ui::consume_ui_action(tx, &queue_key, command_id, None, None)?;
                        }
                    }
                    tx.set_kv(&format!("cancelled_ui_command:{id}:{command_id}"), &json!({
                        "command_id": command_id, "request_digest": body["request_digest"], "cancelled_at_ms": now_ms()
                    }))
                });
                if let Err(error) = cancelled { return reply(req, 409, &json!({"error": error.to_string()})); }
                let inner = json!({"cancelled": true, "command_id": command_id});
                let payload = if raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body) { wrap_paired_envelope(&store, host_id, inner) } else { inner };
                return reply_ok(req, &payload, crypto_tok);
            }
            if body.str_non_empty(&["expected_host_id","hostId"]).is_some_and(|v| v != host_id) {
                return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
            }
            if body.get("identity").is_none() && !is_paired_task_cancellation_body(&body) {
                // Stop also means what the host would send next, even right between two replies.
                let _ = crate::runtime_state::queue::Queue::new(&store, conversation_runtime, &id).hold(false, None);
            }
            if let Some(expected) = body.get("expected_run_id").filter(|v| !v.is_null() && body.get("identity").is_none()
                && body.str_non_empty(&["task_id", "taskId"]).is_none()) {
                let Some(run) = expected.as_str().filter(|s| !s.is_empty()) else {
                    return reply_err(req, 400, "invalid_argument", crypto_tok);
                };
                if !conversation_runtime.request_cancel_run(&id, run) {
                    return reply_err(req, 409, "stale_run", crypto_tok);
                }
                return reply(req, 200, &json!({"ok": true, "cancelled": true}));
            }
            if is_paired_task_cancellation_body(&body) {
                return reply_pair(req, handle_paired_task_cancellation(&store, &suite, conversation_runtime, Some(subagent_manager), host_id, &id, None, &body));
            }
            if let Some(identity) = body.get("identity") {
                let run = identity["submission_id"].as_str().unwrap_or_default();
                let (Ok(Some(saved)), Ok(current)) = (store.get_kv(&format!("remote_sub_server_receipt:{id}:{run}")), store.get_kv(&format!("paired_worker:{id}"))) else {
                    return reply_err(req, 409, "submission_not_found", crypto_tok);
                };
                if saved["identity"] != *identity || identity["source_host_id"] != host_id.as_str() || identity["conversation_id"] != id {
                    return reply_err(req, 409, "submission_identity_mismatch", crypto_tok);
                }
                let runs = current.as_ref().and_then(Value::as_str) == Some(run);
                if runs { let _ = crate::runtime_state::queue::Queue::new(&store, conversation_runtime, &id).hold(false, None); }
                let cancelled = runs && conversation_runtime.request_cancel(&id);
                return reply(req, 200, &json!({"cancelled": cancelled}));
            }
            reply(req, 200, &json!({"ok": true, "cancelled": conversation_runtime.request_cancel(&id)}));
        }
        (Method::Get, "/api/execution-backends") => {
            core_command(req, "execution_backends_list", json!({"with_usage": query_flag(query, "with_usage")}));
        }
        (Method::Get, "/api/execution-backends/usage") => {
            core_command(req, "execution_backends_usage", json!({
                "backend_id": parse_query_str(query, "backend_id"), "refresh": query_flag(query, "refresh"),
            }));
        }
        (Method::Get, p) if p.starts_with("/api/execution-backends/") && p.ends_with("/profile") => {
            let backend_id = strip_id(p, "/api/execution-backends/", "/profile");
            core_err_msg(req, "execution_backend_profile_get", json!({"backend_id": backend_id}));
        }
        (Method::Put | Method::Patch, p) if p.starts_with("/api/execution-backends/") && p.ends_with("/profile") => {
            let backend_id = strip_id(p, "/api/execution-backends/", "/profile");
            let mut payload = if body.is_object() { body } else { json!({}) };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("backend_id".into(), json!(backend_id));
            }
            core_err_msg(req, "execution_backend_profile_set", payload);
        }
        (Method::Get, "/api/runtime/environments") => {
            core_command(req, "runtime_environments_list", json!({}));
        }
        (Method::Patch, "/api/runtime/environments/policy") => {
            core_err_msg(req, "runtime_environment_policy_set", body);
        }
        (Method::Post, "/api/runtime/environments/plugin/ensure") => {
            core_err_msg(req, "runtime_plugin_env_ensure", body);
        }
        (Method::Delete, p) if p.strip_prefix("/api/runtime/environments/plugin/").is_some_and(|id| !id.contains('/')) => {
            core_err_msg(req, "runtime_plugin_env_remove", json!({"plugin_id": strip_id(p, "/api/runtime/environments/plugin/", "")}));
        }
        (Method::Get, "/api/notifications") => {
            let req_locale = parse_query_str(query, "locale").or_else(|| {
                req.headers().iter().find(|h| h.field.equiv("Accept-Language")).map(|h| h.value.as_str().to_string())
            });
            core_command(req, "notifications_list", json!({
                "locale": req_locale, "unread_only": query_flag(query, "unread_only"),
                "tier": parse_query_str(query, "tier"),
                "limit": parse_query_str(query, "limit").and_then(|v| v.parse::<u64>().ok()),
            }));
        }
        (Method::Post, "/api/notifications/read") => core_command(req, "notifications_mark_read", body),
        (Method::Post, "/api/notifications/clear") => core_command(req, "notifications_clear", json!({})),
        (Method::Delete, p) if p.strip_prefix("/api/notifications/").is_some_and(|id| !id.contains('/')) => {
            core_command(req, "notifications_delete", json!({"id": strip_id(p, "/api/notifications/", "")}));
        }
        (Method::Get, "/api/notifications/preferences") => core_command(req, "notifications_preferences_get", json!({})),
        (Method::Patch, "/api/notifications/preferences") => core_command(req, "notifications_preferences_patch", body),
        (Method::Post, "/api/notifications/focus") => core_command(req, "notifications_report_focus", body),
        (Method::Get, "/api/orchestration/runs") => {
            let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_list", json!({
                "conversation_id": parse_query_str(query, "conversation_id"), "locale": locale,
            }));
        }
        (Method::Post, "/api/orchestration/runs") => {
            let mut cmd_args = body;
            if let Some(obj) = cmd_args.as_object_mut() {
                if !obj.contains_key("workspace_root") && !obj.contains_key("workspaceRoot") {
                    obj.insert("workspace_root".to_string(), json!(suite.workspace_root.to_string_lossy()));
                }
                if !obj.contains_key("locale") {
                    obj.insert("locale".to_string(), json!(reader_locale(&req).code()));
                }
            }
            core_command(req, "orchestration_create", cmd_args);
        }
        (Method::Get, p) if p.starts_with("/api/orchestration/runs/") && !p.ends_with("/cancel") => {
            let run_id = strip_id(p, "/api/orchestration/runs/", "");
            let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_get", json!({"run_id": run_id, "locale": locale}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/runs/") && p.ends_with("/cancel") => {
            let locale = body.str_non_empty(&["locale"]).map(str::to_owned).unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_cancel", json!({"run_id": strip_id(p, "/api/orchestration/runs/", "/cancel"), "locale": locale}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/followup") => {
            let work_id = strip_id(p, "/api/orchestration/work/", "/followup");
            let mut cmd_args = body;
            if let Some(obj) = cmd_args.as_object_mut() {
                obj.insert("work_id".to_string(), json!(work_id));
                if !obj.contains_key("locale") {
                    obj.insert("locale".to_string(), json!(reader_locale(&req).code()));
                }
            }
            core_command(req, "orchestration_followup", cmd_args);
        }
        (Method::Get, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/diff") => {
            let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_diff", json!({"work_id": strip_id(p, "/api/orchestration/work/", "/diff"), "locale": locale}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/merge") => {
            let locale = body.str_non_empty(&["locale"]).map(str::to_owned).unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_merge", json!({"work_id": strip_id(p, "/api/orchestration/work/", "/merge"), "locale": locale}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/discard") => {
            let locale = body.str_non_empty(&["locale"]).map(str::to_owned).unwrap_or_else(|| reader_locale(&req).code().to_owned());
            core_command(req, "orchestration_discard", json!({"work_id": strip_id(p, "/api/orchestration/work/", "/discard"), "locale": locale}));
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/access") => {
            core_err_msg(req, "get_conversation_access", json!({"conversation_id": conv_path_id(p, "/access")}));
        }
        (Method::Patch | Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/access") => {
            // The route owns the conversation even for an enveloped command.
            let mut merged = with_body_field(body.get("input").unwrap_or(&body), "conversation_id", json!(conv_path_id(p, "/access")));
            if let Some(obj) = merged.as_object_mut() { obj.remove("input"); }
            core_err_msg(req, "set_conversation_access", merged);
        }
        (Method::Get, "/api/chat/slash-commands") => {
            let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
            let running = query_flag(query, "running");
            core_command(req, "slash_commands_list", json!({"locale": locale, "running": running,}));
        }
        (Method::Post, "/api/chat/slash-commands/execute") => { core_err_msg(req, "slash_command_execute", body); }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-snapshot") => {
            let conv_id = conv_path_id(p, "/runtime-snapshot");
            let follow = follow_live(&conv_id);
            let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
            let (status, mut snapshot) = dispatch_daemon_http(&store, &suite, "conversation_runtime_snapshot",
                &json!({"conversation_id": conv_id, "locale": locale}));
            if status == 200 { snapshot["follow"] = json!(follow); }
            reply(req, status, &snapshot);
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/external-terminal") => {
            core_command(req, "external_terminal_snapshot", json!({"conversation_id": conv_path_id(p, "/external-terminal")}));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/external-terminal/takeover") => {
            let merged = with_body_field(&body, "conversation_id", json!(conv_path_id(p, "/external-terminal/takeover")));
            core_err_msg(req, "external_terminal_takeover", merged);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/external-terminal/input") => {
            let merged = with_body_field(&body, "conversation_id", json!(conv_path_id(p, "/external-terminal/input")));
            core_err_msg(req, "external_terminal_input", merged);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/external-terminal/resize") => {
            let merged = with_body_field(&body, "conversation_id", json!(conv_path_id(p, "/external-terminal/resize")));
            core_err_msg(req, "external_terminal_resize", merged);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/external-terminal/stop") => {
            core_err_msg(req, "external_terminal_stop", json!({"conversation_id": conv_path_id(p, "/external-terminal/stop")}));
        }
        (Method::Get, "/api/worktree/fanout") => {
            let parent = parse_query_str(query, "conversation_id");
            core_command(req, "worktree_fanout_list", json!({"parent_conversation_id": parent}));
        }
        (Method::Post, "/api/worktree/fanout") => {
            core_err_msg(req, "worktree_fanout_create", body);
        }
        (Method::Get, p) if p.starts_with("/api/worktree/fanout/") && !p["/api/worktree/fanout/".len()..].contains('/') => {
            let fid = percent_decode_path(p.trim_start_matches("/api/worktree/fanout/"));
            core_command(req, "worktree_fanout_status", json!({"fanout_id": fid}));
        }
        (Method::Post, p) if p.starts_with("/api/worktree/fanout/") && p.ends_with("/cleanup") => {
            let fid = percent_decode_path(
                p.trim_start_matches("/api/worktree/fanout/")
                    .trim_end_matches("/cleanup")
                    .trim_matches('/'),
            );
            let merged = with_body_field(&body, "fanout_id", json!(fid));
            core_err_msg(req, "worktree_fanout_cleanup", merged);
        }
        (Method::Get, "/api/bots/capabilities/catalog") => {
            if is_relay_ingress || header_value(&req, "x-nola-mobile-auth").is_some() {
                return reply_err(req, 403, "mobile_bot_mutation_forbidden", crypto_tok);
            }
            core_command(req, "bot_capability_catalog", json!({"bot_id":parse_query_str(query,"bot_id")}));
        }
        (Method::Get, "/api/bots/context/latest") => {
            let mobile = is_mobile_bot_client(&req, is_relay_ingress);
            core_command(req, "bot_context_get", json!({
                "conversation_id": parse_query_str(query, "conversation_id"), "mobile_client": mobile
            }));
        }
        (Method::Get, "/api/bots") => {
            let mobile_header = is_mobile_bot_client(&req, is_relay_ingress);
            let mobile_only = mobile_header
                || parse_query_str(query, "mobile_only").is_some_and(|v| matches!(v.as_str(), "1" | "true"));
            let tag = parse_query_str(query, "tag");
            core_command(req, "bots_list", json!({"mobile_only": mobile_only, "tag": tag, "web_client": true}));
        }
        (Method::Post, "/api/bots") => {
            if req_authenticated && (is_relay_ingress || header_value(&req, "x-nola-mobile-auth").is_some()) {
                return reply_err(req, 403, "mobile_bot_mutation_forbidden", crypto_tok);
            }
            core_err_msg(req, "bot_upsert", with_body_field(&body, "web_client", json!(true)));
        }
        (Method::Get, p) if p.starts_with("/api/bots/") && !p["/api/bots/".len()..].contains('/') => {
            let mobile_client = is_mobile_bot_client(&req, is_relay_ingress);
            let bid = percent_decode_path(p.trim_start_matches("/api/bots/"));
            core_command(req, "bot_get", json!({"bot_id": bid, "mobile_client": mobile_client, "web_client": true}));
        }
        (Method::Put | Method::Patch, p) if p.starts_with("/api/bots/") && !p["/api/bots/".len()..].contains('/') => {
            if req_authenticated && (is_relay_ingress || header_value(&req, "x-nola-mobile-auth").is_some()) {
                return reply_err(req, 403, "mobile_bot_mutation_forbidden", crypto_tok);
            }
            let bid = percent_decode_path(p.trim_start_matches("/api/bots/"));
            let merged = with_body_field(&with_body_field(&body, "id", json!(bid)), "web_client", json!(true));
            core_err_msg(req, "bot_upsert", merged);
        }
        (Method::Delete, p) if p.starts_with("/api/bots/") && !p["/api/bots/".len()..].contains('/') => {
            if req_authenticated && (is_relay_ingress || header_value(&req, "x-nola-mobile-auth").is_some()) {
                return reply_err(req, 403, "mobile_bot_mutation_forbidden", crypto_tok);
            }
            let bid = percent_decode_path(p.trim_start_matches("/api/bots/"));
            core_err_msg(req, "bot_delete", json!({"bot_id": bid}));
        }
        (Method::Get, p) if p.starts_with("/api/bots/") && p.contains("/docs/") => {
            let mobile_client = is_mobile_bot_client(&req, is_relay_ingress);
            let rest = p.trim_start_matches("/api/bots/");
            if let Some((raw_id, raw_doc)) = rest.split_once("/docs/") {
                core_command(
                    req,
                    "bot_doc_read",
                    json!({"bot_id": percent_decode_path(raw_id), "doc": percent_decode_path(raw_doc), "mobile_client": mobile_client}),
                );
            } else {
                let _ = respond_json(req, 400, &json!({"error": "invalid_bot_doc_path"}));
            }
        }
        (Method::Put | Method::Post, p) if p.starts_with("/api/bots/") && p.contains("/docs/") => {
            if req_authenticated && (is_relay_ingress || header_value(&req, "x-nola-mobile-auth").is_some()) {
                return reply_err(req, 403, "mobile_bot_mutation_forbidden", crypto_tok);
            }
            let mobile_client = is_mobile_bot_client(&req, is_relay_ingress);
            let rest = p.trim_start_matches("/api/bots/");
            if let Some((raw_id, raw_doc)) = rest.split_once("/docs/") {
                let mut merged = with_body_field(&body, "bot_id", json!(percent_decode_path(raw_id)));
                merged = with_body_field(&merged, "doc", json!(percent_decode_path(raw_doc)));
                merged = with_body_field(&merged, "mobile_client", json!(mobile_client));
                core_err_msg(req, "bot_doc_write", merged);
            } else {
                let _ = respond_json(req, 400, &json!({"error": "invalid_bot_doc_path"}));
            }
        }
        (Method::Post, p) if p.starts_with("/api/bots/") && p.ends_with("/conversations") => {
            let mobile_client = is_mobile_bot_client(&req, is_relay_ingress);
            let bid = percent_decode_path(
                p.trim_start_matches("/api/bots/")
                    .trim_end_matches("/conversations")
                    .trim_matches('/'),
            );
            let mut merged = with_body_field(&body, "bot_id", json!(bid));
            merged = with_body_field(&merged, "mobile_client", json!(mobile_client));
            core_err_msg(req, "bot_conversation_create", merged);
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-state") => {
            core_command(req, "conversation_control_get", json!({"conversation_id": conv_path_id(p, "/runtime-state")}));
        }
        (Method::Patch | Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-state") => {
            let id = conv_path_id(p, "/runtime-state");
            if minimal_draft_patch && !id.trim().is_empty() {
                match crate::runtime_state::patch_control_ack(&store, &crate::shared_conversation_runtime(), &id, &body) {
                    Ok(()) => {
                        let response = Response::empty(StatusCode(204))
                            .with_header(hdr(b"Preference-Applied", b"return=minimal"))
                            .with_header(hdr(b"Cache-Control", b"no-store"));
                        let _ = req.respond(response);
                    }
                    Err((code, message)) => reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
                }
            } else {
                let locale = parse_query_str(query, "locale").unwrap_or_else(|| reader_locale(&req).code().to_owned());
                core_err_msg(req, "conversation_control_patch", json!({"conversation_id": id, "patch": body, "locale": locale}));
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/queue") => {
            let id = conv_path_id(p, "/queue");
            let mut merged = with_body_field(&body, "conversation_id", json!(id));
            if !merged.is_object() { merged = json!({"conversation_id": id}); }
            queue_command(req, "conversation_queue_enqueue", &id, merged);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/queue/admission") => {
            let merged = with_body_field(&body, "conversation_id", json!(conv_path_id(p, "/queue/admission")));
            core_err_msg(req, "conversation_queue_admission", merged);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/queue/pop") => {
            core_err_msg(req, "conversation_queue_pop", json!({"conversation_id": conv_path_id(p, "/queue/pop")}));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.contains("/queue/") && p.ends_with("/steer") => {
            let rest = p.trim_start_matches("/api/chat/conversations/");
            if let Some((conv_id, tail)) = rest.split_once("/queue/") {
                let item_id = tail.trim_end_matches("/steer");
                let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &percent_decode_path(conv_id));
                queue_command(req, "conversation_queue_steer_now", &conv_id, json!({
                    "conversation_id": conv_id, "item_id": item_id, "expected_run_id": body["expected_run_id"],
                }));
            } else { return reply_err(req, 400, "invalid_queue_path", crypto_tok); }
        }
        (Method::Delete, p) if p.starts_with("/api/chat/conversations/") && p.contains("/queue/") => {
            let rest = p.trim_start_matches("/api/chat/conversations/");
            if let Some((conv_id, item_id)) = rest.split_once("/queue/") {
                let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &percent_decode_path(conv_id));
                let item_id = percent_decode_path(item_id);
                core_err_msg(req, "conversation_queue_remove", json!({"conversation_id": conv_id, "item_id": item_id}));
            } else { return reply_err(req, 400, "invalid_queue_path", crypto_tok); }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/permission") => {
            let req_id = body.val_any(&["request_id", "requestId"]).or_else(|| body.pointer("/resolution/request_id"))
                .or_else(|| body.get("id")).and_then(Value::as_str).unwrap_or("");
            if body.pointer("/resolution/type") == Some(&json!("intervention")) {
                return reply_err(req, 422, "unsupported_permission_intervention", crypto_tok);
            }
            let Some((allow, scope)) = parse_permission_resolution(&body) else {
                return reply_err(req, 422, "invalid_permission_decision", crypto_tok);
            };
            let conversation_id = conv_path_id(p, "/permission");
            if body.get("nonce").is_some_and(|v| v != req_id)
                || body.get("session_id").is_some_and(|v| {
                    v.as_str().is_none_or(|s| !nola_types::same_session_id(s, &conversation_id))
                })
                || body.get("host_id").is_some_and(|v| v != host_id.as_str())
            { return reply_err(req, 409, "permission_owner_mismatch", crypto_tok); }
            let resolved = pending_interactions.resolve_approval(
                &conversation_id, req_id, nola_engine::ApprovalResolution::from_allow_and_scope(allow, scope),
            );
            reply(req, if resolved { 200 } else { 409 }, &json!({"ok": resolved, "resolved": resolved, "allow": allow, "scope": scope}));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/user-input") => {
            let conversation_id = conv_path_id(p, "/user-input");
            let req_id = body.str_or(&["request_id", "requestId"], "");
            let answer = body.str_any(&["answer", "text"]).map(ToString::to_string);
            let resolved = pending_interactions.resolve_question(Some(&conversation_id), req_id, answer);
            reply(req, if resolved { 200 } else { 409 }, &json!({"ok": resolved, "resolved": resolved}));
        }
        (Method::Get, p) | (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surfaces") => {
            let conv_id = conv_path_id(p, "/ui-surfaces");
            let surfaces: Vec<Value> = crate::daemon::dispatch_command(
                &store, &suite, "list_ui_surfaces", &json!({"conversation_id": conv_id}),
            ).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter().filter(|s| s["phase"] != "deleted").collect();
            let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body)
                || parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            reply_ok(req, &wrap_or_key(&store, host_id, paired, "surfaces", Value::Array(surfaces)), crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-revision") => {
            let conv_id = conv_path_id(p, "/ui-surface-revision");
            let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            match serde_json::from_value::<UiSurfaceRevisionRef>(payload) {
                Ok(reference) if nola_types::same_session_id(&reference.identity.owner.conversation_id, &conv_id) => {
                    match crate::daemon::dispatch_command(
                        &store, &suite, "read_ui_surface_revision",
                        &json!({"identity": reference.identity, "revision": reference.revision}),
                    ) {
                        Ok(snap) => reply_ok(req, &wrap_or_key(&store, host_id, paired, "snapshot", snap), crypto_tok),
                        Err((_, e)) => reply(req, 409, &json!({"error": e})),
                    }
                }
                _ => reply_err(req, 400, "invalid_ui_revision_ref", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-changes") => {
            let conv_id = conv_path_id(p, "/ui-surface-changes");
            let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            let identity = payload.get("identity").cloned().and_then(|v| serde_json::from_value::<UiSurfaceIdentity>(v).ok());
            match identity {
                Some(id) if nola_types::same_session_id(&id.owner.conversation_id, &conv_id) => {
                    match crate::daemon::dispatch_command(
                        &store, &suite, "read_ui_surface_changes",
                        &json!({"identity": id, "base_revision": payload.u64_any(&["base_revision"])}),
                    ) {
                        Ok(update) => reply_ok(req, &wrap_or_key(&store, host_id, paired, "update", update), crypto_tok),
                        Err((_, e)) => reply(req, 409, &json!({"error": e})),
                    }
                }
                _ => reply_err(req, 400, "invalid_ui_changes_query", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-preview") => {
            let conv_id = conv_path_id(p, "/ui-surface-preview");
            let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            match serde_json::from_value::<UiDraftPreviewInput>(payload.clone()) {
                Ok(input) if nola_types::same_session_id(&input.identity.owner.conversation_id, &conv_id) => {
                    match crate::daemon::dispatch_command(&store, &suite, "preview_ui_surface", &payload) {
                        Ok(preview) => reply_ok(req, &wrap_or_key(&store, host_id, paired, "preview", preview), crypto_tok),
                        Err((_, e)) => reply(req, 409, &json!({"error": e})),
                    }
                }
                _ => reply_err(req, 400, "invalid_ui_preview_input", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-interactions") => {
            let conv_id = conv_path_id(p, "/ui-interactions");
            let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            let queued_submission_id = payload.str_non_empty(&["submission_id", "submissionId", "request_id", "requestId"])
                .map(ToString::to_string).unwrap_or_else(new_id);
            let interaction_val = payload.get("interaction").filter(|v| v.is_object())
                .map(|inner| inner.get("interaction").filter(|v| v.is_object()).cloned().unwrap_or_else(|| inner.clone())).unwrap_or(payload);
            let reply_ui_err = |request, status: u16, status_str: &str, msg: &str| {
                let err_payload = json!({"status": status_str, "message": msg, "error": msg});
                if paired {
                    reply_ok(request, &wrap_paired_envelope(&store, host_id, err_payload), crypto_tok);
                } else { reply(request, status, &err_payload); }
            };
            match serde_json::from_value::<UiInteraction>(interaction_val) {
                Ok(interaction) if nola_types::same_session_id(&interaction.identity.owner.conversation_id, &conv_id) => {
                    let queue_key = body["client_id"].as_str().filter(|c| paired && !c.is_empty())
                        .map(|client| paired_ui_queue_key(&conv_id, client));
                    match commit_ui_submission(&store, &interaction, queue_key.as_deref().map(|key| (key, queued_submission_id.as_str()))) {
                        Ok(committed) => {
                            let receipt_sub_id = committed.action_id.as_ref().map(|_| queued_submission_id);
                            let mut inner = json!({
                                "status": "committed", "uiAction": committed.model_action(),
                                "snapshot": committed.snapshot, "dataModel": committed.data_model,
                                "actionId": committed.action_id, "summary": committed.summary, "receipt": {
                                "snapshot": committed.snapshot, "submission_text": committed.submission_text,
                                "queued_submission_id": receipt_sub_id, "action_id": committed.action_id }
                            });
                            if let Some(ref client_dm) = committed.a2ui_client_data_model { inner["a2uiClientDataModel"] = client_dm.clone(); }
                            let resp_val = if paired { wrap_paired_envelope(&store, host_id, inner) } else { inner };
                            reply_ok(req, &resp_val, crypto_tok);
                        }
                        Err(e) => {
                            let is_conflict = e.contains("revision conflict") || e.contains("generation conflict");
                            reply_ui_err(req, if is_conflict { 409 } else { 422 }, if is_conflict { "conflict" } else { "rejected" }, &e);
                        }
                    }
                }
                _ => reply_ui_err(req, 400, "rejected", "invalid_ui_interaction"),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/truncate") => {
            let conv_id = conv_path_id(p, "/truncate");
            if conversation_runtime.is_conversation_active(&conv_id) {
                return reply_err_msg(req, 409, "active_run_in_progress", "cannot truncate while a run is active", crypto_tok);
            }
            let boundary = match parse_message_boundary(&body) {
                Ok(Some(seq)) => seq,
                outcome => return reply(req, 400, &json!({"error": outcome.err().unwrap_or("missing_message_boundary")})),
            };
            let keep_message = body.bool_any(&["keepMessage", "keep_message"]).unwrap_or(false);
            match store.truncate_at(&conv_id, boundary, keep_message) {
                Ok((from_seq, deleted)) => reply(req, 200, &json!({"ok": true, "deletedEvents": deleted, "fromSeq": from_seq})),
                Err(e) => reply(req, if e.is_missing_row() { 404 } else { 500 }, &json!({"error": e.to_string()})),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/compact") => {
            let conv_id = conv_path_id(p, "/compact");
            if conversation_runtime.is_conversation_active(&conv_id) {
                return reply_err_msg(req, 409, "active_run_in_progress", "cannot compact while a run is active", crypto_tok);
            }
            let cfg = load_active_config(&store);
            let llm = LlmClient::new(120).ok();
            let sess = crate::runtime_state::get_session_case_insensitive(&store, &conv_id).ok().flatten();
            let route = crate::conversation_model::stored_route(&store, &cfg, sess.as_ref())
                .or_else(|_| resolve_model_route(&cfg))
                .ok()
                .map(|mut r| {
                    crate::config::ensure_fresh_route_credentials(&store, &mut r);
                    r
                });
            match compact_session_now(&store, llm.as_ref(), route.as_ref(), &conv_id) {
                Ok(mut report) => {
                    let before = report["before_messages"].as_u64().unwrap_or_default();
                    let after = report["after_messages"].as_u64().unwrap_or_default();
                    let ctx = crate::daemon::context::build_context_usage_json(
                        &store, &conv_id, report["checkpoint_revision"].as_i64().unwrap_or_default(),
                    );
                    report["context"] = json!({
                        "used_tokens": ctx["used_tokens"], "context_window_tokens": ctx["context_window_tokens"],
                        "usage_percent": ctx["usage_percent"],
                        "replaced_item_count": before.saturating_sub(after), "remaining_item_count": after,
                    });
                    reply_ok(req, &wrap_paired_result(&store, host_id, &body, report), crypto_tok);
                }
                Err(e) => reply(req, 500, &json!({"error": e})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/goal") => {
            let conv_id = conv_path_id(p, "/goal");
            let wire_id = strip_id(p, "/api/chat/conversations/", "/goal");
            match store.with_read_snapshot(|view| crate::conversation_goals::snapshot(view, &conv_id)) {
                Ok(goal) => reply(req, 200, &json!({
                    "ok": true, "conversationId":wire_id, "source_host_id":host_id,
                    "source_store_epoch":ensure_source_store_epoch(&store),
                    "goal": goal.current, "goalProjection": goal.projection
                })),
                Err(err) => reply(req, 500, &json!({"error": err.to_string()})),
            }
        }
        (Method::Post, p) | (Method::Put, p) if (p.starts_with("/api/chat/conversations/") && p.ends_with("/goal"))
                || p == "/api/chat/agent/v2/goal" => {
            let conv_id = if p == "/api/chat/agent/v2/goal" {
                body.str_or(&["conversation_id", "conversationId"], "default").to_string()
            } else { strip_id(p, "/api/chat/conversations/", "/goal") };
            let (status, payload) = handle_conversation_goal_control(&store, &suite, host_id, &conv_id, &body);
            reply(req, status, &payload);
        }
        (Method::Delete, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/goal") => {
            let conv_id = conv_path_id(p, "/goal");
            if body.str_any(&["expected_host_id"]).is_some_and(|id| id != host_id) {
                return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
            }
            if body.str_any(&["expected_source_store_epoch"]).is_some_and(|id| id != ensure_source_store_epoch(&store)) {
                return reply_err(req, 409, "source_store_epoch_mismatch", crypto_tok);
            }
            match crate::conversation_goals::clear(&store, &conv_id, &body) {
                Ok(()) => reply(req, 200, &json!({"ok": true, "deleted": true})),
                Err((code, _)) => reply_err(req, if code == "storage_error" { 500 } else { 409 }, code, crypto_tok),
            }
        }
        (Method::Post, p) if (p.starts_with("/api/chat/conversations/") && p.ends_with("/device-tool"))
                || p == "/api/chat/agent/v2/device-tool" => {
            let conv_id = if p == "/api/chat/agent/v2/device-tool" {
                let raw = body.str_or(&["conversation_id", "conversationId", "session_id"], "default");
                crate::runtime_state::resolve_canonical_session_id(&store, raw)
            } else { conv_path_id(p, "/device-tool") };
            let req_id = body.str_any(&["request_id", "requestId", "call_id", "callId", "tool_call_id"]).map(str::trim).unwrap_or("").to_string();
            let matches_owner = ["session_id", "conversation_id", "conversationId"].iter()
                .all(|key| body.get(key).is_none_or(|v| v.as_str().is_some_and(|id| nola_types::same_session_id(id, &conv_id))));
            let resolved = matches_owner && body.get("host_id").is_none_or(|id| id == host_id)
                && !req_id.is_empty() && pending_interactions.resolve_device_tool(Some(&conv_id), &req_id, body.clone());
            if resolved {
                let _ = store.append_event(&conv_id, "device_tool_result", json!({
                    "request_id": req_id, "resolved": true, "ok": body.bool_any(&["ok"]).unwrap_or(true),
                    "tool": body.val_any(&["tool_name", "tool", "name"]).cloned().unwrap_or(Value::Null)
                }), 50_000);
            }
            reply(req, if resolved { 200 } else { 409 }, &json!({
                "ok": resolved, "resolved": resolved, "request_id": req_id, "conversation_id": conv_id, "source_host_id": host_id
            }));
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/tasks") => {
            let conv_id = conv_path_id(p, "/tasks");
            let locale = parse_query_str(query, "locale").as_deref().map(crate::tui::i18n::TuiLocale::from_lang_str).unwrap_or_else(|| reader_locale(&req));
            match crate::runtime_state::conversation_task_list(&store, &conv_id, Some(locale)) {
                Ok(list) => reply(req, 200, &json!({
                    "conversationId": conv_id, "tasks": list.tasks, "todos": list.todos
                })),
                Err(error) => reply_err_msg(req, 500, "storage_error", error.to_string(), crypto_tok),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/tasks/events") => {
            let conv_id = strip_id(p, "/api/chat/conversations/", "/tasks/events");
            if parse_query_str(query, "conversationId").is_some_and(|expected| !nola_types::same_session_id(&expected, &conv_id)) {
                return reply_err(req, 409, "conversation_identity_mismatch", crypto_tok);
            }
            let has_after_cursor = parse_query_str(query, "afterCursor").is_some() || parse_query_str(query, "after_cursor").is_some();
            let after_cursor = parse_query_i64(query, "after")
                .or_else(|| parse_query_i64(query, "afterCursor"))
                .or_else(|| parse_query_i64(query, "after_cursor"))
                .or_else(|| parse_query_i64(query, "after_seq"))
                .or_else(|| header_value(&req, "last-event-id").and_then(|s| s.trim().parse::<i64>().ok())).unwrap_or(0);
            let timeout_ms = parse_query_i64(query, "timeoutMs").or_else(|| parse_query_i64(query, "timeout_ms")).map(|v| v.clamp(50, 30_000) as u64);
            let oneshot = parse_query_str(query, "oneshot").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let task_locale = parse_query_str(query, "locale").as_deref().map(crate::tui::i18n::TuiLocale::from_lang_str).unwrap_or_else(|| reader_locale(&req));
            stream_conversation_task_events(req, store.clone(), conv_id, after_cursor, oneshot, timeout_ms, raw_path.starts_with("/api/mobile/") || has_after_cursor,
                Some(task_locale), crypto_tok.map(ToString::to_string));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.contains("/tasks/") && p.ends_with("/stop") => {
            let rest = p.trim_start_matches("/api/chat/conversations/").trim_end_matches("/stop");
            let Some((raw_conv, raw_task)) = rest.split_once("/tasks/") else {
                return reply(req, 400, &json!({"ok": false, "error": "invalid_task_stop_path"}));
            };
            let (conv_id, task_id) = (percent_decode_path(raw_conv), percent_decode_path(raw_task));
            let paired = is_paired_task_cancellation_body(&body) || raw_path.starts_with("/api/mobile/");
            let (status, receipt) = handle_paired_task_cancellation(
                &store, &suite, conversation_runtime, Some(subagent_manager), host_id, &conv_id, Some(&task_id), &body,
            );
            let payload = if paired || status != 200 || receipt.str_any(&["status"]) == Some("stopped") {
                receipt
            } else {
                json!({"ok": true, "stopped": receipt["terminal"], "cancelled": receipt["state"] == "cancelled",
                       "cancelRequested": receipt["cancelRequested"], "conversationId": conv_id, "taskId": task_id})
            };
            reply(req, status, &payload);
        }
        (Method::Get, p) | (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/progress") => {
            let wire_id = strip_id(p, "/api/chat/conversations/", "/progress");
            let expected_host = query_or_body_str(query, &body, "expected_host_id");
            if expected_host.as_deref().is_some_and(|host| host != host_id) {
                return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
            }
            if query_or_body_str(query, &body, "expected_source_store_epoch")
                .is_some_and(|epoch| epoch != ensure_source_store_epoch(&store))
            {
                return reply_err(req, 409, "source_store_epoch_mismatch", crypto_tok);
            }
            if query_or_body_str(query, &body, "conversation_id")
                .is_some_and(|owner| !nola_types::same_session_id(&owner, &wire_id))
            {
                return reply_err(req, 409, "conversation_identity_mismatch", crypto_tok);
            }
            if expected_host.is_some() {
                let include_tasks = parse_query_str(query, "include_tasks").as_deref() == Some("1") || body["include_tasks"] == true;
                let locale = query_or_body_str(query, &body, "locale").as_deref().map(crate::tui::i18n::TuiLocale::from_lang_str).unwrap_or_else(|| reader_locale(&req));
                let mut payload = match crate::runtime_state::inspector_projection(&store, &wire_id, include_tasks, Some(locale)) {
                    Ok(value) => value,
                    Err(error) => return reply_err_msg(req, 500, "storage_error", error.to_string(), crypto_tok),
                };
                payload["source_host_id"] = json!(host_id);
                return reply(req, 200, &payload);
            }
            let follow = follow_live(&crate::runtime_state::resolve_canonical_session_id(&store, &wire_id));
            let (conv_id, checklist, goals) = match store.with_read_snapshot(|view| {
                let session = crate::runtime_state::session_in_snapshot(view, &wire_id)?;
                let owner = session.map_or_else(|| wire_id.clone(), |s| s.id);
                let checklist = nola_engine::planning::session_todos_snapshot(view, &owner)?;
                let goals = crate::conversation_goals::snapshot(view, &owner)?;
                Ok((owner, checklist, goals))
            }) {
                Ok(value) => value,
                Err(error) => return reply_err_msg(req, 500, "storage_error", error.to_string(), crypto_tok),
            };
            let crate::conversation_goals::GoalSnapshot { current: goal, projection: goal_projection } = goals;
            {
                let todos = checklist.raw;
                let event_count = store.count_events(&conv_id).unwrap_or(0);
                let mut snap = conversation_runtime.snapshot(&conv_id);
                crate::approval_words::describe_waiting(&mut snap.pending_interactions, reader_locale(&req));
                let (needs_resp, pending_perm, pending_q) = pending_prompts(&snap.pending_interactions);
                let mut payload = json!({
                    "ok": true, "conversationId": conv_id, "source_host_id": host_id,
                    "active": conversation_runtime.is_conversation_active(&conv_id),
                    "needsResponse": needs_resp, "pendingPermission": pending_perm, "pendingQuestion": pending_q,
                    "pending_interactions": snap.pending_interactions,
                    "todos": todos, "plan": load_session_plan(&store, &conv_id), "planMode": is_plan_mode(&store, &conv_id), "goal": goal,
                    "goal_projection": goal_projection, "usage": session_usage_json(&store, &conv_id), "eventCount": event_count,
                    "follow": follow
                });
                if let Some(lt) = snap.live_turn {
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("run_id".into(), json!(lt.run_id));
                        obj.insert("text".into(), json!(lt.text));
                        obj.insert("reasoning".into(), json!(lt.reasoning));
                        obj.insert("reply_progress".into(), json!(lt.reply_progress));
                        obj.insert("toolCalls".into(), json!(lt.tool_calls.iter().map(|t| t.to_legacy_web_json()).collect::<Vec<_>>()));
                        obj.insert("stage".into(), json!(lt.stage));
                        if let Some(backend) = lt.execution_backend { obj.insert("execution_backend".into(), json!(backend)); }
                        if !lt.model.is_empty() { obj.insert("model".into(), json!(lt.model)); }
                        if let Some(attr) = lt.reply_attribution.filter(|a| a.kind != nola_types::ReplyAttributionKind::Nola) {
                            obj.insert("reply_attribution".into(), json!(attr));
                        }
                    }
                }
                reply(req, 200, &payload);
            }
        }
        (Method::Get, p) | (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/observe") => {
            let conv_id = conv_path_id(p, "/observe");
            let expected_host_q = query_or_body_str(query, &body, "expected_host_id");
            let client_id_q = query_or_body_str(query, &body, "client_id");
            if expected_host_q.is_some() || client_id_q.is_some() {
                if expected_host_q.as_deref().is_some_and(|h| h != host_id) {
                    reply_err(req, 409, "host_mismatch", crypto_tok);
                } else {
                    let client_id = client_id_q.unwrap_or_else(|| "nola-client".into());
                    let expected_run_id = query_or_body_str(query, &body, "expected_run_id");
                    let expected_asst_id = query_or_body_str(query, &body, "assistant_message_id");
                    match paired_run_observation(&store, host_id, &conv_id, &client_id, expected_run_id.as_deref(), expected_asst_id.as_deref(), conversation_runtime, reader_locale(&req)) {
                        Ok(observation) => reply_ok(req, &observation, crypto_tok),
                        Err(error) => reply(req, 409, &json!({"error": error})),
                    }
                }
            } else {
                let events = match store.events_after(&conv_id, 0, 500) { Ok(EventPage::Events(ev)) => ev, _ => Vec::new() };
                let latest_seq = events.last().map(|e| e.seq).unwrap_or(0);
                let recent: Vec<Value> = events.iter().rev().take(50).rev().filter_map(|e| serde_json::to_value(e).ok()).collect();
                let mut snap = conversation_runtime.snapshot(&conv_id);
                crate::approval_words::describe_waiting(&mut snap.pending_interactions, reader_locale(&req));
                let (needs_resp, pending_perm, pending_q) = pending_prompts(&snap.pending_interactions);
                let mut payload = json!({
                    "ok": true, "conversationId": conv_id, "source_host_id": host_id, "source_store_epoch": ensure_source_store_epoch(&store),
                    "active": conversation_runtime.is_conversation_active(&conv_id),
                    "needsResponse": needs_resp, "pendingPermission": pending_perm, "pendingQuestion": pending_q,
                    "pending_interactions": snap.pending_interactions,
                    "latestSeq": latest_seq, "eventCount": events.len(),
                    "todos": load_session_todos(&store, &conv_id), "plan": load_session_plan(&store, &conv_id),
                    "planMode": is_plan_mode(&store, &conv_id),
                    "goal": current_conversation_goal(&store, &conv_id).unwrap_or(Value::Null), "recentEvents": recent
                });
                if let Some(lt) = snap.live_turn {
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("run_id".into(), json!(lt.run_id));
                        obj.insert("text".into(), json!(lt.text));
                        obj.insert("reasoning".into(), json!(lt.reasoning));
                        obj.insert("reply_progress".into(), json!(lt.reply_progress));
                        obj.insert("toolCalls".into(), json!(lt.tool_calls.iter().map(|t| t.to_legacy_web_json()).collect::<Vec<_>>()));
                        obj.insert("stage".into(), json!(lt.stage));
                        if let Some(backend) = lt.execution_backend { obj.insert("execution_backend".into(), json!(backend)); }
                        if !lt.model.is_empty() { obj.insert("model".into(), json!(lt.model)); }
                        if let Some(attr) = lt.reply_attribution.filter(|a| a.kind != nola_types::ReplyAttributionKind::Nola) {
                            obj.insert("reply_attribution".into(), json!(attr));
                        }
                    }
                }
                reply_ok(req, &payload, crypto_tok);
            }
        }
        (Method::Get, p) | (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/recall") => {
            let conv_id = conv_path_id(p, "/recall");
            let recall_body = if method == Method::Get {
                let mut m = serde_json::Map::new();
                if let Some(q) = parse_query_str(query, "q").or_else(|| parse_query_str(query, "query")) { m.insert("query".into(), json!(q)); }
                if let Some(lim) = parse_query_i64(query, "limit") { m.insert("limit".into(), json!(lim)); }
                if let Some(fs) = parse_query_i64(query, "from_seq").or_else(|| parse_query_i64(query, "fromSeq")) { m.insert("from_seq".into(), json!(fs)); }
                Value::Object(m)
            } else { body.clone() };
            reply_ok(req, &handle_conversation_recall(&store, &conv_id, &recall_body), crypto_tok);
        }
        (Method::Get | Method::Head, p) if p.starts_with("/api/chat/conversations/") && p.contains("/artifacts/") => {
            let Some((raw_conv, raw_art)) = p.trim_start_matches("/api/chat/conversations/").split_once("/artifacts/")
            else {
                return reply(req, 404, &json!({"error": "artifact_not_found"}));
            };
            let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &percent_decode_path(raw_conv));
            let artifact_id = percent_decode_path(raw_art);
            serve_conversation_artifact(req, &store, &conv_id, &artifact_id);
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/artifacts") => {
            let conv_id = conv_path_id(p, "/artifacts");
            match collect_conversation_artifacts(&store, &conv_id) {
                Ok(items) => reply(req, 200, &json!({"ok": true, "conversationId": conv_id, "count": items.len(), "artifacts": items})),
                Err(e) => reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = conv_path_id(p, "/plan");
            reply(req, 200, &json!({
                "ok": true, "conversationId": conv_id, "planMode": is_plan_mode(&store, &conv_id),
                "plan": load_session_plan(&store, &conv_id), "todos": load_session_todos(&store, &conv_id)
            }));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = conv_path_id(p, "/plan");
            let (status, payload) = handle_conversation_plan(&store, &conv_id, &body);
            reply(req, status, &payload);
        }
        (Method::Post, "/api/auxiliary/prepare") | (Method::Post, "/api/auxiliary/admit") | (Method::Post, "/api/auxiliary/invoke")
        | (Method::Post, "/api/auxiliary/inspect") | (Method::Post, "/api/auxiliary/cancel") => {
            let (status, payload) = handle_auxiliary_dispatch(&store, &suite, host_id, path.trim_start_matches("/api/auxiliary/"), &body);
            reply(req, status, &payload);
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") => {
            let raw_id = conv_path_id(p, "/data-sources");
            let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &raw_id);
            match crate::web_api::conversation_source_items(&store, &conv_id) {
                Ok(items) => reply_ok(req, &json!({"items":items}), crypto_tok),
                Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
            }
        }
        (Method::Get, "/api/workspace/directories") => {
            let requested = parse_query_str(query, "path");
            match crate::web_api::list_host_workspace_directories(&store, &suite, requested.as_deref()) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((code, message)) => reply(req, code_http_status(code), &json!({"error": code, "message": message})),
            }
        }
        (Method::Patch, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/workspace") => {
            let conv_id = conv_path_id(p, "/workspace");
            let paired = has_expected_host_id(&body);
            if paired && body.str_any(&["expected_host_id"]) != Some(host_id) {
                return reply_err(req, 409, "host_identity_mismatch", crypto_tok);
            }
            let raw_ws = body.str_any(&["workspace_root", "workspaceRoot", "path"]).map(str::trim).unwrap_or("");
            let reset = raw_ws.is_empty() || raw_ws.eq_ignore_ascii_case("default");
            let resolved = if reset {
                crate::web_api::host_effective_default_workspace(&store, &suite)
            } else {
                match crate::web_api::validate_host_workspace_directory(&store, &suite, raw_ws) {
                    Ok(path) => path,
                    Err((code, message)) => return reply(req, code_http_status(code), &json!({"error": code, "message": message})),
                }
            };
            let sess = match crate::runtime_state::assign_workspace(
                &store, &conv_id, resolved.display().to_string(), paired && !reset && handoff_key.is_none(),
            ) {
                Ok(sess) => sess,
                Err((code, msg)) => return reply_err_msg(req, code_http_status(code), code, msg, crypto_tok),
            };
            reply(req, 200, &json!({
                "ok": true, "conversation_id": sess.id, "workspace_root": sess.workspace_root,
                "is_scratch_workspace": crate::web_api::is_scratch_workspace_path(&resolved)
            }));
        }
        (Method::Patch | Method::Post | Method::Put, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") => {
            let id = conv_path_id(p, "/data-sources");
            let owner = crate::runtime_state::resolve_canonical_session_id(&store, &id);
            let locale = reader_locale(&req);
            let patch = req.method() == &Method::Patch;
            let result = if patch {
                match (body["sourceId"].as_str().filter(|id| !id.is_empty()), body["enabled"].as_bool()) {
                    (Some(id), Some(enabled)) => crate::set_conversation_source(&store, &suite, &owner, id, enabled, locale),
                    _ => Err(("invalid_argument", crate::reasons::explain("Expected sourceId and enabled", locale))),
                }
            } else {
                let cloud = crate::conversation_model::discloses_to_cloud(&store, Some(&owner), None);
                nola_modules::source_access::replace_conversation_bindings_for_model(&store, &owner, &body, cloud)
                    .map_err(|(code, message)| (code, crate::reasons::explain(&message, locale)))
            };
            match result {
                Ok(()) if patch => {
                    // A committed change stays successful if the refresh fails.
                    let items = crate::web_api::conversation_source_items(&store, &owner).ok();
                    reply_ok(req, &json!({"ok": true, "items": items}), crypto_tok)
                }
                Ok(()) => reply_ok(req, &json!({"ok": true, "sources": body}), crypto_tok),
                Err((code, message)) => reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/resources") => {
            let conv_id = conv_path_id(p, "/resources");
            match collect_conversation_resources(&store, &conv_id) {
                Ok(resources) => reply(req, 200, &json!({"conversationId": conv_id, "resources": resources})),
                Err(e) => reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/resources") => {
            let conv_id = conv_path_id(p, "/resources");
            use crate::conversation_resources::{metadata, upload, UploadFailure};
            match upload(&store, &conv_id, &body) {
                Ok(record) => {
                    let id = record.str_or(&["resource_id"], "").to_owned();
                    let meta = resource_preview(&conv_id, metadata(record, &conv_id, &id));
                    reply_ok(req, &meta, crypto_tok)
                }
                Err(error) => {
                    use crate::turn_attachments::{INVALID_UPLOAD, STAGING_FAILED};
                    let (status, code, reason) = match error {
                        UploadFailure::Invalid => (400, "invalid_resource", INVALID_UPLOAD),
                        UploadFailure::Reserved => (409, "invalid_resource", INVALID_UPLOAD),
                        UploadFailure::Storage => (500, "storage_error", STAGING_FAILED),
                    };
                    let reason = crate::reasons::explain(reason, reader_locale(&req));
                    reply_err_msg(req, status, code, reason, crypto_tok)
                }
            }
        }
        (Method::Get | Method::Head, p) if p.starts_with("/api/chat/conversations/") && p.contains("/resources/") => {
            let Some((raw_conv, raw_res)) = p.trim_start_matches("/api/chat/conversations/").split_once("/resources/") else {
                return reply_err(req, 404, "resource_not_found", crypto_tok);
            };
            let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &percent_decode_path(raw_conv));
            let resource_id = percent_decode_path(raw_res);
            let found = match crate::conversation_resources::find(&store, &conv_id, &resource_id) {
                Ok(Some(record)) => record,
                Ok(None) | Err(nola_store::StoreError::Conflict(_)) => {
                    return reply(req, 404, &json!({"error": "resource_not_found", "resource_id": resource_id}));
                }
                Err(e) => return reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok),
            };
            let mime = found.str_non_empty(&["mimeType", "mime_type"]).unwrap_or("application/octet-stream");
            let display_name = found.str_non_empty(&["displayName", "filename", "name"]).unwrap_or("document");
            if let Some(raw_bytes) = crate::conversation_resources::raw_bytes(&found) {
                let mime_lc = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                let safe_inline = matches!(
                    mime_lc.as_str(),
                    "application/pdf"
                        | "image/png"
                        | "image/jpeg"
                        | "image/webp"
                        | "image/gif"
                        | "video/mp4"
                        | "video/webm"
                        | "video/quicktime"
                        | "text/plain"
                );
                let served_mime = if safe_inline { mime_lc.as_str() } else { "application/octet-stream" };
                let ct = Header::from_bytes(&b"Content-Type"[..], served_mime.as_bytes()).unwrap();
                let cd = disposition_header(display_name, safe_inline);
                let nosniff = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap();
                let csp = Header::from_bytes(&b"Content-Security-Policy"[..], &b"default-src 'none'; sandbox"[..]).unwrap();
                let total = raw_bytes.len() as u64;
                respond_with_ranges(req, vec![ct, cd, nosniff, csp], total, std::io::Cursor::new(raw_bytes));
            } else {
                let id = found.str_or(&["resourceId", "resource_id", "id"], &resource_id).to_owned();
                let meta = crate::conversation_resources::metadata(found, &conv_id, &id);
                reply_ok(req, &resource_preview(&conv_id, meta), crypto_tok)
            }
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages/receipt") => {
            let conv_id = conv_path_id(p, "/messages/receipt");
            reply_ok(req, &handle_task_guidance_http(&store, host_id, &conv_id, &body, true), crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages") => {
            let conv_id = conv_path_id(p, "/messages");
            let is_mobile = raw_path.starts_with("/api/mobile/");
            if is_assistant_journal_operation(&body) {
                return match handle_assistant_journal_http(&store, &suite, host_id, &body, is_mobile) {
                    Ok(payload) => reply_ok(req, &payload, crypto_tok),
                    Err((code, msg)) => reply(req, 400, &json!({"error": code, "message": msg})),
                };
            }
            if body.str_any(&["operation"]) == Some("task_child_window") {
                let child_conv_id = body.pointer("/destination/child_conversation_id")
                    .or_else(|| body.pointer("/destination/childConversationID")).or_else(|| body.get("child_conversation_id"))
                    .or_else(|| body.get("conversation_id")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(&conv_id);
                let query_args = json!({
                    "conversation_id": child_conv_id, "before_ordinal": body.get("before_ordinal").cloned().unwrap_or(Value::Null),
                    "limit": body.get("limit").cloned().unwrap_or_else(|| json!(80)), "locale": reader_locale(&req).code()
                });
                return match crate::daemon::dispatch_command(&store, &suite, "load_conversation_projection_window_v1", &query_args) {
                    Ok(window) => {
                        let payload = if is_mobile || has_expected_host_id(&body) || is_paired_journal_operation(&body) {
                            wrap_paired_envelope(&store, host_id, window)
                        } else { window };
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Err((code, msg)) => reply(req, 400, &json!({"error": code, "message": msg})),
                };
            }
            if is_task_guidance_post(&body, accepts_sse) {
                let receipt_only = body.bool_any(&["receipt_only", "receiptOnly"]).unwrap_or(false);
                return reply_ok(req, &handle_task_guidance_http(&store, host_id, &conv_id, &body, receipt_only), crypto_tok);
            }
            if is_messages_read_post_with_accept(&body, accepts_sse) {
                // Paired clients rendering history do not consume the raw event journal.
                if body.get("messages_only").and_then(Value::as_bool) == Some(true) {
                    let inner = json!({
                        "conversationId": conv_id, "hasMore": false,
                        "messages": crate::web_api::reconstruct_v2_messages_only(&store, &conv_id)
                    });
                    return reply_ok(req, &wrap_paired_result(&store, host_id, &body, inner), crypto_tok);
                }
                let (messages, events) = reconstruct_v2_messages(&store, &conv_id);
                let latest_seq = events.last().and_then(|e| e.i64_any(&["seq"])).unwrap_or(0);
                let inner = json!({
                    "conversationId": conv_id, "messages": messages, "events": events,
                    "usage": session_usage_json(&store, &conv_id), "hasMore": false, "projectionRevision": 1, "eventSequence": latest_seq
                });
                return reply_ok(req, &wrap_paired_result(&store, host_id, &body, inner), crypto_tok);
            }
            if let Some(perm) = body.str_any(&["permissionProfile", "permission_profile"]) {
                if let Err(err) = PermissionProfile::parse_strict(perm) {
                    return reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                }
            }
            let caller = turn_caller(&req);
            handle_sse_chat_turn(req, &state, &conv_id, body, caller);
        }
        (Method::Get, p) if p.strip_prefix("/api/chat/conversations/").is_some_and(|r| !r.contains('/')) => {
            let id = conv_path_id(p, "");
            match store.get_session(&id) {
                Ok(Some(sess)) => {
                    let conv = if parse_query_str(query, "header_only").as_deref() == Some("true") {
                        crate::web_api::session_header_json(&store, &sess)
                    } else { session_to_conversation_json(&store, &sess) };
                    reply_ok(req, &conv, crypto_tok);
                }
                Ok(None) => reply_err(req, 404, "conversation_not_found", crypto_tok),
                Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
            }
        }
        (Method::Patch | Method::Post, p) if p.strip_prefix("/api/chat/conversations/").is_some_and(|r| !r.contains('/')) => {
            let id = conv_path_id(p, "");
            if method == Method::Post && body.get("identity").is_some_and(Value::is_object)
                && (body.get("request_digest").is_some_and(Value::is_string) || body.str_any(&["operation"]) == Some("prepare"))
            {
                let paired_mobile = req_authenticated && (header_value(&req, "x-nola-mobile-auth").is_some() || is_relay_ingress);
                let receipt = handle_remote_submission_reconciliation(
                    &store, conversation_runtime, host_id, &id, &body, paired_mobile, reader_locale(&req),
                );
                if let Some(err_code) = receipt["error"].as_str() {
                    let status = match err_code {
                        "storage_error" => 500,
                        "bot_paused" | "forbidden" => 403,
                        _ => 409,
                    };
                    let _ = respond_api_json(req, status, &receipt, crypto_tok);
                    return;
                }
                let paired = raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body) || is_paired_journal_operation(&body);
                return reply_ok(req, &if paired { wrap_paired_envelope(&store, host_id, receipt) } else { receipt }, crypto_tok);
            }
            if method == Method::Post && is_read_only_post(&body) {
                return match store.get_session(&id) {
                    Ok(Some(sess)) => reply_ok(req, &wrap_paired_result(&store, host_id, &body, session_to_conversation_json(&store, &sess)), crypto_tok),
                    Ok(None) => reply_err(req, 404, "conversation_not_found", crypto_tok),
                    Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
                };
            }
            let mut patch = json!({});
            for field in ["title", "selectedModelId", "selectedModelSource", "isPinned", "isArchived"] {
                if let Some(value) = body.get(field) { patch[field] = value.clone(); }
            }
            // A title PATCH compares the title revision. Passing expectedRevision in
            // the configuration patch would compare the independent configurationRevision.
            let mut rename = None;
            if method == Method::Patch && patch["title"].is_string() {
                let mut expected = None;
                for value in ["expectedRevision", "expected_revision"].iter().filter_map(|key| body.get(*key)) {
                    let Some(revision) = value.as_u64().filter(|v| *v > 0) else {
                        return reply_err(req, 400, "invalid_argument", crypto_tok);
                    };
                    if expected.is_some_and(|prior| prior != revision) {
                        return reply_err(req, 400, "invalid_argument", crypto_tok);
                    }
                    expected = Some(revision);
                }
                rename = Some(crate::runtime_state::TitleEdit {
                    source: "manual", owner: None, expected, updated_at_ms: None, receipt: None,
                });
            }
            match crate::runtime_state::configure_with_settings(
                &store, conversation_runtime, &id, &patch, None, None, rename.as_mut(),
            ) {
                Ok((sess, _)) => {
                    let mut conv = session_to_conversation_json(&store, &sess);
                    // A later rename may already have advanced the projected metadata.
                    if let Some((_, revision)) = rename.and_then(|edit| edit.receipt) {
                        conv["revision"] = json!(revision);
                    }
                    let payload = if method == Method::Post { wrap_paired_result(&store, host_id, &body, conv) } else { conv };
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(("revision_conflict", detail)) => {
                    let mut conflict = serde_json::from_str::<Value>(&detail).unwrap_or_else(|_| json!({}));
                    conflict["error"] = json!("revision_conflict");
                    let _ = respond_api_json(req, 409, &conflict, crypto_tok);
                }
                Err((code, message)) => reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
            }
        }
        (Method::Delete, p) if p.strip_prefix("/api/chat/conversations/").is_some_and(|r| !r.contains('/')) => {
            let id = conv_path_id(p, "");
            match crate::runtime_state::delete_conversation_control_state(&store, conversation_runtime, &id) {
                Ok(_) => {
                    if let Some(mgr) = subagent_manager.lock().unwrap().as_ref().cloned() { mgr.forget_deleted_parent(&id); }
                    browser_manager.close_for_conversation(&id);
                    pty_manager.close_for_conversation(&id);
                    shell_pipeline.close_for_conversation(&id);
                    reply(req, 200, &json!({"ok": true, "deleted": true, "conversationId": id}));
                }
                Err(e) => {
                    let (code, message) = crate::continuity::map_storage(e);
                    reply_err_msg(req, code_http_status(code), code, message, crypto_tok);
                }
            }
        }

        // --- Models & Local Model Runtime ---
        (Method::Get, "/api/model-profiles/presets") => {
            reply(req, 200, &json!({"presets": crate::web_api::canonical_model_provider_presets()}));
        }
        (Method::Get, "/api/models" | "/api/models/config" | "/api/model-profiles") => {
            let mut payload = crate::web_api::build_model_profiles_response_cached(&store);
            if plan_local_trust { chatgpt_plan::add_profiles(&store, &mut payload); }
            payload["llm"]["media_models"] = crate::media_generation::choices(&store, &load_active_config(&store), reader_locale(&req));
            reply(req, 200, &payload);
        }
        (Method::Get, "/api/chatgpt-plan/status")
        | (Method::Post, "/api/chatgpt-plan/start" | "/api/chatgpt-plan/cancel" | "/api/chatgpt-plan/disconnect" | "/api/chatgpt-plan/refresh-models") => {
            if !plan_local_trust { return reply_err(req, 403, "chatgpt_plan_local_only", crypto_tok); }
            reply_pair(req, chatgpt_plan::handle(&store, path.trim_start_matches("/api/chatgpt-plan/"), &body));
        }
        (Method::Post, "/api/models/config" | "/api/model-profiles") => {
            let default_model_obj = body.get("default_model").or_else(|| body.get("defaultModel")).and_then(Value::as_object);
            let conn_id = body.str_non_empty(&["connection_id", "connectionId"])
                .or_else(|| default_model_obj.and_then(|o| o.get("connection").and_then(Value::as_str)).filter(|s| !s.trim().is_empty()))
                .unwrap_or("default")
                .to_string();
            let mut edit = match crate::model_control::edit::ModelConfigEdit::load(&store, &conn_id) {
                Ok(edit) => edit,
                Err((code, _)) => return reply_err(req, code_http_status(code), code, crypto_tok),
            };
            let cfg = &mut edit.cfg;
            let model = body.str_any(&["model", "modelName", "modelId"])
                .or_else(|| default_model_obj.and_then(|o| o.get("model").and_then(Value::as_str)).filter(|s| !s.trim().is_empty()))
                .map(ToString::to_string);
            let clear = body.bool_any(&["clear_api_key", "clearApiKey"]).unwrap_or(false);
            let endpoint = body.str_any(&["endpoint", "baseUrl", "base_url"]).map(ToString::to_string);
            let protocol = body.str_any(&["protocol"]).map(ToString::to_string);
            let api_key = body.str_any(&["api_key", "apiKey"]).map(ToString::to_string);
            let has_default_image_model = body.get("default_image_model").is_some() || body.get("defaultImageModel").is_some();
            let has_default_video_model = body.get("default_video_model").is_some() || body.get("defaultVideoModel").is_some();
            let changes_key = clear || api_key.as_ref().is_some_and(|v| !v.trim().is_empty());
            let has_routing_update = ["default_subagent_model", "defaultSubagentModel", "fast_model", "fastModel", "strong_model", "strongModel"]
                .iter().any(|key| body.get(*key).is_some());
            let has_standalone_slot_update = has_default_image_model || has_default_video_model || has_routing_update;
            let has_conn_update = endpoint.is_some() || protocol.is_some() || model.is_some() || api_key.is_some() || clear;
            let is_chatgpt_plan = conn_id.starts_with("chatgpt-plan:");
            if is_chatgpt_plan && !plan_local_trust {
                return reply_err(req, 403, "chatgpt_plan_local_only", crypto_tok);
            }
            if !is_chatgpt_plan && (has_conn_update || !has_standalone_slot_update) {
                if let Err(code) = cfg.edit_connection(&conn_id, endpoint, protocol, model.as_deref(), api_key, clear) {
                    return reply_err(req, 400, code, crypto_tok);
                }
            }
            let updated_default_model = if let Some(m) = model {
                let normalized_model = if is_chatgpt_plan {
                    m.strip_prefix(&conn_id)
                        .and_then(|r| r.strip_prefix('/').or_else(|| r.strip_prefix(':')))
                        .unwrap_or(&m)
                        .trim()
                        .to_string()
                } else {
                    m
                };
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: conn_id.clone(),
                    model: normalized_model.clone(),
                });
                Some(normalized_model)
            } else {
                None
            };
            if has_default_image_model { crate::config::apply_image_model_value(&body, &mut cfg.llm); }
            if has_default_video_model { crate::config::apply_video_model_value(&body, &mut cfg.llm); }
            if let Some(obj) = body.as_object().filter(|_| has_routing_update) {
                crate::config::apply_subagent_routing_object(obj, &mut cfg.llm);
            }
            if let Err((code, _)) = edit.commit(&store, changes_key, None) {
                reply_err(req, code_http_status(code), code, crypto_tok);
            } else {
                if let Some(ref chosen_model) = updated_default_model {
                    // Keep `product_setting:chat.default_model` in lockstep when an explicit
                    // profile override existed previously so native & Web never diverge.
                    if let Ok(crate::product_settings::ChatDefaultModelSelection::Profile(_)) =
                        crate::product_settings::chat_default_model(&store)
                    {
                        let pid = if is_chatgpt_plan {
                            format!("{conn_id}/{chosen_model}")
                        } else {
                            format!("conn:{conn_id}:{chosen_model}")
                        };
                        let val = json!({"version": 1, "selection": {"kind": "profile", "profile_id": pid}});
                        let _ = crate::product_settings::write(
                            &store,
                            "chat.default_model",
                            Some((val.clone(), val.to_string())),
                            None,
                            false,
                            now_ms(),
                        );
                    }
                }
                sync_web_model_profiles_cache(&store);
                let mut payload = build_model_profiles_response(&store);
                if plan_local_trust { chatgpt_plan::add_profiles(&store, &mut payload); }
                payload["llm"]["media_models"] = crate::media_generation::choices(&store, &load_active_config(&store), reader_locale(&req));
                reply(req, 200, &payload);
            }
        }
        (Method::Post, "/api/model-profiles/catalog/replace") => {
            reply_res(req, crate::model_control::remote::replace_remote_catalog(&store, &body));
        }

        // --- Local Models (Real Hardware, Engine Probe, Process Lifecycle & Recommendations) ---
        (Method::Get, "/api/local-models") => { reply(req, 200, &crate::model_control::local::list_local_models_snapshot(&store, &suite)); }
        (Method::Get, "/api/local-models/search") => {
            let q = parse_query_str(query, "q").or_else(|| parse_query_str(query, "query")).unwrap_or_default();
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let mirror = parse_query_str(query, "mirror");
            match search_hub_models(&q, &eng, mirror.as_deref()) {
                Ok(results) => reply(req, 200, &json!({"ok": true, "query": q, "engine": eng, "results": results, "models": results})),
                Err(e) => reply(req, 400, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Post, "/api/local-models/search") => {
            let (q, eng, src) = (body.str_or(&["query", "q"], ""), body.str_or(&["engine"], "llama.cpp"), body.str_or(&["source"], "huggingface"));
            match crate::model_control::local::search_local_models_response(q, eng, src, body.str_any(&["mirror", "mirror_base"])) {
                Ok(payload) => reply(req, 200, &payload),
                Err(e) => reply(req, 400, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Get, "/api/local-models/hardware") => {
            let hw = probe_hardware();
            let mut out = hw.as_object().cloned().unwrap_or_default();
            out.insert("hardware".into(), hw);
            reply(req, 200, &Value::Object(out));
        }
        (Method::Get, "/api/local-models/engine-status") => {
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let st = probe_engine_status(&eng);
            reply(req, 200, &json!({
                "engineStatus": st, "ready": st.bool_any(&["ready"]).unwrap_or(false), "engines": ["llama.cpp", "ollama", "vllm", "mlx"]
            }));
        }
        (Method::Get, "/api/local-models/setup-engine/status") => {
            let setup_state = current_engine_setup_status();
            let eng = parse_query_str(query, "engine").filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| if setup_state.engine.trim().is_empty() { "llama.cpp".into() } else { setup_state.engine.clone() });
            let engine_status = probe_engine_status(&eng);
            reply(req, 200, &json!({
                "ok": true, "ready": engine_status.bool_any(&["ready"]).unwrap_or(false),
                "engineSetup": setup_state, "engineStatus": engine_status
            }));
        }
        (Method::Post, "/api/local-models/setup-engine/cancel") => {
            if !local_trust { return reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"})); }
            reply(req, 200, &json!({"ok": true, "cancelled": true, "engineSetup": cancel_managed_engine_setup()}));
        }
        (Method::Post, "/api/local-models/setup-engine") => {
            if !local_trust { return reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"})); }
            let eng = body.str_non_empty(&["engine"]).unwrap_or("llama.cpp");
            let opt_in = body.bool_any(&["opt_in_install", "optInInstall", "autoInstall"]).unwrap_or(true);
            let async_mode = body.bool_any(&["async", "asyncMode", "async_mode"]).unwrap_or(true);
            let variant = body.str_non_empty(&["variant", "runtimeVariant", "runtime_variant"]);
            if opt_in && async_mode {
                let engine_setup = start_managed_engine_setup_async(eng, true, variant);
                let engine_status = probe_engine_status(eng);
                let ready = engine_status.bool_any(&["ready"]).unwrap_or(false);
                let failed = engine_setup.status == "failed";
                return reply(req, if failed { 500 } else { 200 }, &json!({
                    "ok": !failed, "async": true, "ready": ready, "installed": ready,
                    "error": engine_setup.error, "message": engine_setup.message,
                    "engineSetup": engine_setup, "engineStatus": engine_status
                }));
            }
            let setup = run_engine_setup_with_opt_in_and_variant(eng, opt_in, variant);
            let ready = setup.bool_any(&["ready"]).unwrap_or(false);
            let err_opt = setup.str_non_empty(&["error"]).map(ToString::to_string);
            let ok = err_opt.is_none() && (!opt_in || ready);
            reply(req, if ok { 200 } else { 500 }, &json!({
                "ok": ok, "ready": ready, "installed": setup.bool_any(&["installed"]).unwrap_or(ready),
                "error": err_opt, "engineStatus": setup.get("status").cloned().unwrap_or(Value::Null),
                "engineSetup": current_engine_setup_status(),
                "steps": setup.get("steps").cloned().unwrap_or_else(|| json!([])),
                "message": setup.get("message").cloned().unwrap_or(Value::Null), "setup": setup
            }));
        }
        (Method::Delete, "/api/local-models/engine-runtime") => {
            if !local_trust { return reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"})); }
            let eng = parse_query_str(query, "engine").or_else(|| body.str_non_empty(&["engine"]).map(ToString::to_string))
                .unwrap_or_else(|| "llama.cpp".into());
            match remove_managed_engine_runtime(&eng) {
                Ok(status) => reply(req, 200, &json!({
                    "ok": true, "removed": true, "engine": status.get("engine").cloned().unwrap_or_else(|| json!(eng)),
                    "ready": status.bool_any(&["ready"]).unwrap_or(false), "engineStatus": status
                })),
                Err(err) => reply(req, 400, &json!({"ok": false, "removed": false, "error": err})),
            }
        }
        (Method::Post, "/api/local-models/install-plan") => {
            reply_res(req, crate::model_control::local::start_local_model_install_plan(&store, &suite, &body));
        }
        (Method::Post, "/api/local-models/cancel") => {
            match ModelDownloadManager::global().cancel_download(&store, body.str_non_empty(&["id", "downloadId", "download_id"])) {
                Ok(res) => {
                    let mut updated = ModelDownloadManager::global().current_status(&store);
                    enrich_download_status_json(&store, &mut updated);
                    reply(req, 200, &json!({"ok": true, "cancelled": true, "result": res, "job": updated}));
                }
                Err(e) => {
                    let lower = e.to_ascii_lowercase();
                    let status = if lower.contains("not found") || lower.contains("invalid") || lower.contains("no active") { 400 } else { 500 };
                    reply(req, status, &json!({"ok": false, "cancelled": false, "error": e}));
                }
            }
        }
        (Method::Post, "/api/local-models/recommend") => reply_ok(req, &crate::model_control::local::recommend_local_models_response(&body), crypto_tok),
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/start") => {
            reply_res(req, crate::model_control::local::start_local_model(&suite, &strip_id(p, "/api/local-models/", "/start"), &body));
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/stop") => {
            match LocalModelProcessManager::global().stop_local_model(&strip_id(p, "/api/local-models/", "/stop")) {
                Ok(res) => reply(req, 200, &json!({"ok": true, "result": res})),
                Err(e) => reply(req, 500, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/select") => {
            reply_res(req, crate::model_control::local::select_local_model(&store, &suite, &strip_id(p, "/api/local-models/", "/select"), &body));
        }
        (Method::Post | Method::Patch, p) if p.starts_with("/api/local-models/") && p.ends_with("/configuration") => {
            match crate::model_control::local::update_local_model_configuration(&store, &suite, &strip_id(p, "/api/local-models/", "/configuration"), &body) {
                Ok(updated) => reply(req, 200, &json!({"ok": true, "model": updated})),
                Err((s, p)) => reply(req, s, &p),
            }
        }
        (Method::Delete, p) if p.starts_with("/api/local-models/") && p.ends_with("/installation") => {
            let id = strip_id(p, "/api/local-models/", "/installation");
            reply(req, 200, &json!({"ok": true, "deleted": delete_local_model_installation(&store, &suite, &id, &managed_local_models_dir()), "id": id}));
        }

        // --- Model Connections, Real Probe, Import & Gateway ---
        (Method::Get, "/api/model-connections") => reply_model_connections(req, &store, &suite, crypto_tok),
        (Method::Post, "/api/model-connections") => {
            let cmd_type = body.str_or(&["type"], "");
            if matches!(cmd_type, "configure_connection_models" | "set_connection_capability_override") {
                let result = if cmd_type == "configure_connection_models" {
                    crate::model_control::profiles::configure(&store, &body, &body, false)
                } else { crate::model_control::profiles::set_connection_capability_override(&store, &body, &body) };
                if let Err((code, message)) = result { return reply_err_msg(req, code_http_status(code), code, message, crypto_tok); }
            } else {
                let conn_id = body.str_non_empty(&["id", "connection_id"]).map(ToString::to_string).unwrap_or_else(new_id);
                let mut edit = match crate::model_control::edit::ModelConfigEdit::load(&store, &conn_id) {
                    Ok(edit) => edit,
                    Err((code, _)) => return reply_err(req, code_http_status(code), code, crypto_tok),
                };
                let cfg = &mut edit.cfg;
                if let Err(code) = cfg.edit_connection(
                    &conn_id,
                    body.str_non_empty(&["base_url", "endpoint"]).map(str::to_owned),
                    body.str_non_empty(&["protocol"]).map(str::to_owned),
                    None,
                    body.str_non_empty(&["api_key", "apiKey"]).map(str::to_owned),
                    false,
                ) {
                    let error = if code == "missing_endpoint" { "invalid_connection" } else { code };
                    return reply_err(req, 400, error, crypto_tok);
                }
                if let Some(name) = body.str_non_empty(&["display_name", "name"]) {
                    cfg.connection_extras.entry(conn_id.clone()).or_default().name = Some(name.to_owned());
                }
                let changes_key = body.str_non_empty(&["api_key", "apiKey"]).is_some();
                if let Err((code, _)) = edit.commit(&store, changes_key, Some("manual")) {
                    return reply_err(req, code_http_status(code), code, crypto_tok);
                }
            }
            sync_web_model_profiles_cache(&store);
            reply_model_connections(req, &store, &suite, crypto_tok);
        }
        (Method::Post, "/api/model-connections/probe") => {
            let probe_res = run_real_model_connection_probe(&store, &suite, &body);
            let status = if probe_res.bool_any(&["ok"]).unwrap_or(false) {
                200
            } else {
                let err_str = probe_res.str_or(&["error"], "");
                if err_str == "model_not_found" || ["missing", "invalid", "blocked", "rejected", "http://"].iter().any(|k| err_str.contains(k)) {
                    400
                } else { 502 }
            };
            reply(req, status, &probe_res);
        }
        (Method::Post, "/api/model-endpoints/discover") => reply_model_discovery(req, &store, &body, None, crypto_tok),
        (Method::Post, p) if p.starts_with("/api/model-endpoints/") && p.ends_with("/discover") => {
            let id = strip_id(p, "/api/model-endpoints/", "/discover");
            reply_model_discovery(req, &store, &body, Some(&id), crypto_tok);
        }
        (Method::Get, p) if p.starts_with("/api/model-endpoints/") && p.ends_with("/credential") => {
            match build_endpoint_credential_response(&store, &strip_id(p, "/api/model-endpoints/", "/credential")) {
                Some(payload) => reply_ok(req, &payload, crypto_tok),
                None => reply_err(req, 404, "endpoint_not_found", crypto_tok),
            }
        }
        (Method::Post | Method::Put, p) if p.starts_with("/api/model-endpoints/") && p.ends_with("/credential") => {
            reply_res(req, crate::model_control::remote::update_endpoint_credential(&store, &strip_id(p, "/api/model-endpoints/", "/credential"), &body));
        }
        (Method::Get, "/api/model-gateway/access") => {
            let access = store.get_kv("model_gateway_access").ok().flatten().unwrap_or_else(|| json!({"revision": 1, "enabled": false}));
            reply_ok(req, &access, crypto_tok);
        }
        (Method::Post, "/api/model-gateway/access") => {
            let revoke = body.bool_any(&["revoke"]).unwrap_or(false);
            let prev_rev = store.get_kv("model_gateway_access").ok().flatten().and_then(|v| v.i64_any(&["revision"])).unwrap_or(1);
            if let Some(expected_rev) = body.i64_any(&["expected_revision", "expectedRevision"]).filter(|&e| e != prev_rev) {
                return reply(req, 409, &json!({"ok": false, "error": "revision_conflict", "expected_revision": expected_rev, "current_revision": prev_rev}));
            }
            let next_rev = prev_rev + 1;
            let saved = json!({"revision": next_rev, "enabled": !revoke});
            let _ = store.set_kv("model_gateway_access", &saved);
            if revoke {
                let _ = store.set_kv("gateway_token_hash", &Value::Null);
                reply_ok(req, &saved, crypto_tok);
            } else {
                let token = format!("nola_gw_{}", generate_hex_token_32());
                let _ = store.set_kv("gateway_token_hash", &json!(sha256_hex(token.as_bytes())));
                reply(req, 200, &json!({"revision": next_rev, "enabled": true, "token": token}));
            }
        }
        (Method::Get, "/api/model-gateway/attempts") => {
            let records: Vec<Value> = suite.list_records::<Value>("gateway_attempt").unwrap_or_default()
                .into_iter().take(MAX_GATEWAY_ATTEMPTS).map(|rec| json!({ "record": rec })).collect();
            reply(req, 200, &Value::Array(records));
        }
        (Method::Get, "/api/agent/skill-settings-review") => reply(req, 200, &json!({
            "pending": false, "expected_revision": 1, "previous": Value::Null, "current": [], "items": []
        })),
        (Method::Post, "/api/agent/skill-settings-review") => reply(req, 200, &json!({"ok": true, "pending": false})),

        // --- Agent Settings, Tools, Defaults & Permission Rules ---
        (Method::Get, "/api/agent/settings") | (Method::Post, "/api/agent/settings") => {
            let expected_host = header_value(&req, "x-nola-expected-host-id").map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
                .or_else(|| parse_query_str(query, "expected_host_id").or_else(|| parse_query_str(query, "expectedHostId")).filter(|s| !s.trim().is_empty()))
                .or_else(|| (method == Method::Post).then(|| body.str_non_empty(&["expected_host_id", "expectedHostId"]).map(ToString::to_string)).flatten());
            if expected_host.as_deref().is_some_and(|exp| exp != host_id.as_str()) {
                return reply(req, 403, &json!({"error": "host_identity_mismatch", "source_host_id": host_id}));
            }
            let view = parse_query_str(query, "view");
            if method == Method::Get {
                let force_refresh = parse_query_str(query, "refresh").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                if view.as_deref() == Some("capabilities") {
                    if force_refresh {
                        return reply(req, 200, &crate::web_api::agent_capability_settings_snapshot(&store, &suite));
                    }
                    let bytes = crate::web_api::agent_capability_settings_snapshot_cached_bytes(&store, &suite);
                    return reply_cached_json(req, &bytes);
                }
                if view.as_deref() == Some("models") {
                    return reply(req, 200, &crate::web_api::agent_model_settings_snapshot(&store, &suite));
                }
                if force_refresh {
                    return reply(req, 200, &build_agent_settings_snapshot(&store, &suite));
                }
                let bytes = crate::web_api::build_agent_settings_snapshot_cached_bytes(&store, &suite);
                return reply_cached_json(req, &bytes);
            }
            let parsed_profile = match crate::runtime_state::request_permission_profile(&body) {
                Ok(p) => p,
                Err(err) => return reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok),
            };
            let skill_changes = if body.get("skills").is_some() || body.get("disabled_skills").is_some() {
                match nola_modules::skills::SkillChanges::prepare(&suite, &body) {
                    Ok(changes) => Some(changes),
                    Err(code) => return reply(req, if code == "skill_settings_conflict" { 409 } else { 400 }, &json!({"error": code})),
                }
            } else { None };
            let mut mcp = match body.get("mcp_servers") {
                None => None,
                Some(value) => {
                    let mut seen = HashSet::new();
                    let parsed = value.as_array().and_then(|items| {
                        let mut out = Vec::new();
                        for v in items {
                            let raw_id = v.str_any(&["server_id", "id"]).map(str::trim).unwrap_or("");
                            if raw_id.starts_with("plugin:") { continue; }
                            let row = crate::mcp_control::parse_mcp_record(v, None).ok()?;
                            if row.config.id.starts_with("plugin:") { continue; }
                            if !seen.insert(row.config.id.clone()) { return None; }
                            out.push(row);
                        }
                        Some(out)
                    });
                    if parsed.is_none() { return reply_err(req, 400, "invalid_mcp_servers", crypto_tok); }
                    parsed
                }
            };
            let folders = match crate::security_policy::FolderPatch::read(&[&body]) {
                Ok(folders) => folders,
                Err((code, message)) => return reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
            };
            let (mut changed_servers, mut removed_servers) = (Vec::new(), Vec::new());
            let saved = store.with_write_tx(|tx| {
                let mut merged = tx.get_kv("agent_settings")?.unwrap_or_else(|| json!({}));
                if let (Some(dst), Some(src)) = (merged.as_object_mut(), body.as_object()) {
                    for (key, value) in src {
                        if !key.ends_with("_baseline") && !matches!(key.as_str(), "mcp_servers" | "skills" | "expected_host_id" | "permissionProfile")
                            && !crate::security_policy::FolderPatch::FIELDS.contains(&key.as_str()) {
                            dst.insert(key.clone(), value.clone());
                        }
                    }
                    if let Some(profile) = parsed_profile {
                        dst.insert("permission_profile".into(), json!(profile.as_str()));
                        dst.remove("permissionProfile");
                    }
                    folders.apply(dst);
                }
                let current = if mcp.is_some() || body.get("mcp_baseline").is_some() { tx.mcp_records()? } else { Vec::new() };
                if body.get("mcp_baseline").is_some_and(|b| !mcp_baseline_matches(b, &current)) { return Ok(Some("mcp_settings_conflict")); }
                if let Some(entries) = &mcp {
                    for row in entries { if tx.mcp_deleted(&row.config.id)? { return Ok(Some("mcp_settings_conflict")); } }
                }
                if let Some(changes) = skill_changes { if !changes.apply(tx, &mut merged)? { return Ok(Some("skill_settings_conflict")); } }
                if let Some(entries) = &mut mcp { (changed_servers, removed_servers) = replace_settings_mcp_servers(tx, entries, &current)?; }
                if let Some(obj) = merged.as_object_mut() { obj.remove("uploaded_skills"); }
                crate::product_settings::project_agent_patch(tx, &mut merged, &body)?;
                if body.get("enable_local_dev_tools").is_none() {
                    if let Some(enabled) = body.bool_any(&["local_dev_tools_enabled"]) { merged["enable_local_dev_tools"] = json!(enabled); }
                }
                tx.set_kv("agent_settings", &merged)?;
                Ok(None)
            });
            match saved {
                Ok(Some(code)) => return reply(req, 409, &json!({"error": code})),
                Err(e) => return reply_err_msg(req, 500, "settings_write_failed", e.to_string(), crypto_tok),
                Ok(None) => {}
            }
            for id in removed_servers { mcp_manager.disconnect(&id); }
            for id in changed_servers { mcp_manager.evict(&id); }
            crate::web_api::invalidate_read_caches(store.instance_id());
            let snapshot = if view.as_deref() == Some("capabilities") {
                crate::web_api::agent_capability_settings_snapshot(&store, &suite)
            } else {
                build_agent_settings_snapshot(&store, &suite)
            };
            reply(req, 200, &snapshot);
        }
        (Method::Get, "/api/security/policy") => core_err_msg(req, "security_policy_get", json!({})),
        (Method::Patch | Method::Post, "/api/security/policy") => core_err_msg(req, "security_policy_patch", body),
        (Method::Delete, "/api/security/policy/rules") => core_err_msg(req, "security_policy_revoke_rule", json!({})),
        (Method::Delete, p) if p.starts_with("/api/security/policy/rules/") => {
            core_err_msg(req, "security_policy_revoke_rule", json!({"rule_id": strip_id(p, "/api/security/policy/rules/", "")}));
        }
        (Method::Get, "/api/agent/permission_rules") => {
            reply(req, 200, &json!({"rules": store.get_kv("permission_rules").ok().flatten().unwrap_or_else(|| json!([]))}));
        }
        (Method::Post, "/api/agent/permission_rules") => {
            if let Err((code, message)) = crate::web_api::validate_permission_rules_payload(&body, &suite.workspace_root) {
                reply_err_msg(req, 400, code, message, crypto_tok);
            } else if let Err(e) = store.set_kv("permission_rules", &body) {
                reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok);
            } else { reply(req, 200, &json!({"ok": true})); }
        }
        (Method::Get, "/api/agent/tools") => {
            let flat = tool_catalog(&suite, false);
            reply(req, 200, &json!({"count": flat.len(), "tools": flat}));
        }
        (Method::Get, "/api/assistant/memory-default") => {
            let enabled = nola_modules::memory::brings_memories(&store, None);
            reply(req, 200, &json!({"enabled": enabled, "hostAllowed": true}));
        }
        (Method::Put, "/api/assistant/memory-default") => {
            let enabled = body.bool_any(&["enabled"]).unwrap_or(true);
            match crate::security_policy::patch_security_policy(&store, &json!({"data_boundary": {"auto_recall_memory_default": enabled}})) {
                Ok(_) => reply_ok(req, &json!({"enabled": enabled, "hostAllowed": true}), crypto_tok),
                Err((code, message)) => reply_err_msg(req, code_http_status(code), code, message, crypto_tok),
            }
        }

        // --- Business Modules (Skills, Memory, Goals, Rooms, Experts, Automations, DataSources, MCP) ---
        (Method::Get, "/api/skills") | (Method::Get, "/api/automation-skills") => {
            let skills = host_skills(&store, &suite);
            reply(req, 200, &json!({"skills": skills}));
        }
        (Method::Get, "/api/skills/github/search") => {
            let q = parse_query_str(query, "q").or_else(|| parse_query_str(query, "query")).unwrap_or_default();
            let trimmed_q = q.trim();
            if trimmed_q.is_empty() {
                return reply(req, 400, &json!({"ok": false, "error": "invalid_argument", "message": "query parameter 'q' must not be empty"}));
            }
            let limit = parse_query_str(query, "limit").and_then(|s| s.parse::<usize>().ok());
            match crate::daemon::github_skills_search(&store, trimmed_q, limit) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((code, message)) => {
                    let status = match code { "invalid_argument" => 400, "network_denied" => 403, _ => 502 };
                    reply(req, status, &json!({"ok": false, "error": code, "message": message}));
                }
            }
        }
        (Method::Post, "/api/skills/github/install") => {
            let Some(source) = body.str_non_empty(&["source", "repo", "url"]) else {
                return reply(req, 400, &json!({"ok": false, "error": "invalid_source", "message": "missing 'source' (owner/repo or https://github.com/...)"}));
            };
            match crate::daemon::github_skills_install(&store, &suite, source, body.str_any(&["skill_path", "skillPath"]), body.str_any(&["ref", "branch"]), body.str_any(&["name"])) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((code, message)) => {
                    let status = match code {
                        "invalid_source" | "invalid_path" | "invalid_ref" | "invalid_name"
                        | "invalid_manifest_json" | "invalid_manifest_files" | "symlink_rejected" => 400,
                        "network_denied" => 403, "write_error" => 500, _ => 502,
                    };
                    reply(req, status, &json!({"ok": false, "error": code, "message": message}));
                }
            }
        }
        (Method::Get, "/api/tools/custom") => core_command(req, "custom_tools_list", json!({})),
        (Method::Post, "/api/tools/custom") => core_command(req, "custom_tool_create", json!({"tool": body})),
        (Method::Patch, p) if p.starts_with("/api/tools/custom/") && !p.ends_with("/test") => {
            core_command(req, "custom_tool_update", json!({"id": strip_id(p, "/api/tools/custom/", ""), "tool": body}));
        }
        (Method::Delete, p) if p.starts_with("/api/tools/custom/") => {
            core_command(req, "custom_tool_delete", json!({"id": strip_id(p, "/api/tools/custom/", "")}));
        }
        (Method::Post, p) if p.starts_with("/api/tools/custom/") && p.ends_with("/test") => {
            // HTTP callers supply tool arguments only. The host owns the workspace.
            core_command(req, "custom_tool_test", json!({
                "id": strip_id(p, "/api/tools/custom/", "/test"), "arguments": body.get("arguments").cloned().unwrap_or_else(|| json!({})),
            }));
        }
        (Method::Get, "/api/toolsets") => core_command(req, "toolsets_list", json!({})),
        (Method::Post, "/api/toolsets") => core_command(req, "toolset_create", json!({"toolset": body})),
        (Method::Post, "/api/toolsets/import") => core_command(req, "toolset_import", json!({"bundle": body})),
        (Method::Get, p) if p.starts_with("/api/toolsets/") && p.ends_with("/export") => {
            core_command(req, "toolset_export", json!({"id": strip_id(p, "/api/toolsets/", "/export")}));
        }
        (Method::Patch, p) if p.starts_with("/api/toolsets/") => {
            core_command(req, "toolset_update", json!({"id": strip_id(p, "/api/toolsets/", ""), "toolset": body}));
        }
        (Method::Delete, p) if p.starts_with("/api/toolsets/") => {
            core_command(req, "toolset_delete", json!({"id": strip_id(p, "/api/toolsets/", "")}));
        }
        (Method::Get, "/api/settings/compaction") => {
            let pct = store.get_auto_compact_percent().unwrap_or(nola_types::AUTO_COMPACT_DEFAULT_PERCENT);
            reply(req, 200, &json!({
                "ok": true, "autoCompactTriggerPercent": pct, "auto_compact_percent": pct,
                "defaultPercent": nola_types::AUTO_COMPACT_DEFAULT_PERCENT, "minPercent": nola_types::AUTO_COMPACT_MIN_PERCENT, "maxPercent": nola_types::AUTO_COMPACT_MAX_PERCENT
            }));
        }
        (Method::Patch, "/api/settings/compaction") => {
            match body.u64_any(&["autoCompactTriggerPercent", "auto_compact_percent"]).map(nola_types::effective_auto_compact_percent) {
                Some(pct) => match store.set_auto_compact_percent(pct) {
                    Ok(saved) => reply(req, 200, &json!({"ok": true, "autoCompactTriggerPercent": saved, "auto_compact_percent": saved})),
                    Err(e) => reply(req, 500, &json!({"ok": false, "error": e.to_string()})),
                },
                None => reply(req, 400, &json!({"ok": false, "error": "missing or invalid auto_compact_percent (50..=92)"})),
            }
        }
        (Method::Get | Method::Patch, "/api/settings/conversations") => {
            use nola_store::db::organization::{archive_days, workspace_order, DEFAULT_ARCHIVE_DAYS};
            let settings = if req.method() == &Method::Patch {
                // Validate the complete request before opening a write transaction.
                fn field<T>(
                    body: &Value, camel: &str, snake: &str, decode: impl FnOnce(&Value) -> Option<T>,
                ) -> Result<Option<T>, ()> {
                    match (body.get(camel), body.get(snake)) {
                        (Some(a), Some(b)) if a != b => Err(()),
                        (Some(value), _) | (_, Some(value)) => decode(value).ok_or(()).map(Some),
                        _ => Ok(None),
                    }
                }
                let (days, grouped, order) = match (
                    field(&body, "autoArchiveDays", "auto_archive_days", archive_days),
                    field(&body, "groupByWorkspace", "group_by_workspace", Value::as_bool),
                    field(&body, "workspaceOrder", "workspace_order", workspace_order),
                ) {
                    (Ok(days), Ok(grouped), Ok(order)) if days.is_some() || grouped.is_some() || order.is_some() =>
                        (days, grouped, order),
                    _ => return reply_err(req, 400, "invalid_argument", crypto_tok),
                };
                let saved = store.patch_conversation_organization(days, grouped, order);
                if saved.is_ok() && days.is_some() { crate::web_api::invalidate_read_caches(store.instance_id()); }
                saved
            } else {
                store.conversation_organization()
            };
            match settings {
                Ok(v) => reply(req, 200, &json!({
                    "ok": true, "autoArchiveDays": v.days, "auto_archive_days": v.days, "defaultDays": DEFAULT_ARCHIVE_DAYS,
                    "groupByWorkspace": v.grouped, "group_by_workspace": v.grouped,
                    "workspaceOrder": v.order, "workspace_order": v.order,
                })),
                Err(nola_store::StoreError::Conflict(_)) => reply_err(req, 409, "revision_conflict", crypto_tok),
                Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
            }
        }
        (Method::Get, "/api/settings/assistant") => core_command(req, "assistant_defaults", json!({})),
        (Method::Patch, "/api/settings/assistant") => core_err_msg(req, "assistant_defaults_set", body),
        (Method::Get, "/api/settings/hooks") => {
            let (user_hooks, unreadable) = match suite.user_home.as_deref().map(nola_engine::hooks::user_hooks_for_edit) {
                Some(Err(_)) => (Vec::new(), true),
                hooks => (hooks.and_then(Result::ok).unwrap_or_default(), false),
            };
            let ws_root = crate::web_api::host_effective_default_workspace(&store, &suite);
            let workspace_hooks = nola_engine::hooks::read_hooks_from_file(&ws_root.join(".nola/hooks.json"));
            let plugin_hooks: Vec<Value> = nola_modules::local_models_plugins::enabled_plugin_hook_files(&store, &ws_root)
                .iter().map(|path| json!({"plugin_id": path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("plugin"), "hooks": nola_engine::hooks::read_hooks_from_file(path)})).collect();
            let hooks_path = suite.user_home.as_ref().map(|h| h.join(".nola/hooks.json").display().to_string()).unwrap_or_default();
            reply(req, 200, &json!({"ok": true, "hooks_path": hooks_path, "user_hooks": user_hooks, "user_hooks_unreadable": unreadable, "workspace_hooks": workspace_hooks, "plugin_hooks": plugin_hooks}));
        }
        (Method::Post, "/api/settings/hooks") => {
            let Some(user_home) = suite.user_home.as_deref() else { return reply(req, 400, &json!({"ok": false, "error": "user_home unavailable"})); };
            let parse_arr = |arr: &Value| serde_json::from_value::<Vec<nola_types::CommandHookConfig>>(arr.clone())
                .map_err(|e| format!("Invalid hook entry: {e}")).and_then(nola_engine::hooks::normalize_and_validate_hooks);
            // One edit at a time, each on the file as it is now.
            static EDIT: Mutex<()> = Mutex::new(());
            let _edit = EDIT.lock().unwrap_or_else(|e| e.into_inner());
            let action = body.str_or(&["action"], "save");
            let parsed = if matches!(action, "add" | "remove") {
                body.get("hook").ok_or_else(|| "missing hook".to_string()).and_then(|hook| parse_arr(&json!([hook]))).and_then(|named| {
                    let mut list = nola_engine::hooks::user_hooks_for_edit(user_home)?;
                    match list.iter().position(|hook| *hook == named[0]) {
                        Some(at) if action == "remove" => { list.remove(at); }
                        None if action == "add" => list.extend(named),
                        _ => {}
                    }
                    Ok(list)
                })
            } else if action == "import" {
                let imported = if let Some(raw) = body.get("raw").and_then(Value::as_str) { nola_engine::hooks::parse_hooks_json(raw) }
                    else if let Some(arr) = body.get("hooks") { parse_arr(arr) } else { Err("missing raw or hooks".into()) };
                imported.and_then(|list| if body.bool_any(&["replace"]).unwrap_or(false) { Ok(list) } else {
                    let mut merged = nola_engine::hooks::user_hooks_for_edit(user_home)?;
                    for h in list {
                        if !merged.iter().any(|e| e.event == h.event && e.matcher == h.matcher && e.command == h.command) { merged.push(h); }
                    }
                    nola_engine::hooks::normalize_and_validate_hooks(merged)
                })
            } else { body.get("hooks").ok_or_else(|| "missing hooks array".to_string()).and_then(parse_arr) };
            let next_hooks = match parsed { Ok(h) => h, Err(e) => return reply(req, 400, &json!({"ok": false, "error": e})) };
            match nola_engine::hooks::write_user_hooks(user_home, &next_hooks) {
                Ok(saved_path) => {
                    crate::web_api::invalidate_read_caches(store.instance_id());
                    reply(req, 200, &json!({"ok": true, "hooks_path": saved_path.display().to_string(), "user_hooks": next_hooks}));
                }
                Err(e) => reply(req, 500, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Get, "/api/memory/core-profile") => {
            let (profile_text, items) = nola_modules::memory::build_core_profile_block(&store, None, false, 400)
                .unwrap_or_else(|| (String::new(), Vec::new()));
            reply(req, 200, &json!({"ok": true, "profileText": profile_text, "count": items.len(), "items": items}));
        }
        (Method::Post, "/api/memory/consolidate") => {
            match nola_modules::memory::MemoryWorker::run_sleep_consolidation(&store) {
                Ok(r) => reply(req, 200, &json!({
                    "ok": true, "backfilledEmbeddings": r.backfilled_embeddings,
                    "mergedDuplicates": r.merged_duplicates, "promotedCoreProfile": r.promoted_core_profile
                })),
                Err(e) => reply(req, 500, &json!({"error": e})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/memory/") && p.ends_with("/history") => {
            let id = strip_id(p, "/api/memory/", "/history");
            let history = nola_modules::memory::get_memory_history_chain(&store, &id);
            reply(req, 200, &json!({"ok": true, "id": id, "count": history.len(), "history": history}));
        }
        (Method::Get, "/api/memory") => {
            let q = parse_query_str(query, "q").unwrap_or_default();
            match crate::memory_control::active_memories(&store, &q) {
                Ok((records, items)) => reply(req, 200, &json!({"type": "memory_records", "limit": records.len().max(2000), "records": records, "items": items})),
                Err(error) => reply(req, 500, &json!({"error": error.to_string()})),
            }
        }
        (Method::Post, "/api/memory") => {
            let op = body.str_or(&["operation"], "create");
            let kind = match op {
                "create" => "memory_created", "promote" => "memory_promoted", "revise" => "memory_revised",
                _ => return reply_err(req, 400, "invalid_argument", crypto_tok),
            };
            match crate::memory_control::edit(&store, op, &body, &Value::Null, None) {
                Ok((item, meta)) => {
                    let record = crate::memory_control::memory_record(&item, meta.as_ref());
                    let mut result = json!({"type": kind, "record": record, "ok": true, "item": item});
                    if op == "revise" { result["previous_id"] = body.get("id").unwrap_or(&body["draft"]["id"]).clone(); }
                    reply(req, 200, &result);
                }
                Err((code, message)) => {
                    let status = match code { "memory_snapshot_conflict" => 409, "memory_not_found" => 404, "invalid_argument" => 400, _ => 500 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Delete, p) if p.starts_with("/api/memory/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/memory/"));
            let expected = parse_query_str(query, "expected_updated_at");
            match crate::memory_control::delete(&store, &id, &[&json!({"expected_updated_at": expected})]) {
                Ok(deleted) => reply(req, 200, &json!({"type": "memory_deleted", "ok": true, "deleted": deleted, "id": id})),
                Err((code, message)) => {
                    let status = match code { "memory_snapshot_conflict" => 409, "invalid_argument" => 400, _ => 500 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }

        // --- MCP Server Full CRUD ---
        (Method::Get, "/api/mcp") => {
            let servers = effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default();
            reply(req, 200, &json!({"servers": servers}));
        }
        (Method::Post, "/api/mcp") | (Method::Put | Method::Delete, _) if (method == Method::Post && path == "/api/mcp")
                || (method != Method::Post && path.strip_prefix("/api/mcp/").is_some_and(|id| !id.is_empty() && !id.contains('/'))) => {
            let id = path.strip_prefix("/api/mcp/").map(percent_decode_path);
            let op = if method == Method::Delete { "delete" } else { "upsert" };
            let expected = body["expected_revision"].as_u64();
            match crate::mcp_control::mutate(&store, &suite, op, &body, id.as_deref(), expected) {
                Ok(deleted) if method == Method::Delete => {
                    if let Some(id) = &id { mcp_manager.disconnect(id); }
                    reply(req, 200, &json!({"ok":true, "deleted":deleted, "id":id}));
                }
                Ok(mut result) => {
                    if let Some(id) = result["id"].as_str() { mcp_manager.evict(id); }
                    if let Some(server) = result["server"].as_object_mut() {
                        server.remove("configuration_json");
                    }
                    reply(req, 200, &json!({"ok":true, "server":result["server"]}));
                }
                Err((code, message)) => {
                    let status = match code {
                        "storage_error" => 500,
                        "invalid_argument" => 400,
                        "not_found" => 404,
                        _ => 409,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }

        (Method::Get, "/api/goals") => {
            let items: Vec<Value> = suite.list_records("goal").unwrap_or_default();
            reply(req, 200, &json!({"goals": items, "items": items}));
        }
        (Method::Post, "/api/goals") => {
            let mut val = body;
            let id = val.str_any(&["id"]).map(ToString::to_string).unwrap_or_else(new_id);
            val["id"] = json!(id);
            match suite.upsert_record("goal", &id, &val) {
                Ok(()) => reply(req, 200, &json!({"ok": true, "id": id, "goal": val})),
                Err(e) => reply(req, 500, &json!({"error": e.to_string()})),
            }
        }
        (Method::Get, "/api/sops") => {
            let items: Vec<Value> = suite.list_records("sop").unwrap_or_default();
            reply(req, 200, &json!({"sops": items, "items": items}));
        }
        (Method::Get, "/api/automations" | "/api/scheduled-actions") => {
            let mut seen_ids = HashSet::new();
            let actions: Vec<Value> = suite.list_records::<Value>("automation").unwrap_or_default()
                .iter().map(|raw| crate::automation_definition::response(&store, raw))
                .filter(|rec| rec.str_any(&["id"]).is_some_and(|id| !id.is_empty() && seen_ids.insert(id.to_string()))).collect();
            let mut answer = json!({
                "actions": actions, "automations": actions,
                "executionCapabilities": {"manualRun": true, "scheduledDispatch": true, "promptAutomations": true}
            });
            crate::automation_schedule::describe(&mut answer, reader_locale(&req));
            reply(req, 200, &answer);
        }
        (Method::Post, "/api/scheduled-actions" | "/api/automations") => {
            let (status, mut answer) = crate::automation_definition::http(&store, None, "create", &body);
            crate::automation_schedule::describe(&mut answer, reader_locale(&req));
            reply(req, status, &answer);
        }
        (Method::Patch | Method::Delete | Method::Post, p) if p.starts_with("/api/scheduled-actions/") && !p.ends_with("/run-now") => {
            let (key, suffix) = p.trim_start_matches("/api/scheduled-actions/").split_once('/').unwrap_or((p.trim_start_matches("/api/scheduled-actions/"), ""));
            let operation = match (&method, suffix) {
                (Method::Patch, "") => "patch",
                (Method::Delete, "") => "delete",
                (Method::Post, "authorize" | "approve-script") => suffix,
                _ => return reply(req, 404, &json!({"error": "not_found"})),
            };
            let (status, mut answer) = crate::automation_definition::http(&store, Some(&percent_decode_path(key)), operation, &body);
            crate::automation_schedule::describe(&mut answer, reader_locale(&req));
            reply(req, status, &answer);
        }
        (Method::Post, p) if (p.starts_with("/api/scheduled-actions/") && p.ends_with("/run-now"))
                || (p.starts_with("/api/automations/") && p.ends_with("/trigger")) =>
        {
            let action_id = if p.starts_with("/api/automations/") {
                strip_id(p, "/api/automations/", "/trigger")
            } else { strip_id(p, "/api/scheduled-actions/", "/run-now") };
            let action = match suite.get_record::<Value>("automation", &action_id) {
                Ok(Some(record)) => record,
                Ok(None) => return reply(req, 404, &json!({"error": "action_not_found"})),
                Err(e) => return reply(req, 500, &json!({"error": e.to_string()})),
            };
            let rev = action.i64_any(&["revision"]).unwrap_or(1).max(1);
            if let Some(expected_rev) = body.i64_any(&["expectedRevision", "expected_revision"]).filter(|&e| e != rev) {
                return reply(req, 409, &json!({
                    "error": "revision_conflict", "code": "automation_revision_conflict",
                    "expectedRevision": expected_rev, "actualRevision": rev
                }));
            }
            let format = action.str_or(&["format"], "agent").to_string();
            if !nola_modules::scheduler::authorized(&action) {
                return reply(req, 403, &json!({"error": if format == "script" { "script_not_approved" } else { "approval_required" }}));
            }
            let active_caps = nola_modules::automations_messaging::active_automation_approved_capabilities(&store, &action_id, &action);
            let name = action.str_any(&["name"]).unwrap_or(&action_id).to_string();
            let exec_spec = action.pointer("/executionSpec/spec");
            let ws_candidate = exec_spec.and_then(|s| s.pointer("/execution_scope/root")).and_then(Value::as_str)
                .map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).filter(|p| p.is_dir());
            let ws_root_path = match ws_candidate {
                Some(p) if nola_tools::path_within_workspace(&suite.workspace_root, &p) => p,
                Some(p) => {
                    let stored_ws = action.str_any(&["workspaceRoot", "workspace_root", "workspacePath", "workspace_path"])
                        .map(str::trim).unwrap_or("");
                    if !stored_ws.is_empty() && std::path::Path::new(stored_ws) == p.as_path()
                        && p != std::path::Path::new("/") && Some(p.as_path()) != suite.user_home.as_deref()
                    {
                        p
                    } else {
                        return reply(req, 403, &json!({"error": "workspace_boundary_denied"}));
                    }
                }
                None => suite.workspace_root.clone(),
            };
            let spec_perm = exec_spec.and_then(|s| s.get("permission_profile")).and_then(Value::as_str)
                .and_then(|s| PermissionProfile::parse_strict(s).ok()).unwrap_or(PermissionProfile::WorkspaceAuto);
            let prompt_override = body.str_any(&["promptOverride", "prompt_override"]).filter(|s| !s.trim().is_empty());
            if prompt_override.is_some() && (!active_caps.is_empty() || spec_perm == PermissionProfile::AllowAll) {
                return reply(req, 403, &json!({"error": "prompt_override_forbidden_for_privileged_automation"}));
            }
            let base_prompt = prompt_override
                .or_else(|| exec_spec.and_then(|s| s.get("prompt")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
                .or_else(|| action.str_any(&["userPrompt", "prompt"]).filter(|s| !s.trim().is_empty()))
                .unwrap_or("Run scheduled automation check");
            let prompt = match body.get("payload").filter(|v| !v.is_null()) {
                Some(trigger_payload) => format!("{base_prompt}\n\nTrigger payload:\n{trigger_payload}"),
                None => base_prompt.to_string(),
            };
            let schedule = nola_modules::scheduler::parse_automation_value(&action, &ws_root_path)
                .map(|r| r.schedule).unwrap_or_else(|| "0 9 * * *".into());
            let run_id = new_id();
            let occ_id = body.str_non_empty(&["occurrenceKey", "occurrence_key"])
                .map(ToString::to_string).unwrap_or_else(|| format!("occ-{run_id}"));
            let conv_id = format!("auto-{run_id}");
            let (now_ts, now_dt) = (now_ms(), Utc::now());
            let now_iso = now_dt.to_rfc3339();
            let cfg = load_active_config(&store);
            let turn_policy = match crate::turn_context::resolve_session_turn_policy(
                &store, &cfg, &conv_id, None, None, Some(spec_perm),
            ) {
                Ok(policy) => policy,
                Err(error) => return reply(req, 500, &json!({"error": "storage_error", "message": error.to_string()})),
            };
            let network_allowed = turn_policy.network_allowed && active_caps.iter().any(|c| c == "network");
            if format == "script" && !nola_engine::tool_policy::ToolLimits::saved(&store).script_allowed(&active_caps) {
                return reply(req, 403, &json!({"error": "approval_required"}));
            }
            // Upsert conversation Session BEFORE running so Automation Center run detail never 404s,
            // and tag origin='automation' so it stays excluded from main chat conversation lists.
            let _ = store.upsert_session(&Session {
                id: conv_id.clone(), title: format!("Automation: {name}"), workspace_root: ws_root_path.display().to_string(),
                model_connection: None, model_id: None, created_at_ms: now_ts, updated_at_ms: now_ts,
            });
            let _ = store.set_kv(
                &crate::web_api::session_meta_key(&conv_id),
                &json!({"origin": "automation", "automationId": action_id}),
            );
            let _ = store.append_event(&conv_id, "chat_user", json!({"content": if format == "script" { &name } else { &prompt }, "attachments": []}), 50_000);

            let exec_result: Result<(String, String, Vec<Value>, &'static str), (String, String, Vec<Value>)> = if format == "script" {
                nola_modules::scheduler::execute_script(&action, &suite.workspace_root, &ws_root_path,
                    turn_policy.effective_permission_profile, network_allowed, Arc::new(AtomicBool::new(false)), 60)
                    .map(|out| (out, String::new(), Vec::new(), "action_completed"))
                    .map_err(|e| (e, String::new(), Vec::new()))
            } else if format == "webhook" {
                nola_modules::scheduler::deliver_webhook(action.str_or(&["url"], ""), network_allowed, json!({
                    "automationId": action_id, "name": name, "prompt": prompt, "payload": body.get("payload"), "triggeredAt": now_iso,
                }))
                .map(|out| (out, String::new(), Vec::new(), "action_completed"))
                .map_err(|e| (e, String::new(), Vec::new()))
            } else {
                match resolve_model_route(&cfg) {
                    Err(e) => Err((e, String::new(), Vec::new())),
                    Ok(mut route) => {
                        crate::config::ensure_fresh_route_credentials(&store, &mut route);
                        match crate::config::http_model_caller(300) {
                            Err(e) => Err((e.to_string(), String::new(), Vec::new())),
                            Ok(http_caller) => {
                                let caller: Arc<dyn ModelCaller> = Arc::new(http_caller);
                                let mut policy = crate::turn_context::hydrate_effective_policy(
                                    &store, &ws_root_path, suite.user_home.as_deref(), &turn_policy, network_allowed, false,
                                );
                                policy.grant_tool_types(&active_caps);
                                let trusted = turn_policy.effective_permission_profile == PermissionProfile::AllowAll;
                                let hooks = crate::web_api::load_configured_hooks(&store, &ws_root_path, suite.user_home.as_deref(), trusted);
                                let mut auto_reg = suite.tool_registry();
                                crate::register_media_generation_tools(&mut auto_reg, Arc::new(store.clone()), None);
                                let cloud = caller.discloses_externally(&route);
                                let engine = AgentEngine::new(store.clone(), Arc::new(auto_reg), caller);
                                let mut ctx = ToolContext::new(&ws_root_path);
                                ctx.permission_profile = policy.profile;
                                ctx.network_allowed = network_allowed;
                                let mut frozen_system_blocks = build_frozen_system_blocks(&ws_root_path, &cfg);
                                match nola_modules::scheduler::prepare_turn(
                                    &suite, &action, &ws_root_path, &conv_id, network_allowed, cloud, None,
                                ) {
                                    Ok(blocks) => frozen_system_blocks.extend(blocks),
                                    Err(error) => return reply(req, 500, &json!({"error": "storage_error", "message": error.to_string()})),
                                }
                                let run_cfg = AgentRunConfig {
                                    session_id: Some(conv_id.clone()), resume: false, route, frozen_system_blocks,
                                    host_capabilities: HostCapabilities { interactive_user_input: false, network_allowed },
                                    policy, hooks, approval: None, max_steps: 12, force_tool_set: ForceToolSet::Auto,
                                    stream: false, json_schema: None, cancel: Arc::new(AtomicBool::new(false)),
                                    auto_recall_memory: turn_policy.auto_recall_memory, inbox: None,
                                };
                                let mut reasoning_buf = String::new();
                                let mut tool_calls_buf: Vec<Value> = Vec::new();
                                let mut tool_index_by_id: HashMap<String, usize> = HashMap::new();
                                let run_res = engine.run(&ctx, &prompt, run_cfg, |ev| match ev {
                                    nola_engine::AgentEvent::StreamReset => {
                                        reasoning_buf.clear();
                                    }
                                    nola_engine::AgentEvent::ReasoningDelta { delta } => {
                                        reasoning_buf.push_str(&delta);
                                    }
                                    nola_engine::AgentEvent::ToolStarted { call_id, name, arguments } => {
                                        let idx = tool_calls_buf.len();
                                        tool_index_by_id.insert(call_id.clone(), idx);
                                        tool_calls_buf.push(json!({
                                            "call_id": call_id,
                                            "name": name,
                                            "arguments": arguments,
                                            "status": "running",
                                            "ok": false,
                                            "summary": "",
                                        }));
                                    }
                                    nola_engine::AgentEvent::ToolFinished { call_id, name, is_error, summary, cancelled, .. } => {
                                        let status = if cancelled {
                                            "cancelled"
                                        } else if is_error {
                                            "failed"
                                        } else {
                                            "completed"
                                        };
                                        let ok = !cancelled && !is_error;
                                        if let Some(&idx) = tool_index_by_id.get(&call_id) {
                                            if let Some(entry) = tool_calls_buf.get_mut(idx) {
                                                entry["status"] = json!(status);
                                                entry["ok"] = json!(ok);
                                                entry["is_error"] = json!(is_error);
                                                entry["summary"] = json!(summary);
                                            }
                                        } else {
                                            tool_calls_buf.push(json!({
                                                "call_id": call_id,
                                                "name": name,
                                                "status": status,
                                                "ok": ok,
                                                "is_error": is_error,
                                                "summary": summary,
                                            }));
                                        }
                                    }
                                    _ => {}
                                });
                                for entry in &mut tool_calls_buf {
                                    if entry["status"].as_str() == Some("running") {
                                        entry["status"] = json!("failed");
                                        entry["ok"] = json!(false);
                                        entry["is_error"] = json!(true);
                                    }
                                }
                                match run_res {
                                    Ok(res) if res.cancelled => Err((nola_engine::AgentError::Cancelled.to_string(), reasoning_buf, tool_calls_buf)),
                                    Ok(res) => {
                                        let kind = match res.stop_reason.as_deref() {
                                            Some("approval_required") => "approval_required",
                                            Some(_) => "incomplete",
                                            None => "answered",
                                        };
                                        Ok((res.final_text, reasoning_buf, tool_calls_buf, kind))
                                    }
                                    Err(err) => Err((err.to_string(), reasoning_buf, tool_calls_buf)),
                                }
                            }
                        }
                    }
                }
            };

            let (summary, reasoning_text, tool_calls_val, terminal_kind, failure) = match exec_result {
                Ok((text, reasoning, calls, kind)) => (text, reasoning, calls, kind, None),
                Err((e, reasoning, calls)) => (format!("Automation failed: {e}"), reasoning, calls, "failed", Some(e)),
            };
            let _ = store.append_event(&conv_id, "chat_assistant",
                json!({"content": &summary, "reasoning": &reasoning_text, "toolCalls": &tool_calls_val, "uiSurfaces": []}), 50_000);
            let mut rec = json!({
                "resultId": new_id(), "sourceId": action_id, "sourceName": name,
                "sourceUrl": action.str_or(&["url"], ""), "sourceFormat": format,
                "conversationId": conv_id, "runId": run_id, "status": terminal_kind,
                "scheduledAt": now_iso, "createdAt": now_iso, "fetchedAt": now_iso,
                "previewText": summary.chars().take(240).collect::<String>(),
                "llmSummaryText": summary, "ackCount": 0, "expired": false, "events": []
            });
            if let Some(reason) = &failure { rec["failureReason"] = json!(reason); }
            if let Err(err) = store.with_write_tx(|tx| {
                nola_modules::scheduler::save_automation_result(tx, &action_id, &rec, &schedule, now_dt, failure.as_deref())
            }) {
                return reply(req, 500, &json!({"error": err.to_string()}));
            }
            if let Some(ch_id) = action.str_non_empty(&["notifyChannelId", "notify_channel_id"]) {
                if suite.get_record::<Value>("automation", &action_id).ok().flatten().is_some_and(|v| v["revision"].as_i64() == Some(rev)) {
                    nola_modules::scheduler::notify_result(&suite, ch_id, &name, &summary, failure.is_some());
                }
            }
            let mut notif_params = BTreeMap::new();
            notif_params.insert("title".to_string(), name.clone());
            notif_params.insert("detail".to_string(), summary.chars().take(240).collect::<String>());
            let _ = nola_modules::dispatch_notification(
                &store,
                nola_modules::NotificationCandidate {
                    kind: if failure.is_none() {
                        nola_modules::NotificationKind::AutomationCompleted
                    } else {
                        nola_modules::NotificationKind::AutomationFailed
                    },
                    dedupe_key: format!(
                        "automation_manual:{}:{}:{}",
                        action_id,
                        run_id,
                        if failure.is_none() { "ok" } else { "err" }
                    ),
                    collapse_key: format!("automation:{action_id}"),
                    conversation_id: Some(conv_id.clone()),
                    run_id: Some(run_id.clone()),
                    params: notif_params,
                    duration_secs: None,
                    source_tag: None,
                },
                None,
            );
            if let Some(error) = failure { return reply(req, 400, &json!({"error": error})); }
            let binding = json!({"occurrence_id": occ_id, "definition_revision": rev, "conversation_id": conv_id, "run_id": run_id});
            reply(req, 200, &json!({
                "success": true, "ok": true, "occurrenceId": occ_id, "execution": { "binding": binding },
                "receipt": { "binding": binding, "terminal": { "result": { "value": { "kind": terminal_kind } } } }, "result": rec
            }));
        }

        // --- Data Sources (Real Usage + Real Connection Probing + Connector Presets) ---
        (Method::Get, "/api/data-sources/presets") => {
            reply(req, 200, &json!({"presets": nola_modules::imap_source::builtin_connector_presets()}));
        }
        (Method::Get, "/api/data-sources/usage") => {
            let usage = match list_data_source_usage(&store) { Ok(usage) => usage, Err(_) => return reply(req, 500, &json!({"error":"storage_error"})) };
            reply(req, 200, &json!({"usageRecords": usage}));
        }
        (Method::Get, "/api/data-sources") => {
            let raw_items = match suite.list_records::<Value>("data_source") {
                Ok(items) => items,
                Err(_) => return reply(req, 500, &json!({"error":"storage_error"})),
            };
            let locale = reader_locale(&req);
            let items = raw_items.iter().filter(|r| r["deleted_at_ms"].is_null()).map(|raw| {
                let mut item = normalize_data_source_record(raw);
                item["indexReport"] = json!(crate::reasons::index_report(&raw["metadata"], locale));
                item
            }).collect::<Vec<_>>();
            reply(req, 200, &json!({"data_sources":items}));
        }
        (Method::Post, "/api/data-sources") => save_source(req, SourceWrite::Create),
        (Method::Patch, p) if p.strip_prefix("/api/data-sources/").is_some_and(|r| !r.contains('/')) => {
            save_source(req, SourceWrite::Patch(strip_id(p, "/api/data-sources/", "")));
        }
        (Method::Delete, p) if p.strip_prefix("/api/data-sources/").is_some_and(|r| !r.contains('/')) => {
            let id = strip_id(p, "/api/data-sources/", "");
            let Ok(expected) = parse_query_str(query, "expected_revision").as_deref().map(str::parse::<u64>).transpose() else {
                return reply(req, 400, &json!({"error": "invalid_argument"}));
            };
            let locale = reader_locale(&req);
            reply_pair(req, save_data_source(&suite, &json!({"expected_revision": expected}), SourceWrite::Delete(id), locale));
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/index") => {
            let id = strip_id(p, "/api/data-sources/", "/index");
            match nola_modules::data_sources::index_source_revision(&store, &id, body["expected_revision"].as_u64()) {
                Ok(chunks) => {
                    let record = suite.get_record::<Value>("data_source", &id).ok().flatten().unwrap_or_default();
                    let report = crate::reasons::index_report(&record["metadata"], reader_locale(&req)).unwrap_or_default();
                    let message = format!("{}: {report}", record.str_non_empty(&["name", "title"]).unwrap_or(&id));
                    reply(req, 200, &json!({"ok": true, "sourceId": id, "indexedChunks": chunks, "message": message}))
                }
                Err(e) => reply(req, if e == "revision_conflict" { 409 } else { 400 }, &json!({"ok": false, "sourceId": id, "error": e})),
            }
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/test") => {
            save_source(req, SourceWrite::Validate(strip_id(p, "/api/data-sources/", "/test")));
        }

        // --- Messaging Channels & Worker (Full Schema + Fail-Closed Inbound Webhook) ---
        (Method::Get, "/api/messaging-channels") => {
            match list_messaging_channels(&store) {
                Ok(items) => reply(req, 200, &json!({"channels": items, "items": items})),
                Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
            }
        }
        (Method::Put, "/api/messaging-channels") => {
            let batch = body.arr_any(&["channels"]);
            if body.get("channels").is_some() && batch.is_none() {
                return reply_err(req, 422, "invalid_argument", crypto_tok);
            }
            let must_exist = match (header_value(&req, "if-match"), header_value(&req, "if-none-match")) {
                (Some("*"), None) => Some(true),
                (None, Some("*")) => Some(false),
                (None, None) => None,
                _ => return reply_err(req, 412, "conflict", crypto_tok),
            };
            let rows = batch.map(|items| &items[..]).unwrap_or_else(|| std::slice::from_ref(&body));
            let saved = match save_messaging_channels(&store, rows, must_exist) {
                Ok(saved) => saved,
                Err(nola_store::StoreError::Conflict(code)) if code == "channel_changed" => return reply_err(req, 412, "conflict", crypto_tok),
                Err(nola_store::StoreError::Conflict(_)) => return reply_err(req, 422, "invalid_argument", crypto_tok),
                Err(_) => return reply_err(req, 500, "storage_error", crypto_tok),
            };
            let _ = reconcile_messaging_worker(messaging_worker, &store, &suite.workspace_root);
            if batch.is_some() {
                match list_messaging_channels(&store) {
                    Ok(items) => reply(req, 200, &json!({"channels": items, "ok": true})),
                    Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
                }
            } else {
                reply_ok(req, &saved[0], crypto_tok);
            }
        }
        (Method::Delete, p) if p.starts_with("/api/messaging-channels/") && !p.trim_start_matches("/api/messaging-channels/").contains('/') => {
            let id = strip_id(p, "/api/messaging-channels/", "");
            let deleted = match Vault::open(resolve_vault_path_for_store(&store))
                .and_then(|vault| nola_modules::im_gateway::remove_messaging_channel(&store, &vault, &id)) {
                Ok(deleted) => deleted,
                Err(_) => return reply_err(req, 500, "storage_error", crypto_tok),
            };
            let _ = reconcile_messaging_worker(messaging_worker, &store, &suite.workspace_root);
            reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id}));
        }
        (Method::Get, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/conversations") => {
            let raw_id = p.strip_prefix("/api/messaging-channels/").and_then(|s| s.strip_suffix("/conversations")).unwrap_or("");
            if raw_id.is_empty() || raw_id.contains('/') {
                return reply(req, 404, &json!({"ok": false, "error": "channel_not_found"}));
            }
            let id = percent_decode_path(raw_id);
            if id.is_empty() || suite.get_record::<Value>("messaging_channel", &id).ok().flatten().is_none() {
                return reply(req, 404, &json!({"ok": false, "error": "channel_not_found", "channel_id": id}));
            }
            let limit = parse_query_str(query, "limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(50);
            match nola_modules::im_gateway::list_channel_conversations(&store, &id, limit) {
                Ok(conversations) => reply(req, 200, &json!({"ok": true, "channel_id": id, "conversations": conversations,})),
                Err(e) => reply(req, 500, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/messaging-channels/") && p.contains("/conversations/") && p.ends_with("/messages") => {
            let rest = p.strip_prefix("/api/messaging-channels/").and_then(|s| s.strip_suffix("/messages")).unwrap_or("");
            let Some((raw_id, raw_session_id)) = rest.split_once("/conversations/") else {
                return reply(req, 404, &json!({"ok": false, "error": "not_found"}));
            };
            if raw_id.is_empty() || raw_session_id.is_empty() || raw_id.contains('/') || raw_session_id.contains('/')
            {
                return reply(req, 404, &json!({"ok": false, "error": "not_found"}));
            }
            let id = percent_decode_path(raw_id);
            let session_id = percent_decode_path(raw_session_id);
            if id.is_empty() || session_id.is_empty() || suite.get_record::<Value>("messaging_channel", &id).ok().flatten().is_none()
            {
                return reply(req, 404, &json!({"ok": false, "error": "channel_not_found", "channel_id": id}));
            }
            let limit = parse_query_str(query, "limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(100);
            match nola_modules::im_gateway::list_channel_conversation_messages(&store, &id, &session_id, limit) {
                Ok(messages) => reply(req, 200, &json!({"ok": true, "channel_id": id, "session_id": session_id, "messages": messages,})),
                Err(e) if e.contains("does not belong") || e.contains("not found") => {
                    reply(req, 404, &json!({
                        "ok": false,
                        "error": "session_not_found",
                        "channel_id": id,
                        "session_id": session_id,
                    }))
                }
                Err(e) => reply(req, 500, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/access") => {
            let id = strip_id(p, "/api/messaging-channels/", "/access");
            let (cfg, pending) = match nola_modules::im_gateway::channel_access_snapshot(&store, &id) {
                Ok(snapshot) => snapshot,
                Err(nola_store::StoreError::Conflict(_)) => return reply_err(req, 404, "channel_not_found", crypto_tok),
                Err(_) => return reply_err(req, 500, "storage_error", crypto_tok),
            };
            let tag = nola_modules::im_gateway::channel_access_tag(&id, &cfg, &pending);
            let headers = vec![
                Header::from_bytes("ETag", tag).unwrap(),
                Header::from_bytes("Cache-Control", "no-store").unwrap(),
            ];
            let _ = respond_api_json_with_headers(req, 200,
                &json!({"ok": true, "channel_id": id, "config": cfg, "pending_pairings": pending}), headers, crypto_tok);
        }
        (Method::Put, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/access") => {
            let id = strip_id(p, "/api/messaging-channels/", "/access");
            if body.get("open_dm").is_some_and(|v| !v.is_boolean())
                || body.get("allowed_users").is_some_and(|v| v.as_array().is_none_or(|a| a.iter().any(|s| !s.is_string()))) {
                return reply_err(req, 422, "invalid_argument", crypto_tok);
            }
            let expected = header_value(&req, "if-match");
            let updated = nola_modules::im_gateway::edit_channel_access(&store, &id, expected, |cfg| {
                if let Some(v) = body.get("open_dm").and_then(Value::as_bool) { cfg.open_dm = v; }
                if let Some(arr) = body.get("allowed_users").and_then(Value::as_array) {
                    cfg.allowed_users = arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect();
                }
                if let Some(v) = body.str_any(&["feishu_app_id", "feishuAppId"]) {
                    cfg.feishu_app_id = (!v.trim().is_empty()).then(|| v.trim().to_string());
                }
                if let Some(v) = body.str_any(&["feishu_domain", "feishuDomain"]) {
                    cfg.feishu_domain = (!v.trim().is_empty()).then(|| v.trim().to_string());
                }
                if let Some(v) = body.str_any(&["telegram_api_base", "telegramApiBase"]) {
                    cfg.telegram_api_base = (!v.trim().is_empty()).then(|| v.trim().to_string());
                }
                if let Some(v) = body.str_any(&["weixin_base_url", "weixinBaseUrl"]) {
                    cfg.weixin_base_url = (!v.trim().is_empty()).then(|| v.trim().to_string());
                }
            });
            match updated {
                Ok(cfg) => {
                    let _ = reconcile_messaging_worker(messaging_worker, &store, &suite.workspace_root);
                    reply(req, 200, &json!({"ok": true, "channel_id": id, "config": cfg}));
                }
                Err(nola_store::StoreError::Conflict(code)) if code == "access_changed" => reply_err(req, 412, "conflict", crypto_tok),
                Err(nola_store::StoreError::Conflict(_)) => reply_err(req, 404, "channel_not_found", crypto_tok),
                Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/pairing/approve") => {
            let id = strip_id(p, "/api/messaging-channels/", "/pairing/approve");
            use nola_modules::im_gateway::ChannelApproval;
            let target = match (body.get("code"), body.str_non_empty(&["sender_id", "senderId"])) {
                (Some(Value::String(code)), None) if !code.trim().is_empty() => ChannelApproval::Code(code),
                (None, Some(sender)) => ChannelApproval::Sender(sender),
                _ => return reply_err(req, 422, "invalid_argument", crypto_tok),
            };
            match nola_modules::im_gateway::approve_channel_access(&store, &id, target) {
                Ok(sender) => reply(req, 200, &json!({"ok": true, "channel_id": id, "approved_sender": sender})),
                Err(nola_store::StoreError::Conflict(code)) if code == "channel_not_found" => reply_err(req, 404, "channel_not_found", crypto_tok),
                Err(nola_store::StoreError::Conflict(_)) => reply_err(req, 409, "inactive_pairing", crypto_tok),
                Err(_) => reply_err(req, 500, "storage_error", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/weixin/qr") => {
            let id = strip_id(p, "/api/messaging-channels/", "/weixin/qr");
            let cfg = nola_modules::im_gateway::load_im_channel_config(&store, &id);
            let base = body.str_any(&["base_url", "baseUrl"]).or(cfg.weixin_base_url.as_deref());
            match nola_modules::im_gateway::weixin_ilink_start_qr_login(base, &[]) {
                Ok(qr) => reply(req, 200, &json!({"ok": true, "channel_id": id, "qr": qr})),
                Err(e) => reply(req, 502, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Get, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/weixin/qr/status") => {
            let id = strip_id(p, "/api/messaging-channels/", "/weixin/qr/status");
            let qrcode = parse_query_str(query, "qrcode").unwrap_or_default();
            if qrcode.trim().is_empty() {
                return reply(req, 400, &json!({"ok": false, "error": "missing qrcode query parameter"}));
            }
            let cfg = nola_modules::im_gateway::load_im_channel_config(&store, &id);
            let base_override = parse_query_str(query, "base_url");
            let base = base_override.as_deref().or(cfg.weixin_base_url.as_deref());
            let vault = Vault::open(resolve_vault_path_for_store(&store)).ok();
            match nola_modules::im_gateway::weixin_ilink_poll_qr_status(&store, vault.as_ref(), &id, base, &qrcode) {
                Ok(status) => {
                    if status.bool_any(&["confirmed"]).unwrap_or(false) {
                        let _ = reconcile_messaging_worker(messaging_worker, &store, &suite.workspace_root);
                    }
                    reply(req, 200, &json!({"ok": true, "channel_id": id, "status": status}));
                }
                Err(e) => reply(req, 502, &json!({"ok": false, "error": e})),
            }
        }
        (Method::Post, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/test") => {
            let id = strip_id(p, "/api/messaging-channels/", "/test");
            let Some(ch) = suite.get_record::<Value>("messaging_channel", &id).ok().flatten() else {
                return reply(req, 404, &json!({"ok": false, "error": "channel_not_found", "id": id}));
            };
            let norm = normalize_messaging_channel(&ch, &id, false);
            let has_secret = norm.bool_any(&["has_webhook_secret"]).unwrap_or(false)
                || !resolve_channel_webhook_secret(&store, &ch).trim().is_empty();
            let has_ref = ["credential_ref", "webhook_secret_ref", "verify_token_ref", "account_id"]
                .iter().any(|k| norm.get(*k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()));
            let has_provider_cfg = norm.get("provider_config").and_then(Value::as_object)
                .is_some_and(|m| m.values().any(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())));
            let endpoint_url = norm.str_non_empty(&["endpoint"])
                .or_else(|| norm.get("provider_config").and_then(|pc| pc.str_non_empty(&["endpoint", "webhook_url", "webhookUrl", "url", "base_url"])))
                .map(str::trim).filter(|s| !s.is_empty());
            if let Some(url_str) = endpoint_url {
                use crate::model_control::endpoint::{http_client, Scope};
                let client = match http_client(url_str, Scope::ChannelProbe, std::time::Duration::from_secs(8)) {
                    Err(err) => return reply(req, 400, &json!({"ok": false, "status": "invalid", "connectivity_checked": false, "error": err, "channelId": id})),
                    Ok(builder) => match builder.build() {
                        Ok(c) => c,
                        Err(e) => return reply(req, 500, &json!({"ok": false, "status": "unreachable", "connectivity_checked": false, "error": e.to_string(), "channelId": id})),
                    },
                };
                let now = Utc::now().to_rfc3339();
                match client.head(url_str).send() {
                    Ok(resp) => {
                        let code = resp.status().as_u16();
                        let reachable = resp.status().is_success() || resp.status().is_redirection() || code == 405;
                        let mut out = json!({"ok": reachable, "status": if reachable { "verified" } else { "unreachable" }, "connectivity_checked": true, "httpStatus": code, "channelId": id, "testedAt": now});
                        if !reachable { out["error"] = json!(format!("endpoint returned HTTP {code}")); }
                        reply(req, if reachable { 200 } else { 502 }, &out);
                    }
                    Err(e) => reply(req, 502, &json!({"ok": false, "status": "unreachable", "connectivity_checked": true, "error": e.to_string(), "channelId": id, "testedAt": now})),
                }
            } else if has_secret || has_ref || has_provider_cfg {
                reply(req, 200, &json!({"ok": true, "status": "configured", "connectivity_checked": false, "channelId": id, "testedAt": Utc::now().to_rfc3339()}));
            } else {
                reply(req, 400, &json!({
                    "ok": false, "status": "invalid", "connectivity_checked": false,
                    "error": "missing_channel_configuration",
                    "message": "Configure a webhook secret, credential, token, or endpoint URL before testing this messaging channel."
                }));
            }
        }
        (Method::Post, p) if (p.starts_with("/api/messaging-channels/") && p.ends_with("/inbound")) || p.starts_with("/api/messaging/webhooks/")
                || p.starts_with("/v1/channels/webhook/") || p.starts_with("/api/v1/channels/webhook/") => {
            let (id, kind_override) = if p.starts_with("/api/messaging-channels/") {
                (strip_id(p, "/api/messaging-channels/", "/inbound"), None)
            } else if p.starts_with("/api/messaging/webhooks/") {
                (strip_id(p, "/api/messaging/webhooks/", ""), None)
            } else {
                match p.trim_start_matches("/api").trim_start_matches("/v1/channels/webhook/").split_once('/') {
                    Some((k, cid)) => (percent_decode_path(cid.trim_end_matches('/')), Some(percent_decode_path(k))),
                    None => (String::new(), None),
                }
            };
            let Some(ch) = (!id.is_empty()).then(|| suite.get_record::<Value>("messaging_channel", &id).ok().flatten()).flatten() else {
                let _ = respond_json(req, 404, &json!({"error": "channel_not_found"}));
                return;
            };
            if let Some(ref k_ov) = kind_override {
                let stored_kind = ch.str_or(&["kind"], "");
                if !stored_kind.is_empty() && stored_kind != k_ov.as_str() {
                    let _ = respond_json(req, 404, &json!({"error": "channel_kind_mismatch"}));
                    return;
                }
            }
            let expected_secret = resolve_channel_webhook_secret(&store, &ch);
            let provided = header_value(&req, "x-nola-webhook-token").or_else(|| header_value(&req, "x-webhook-secret"))
                .or_else(|| extract_bearer_token(&req)).unwrap_or("");
            if !verify_inbound_webhook_token(&expected_secret, provided) {
                let _ = respond_json(req, 401, &json!({"error": "invalid_webhook_token"}));
                return;
            }
            match parse_inbound_webhook_payload(ch.str_or(&["kind"], "webhook"), &body) {
                Ok(parsed) => {
                    // A busy worker must not leave an accepted event in the channel history.
                    let start = if let Ok(mut route) = resolve_model_route(&load_active_config(&store)) {
                        crate::config::ensure_fresh_route_credentials(&store, &mut route);
                        let (store, root, id) = (store.clone(), suite.workspace_root.clone(), id.clone());
                        let secret = (!expected_secret.trim().is_empty()).then_some(expected_secret);
                        match ImIngress::Webhook.prepare(move |()| {
                            handle_inbound_webhook_turn_with_secret(&store, route, &root, &id, &body, secret.as_deref()).map(drop)
                        }) {
                            Ok(Some(start)) => Some(start),
                            Ok(None) => {
                                let _ = respond_json(req, 429, &json!({"error": "too_many_requests"}));
                                return;
                            }
                            Err(_) => return reply_err(req, 503, "service_unavailable", crypto_tok),
                        }
                    } else { None };
                    // Delivery metadata must never replace current channel settings or
                    // bring a deleted channel back when another request wins the race.
                    let received = store.with_write_tx(|tx| {
                        let Some(mut current) = tx.get_module_record::<Value>("messaging_channel", &id)? else {
                            return Ok(false);
                        };
                        if current["updated_at_ms"] != ch["updated_at_ms"] || current["kind"] != ch["kind"]
                            || !current.bool_any(&["enabled"]).unwrap_or(false) {
                            return Ok(false);
                        }
                        current["last_received_at"] = json!(Utc::now().to_rfc3339());
                        tx.put_module_record("messaging_channel", &id, &current)?;
                        tx.append_event(&format!("channel:{id}"), "inbound_webhook", parsed.clone(), 10_000)?;
                        Ok(true)
                    });
                    match received {
                        Ok(true) => {}
                        Ok(false) => return reply_err(req, 409, "conflict", crypto_tok),
                        Err(_) => return reply_err(req, 500, "storage_error", crypto_tok),
                    }
                    let turn_scheduled = start.is_some();
                    if let Some(start) = start {
                        if start.send(()).is_err() { return reply_err(req, 503, "service_unavailable", crypto_tok); }
                    }
                    let _ = respond_json(req, 200, &json!({"ok": true, "event": parsed, "turnScheduled": turn_scheduled}));
                }
                Err(e) => { let _ = respond_json(req, 400, &json!({"error": e})); }
            }
        }
        (Method::Get, "/api/messaging-channel-worker") => {
            let Ok(mut val) = load_messaging_worker_snapshot(&store) else {
                return reply_err(req, 500, "storage_error", crypto_tok);
            };
            val["running"] = json!(messaging_worker.lock().unwrap_or_else(|e| e.into_inner()).is_some());
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Put, "/api/messaging-channel-worker") => {
            let mut current = match save_messaging_worker_settings(&store, &body) {
                Ok(snapshot) => snapshot,
                Err((status, code)) => return reply_err(req, status, code, crypto_tok),
            };
            current["running"] = json!(reconcile_messaging_worker(messaging_worker, &store, &suite.workspace_root));
            reply_ok(req, &current, crypto_tok);
        }

        // --- Agent Rooms & Expert Prompt Templates ---
        (Method::Get | Method::Post, "/api/agent-rooms") => {
            let cmd = body.get("command").filter(|v| v.is_object()).unwrap_or(&body);
            let action = cmd.val_any(&["type", "action", "operation"]);
            let mut response = json!({
                "host_id": host_id, "source_store_epoch": ensure_source_store_epoch(&store),
                "executionBackends": crate::execution_backends::apply_external_agents_policy(&store, crate::execution_backends::execution_backend_catalog())
            });
            if method == Method::Post {
                let dispatched = if body.get("command").is_some_and(Value::is_object)
                    || action.and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
                    crate::daemon::dispatch_agent_room_command(&store, &suite, &body)
                } else { Ok(json!({})) };
                match dispatched {
                    Err((code, err)) => {
                        let status = match code { "not_found" => 404, "storage_error" => 500, _ => 400 };
                        reply(req, status, &json!({"ok":false,"code":code,"error":err}));
                        return;
                    }
                    Ok(result) => {
                        response["ok"] = json!(true);
                        response["source_matches"] = json!(true);
                        response["client_id"] = body.get("client_id").unwrap_or(&cmd["client_id"]).clone();
                        response["requestType"] = action.cloned().unwrap_or(Value::Null);
                        response["item"] = result.val_any(&["room", "expert", "submission"]).cloned().unwrap_or(Value::Null);
                        response["result"] = result;
                    }
                }
            }
            match crate::daemon::rooms::directory_records(&store, &suite, true) {
                Ok((rooms, experts)) => {
                    response["rooms"] = json!(rooms);
                    response["experts"] = Value::Array(experts);
                    response["roleTemplates"] = json!(nola_modules::rooms_peers::built_in_role_templates());
                    reply(req, 200, &response);
                }
                Err((code, err)) => reply(req, 500, &json!({"ok":false,"code":code,"error":err})),
            }
        }
        (Method::Delete, p) if p.strip_prefix("/api/agent-rooms/experts/").is_some_and(|r| !r.contains('/')) => {
            let id = strip_id(p, "/api/agent-rooms/experts/", "");
            match crate::daemon::rooms::delete_expert_and_prune_rooms(&store, &id) {
                Ok(deleted) => reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id})),
                Err(error) => reply(req, 500, &json!({"ok": false, "code": "storage_error", "error": error.to_string()})),
            }
        }
        (Method::Delete, p) if p.strip_prefix("/api/agent-rooms/").is_some_and(|r| !r.contains('/')) => {
            let id = strip_id(p, "/api/agent-rooms/", "");
            reply(req, 200, &json!({"ok": true, "deleted": suite.delete_record("agent_room", &id).unwrap_or(false), "id": id}));
        }
        (Method::Post, p) if p.starts_with("/api/agent-rooms/") && p.ends_with("/messages") => {
            let room_id = strip_id(p, "/api/agent-rooms/", "/messages");
            let msg = body.str_or(&["content"], "").to_string();
            let target = body.str_non_empty(&["to", "recipient", "target_recipient"]).map(ToString::to_string);
            match run_with_cautious_model_runner(&store, &suite, |caller, route, policy| {
                RoomRuntime::send_message_to(&suite, caller, route, policy, &room_id, &msg, target.as_deref())
            }) {
                Ok(replies) => reply(req, 200, &json!({"replies": replies})),
                Err(e) => reply(req, 400, &json!({"error": e})),
            }
        }
        (Method::Post, p) if p.starts_with("/api/goals/") && p.ends_with("/run") => {
            let goal_id = strip_id(p, "/api/goals/", "/run");
            match run_with_cautious_model_runner(&store, &suite, |caller, route, policy| {
                GoalWorker::execute_goal(&suite, caller, route, policy, &goal_id, 32, Arc::new(AtomicBool::new(false)))
            }) {
                Ok(goal) => reply(req, 200, &json!({"goal": goal})),
                Err(e) => reply(req, 400, &json!({"error": e})),
            }
        }
        (Method::Post, "/api/automations/tick") => {
            match run_with_cautious_model_runner(&store, &suite, |caller, route, policy| {
                Ok(AutomationScheduler::run_due(&suite, caller, route, policy, Utc::now()))
            }) {
                Ok(results) => reply(req, 200, &json!({"triggered": results.len()})),
                Err(e) => reply(req, 400, &json!({"error": e})),
            }
        }

        // --- Chrome Native Browser Extension Bridge ---
        (Method::Get, "/api/native-browser/status") => {
            let mut st = native_browser.status();
            if let Some(obj) = st.as_object_mut() { obj.entry("hosts").or_insert_with(|| json!([])); }
            reply_ok(req, &st, crypto_tok);
        }
        (Method::Post, "/api/native-browser/command") => {
            if !native_browser.is_locally_connected() {
                return reply(req, 503, &json!({"ok": false, "error": "native_browser_not_connected", "message": "Chrome native browser extension is not connected."}));
            }
            let timeout_sec = body.u64_any(&["timeout_sec", "timeoutSec"]).unwrap_or(20).clamp(1, 60);
            let cmd_id = native_browser.enqueue(body);
            let deadline = Instant::now() + Duration::from_secs(timeout_sec);
            let mut result_payload = None;
            while Instant::now() < deadline {
                if let Some(res) = native_browser.take_result(&cmd_id) {
                    result_payload = Some(res);
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            match result_payload {
                Some(res) => reply(req, 200, &res),
                None => reply(req, 504, &json!({"ok": false, "command_id": cmd_id, "error": "native_browser_timeout", "message": "Timed out waiting for Chrome extension response."})),
            }
        }
        (Method::Post, "/api/native-browser/host/poll") => {
            let payload = match native_browser.poll_next() {
                Some(next) => json!({"type": "command", "command": next}),
                None => json!({"type": "idle", "retry_ms": 500}),
            };
            let _ = respond_json(req, 200, &payload);
        }
        (Method::Post, "/api/native-browser/host/result") => {
            if let Some(id) = body.str_any(&["command_id"]) { native_browser.submit_result(id.to_string(), body); }
            let _ = respond_json(req, 200, &json!({"ok": true}));
        }

        // --- Generic Unified Module CRUD (/api/modules/<kind>) with SEC-7 Allowlist ---
        (Method::Get | Method::Post | Method::Delete, p) if p.starts_with("/api/modules/") => {
            let rest = p.trim_start_matches("/api/modules/");
            let (kind, id) = if method == Method::Delete {
                let Some((k, i)) = rest.split_once('/') else {
                    return reply(req, 400, &json!({"error": "missing module id"}));
                };
                (k, Some(percent_decode_path(i)))
            } else { (rest, None) };
            if !is_allowed_module_kind(kind) {
                return reply(req, 403, &json!({"error": "module_kind_forbidden", "kind": kind}));
            }
            match method {
                Method::Get => core_command(req, "module_list", json!({"kind": kind})),
                Method::Post => core_command(req, "module_upsert", json!({"kind": kind, "record": body})),
                _ => core_command(req, "module_delete", json!({"kind": kind, "id": id.unwrap_or_default()})),
            }
        }

        // --- Unknown API endpoints never fall through to static assets ---
        (_, p) if p.starts_with("/api/") => reply_err(req, 404, "not_found", crypto_tok),
        // --- SPA Convenience Redirect: `/automations` -> `/scheduled-actions` ---
        (Method::Get, "/automations" | "/ui/automations") => {
            let _ = req.respond(Response::empty(StatusCode(302)).with_header(hdr(b"Location", b"/scheduled-actions")));
        }
        // --- Static frontend assets (/ui/*, /static/*, and SPA fallback) ---
        (Method::Get, p) => serve_static_asset(req, ui_dir, static_dir, p),
        _ => { let _ = respond_json(req, 404, &json!({"error": "not_found"})); }
    }
}

fn artifact_mime_for_path(path: &std::path::Path, explicit: Option<&str>) -> &'static str {
    if let Some(m) = explicit {
        match m.trim().to_ascii_lowercase().as_str() {
            "image/png" => return "image/png",
            "image/jpeg" | "image/jpg" => return "image/jpeg",
            "image/webp" => return "image/webp",
            "image/gif" => return "image/gif",
            "image/svg+xml" => return "image/svg+xml",
            "video/mp4" => return "video/mp4",
            "video/webm" => return "video/webm",
            "video/quicktime" => return "video/quicktime",
            _ => {}
        }
    }
    match path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        _ => "application/octet-stream",
    }
}

/// Parse an RFC 7233 single byte range (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`).
/// Returns `Ok(None)` when the header is not a `bytes=` range, `Ok(Some((start, end)))` (inclusive)
/// when satisfiable, or `Err(())` when unsatisfiable (`416 Range Not Satisfiable`).
/// The part of a file that a `Range` header asks for. `Ok(None)` means the whole file: a header that
/// is not understood, or asks for several parts at once, is to be ignored (RFC 9110, 14.2).
fn parse_byte_range(header: &str, total: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some((unit, spec)) = header.trim().split_once('=') else { return Ok(None) };
    if !unit.trim().eq_ignore_ascii_case("bytes") || spec.contains(',') { return Ok(None); }
    let Some((start, end)) = spec.split_once('-') else { return Ok(None) };
    let (start, end) = match (start.trim(), end.trim()) {
        ("", last) => match last.parse::<u64>() {
            Ok(0) => return Err(()),
            Ok(last) => (total.saturating_sub(last), u64::MAX),
            Err(_) => return Ok(None),
        },
        (start, end) => {
            let Ok(start) = start.parse::<u64>() else { return Ok(None) };
            let Ok(end) = (if end.is_empty() { Ok(u64::MAX) } else { end.parse::<u64>() }) else { return Ok(None) };
            if end < start { return Ok(None); }
            (start, end)
        }
    };
    if start >= total { return Err(()); }
    Ok(Some((start, end.min(total - 1))))
}

/// Answer with a file, or with the part of it that was asked for. Players need the length to seek,
/// and Safari plays nothing without it.
fn respond_with_ranges<R: Read + std::io::Seek + Send>(req: tiny_http::Request, mut headers: Vec<Header>, total: u64, mut source: R) {
    let header = |name: &str, value: &str| Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap();
    headers.push(header("Accept-Ranges", "bytes"));
    let (status, start, length) = match header_value(&req, "range").map_or(Ok(None), |range| parse_byte_range(range, total)) {
        Err(()) => {
            headers.push(header("Content-Range", &format!("bytes */{total}")));
            let _ = req.respond(Response::new(StatusCode(416), headers, std::io::empty(), Some(0), None));
            return;
        }
        Ok(Some((start, end))) => {
            headers.push(header("Content-Range", &format!("bytes {start}-{end}/{total}")));
            (206, start, end - start + 1)
        }
        Ok(None) => (200, 0, total),
    };
    if source.seek(std::io::SeekFrom::Start(start)).is_err() {
        let _ = respond_json(req, 500, &json!({ "error": "storage_error" }));
        return;
    }
    // Exactly as long as announced, even if a program shortens the file meanwhile.
    let body = source.take(length).chain(std::io::repeat(0)).take(length);
    let response = Response::new(StatusCode(status), headers, body, usize::try_from(length).ok(), None);
    let _ = req.respond(response.with_chunked_threshold(usize::MAX));
}

const MAX_SERVED_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;

fn file_uri_to_path(raw_after_scheme: &str) -> PathBuf {
    let literal = PathBuf::from(raw_after_scheme); if literal.exists() || !raw_after_scheme.contains('%') { return literal; }
    PathBuf::from(percent_decode_path(raw_after_scheme))
}

/// tiny_http accepts ASCII headers only. Keep an ASCII fallback and send
/// the real UTF-8 download name as an RFC 8187 extended parameter.
fn disposition_header(name: &str, inline: bool) -> Header {
    let clean: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"'))
        .take(200).collect();
    let name = clean.trim_matches(['.', ' ']);
    let name = if name.is_empty() { "attachment" } else { name };
    let fallback: String = name.chars().map(|c| {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }
    }).collect();
    let action = if inline { "inline" } else { "attachment" };
    let value = format!("{action}; filename=\"{fallback}\"; filename*=UTF-8''{}", percent_encode_path_segment(name));
    Header::from_bytes(&b"Content-Disposition"[..], value.as_bytes())
        .unwrap_or_else(|_| Header::from_bytes(&b"Content-Disposition"[..], action.as_bytes()).unwrap())
}

fn extract_effect_sha256(effect: &Value) -> Option<&str> {
    let transition = effect.get("transition")?;
    if transition.pointer("/after/kind").and_then(Value::as_str) == Some("sha256") {
        if let Some(val) = transition.pointer("/after/value").and_then(Value::as_str) { return Some(val); }
    }
    transition.pointer("/after/Sha256").or_else(|| transition.pointer("/Created/after/Sha256"))
        .or_else(|| transition.pointer("/Modified/after/Sha256")).or_else(|| transition.pointer("/after/sha256")).and_then(Value::as_str)
}

fn resolve_conversation_artifact_file(store: &Store, conv_id: &str, artifact_id: &str) -> Option<(PathBuf, Option<String>)> {
    let needle = artifact_id.trim();
    if needle.is_empty() { return None; }

    let match_obj = |obj: &Value| -> Option<(PathBuf, Option<String>)> {
        let id_match = [
            "id",
            "artifact_id",
            "artifactId",
            "attachment_id",
            "attachmentId",
            "sha256",
            "after_sha256",
            "name",
            "filename",
            "title",
        ].iter().any(|k| obj.get(*k).and_then(Value::as_str) == Some(needle));
        if !id_match { return None; }
        let path = if let Some(p) = obj.get("path").and_then(Value::as_str) {
            PathBuf::from(p)
        } else if let Some(u) = obj.get("uri").and_then(Value::as_str).and_then(|u| u.strip_prefix("file://"))
        {
            file_uri_to_path(u)
        } else { return None; };
        let mime = obj.get("mimeType").or_else(|| obj.get("mime_type")).and_then(Value::as_str).map(ToString::to_string);
        Some((path, mime))
    };

    // A file preview does not need all resource bodies, UI surfaces or the
    // complete journal. Only inspect attachment parts owned by this session.
    if let Some(found) = store.find_journal_attachment(conv_id, |part| {
        let data = part.pointer("/metadata/data")?;
        let uri = data.pointer("/uri/value").or_else(|| data.get("uri"))?.as_str()?;
        let path = file_uri_to_path(uri.strip_prefix("file://")?);
        let name = data.pointer("/name/value").or_else(|| data.get("name")).and_then(Value::as_str);
        if data["attachment_id"].as_str() == Some(needle) || part["part_id"].as_str() == Some(needle)
            || name == Some(needle) || path.file_name().and_then(|s| s.to_str()) == Some(needle)
        {
            let mime = data.pointer("/mime_type/value").or_else(|| data.get("mime_type"))
                .and_then(Value::as_str).map(str::to_owned);
            return Some((path, mime));
        }
        None
    }).ok().flatten() {
        return Some(found);
    }

    if let Some(found) = store.visit_asset_events(conv_id, true, |mut ev| {
        for field in ["attachments", "images", "output_artifacts"] {
            if let Some(items) = ev.payload.get_mut(field).and_then(Value::as_array_mut) {
                for (index, item) in items.iter_mut().enumerate() {
                    if let Some(obj) = item.as_object_mut() {
                        if field == "output_artifacts" {
                            obj.entry("id").or_insert_with(|| json!(format!("art-{}-{index}", ev.seq)));
                        } else if field == "attachments" && !obj.contains_key("id") {
                            let fallback = obj.str_non_empty(&["resourceId", "resource_id"])
                                .map(str::to_owned).unwrap_or_else(|| format!("res-{}-{index}", ev.seq));
                            obj.insert("id".into(), Value::String(fallback));
                        }
                    }
                    if let Some(found) = match_obj(item) { return Some(found); }
                }
            }
        }
        if let Some(found) = ev.payload.get("resource").and_then(match_obj) { return Some(found); }
        if matches!(ev.kind.as_str(), "tool_finished" | "file_modified") && needle == format!("file-{}", ev.seq) {
            if let Some(path) = ev.payload["path"].as_str() { return Some((PathBuf::from(path), None)); }
        }
        for effect in ev.payload.arr_any(&["effects"]).into_iter().flatten() {
            let Some(uri) = effect["uri"].as_str().and_then(|u| u.strip_prefix("file://")) else { continue; };
            let path = file_uri_to_path(uri);
            if extract_effect_sha256(effect) == Some(needle) || path.file_name().and_then(|s| s.to_str()) == Some(needle) {
                return Some((path, None));
            }
        }
        None
    }).ok().flatten() {
        return Some(found);
    }
    // Older explicitly stored resource links may contain local paths.
    if let Ok(Some(values)) = store.get_kv(&format!("conv_resources:{conv_id}")) {
        if let Some(found) = values.as_array().and_then(|values| values.iter().find_map(match_obj)) {
            return Some(found);
        }
    }
    store.conversation_resource_list(Some(conv_id), false).ok()?.iter().find_map(match_obj)
}

fn serve_conversation_artifact(req: tiny_http::Request, store: &Store, conv_id: &str, artifact_id: &str) {
    let not_found = |req: tiny_http::Request| {
        let _ = respond_json(
            req,
            404,
            &json!({"error": "artifact_not_found", "artifact_id": artifact_id}),
        );
    };

    let Ok(Some(session)) = store.get_session(conv_id) else { return not_found(req); };

    let Some((candidate_path, explicit_mime)) = resolve_conversation_artifact_file(store, conv_id, artifact_id)
    else { return not_found(req); };

    // Reject non-regular files (FIFOs, sockets, devices, directories) before reading.
    let Ok(sym_meta) = std::fs::symlink_metadata(&candidate_path) else { return not_found(req); };
    if !sym_meta.file_type().is_file() && !sym_meta.file_type().is_symlink() { return not_found(req); }

    let Ok(canon) = std::fs::canonicalize(&candidate_path) else { return not_found(req); };
    let Ok(target_meta) = std::fs::symlink_metadata(&canon) else { return not_found(req); };
    if !target_meta.file_type().is_file() { return not_found(req); }

    // Enforce directory containment: file must live inside the conversation workspace or `<store_dir>/artifacts/`.
    let mut allowed_roots: Vec<PathBuf> = Vec::new();
    if let Ok(root) = crate::turn_context::checked_workspace(std::path::Path::new(&session.workspace_root)) {
        allowed_roots.push(root);
    }
    if let Some(store_dir) = resolve_vault_path_for_store(store).parent() {
        let artifacts_dir = store_dir.join("artifacts");
        if let Ok(c) = std::fs::canonicalize(&artifacts_dir) { allowed_roots.push(c); }
    }
    if !allowed_roots.iter().any(|root| canon.starts_with(root)) { return not_found(req); }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(file) = options.open(&canon) else { return not_found(req); };
    let Ok(file_meta) = file.metadata() else { return not_found(req); };
    if !file_meta.file_type().is_file() { return not_found(req); }
    if file_meta.len() > MAX_SERVED_ARTIFACT_BYTES {
        let _ = respond_json(
            req,
            413,
            &json!({
                "error": "artifact_too_large",
                "artifact_id": artifact_id,
                "max_bytes": MAX_SERVED_ARTIFACT_BYTES
            }),
        );
        return;
    }

    // Fix the maximum readable length at admission. A preview streams from
    // the opened regular file even if the producing tool continues writing.
    let mime = artifact_mime_for_path(&canon, explicit_mime.as_deref());
    let ct = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes()).unwrap_or_else(|_| {
        Header::from_bytes(&b"Content-Type"[..], &b"application/octet-stream"[..]).unwrap()
    });
    let cc = Header::from_bytes(&b"Cache-Control"[..], &b"private, no-cache"[..]).unwrap();
    let nosniff = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap();
    let csp = Header::from_bytes(
        &b"Content-Security-Policy"[..],
        &b"default-src 'none'; sandbox"[..],
    ).unwrap();

    let mut headers = vec![ct, cc, nosniff, csp];
    if matches!(mime, "image/svg+xml" | "application/octet-stream") {
        let name = canon.file_name().and_then(|s| s.to_str()).unwrap_or("artifact.svg");
        headers.push(disposition_header(name, false));
    }

    respond_with_ranges(req, headers, file_meta.len(), file);
}
