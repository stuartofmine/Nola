// SPDX-License-Identifier: Apache-2.0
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
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use nola_engine::{
    compact_session_now, is_plan_mode, load_session_plan, load_session_todos, AgentEngine,
    AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
    SubagentManager,
};
use nola_llm::LlmClient;
use nola_mcp::McpManager;
use nola_modules::local_models_plugins::active_desktop_plugin_pages;
use nola_modules::a2ui::{
    commit_ui_submission, list_conversation_surfaces, preview_ui_surface, read_ui_surface_changes,
    read_ui_surface_revision, UiDraftPreviewInput, UiInteraction, UiSurfaceIdentity,
    UiSurfaceRevisionRef,
};
use nola_modules::automations_messaging::handle_inbound_webhook_turn_with_secret;
use nola_modules::{
    effective_mcp_servers,
    built_in_role_templates, check_for_update, index_data_source,
    install_plugin_package, list_data_source_usage,
    list_harness_plugins, parse_inbound_webhook_payload, probe_engine_status, probe_hardware,
    recommend_local_models_for_source, reconcile_enabled_plugins, run_engine_setup_with_opt_in,
    search_hub_models, spawn_background_goal_worker, verify_inbound_webhook_token,
    AutomationScheduler, GoalWorker, LocalModelProcessManager, ModelDownloadManager,
    ModelDownloadPlan, ModulesSuite, RoomRuntime,
};
use nola_store::{EventPage, Store, Vault};
use nola_tools::{
    BrowserManager, NativeBrowserBridge, PtyManager, ShellExecutionPipeline, ToolContext,
    ToolRegistry,
};
use nola_types::{
    new_id, now_ms, sha256_hex, HostCapabilities, MemoryItem, ModelCapabilities, PermissionProfile,
    PluginRecord, Session,
};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::config::{
    build_frozen_system_blocks, default_home_dir, load_active_config,
    resolve_model_route, resolve_vault_path_for_store, save_applied_config, vault_secret_key,
    ConnectionConfig, DefaultModelSelection, ModelEntry,
};
use crate::web_api::{
    build_agent_settings_snapshot, build_dashboard_snapshot, build_model_profiles_response,
    build_workspace_review, canonical_automation_format, conversation_configuration_json,
    conversation_knowledge_key, ensure_host_id, ensure_source_store_epoch,
    infer_model_capabilities, load_conversation_knowledge, memory_item_to_record_with_store,
    memory_meta_key, ms_to_rfc3339, normalize_automation_record, normalize_data_source_record,
    persist_memory_v2_metadata, host_skills, reconstruct_v2_messages,
    session_meta_key,
    session_to_conversation_json, session_usage_json, sync_agent_settings_mcp_servers,
    sync_web_model_profiles_cache,
};

mod activity;
pub(crate) use activity::build_conversation_task_projection_items;
mod attachments;
mod auth;
mod chat_sse;
mod chatgpt_plan;
mod gateway;
mod helpers;
mod interactions;
mod model_inventory;
mod network_guard;
mod oauth;
fn paired_ui_queue_key(conversation: &str, client: &str) -> String {
    format!("ui_queue:{}", json!([conversation, client]))
}

mod paired;
mod static_assets;
mod tailcat;
pub(crate) mod tailcat_client;
#[cfg(test)]
mod tests;

pub use auth::{validate_native_browser_token, validate_same_origin, BoundedNonceCache};

use activity::*;
use attachments::*;
use auth::*;
use chat_sse::*;
use gateway::*;
use helpers::*;
use interactions::*;
use crate::model_import::{
    handle_web_model_import_commit, handle_web_model_import_plan,
};
#[cfg(test)]
use crate::model_import::parse_model_import_candidates;
use model_inventory::*;
use network_guard::*;
use oauth::*;
use paired::*;
use static_assets::*;
use tailcat::*;

const MAX_CONCURRENT_SSE_REQUESTS: usize = 32;
const MAX_CONCURRENT_API_REQUESTS: usize = 64;
const MAX_CONCURRENT_CONTROL_REQUESTS: usize = 32;

struct WebServerState {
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
    active_cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    pending_interactions: Arc<PendingInteractions>,
    native_browser: Arc<NativeBrowserBridge>,
    browser_manager: Arc<BrowserManager>,
    tool_plans: Arc<Mutex<BTreeMap<String, Value>>>,
    mcp_manager: Arc<McpManager>,
    pty_manager: Arc<PtyManager>,
    shell_pipeline: Arc<ShellExecutionPipeline>,
    subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>>,
    tailcat: TailcatConfig,
    tailcat_leases: Arc<TailcatLeaseManager>,
    messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    oauth_flows: Arc<Mutex<BTreeMap<String, OAuthFlowState>>>,
    auxiliary_ops: Arc<Mutex<BTreeMap<String, Value>>>,
    self_lan_host: Option<crate::lan_discovery::DiscoveredLanHost>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestPool {
    Control,
    Sse,
    Api,
}

fn classify_request_pool(method: &Method, url: &str, accept_header: Option<&str>) -> RequestPool {
    let raw_path = url.split('?').next().unwrap_or(url);
    let normalized = raw_path
        .strip_prefix("/api/mobile/")
        .map(|rest| format!("/api/{rest}"));
    let path = normalized.as_deref().unwrap_or(raw_path);

    if path == "/api/health"
        || path.ends_with("/cancel")
        || (path.starts_with("/api/chat/conversations/")
            && (path.ends_with("/runtime-state")
                || path.ends_with("/runtime-snapshot")
                || path.contains("/approvals/")
                || path.contains("/questions/")))
    {
        return RequestPool::Control;
    }

    let accepts_sse = accept_header
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    if accepts_sse
        || (*method == Method::Get
            && (path == "/api/native-browser/host/poll"
                || (path.starts_with("/api/chat/conversations/")
                    && path.ends_with("/tasks/events"))))
    {
        return RequestPool::Sse;
    }

    RequestPool::Api
}

struct RequestLimiter {
    sse: AtomicUsize,
    api: AtomicUsize,
    control: AtomicUsize,
    max_sse: usize,
    max_api: usize,
    max_control: usize,
}

impl RequestLimiter {
    fn new(max_sse: usize, max_api: usize, max_control: usize) -> Arc<Self> {
        Arc::new(Self {
            sse: AtomicUsize::new(0),
            api: AtomicUsize::new(0),
            control: AtomicUsize::new(0),
            max_sse,
            max_api,
            max_control,
        })
    }

    fn default_limits() -> Arc<Self> {
        Self::new(
            MAX_CONCURRENT_SSE_REQUESTS,
            MAX_CONCURRENT_API_REQUESTS,
            MAX_CONCURRENT_CONTROL_REQUESTS,
        )
    }

    fn counter_and_limit(&self, pool: RequestPool) -> (&AtomicUsize, usize) {
        match pool {
            RequestPool::Sse => (&self.sse, self.max_sse),
            RequestPool::Api => (&self.api, self.max_api),
            RequestPool::Control => (&self.control, self.max_control),
        }
    }

    fn try_acquire(self: &Arc<Self>, pool: RequestPool) -> Option<RequestSlotGuard> {
        let (counter, limit) = self.counter_and_limit(pool);
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= limit {
                return None;
            }
            match counter.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(RequestSlotGuard {
                        limiter: Arc::clone(self),
                        pool,
                    });
                }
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
            !h.is_null()
                && h != (-1isize as *mut std::ffi::c_void)
                && GetFileType(h) == FILE_TYPE_PIPE
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

pub fn run_web_server(
    store: Store,
    suite: Arc<ModulesSuite>,
    args: &[String],
    mut json_mode: bool,
) -> Result<u8, String> {
    let mut host = "127.0.0.1".to_string();
    let mut port: u16 = 5001;
    let mut web_root: Option<PathBuf> = None;
    let mut assets_override: Option<PathBuf> = None;
    let mut tailcat_ingress = false;
    let mut tailcat_helper: Option<PathBuf> = None;
    let mut tailcat_helper_sha256: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(p_raw) = arg.strip_prefix("--port=") {
            port = p_raw
                .parse::<u16>()
                .map_err(|_| format!("invalid --port value: '{p_raw}'"))?;
            i += 1;
            continue;
        }
        if let Some(h) = arg.strip_prefix("--host=") {
            host = h.to_string();
            i += 1;
            continue;
        }
        if let Some(r) = arg.strip_prefix("--web-root=") {
            web_root = Some(PathBuf::from(r));
            i += 1;
            continue;
        }
        if let Some(a) = arg.strip_prefix("--assets=") {
            assets_override = Some(PathBuf::from(a));
            i += 1;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--tailcat-ingress=") {
            tailcat_ingress = !matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off" | ""
            );
            i += 1;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--tailcat-helper=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                tailcat_helper = Some(PathBuf::from(trimmed));
            }
            i += 1;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--tailcat-helper-sha256=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                tailcat_helper_sha256 = Some(trimmed.to_string());
            }
            i += 1;
            continue;
        }
        match arg {
            "--host" => {
                i += 1;
                if let Some(h) = args.get(i) {
                    host = h.clone();
                }
            }
            "--port" => {
                i += 1;
                let Some(raw_port) = args.get(i) else {
                    return Err("missing value for --port".into());
                };
                port = raw_port
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port value: '{raw_port}'"))?;
            }
            "--web-root" => {
                i += 1;
                if let Some(r) = args.get(i) {
                    web_root = Some(PathBuf::from(r));
                }
            }
            "--assets" => {
                i += 1;
                if let Some(a) = args.get(i) {
                    assets_override = Some(PathBuf::from(a));
                }
            }
            "--tailcat-ingress" => {
                if let Some(next) = args.get(i + 1).filter(|s| !s.starts_with("--")) {
                    tailcat_ingress = !matches!(
                        next.trim().to_ascii_lowercase().as_str(),
                        "0" | "false" | "no" | "off"
                    );
                    i += 1;
                } else {
                    tailcat_ingress = true;
                }
            }
            "--tailcat-helper" => {
                i += 1;
                let Some(h) = args.get(i).filter(|s| !s.trim().is_empty()) else {
                    return Err("missing value for --tailcat-helper".into());
                };
                tailcat_helper = Some(PathBuf::from(h.trim()));
            }
            "--tailcat-helper-sha256" => {
                i += 1;
                let Some(digest) = args.get(i).filter(|s| !s.trim().is_empty()) else {
                    return Err("missing value for --tailcat-helper-sha256".into());
                };
                tailcat_helper_sha256 = Some(digest.trim().to_string());
            }
            "--json" => {
                json_mode = true;
            }
            other => return Err(format!("nola web: {other} (nola web --help)")),
        }
        i += 1;
    }

    if let Some(ref helper_path) = tailcat_helper {
        let _ = verified_tailcat_command(helper_path, tailcat_helper_sha256.as_deref())?;
    } else if tailcat_helper_sha256.is_some() {
        return Err("--tailcat-helper-sha256 requires --tailcat-helper".into());
    }

    let (ui_dir, static_dir) = if let Some(root) = web_root {
        let ui = root.join("app/static/ui");
        let st = root.join("app/static");
        if ui.is_dir() {
            (ui, st)
        } else {
            (root.clone(), root)
        }
    } else if let Some(assets) = assets_override {
        (assets.clone(), assets)
    } else {
        let built_ui = suite.workspace_root.join("apps/web/app/static/ui");
        let dist_ui = suite.workspace_root.join("apps/web/frontend/dist");
        let ui = if built_ui.is_dir() { built_ui } else { dist_ui };
        let st = suite.workspace_root.join("apps/web/app/static");
        (ui, st)
    };

    let addr = format!("{host}:{port}");
    let server = Arc::new(Server::http(&addr).map_err(|e| format!("failed to bind {addr}: {e}"))?);
    let bound_port = server
        .server_addr()
        .to_ip()
        .map(|s| s.port())
        .unwrap_or(port);
    let loopback = is_loopback_host(&host);
    let host_id = ensure_host_id(&store);
    let token_path = mobile_access_token_path();
    let (access_token, env_token_override) = load_or_create_web_access_token();
    let tailcat = TailcatConfig {
        ingress: tailcat_ingress,
        helper_path: tailcat_helper,
        helper_sha256: tailcat_helper_sha256,
        web_port: bound_port,
    };
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    if json_mode && stdin_is_pipe() {
        let server_stdin = Arc::clone(&server);
        let flag_stdin = Arc::clone(&shutdown_flag);
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 256];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            flag_stdin.store(true, Ordering::SeqCst);
            server_stdin.unblock();
        });
    }
    #[cfg(unix)]
    {
        if let Ok(mut signals) = signal_hook::iterator::Signals::new([
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
        ]) {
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
    let active_cancels: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let pending_interactions = Arc::new(PendingInteractions::with_runtime(
        crate::shared_conversation_runtime(),
    ));
    let native_browser = Arc::new(NativeBrowserBridge::default());
    let browser_manager = Arc::new(BrowserManager::with_native_bridge(Arc::clone(
        &native_browser,
    )));
    let tool_plans: Arc<Mutex<BTreeMap<String, Value>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let tailcat_leases = Arc::new(TailcatLeaseManager::default());
    let messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
    let oauth_flows: Arc<Mutex<BTreeMap<String, OAuthFlowState>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let auxiliary_ops: Arc<Mutex<BTreeMap<String, Value>>> = Arc::new(Mutex::new(BTreeMap::new()));

    // Reconcile enabled harness plugins on startup so plugin MCP servers & skills are wired cleanly.
    let _ = reconcile_enabled_plugins(&store, &suite.workspace_root);

    let vault_arc = Vault::open(resolve_vault_path_for_store(&store))
        .ok()
        .map(Arc::new);
    let mcp_manager = Arc::new(McpManager::new(vault_arc));
    let pty_manager = Arc::new(PtyManager::default());
    let shell_pipeline = Arc::new(ShellExecutionPipeline::default());
    let initial_subagents = crate::config::http_model_caller(300).ok().map(|caller| {
        let caller: Arc<dyn ModelCaller> = Arc::new(
            caller.with_local_runtime_verifier(
                nola_modules::LocalModelProcessManager::verifies_local_route,
            ),
        );
        let mgr = Arc::new(SubagentManager::new(store.clone(), caller));
        let _ = mgr.reconcile_orphaned_tasks();
        mgr
    });
    let subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>> =
        Arc::new(Mutex::new(initial_subagents));

    // Spawn background automation scheduler so Web-created automations execute on schedule.
    let scheduler_llm = LlmClient::new(300).ok().map(Arc::new);
    let scheduler_stop = nola_modules::scheduler::spawn_host_scheduler(
        Arc::clone(&suite),
        scheduler_llm,
        crate::daemon::scheduler_route_resolver(store.clone()),
    );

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

    let (self_lan_host, lan_advertiser) = if !loopback {
        let advertised_ip = if is_wildcard_bind_host(&host) {
            crate::lan_discovery::select_best_lan_ipv4()
        } else {
            host.parse::<std::net::Ipv4Addr>()
                .ok()
                .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
                .or_else(crate::lan_discovery::select_best_lan_ipv4)
        };
        if let Some(ip) = advertised_ip {
            let announcement = crate::lan_discovery::LanHostAnnouncement {
                host_id: host_id.clone(),
                name: crate::lan_discovery::local_host_display_name(),
                ip,
                port: bound_port,
                version: "2.0.0".to_string(),
                tailcat: tailcat.ingress,
            };
            let self_host = announcement.to_discovered_host();
            let advertiser = crate::lan_discovery::LanDiscoveryAdvertiser::start(announcement);
            (Some(self_host), Some(advertiser))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let reconciled_orphans = reconcile_orphaned_paired_workers(&store);
    if reconciled_orphans > 0 {
        eprintln!(
            "[nola-web] INFO reconciled {reconciled_orphans} orphaned paired run(s) from previous host process"
        );
    }

    if json_mode {
        println!(
            "{}",
            server_started_handshake_full(&host, bound_port, &host_id, &access_token, &token_path)
        );
    } else {
        println!("Nola v2 WebHost listening on http://{host}:{bound_port}");
    }
    let _ = std::io::stdout().flush();

    let state = Arc::new(WebServerState {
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
        active_cancels,
        pending_interactions,
        native_browser,
        browser_manager,
        tool_plans,
        mcp_manager,
        pty_manager,
        shell_pipeline,
        subagent_manager,
        tailcat,
        tailcat_leases: Arc::clone(&tailcat_leases),
        messaging_worker: Arc::clone(&messaging_worker),
        oauth_flows,
        auxiliary_ops,
        self_lan_host,
    });
    let request_limiter = RequestLimiter::default_limits();

    for req in server.incoming_requests() {
        if shutdown_flag.load(Ordering::SeqCst) {
            break;
        }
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
    scheduler_stop.store(true, Ordering::Relaxed);
    goal_worker_stop.store(true, Ordering::Relaxed);
    if let Ok(mut guard) = messaging_worker.lock() {
        if let Some(stop) = guard.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
    let active_conv_ids: Vec<String> = {
        let map = state
            .active_cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for flag in map.values() {
            flag.store(true, Ordering::SeqCst);
        }
        map.keys().cloned().collect()
    };
    let mut cancel_convs: std::collections::BTreeSet<String> = active_conv_ids.into_iter().collect();
    for pending in state.pending_interactions.runtime.interactions().all_pending() {
        cancel_convs.insert(pending.conversation_id().to_string());
    }
    for conv_id in cancel_convs {
        state.pending_interactions.runtime.request_cancel(&conv_id);
        state
            .pending_interactions
            .runtime
            .interactions()
            .cancel_conversation(&conv_id, true);
    }
    state.pty_manager.close_all();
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
    let active_cancels = &state.active_cancels;
    let pending_interactions = &state.pending_interactions;
    let native_browser = &state.native_browser;
    let browser_manager = &state.browser_manager;
    let tool_plans = &state.tool_plans;
    let mcp_manager = &state.mcp_manager;
    let pty_manager = &state.pty_manager;
    let shell_pipeline = &state.shell_pipeline;
    let subagent_manager = &state.subagent_manager;
    let tailcat = &state.tailcat;
    let tailcat_leases = &state.tailcat_leases;
    let messaging_worker = &state.messaging_worker;
    let oauth_flows = &state.oauth_flows;
    let auxiliary_ops = &state.auxiliary_ops;

    let full_url = req.url().to_string();
    let (raw_path, query) = full_url.split_once('?').unwrap_or((full_url.as_str(), ""));
    let normalized_path = if let Some(rest) = raw_path.strip_prefix("/api/mobile/") {
        format!("/api/{rest}")
    } else if raw_path == "/api/mobile" {
        "/api".to_string()
    } else {
        raw_path.to_string()
    };
    let path = normalized_path.as_str();
    let method = req.method().clone();
    let method_str = method_as_str(&method);

    let is_gateway_route = path.starts_with("/gateway/v1/");
    let is_native_browser_host_route = matches!(
        path,
        "/api/native-browser/host/poll" | "/api/native-browser/host/result"
    );
    let is_inbound_webhook_route = is_inbound_webhook_path(path);

    if is_native_browser_host_route {
        if !validate_native_browser_token_with_store(&req, Some(&store)) {
            let _ = respond_json(
                req,
                401,
                &json!({"error": "unauthorized_native_browser_host"}),
            );
            return;
        }
    } else if !is_gateway_route && !is_inbound_webhook_route {
        if let Err(reason) = validate_same_origin(&req) {
            let _ = respond_json(
                req,
                403,
                &json!({"error": "csrf_blocked", "message": reason}),
            );
            return;
        }
    }

    let raw_body = match read_raw_body(&mut req) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = respond_json(req, 413, &json!({"error": err}));
            return;
        }
    };
    let is_public_api = matches!(
        path,
        "/api/health" | "/api/web/session" | "/api/web/login" | "/api/login"
    ) || is_native_browser_host_route
        || is_inbound_webhook_route;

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
    let has_explicit_auth = header_value(&req, "x-nola-mobile-auth").is_some()
        || header_value(&req, "authorization").is_some();
    let local_trust =
        !tailcat.ingress && compute_local_trust(loopback, env_token_override, raw_path, has_explicit_auth);
    let plan_local_trust = local_trust && header_value(&req, "host")
        .is_some_and(chatgpt_plan::is_loopback_host);
    if !local_trust && path.starts_with("/api/") && !is_public_api && !req_authenticated {
        let _ = respond_json(req, 401, &json!({"error": "unauthorized"}));
        return;
    }

    // SEC-1: Check `x-nola-nonce` independently AFTER authentication succeeds and in its own
    // bounded bucket so unauthenticated flooding cannot evict mobile HMAC nonces.
    if req_authenticated || local_trust {
        if let Some(nonce) = header_value(&req, "x-nola-nonce")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
        {
            if !nonces
                .lock()
                .unwrap()
                .record_header_if_fresh(format!("hdr:{nonce}"))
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
    } else {
        parse_json_or_empty(&raw_body)
    };

    // --- Model Gateway Reverse Proxy (/gateway/v1/*) ---
    if is_gateway_route {
        handle_gateway_route(req, &store, &suite, &method, path, query, &raw_body);
        return;
    }

    match (method.clone(), path) {
        // --- Health, Session, Auth & Software Update ---
        (Method::Get, "/api/health") => {
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "version": "2.0.0",
                    "service": "nola-v2",
                    "mode": "web",
                    "host": {
                        "id": host_id,
                        "permissionProtocolVersion": 1
                    }
                }),
                crypto_tok,
            );
        }
        (Method::Get, "/api/lan/hosts") => {
            let discovered = crate::lan_discovery::discover_lan_hosts(350);
            let hosts = crate::lan_discovery::merge_discovered_hosts(
                discovered,
                state.self_lan_host.clone(),
            );
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "hosts": hosts
                }),
                crypto_tok,
            );
        }
        (Method::Get, "/api/me") => {
            let authed = local_trust || req_authenticated;
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "authenticated": authed,
                    "hostId": host_id,
                    "version": "2.0.0",
                    "workspaceRoot": suite.workspace_root.display().to_string()
                }),
                crypto_tok,
            );
        }
        (Method::Get, "/api/web/session") => {
            let session_auth = is_valid_session_cookie(&req, sessions);
            let bearer_auth = !session_auth && req_authenticated;
            let authed = session_auth || local_trust || bearer_auth;
            let desktop_platform = std::env::var("NOLA_DESKTOP_PLATFORM")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "authenticated": authed,
                    "sessionAuthenticated": session_auth,
                    "bearerAuthenticated": bearer_auth,
                    "localTrust": local_trust,
                    "tailcatAvailable": tailcat.is_available(),
                    "transportIngress": if tailcat.ingress { "tailcat" } else { "direct" },
                    "desktopPlatform": desktop_platform,
                    "hostId": host_id,
                    "version": "2.0.0"
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/transport/tailcat") => {
            let owner_tok = extract_bearer_token(&req)
                .map(ToString::to_string)
                .or_else(|| extract_cookie_value(&req, "nola_session"))
                .unwrap_or_else(|| access_token.clone());
            let owner = sha256_hex(owner_tok.as_bytes());
            let op = body.str_any(&["operation", "action"])
                .map(str::trim);
            let result = match op {
                Some("connect") | Some("grant") => {
                    let expected = body.str_any(&["expectedHostId", "expected_host_id"]);
                    if let Some(exp) = expected {
                        if exp != host_id.as_str() {
                            Err(TailcatLeaseError::new(
                                409,
                                "transport_host_identity_mismatch",
                            ))
                        } else if let Some(public) = body.str_any(&["clientPublicKey", "client_public_key"])
                        {
                            tailcat_leases.create_lease(tailcat, host_id, owner, public)
                        } else {
                            Err(TailcatLeaseError::new(400, "client_public_key_required"))
                        }
                    } else if let Some(public) = body.str_any(&["clientPublicKey", "client_public_key"])
                    {
                        tailcat_leases.create_lease(tailcat, host_id, owner, public)
                    } else {
                        Err(TailcatLeaseError::new(400, "client_public_key_required"))
                    }
                }
                Some("renew") => body.str_any(&["leaseId", "lease_id"])
                    .ok_or_else(|| TailcatLeaseError::new(400, "transport_lease_required"))
                    .and_then(|lease_id| tailcat_leases.renew_lease(&owner, lease_id)),
                Some("close") => body.str_any(&["leaseId", "lease_id"])
                    .ok_or_else(|| TailcatLeaseError::new(400, "transport_lease_required"))
                    .and_then(|lease_id| tailcat_leases.close_lease(&owner, lease_id)),
                _ => Err(TailcatLeaseError::new(400, "unknown_transport_operation")),
            };
            match result {
                Ok(value) => {
                    reply_ok(req, &value, crypto_tok);
                }
                Err(err) => {
                    let payload = match err.detail {
                        Some(detail) => {
                            json!({"error": err.code, "code": err.code, "detail": detail})
                        }
                        None => json!({"error": err.code, "code": err.code}),
                    };
                    let _ = respond_api_json(req, err.status, &payload, crypto_tok);
                }
            }
        }
        (Method::Post, "/api/web/login") | (Method::Post, "/api/login") => {
            let supplied_token = body.str_non_empty(&["token", "access_token", "accessToken", "password"]);

            let authorized = match supplied_token {
                Some(tok) => ct_eq(tok, access_token),
                None => local_trust,
            };

            if !authorized {
                let _ = respond_api_json(
                    req,
                    401,
                    &json!({
                        "authenticated": false,
                        "sessionAuthenticated": false,
                        "error": "invalid_token"
                    }),
                    crypto_tok,
                );
            } else {
                let session_tok = issue_browser_session(sessions);
                let cookie_val =
                    format!("nola_session={session_tok}; HttpOnly; SameSite=Strict; Path=/");
                let set_cookie =
                    Header::from_bytes(&b"Set-Cookie"[..], cookie_val.as_bytes()).unwrap();
                let payload = json!({
                    "authenticated": true,
                    "sessionAuthenticated": true,
                    "hostId": host_id,
                    "token": session_tok,
                    "token_type": "Bearer",
                    "expires_in": SESSION_TTL_MS / 1000
                });
                let _ =
                    respond_api_json_with_headers(req, 200, &payload, vec![set_cookie], crypto_tok);
            }
        }
        (Method::Post, "/api/web/logout") => {
            {
                let mut map = sessions.lock().unwrap();
                if let Some(tok) = extract_cookie_value(&req, "nola_session") {
                    map.remove(&tok);
                }
                if let Some(bearer) = extract_bearer_token(&req) {
                    map.remove(bearer);
                }
            }
            let clear_cookie = Header::from_bytes(
                &b"Set-Cookie"[..],
                &b"nola_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"[..],
            )
            .unwrap();
            let _ = respond_api_json_with_headers(
                req,
                200,
                &json!({"authenticated": false, "sessionAuthenticated": false}),
                vec![clear_cookie],
                crypto_tok,
            );
        }
        (Method::Get, "/api/software-update") => {
            let snapshot = nola_modules::updater::UpdateSource::bundled().map(|source| {
                json!({"status":"not_checked", "current_version":env!("CARGO_PKG_VERSION"),
                       "current_build":source.build, "channel":source.channel,
                       "target":nola_modules::current_update_target(), "update_available":false, "release":null})
            });
            match snapshot {
                Ok(value) => {
                    let cached = store.get_kv("latest_update_snapshot");
                    match cached {
                        Ok(item) => {
                            let snapshot = item.filter(|item| {
                                item["snapshot"]["current_version"] == value["current_version"]
                                    && item["snapshot"]["current_build"] == value["current_build"]
                                    && item["snapshot"]["channel"] == value["channel"]
                                    && item["snapshot"]["target"] == value["target"]
                                    && item["checked_at"].as_i64().is_some_and(|ts| (0..3600).contains(&(Utc::now().timestamp() - ts)))
                            });
                            let report = snapshot.as_ref().map(|item| &item["snapshot"]).unwrap_or(&value);
                            let _ = respond_api_json(req, 200, report, crypto_tok);
                        }
                        Err(error) => { let _ = respond_api_json(req, 500, &json!({"error":error.to_string()}), crypto_tok); }
                    }
                }
                Err(error) => { let _ = respond_api_json(req, 500, &json!({"error":error}), crypto_tok); }
            }
        }
        (Method::Post, "/api/software-update/check") => {
            match check_for_update("", env!("CARGO_PKG_VERSION")) {
                Ok(res) => {
                    let release = res.latest.map(|m| json!({
                        "release_id":m.release_id, "version":m.version, "build":m.build,
                        "notes":m.notes, "artifact":{"kind":m.kind, "url":m.download_url,
                        "filename":m.filename, "size":m.size, "sha256":m.sha256}
                    }));
                    let snapshot = json!({"status":res.status, "current_version":res.current_version,
                        "current_build":res.current_build, "channel":res.channel, "target":res.target,
                        "update_available":res.update_available, "release":release});
                    match store.set_kv("latest_update_snapshot", &json!({"snapshot":snapshot,"checked_at":Utc::now().timestamp()})) {
                        Ok(()) => { reply_ok(req, &snapshot, crypto_tok); }
                        Err(error) => { let _ = respond_api_json(req, 500, &json!({"error":error.to_string()}), crypto_tok); }
                    }
                }
                Err(error) => {
                    let _ = store.delete_kv("latest_update_snapshot");
                    let _ = respond_api_json(req, 502, &json!({"error":error}), crypto_tok);
                }
            }
        }
        (Method::Get, "/api/software-update/package") => {
            let Some(release_id) = parse_query_str(query, "release_id").filter(|id| !id.trim().is_empty()) else {
                reply_err(req, 400, "missing_release_id", crypto_tok);
                return;
            };
            let checked = match check_for_update("", env!("CARGO_PKG_VERSION")) {
                Ok(value) => value,
                Err(error) => { let _ = respond_api_json(req, 502, &json!({"error":error}), crypto_tok); return; }
            };
            let Some(offer) = checked.latest.filter(|m| checked.update_available &&
                m.release_id.as_deref() == Some(release_id.as_str()) && m.kind != "store" && !m.sha256.is_empty()) else {
                reply_err(req, 404, "release_not_found", crypto_tok);
                return;
            };
            let pkg_url = offer.download_url;
            let expected_sha = offer.sha256;
            let mut filename = offer.filename.unwrap_or_default();
            let dest_dir = default_home_dir().join(".nola/updates");
            match nola_modules::updater::download_update_package_with_size(&pkg_url, &expected_sha, offer.size, &dest_dir) {
                Ok(receipt) => {
                    let saved_path = receipt.str_any(&["path"])
                        .map(PathBuf::from);
                    let Some(file_path) = saved_path else {
                        let _ = respond_api_json(
                            req,
                            500,
                            &json!({"ok": false, "error": "downloaded package path missing"}),
                            crypto_tok,
                        );
                        return;
                    };
                    if filename.is_empty() {
                        filename = file_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("nola-update.bin")
                            .to_string();
                    }
                    let safe_filename: String = filename
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                        .collect();
                    let disp_name = if safe_filename.is_empty() {
                        "nola-update.bin".to_string()
                    } else {
                        safe_filename
                    };
                    match fs::File::open(&file_path) {
                        Ok(file) => {
                            let ct = Header::from_bytes(
                                &b"Content-Type"[..],
                                &b"application/octet-stream"[..],
                            )
                            .unwrap();
                            let cd_val = format!("attachment; filename=\"{disp_name}\"");
                            let cd =
                                Header::from_bytes(&b"Content-Disposition"[..], cd_val.as_bytes())
                                    .unwrap();
                            let resp = Response::from_file(file)
                                .with_status_code(StatusCode(200))
                                .with_header(ct)
                                .with_header(cd);
                            let _ = req.respond(resp);
                        }
                        Err(e) => {
                            let _ = respond_api_json(
                                req,
                                500,
                                &json!({"ok": false, "error": format!("failed opening downloaded package: {e}")}),
                                crypto_tok,
                            );
                        }
                    }
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 400, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }

        // --- iOS / macOS REST Parity: Tool Plan, Web Handoff, Attachments Parse ---
        (Method::Post, "/api/agent/tool-plan/prepare") => {
            let mut reg = ToolRegistry::with_builtin_tools();
            suite.register_tools(&mut reg);
            let specs = reg.all_specs();
            let manifest_id = new_id();
            let issued_at_ms = now_ms();
            let expires_at_ms = issued_at_ms.saturating_add(300_000);
            let client_id = body.str_any(&["client_id", "clientId"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("nola-client");
            let session_id = body.str_any(&["session_id", "sessionId", "conversation_id"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("default-session");
            let paired = has_expected_host_id(&body);
            let plan = if paired {
                let tools: Vec<Value> = specs
                    .iter()
                    .map(|s| {
                        json!({
                            "tool_id": s.schema.name,
                            "route": "agent_host",
                            "schema": {
                                "type": "function",
                                "function": {
                                    "name": s.schema.name,
                                    "description": s.schema.description,
                                    "parameters": s.schema.parameters
                                }
                            }
                        })
                    })
                    .collect();
                let catalog_bytes = serde_json::to_vec(&tools).unwrap_or_default();
                let catalog_revision = sha256_hex(&catalog_bytes);
                json!({
                    "schema_version": 1,
                    "reference": {
                        "manifest_id": manifest_id,
                        "host_id": host_id,
                        "client_id": client_id,
                        "session_id": session_id,
                        "catalog_revision": catalog_revision
                    },
                    "issued_at_ms": issued_at_ms,
                    "expires_at_ms": expires_at_ms,
                    "tools": tools
                })
            } else {
                let flat: Vec<Value> = specs
                    .iter()
                    .map(|s| {
                        json!({
                            "name": s.schema.name,
                            "description": s.schema.description,
                            "parameters": s.schema.parameters,
                            "tier": s.tier,
                            "domain": s.domain,
                            "read_only": s.read_only
                        })
                    })
                    .collect();
                json!({
                    "manifest_id": manifest_id,
                    "catalog_revision": 1,
                    "ttl_seconds": 300,
                    "tools": flat
                })
            };
            {
                let mut plans = tool_plans.lock().unwrap();
                if plans.len() >= 128 {
                    if let Some(first) = plans.keys().next().cloned() {
                        plans.remove(&first);
                    }
                }
                plans.insert(manifest_id, plan.clone());
            }
            let payload = wrap_paired_result(&store, host_id, &body, plan);
            reply_ok(req, &payload, crypto_tok);
        }
        (Method::Post, "/api/agent/tool-plan/read") => {
            let mid = body.val_any(&["manifest_id", "manifestId"])
                .or_else(|| body.pointer("/reference/manifest_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let paired = has_expected_host_id(&body);
            let cached = tool_plans.lock().unwrap().get(mid).cloned();
            let plan = if let Some(existing) = cached {
                if paired && existing.get("schema_version").is_none() {
                    // Rebuild in strict paired schema if cached plan was legacy flat format
                    build_paired_tool_plan(
                        &suite,
                        host_id,
                        &body,
                        if mid.is_empty() {
                            new_id()
                        } else {
                            mid.to_string()
                        },
                    )
                } else {
                    existing
                }
            } else if paired {
                build_paired_tool_plan(
                    &suite,
                    host_id,
                    &body,
                    if mid.is_empty() {
                        new_id()
                    } else {
                        mid.to_string()
                    },
                )
            } else {
                let mut reg = ToolRegistry::with_builtin_tools();
                suite.register_tools(&mut reg);
                let flat: Vec<Value> = reg
                    .all_specs()
                    .iter()
                    .map(|s| {
                        json!({
                            "name": s.schema.name,
                            "description": s.schema.description,
                            "parameters": s.schema.parameters,
                            "tier": s.tier,
                            "domain": s.domain,
                            "read_only": s.read_only
                        })
                    })
                    .collect();
                json!({
                    "manifest_id": if mid.is_empty() { new_id() } else { mid.to_string() },
                    "catalog_revision": 1,
                    "ttl_seconds": 300,
                    "tools": flat
                })
            };
            let payload = wrap_paired_result(&store, host_id, &body, plan);
            reply_ok(req, &payload, crypto_tok);
        }
        (Method::Post, "/api/web-handoff") => {
            let raw_target = body.str_or(&["target"], "/settings");
            let (code, safe_path) = mint_web_handoff(handoffs, raw_target, Instant::now());
            let handoff_path = format!("/auth/mobile-handoff/{code}");
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "path": handoff_path,
                    "code": code,
                    "target": safe_path,
                    "expiresIn": HANDOFF_TTL_SECS,
                    "hostId": host_id
                }),
                crypto_tok,
            );
        }
        (Method::Get, p) if p.starts_with("/auth/mobile-handoff/") => {
            let code = p.trim_start_matches("/auth/mobile-handoff/");
            let no_store = Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap();
            if let Some(target) = consume_web_handoff(handoffs, code, Instant::now()) {
                let session_tok = issue_browser_session(sessions);
                let cookie_val =
                    format!("nola_session={session_tok}; HttpOnly; SameSite=Strict; Path=/");
                let set_cookie =
                    Header::from_bytes(&b"Set-Cookie"[..], cookie_val.as_bytes()).unwrap();
                let safe_loc = safe_handoff_target(&target);
                let loc = Header::from_bytes(&b"Location"[..], safe_loc.as_bytes()).unwrap_or_else(
                    |_| Header::from_bytes(&b"Location"[..], &b"/settings"[..]).unwrap(),
                );
                let resp = Response::empty(StatusCode(302))
                    .with_header(loc)
                    .with_header(set_cookie)
                    .with_header(no_store);
                let _ = req.respond(resp);
            } else {
                let loc =
                    Header::from_bytes(&b"Location"[..], &b"/login?error=expired_handoff"[..])
                        .unwrap();
                let resp = Response::empty(StatusCode(302))
                    .with_header(loc)
                    .with_header(no_store);
                let _ = req.respond(resp);
            }
        }
        (Method::Post, "/api/attachments/parse") => {
            let filename = body.str_or(&["filename", "name"], "attachment");
            let mime_type = body.str_or(&["mime_type", "mimeType"], "application/octet-stream");
            let b64 = body.str_or(&["data_base64", "dataBase64", "base64"], "");
            match base64_decode(b64) {
                Ok(bytes) => {
                    let parsed = parse_attachment_payload(filename, mime_type, &bytes);
                    reply_ok(req, &parsed, crypto_tok);
                }
                Err(e) => {
                    reply_err_msg(req, 400, "invalid_base64", e, crypto_tok);
                }
            }
        }

        // --- Dashboard, Home, Today, Activity, Results ---
        (Method::Get, "/api/home") => {
            let _ = respond_api_json(req, 200, &build_dashboard_snapshot(&suite), crypto_tok);
        }
        (Method::Get, "/api/workspace/today") => {
            let offset = parse_query_i64(query, "offset").unwrap_or(0).max(0) as usize;
            let sessions_list = store.list_root_sessions(50).unwrap_or_default();
            let active_ids: HashSet<String> =
                active_cancels.lock().unwrap().keys().cloned().collect();
            let to_fact = |s: &Session| {
                let needs_resp = pending_interactions.conversation_needs_response(&s.id);
                let active_run = if active_ids.contains(&s.id) {
                    json!({
                        "run_id": format!("run-{}", s.id),
                        "assistant_message_id": format!("msg-active-{}", s.id),
                        "conversation_id": s.id,
                        "status": if needs_resp { "waiting_for_input" } else { "running" }
                    })
                } else {
                    Value::Null
                };
                json!({
                    "conversation_id": s.id,
                    "title": s.title,
                    "updated_at_ms": s.updated_at_ms,
                    "needs_response": needs_resp,
                    "active_run": active_run
                })
            };
            let page_sessions: Vec<Value> = sessions_list
                .iter()
                .skip(offset)
                .take(20)
                .map(to_fact)
                .collect();
            let recent_sessions: Vec<Value> = sessions_list.iter().take(5).map(to_fact).collect();
            let has_more = sessions_list.len() > offset + page_sessions.len();
            let next_offset = if has_more {
                json!(offset + page_sessions.len())
            } else {
                Value::Null
            };
            let needs_attention = pending_interactions.any_needs_response();
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "source_host_id": host_id,
                    "snapshot": {
                        "conversations": page_sessions,
                        "recent_conversations": recent_sessions,
                        "queued_instances": [],
                        "needs_attention": needs_attention,
                        "unrepresented_expert_contexts": [],
                        "has_more_conversations": has_more,
                        "next_conversation_offset": next_offset,
                        "has_more_queued_instances": false
                    }
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/activity") => {
            let page =
                build_activity_page(&store, &suite, active_cancels, pending_interactions, &body);
            reply_ok(req, &page, crypto_tok);
        }
        (Method::Post, "/api/activity/detail") => {
            let detail = build_activity_detail(
                &store,
                &suite,
                active_cancels,
                pending_interactions,
                host_id,
                &body,
            );
            reply_ok(req, &detail, crypto_tok);
        }
        (Method::Get, "/api/results") => {
            let results: Vec<Value> = suite.list_records("automation_result").unwrap_or_default();
            let _ = respond_api_json(req, 200, &json!({"results": results}), crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/results/")
                && !p.trim_start_matches("/api/results/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/results/"));
            if let Ok(Some(rec)) = suite.get_record::<Value>("automation_result", &id) {
                reply_ok(req, &rec, crypto_tok);
            } else {
                let _ =
                    respond_api_json(req, 404, &json!({"error": "result_not_found"}), crypto_tok);
            }
        }
        (Method::Get, "/api/documents/search") => {
            let q = parse_query_str(query, "q")
                .or_else(|| parse_query_str(query, "query"))
                .unwrap_or_default();
            let limit = parse_query_i64(query, "limit").unwrap_or(20).clamp(1, 100) as usize;
            let source_ids: Option<Vec<String>> = parse_query_str(query, "sourceId")
                .or_else(|| parse_query_str(query, "source_id"))
                .map(|s| {
                    s.split(',')
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty());
            let res = execute_documents_search(
                &store,
                &suite.workspace_root,
                &q,
                source_ids.as_deref(),
                limit,
            );
            reply_ok(req, &res, crypto_tok);
        }
        (Method::Post, "/api/documents/search") => {
            let q = body.str_or(&["query", "q"], "");
            let limit = body.u64_any(&["limit"])
                .unwrap_or(20)
                .clamp(1, 100) as usize;
            let source_ids: Option<Vec<String>> = body.arr_any(&["sourceIds", "source_ids"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| {
                            x.as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                        })
                        .collect::<Vec<_>>()
                })
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    body.str_non_empty(&["sourceId", "source_id"])
                        .map(|s| vec![s.to_string()])
                });
            let res = execute_documents_search(
                &store,
                &suite.workspace_root,
                q,
                source_ids.as_deref(),
                limit,
            );
            reply_ok(req, &res, crypto_tok);
        }
        (Method::Get, "/api/workspace/worktrees") => {
            let (status, payload) =
                handle_workspace_worktrees(&suite.workspace_root, false, &json!({}));
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, "/api/workspace/worktrees") => {
            let (status, payload) = handle_workspace_worktrees(&suite.workspace_root, true, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Get, "/api/workspace/diff") => {
            let review = build_workspace_review(host_id, "workspace", &suite.workspace_root);
            reply_ok(req, &review, crypto_tok);
        }
        (Method::Get, "/api/workspace/checkpoints") => {
            let checkpoints: Vec<Value> = suite
                .list_records("workspace_checkpoint")
                .unwrap_or_default();
            let _ = respond_api_json(req, 200, &json!({"checkpoints": checkpoints}), crypto_tok);
        }
        (Method::Post, "/api/workspace/undo") => {
            let git_bin = nola_modules::local_models_plugins::find_binary_on_path("git")
                .unwrap_or_else(|| std::path::PathBuf::from("git"));
            let out = Command::new(&git_bin)
                .args(["stash", "push", "-u", "-m", "nola-v2-undo"])
                .current_dir(&suite.workspace_root)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}),
                        crypto_tok,
                    );
                }
                Ok(o) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        500,
                        &json!({"ok": false, "error": e.to_string()}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, "/api/workspace/redo") => {
            let git_bin = nola_modules::local_models_plugins::find_binary_on_path("git")
                .unwrap_or_else(|| std::path::PathBuf::from("git"));
            let out = Command::new(&git_bin)
                .args(["stash", "pop"])
                .current_dir(&suite.workspace_root)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}),
                        crypto_tok,
                    );
                }
                Ok(o) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        500,
                        &json!({"ok": false, "error": e.to_string()}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, "/api/harness-plugins") | (Method::Post, "/api/harness/plugins") => {
            let action = body.str_or(&["action"], "library")
                .trim();
            match action {
                "install" => {
                    let source = body.str_any(&["source", "path", "name"])
                        .map(str::trim)
                        .unwrap_or("");
                    if source.is_empty() {
                        let _ = respond_api_json(
                            req,
                            400,
                            &json!({"ok": false, "error": "missing_plugin_source"}),
                            crypto_tok,
                        );
                    } else {
                        let runtime = body.str_or(&["runtime"], "dsh");
                        let profile = body.str_or(&["profile"], "web");
                        match install_plugin_package(
                            &store,
                            &suite.workspace_root,
                            runtime,
                            profile,
                            source,
                        ) {
                            Ok(rec) => {
                                let reconciled =
                                    reconcile_enabled_plugins(&store, &suite.workspace_root);
                                let mut catalog =
                                    list_harness_plugins(Some(&store), &suite.workspace_root);
                                if let Some(obj) = catalog.as_object_mut() {
                                    obj.insert("ok".into(), json!(true));
                                    obj.insert(
                                        "installed".into(),
                                        serde_json::to_value(&rec).unwrap_or(Value::Null),
                                    );
                                    obj.insert(
                                        "reconciled".into(),
                                        serde_json::to_value(&reconciled).unwrap_or(Value::Null),
                                    );
                                }
                                reply_ok(req, &catalog, crypto_tok);
                            }
                            Err(e) => {
                                let _ = respond_api_json(
                                    req,
                                    400,
                                    &json!({"ok": false, "error": e}),
                                    crypto_tok,
                                );
                            }
                        }
                    }
                }
                "enable" | "disable" | "toggle" | "remove" => {
                    let catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                    let target = body["id"].as_str().or_else(|| body["source"].as_str()).or_else(|| body["name"].as_str()).unwrap_or("");
                    let matches: Vec<_> = catalog["profiles"].as_array().into_iter().flatten()
                        .filter(|p| body["runtime"].as_str().is_none_or(|rt| p["runtime"] == rt)
                            && body["profile"].as_str().is_none_or(|profile| p["profile"] == profile))
                        .flat_map(|p| p["packages"].as_array().into_iter().flatten())
                        .filter(|pkg| pkg["id"] == target || pkg["source"] == target).collect();
                    let [package] = matches.as_slice() else {
                        let status = if matches.is_empty() { 404 } else { 409 };
                        let _ = respond_api_json(req, status, &json!({"error":"plugin_scope_mismatch"}), crypto_tok);
                        return;
                    };
                    let id = package["id"].as_str().unwrap_or("");
                    let outcome = if action == "remove" {
                        nola_modules::local_models_plugins::remove_plugin_package(&suite, id)
                    } else {
                        store.with_write_tx(|tx| {
                            let Some(mut rec) = tx.get_module_record::<PluginRecord>("plugin", id)? else { return Ok(false) };
                            rec.enabled = match action { "enable" => true, "disable" => false, _ => body["enabled"].as_bool().unwrap_or(!rec.enabled) };
                            tx.put_module_record("plugin", id, &rec)?;
                            Ok(true)
                        })
                    };
                    match outcome {
                        Ok(true) => (),
                        Ok(false) => { reply_err(req, 404, "plugin_not_registered", crypto_tok); return; }
                        Err(error) => { let _ = respond_api_json(req, 500, &json!({"error":error.to_string()}), crypto_tok); return; }
                    }
                    let reconciled = reconcile_enabled_plugins(&store, &suite.workspace_root);
                    let mut catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                    if let Some(obj) = catalog.as_object_mut() {
                        obj.insert("ok".into(), json!(true));
                        obj.insert(
                            "reconciled".into(),
                            serde_json::to_value(&reconciled).unwrap_or(Value::Null),
                        );
                    }
                    reply_ok(req, &catalog, crypto_tok);
                }
                _ => {
                    let catalog = list_harness_plugins(Some(&store), &suite.workspace_root);
                    reply_ok(req, &catalog, crypto_tok);
                }
            }
        }
        (Method::Post, "/api/desktop-plugin-pages") => {
            let records = match suite.list_records::<PluginRecord>("plugin") {
                Ok(records) => records,
                Err(err) => {
                    reply_err_msg(req, 500, "plugin_error", err.to_string(), crypto_tok);
                    return;
                }
            };
            let pages = active_desktop_plugin_pages(&suite.workspace_root, &records);
            if let Some(requested_id) = body.str_non_empty(&["id"])
            {
                if let Some(found) = pages
                    .into_iter()
                    .find(|p| p.str_any(&["id"]) == Some(requested_id))
                {
                    reply_ok(req, &found, crypto_tok);
                } else {
                    let _ = respond_api_json(
                        req,
                        404,
                        &json!({"error": "plugin_page_not_found", "id": requested_id}),
                        crypto_tok,
                    );
                }
            } else {
                let catalog: Vec<Value> = pages
                    .into_iter()
                    .map(|p| {
                        json!({
                            "id": p.get("id").cloned().unwrap_or(Value::Null),
                            "title": p.get("title").cloned().unwrap_or(Value::Null),
                            "package": p.get("package").cloned().unwrap_or(json!("plugin"))
                        })
                    })
                    .collect();
                let _ = respond_api_json(req, 200, &Value::Array(catalog), crypto_tok);
            }
        }

        // --- Conversations & Live Streaming Chat (v2 Native) ---
        (Method::Get, "/api/chat/conversations") | (Method::Get, "/api/sessions") => {
            let directory = if path == "/api/sessions" { store.list_sessions(200) } else { store.list_root_sessions(200) };
            match directory {
                Ok(list) => {
                    let conversations: Vec<Value> = list
                        .iter()
                        .map(|s| session_to_conversation_json(&store, s))
                        .collect();
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"conversations": conversations, "sessions": list}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Post, "/api/chat/conversations") => {
            if is_assistant_journal_operation(&body) {
                let is_mobile = raw_path.starts_with("/api/mobile/");
                match handle_assistant_journal_http(&store, &suite, host_id, &body, is_mobile) {
                    Ok(payload) => {
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Err((code, msg)) => {
                        let _ = respond_api_json(
                            req,
                            400,
                            &json!({"error": code, "message": msg}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            if is_conversations_list_read_post(&body) {
                let limit = body.u64_any(&["limit"])
                    .unwrap_or(200)
                    .clamp(1, 500) as usize;
                match store.list_root_sessions(limit) {
                    Ok(list) => {
                        let conversations: Vec<Value> = list
                            .iter()
                            .map(|s| session_to_conversation_json(&store, s))
                            .collect();
                        let inner = json!({"conversations": conversations, "sessions": list});
                        let payload = wrap_paired_result(&store, host_id, &body, inner);
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Err(e) => {
                        let _ = respond_api_json(
                            req,
                            500,
                            &json!({"error": e.to_string()}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            let perm_opt = body.str_any(&["permissionProfile", "permission_profile"]);
            if let Some(perm) = perm_opt {
                if let Err(err) = PermissionProfile::parse_strict(perm) {
                    reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                    return;
                }
            }
            let requested_workspace = body.str_non_empty(&["workspace_root"]);
            let resolved_workspace = if let Some(raw_ws) = requested_workspace {
                match crate::web_api::validate_host_workspace_directory(&store, &suite, raw_ws) {
                    Ok(path) => path.display().to_string(),
                    Err((code, message)) => {
                        let status = if code == "sensitive_workspace_path"
                            || code == "workspace_outside_shared_roots"
                        {
                            403
                        } else {
                            400
                        };
                        let _ = respond_api_json(
                            req,
                            status,
                            &json!({"error": code, "message": message}),
                            crypto_tok,
                        );
                        return;
                    }
                }
            } else {
                crate::web_api::host_effective_default_workspace(&store, &suite)
                    .display()
                    .to_string()
            };
            let id = new_id();
            let ts = now_ms();
            let sess = Session {
                id: id.clone(),
                title: body.str_any(&["title"])
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("New Conversation")
                    .to_string(),
                workspace_root: resolved_workspace,
                model_connection: body.str_any(&["selectedModelSource"])
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string),
                model_id: body.str_any(&["selectedModelId"])
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string),
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            let reasoning_opt = body.str_non_empty(&["reasoningEffort", "reasoning_effort"]);
            if perm_opt.is_some() || reasoning_opt.is_some() {
                let mut meta = json!({
                    "isPinned": false,
                    "revision": 1,
                    "configurationRevision": 1
                });
                if let Some(perm) = perm_opt {
                    meta["permissionProfile"] = json!(perm.trim());
                }
                if let Some(effort) = reasoning_opt {
                    meta["reasoningEffort"] = json!(effort);
                }
                let _ = store.set_kv(&session_meta_key(&id), &meta);
            }
            match store.upsert_session(&sess) {
                Ok(()) => {
                    let conv = session_to_conversation_json(&store, &sess);
                    let payload = wrap_paired_result(&store, host_id, &body, conv);
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/messages"),
            );
            let (messages, events) = reconstruct_v2_messages(&store, &id);
            let latest_seq = events
                .last()
                .and_then(|e| e.i64_any(&["seq"]))
                .unwrap_or(0);
            let usage = session_usage_json(&store, &id);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "conversationId": id,
                    "messages": messages,
                    "events": events,
                    "usage": usage,
                    "hasMore": false,
                    "projectionRevision": 1,
                    "eventSequence": latest_seq
                }),
                crypto_tok,
            );
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/")
                && p.ends_with("/events")
                && !p.ends_with("/tasks/events") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/events"),
            );
            let after = parse_query_i64(query, "after_seq")
                .or_else(|| {
                    body.i64_any(&["after_seq", "afterSeq"])
                })
                .unwrap_or(0);
            let paired_events = has_expected_host_id(&body)
                || parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            let is_ui_queue_query = paired_events
                || (method == Method::Post
                    && (body.get("expected_source_store_epoch").is_some()
                        || body.get("client_id").is_some()));
            if paired_events && method == Method::Post && body["expected_source_store_epoch"].is_string()
                && body["client_id"].is_string() {
                let client = body["client_id"].as_str().unwrap_or_default();
                let key = paired_ui_queue_key(&id, client);
                let state = store.with_kv_snapshot(|read| {
                    let queue = read(&key)?;
                    let head = queue.as_ref().and_then(|q| q.get(0));
                    let mut view = json!({"head":null,"dispatch":null});
                    if let Some(head) = head {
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
                    Ok(state) => { let _ = respond_api_json(req, 200, &wrap_paired_envelope(&store, host_id, state), crypto_tok); }
                    Err(e) => { let _ = respond_api_json(req, 500, &json!({"error":e.to_string()}), crypto_tok); }
                }
                return;
            }
            match store.events_after(&id, after, 500) {
                Ok(EventPage::Events(ev)) => {
                    let inner = if is_ui_queue_query {
                        json!({
                            "status": "ok",
                            "events": ev,
                            "head": Value::Null,
                            "dispatch": Value::Null
                        })
                    } else {
                        json!({"status": "ok", "events": ev})
                    };
                    let payload = if paired_events {
                        wrap_paired_envelope(&store, host_id, inner)
                    } else {
                        inner
                    };
                    reply_ok(req, &payload, crypto_tok);
                }
                Ok(EventPage::ResyncRequired {
                    earliest_retained_seq,
                    latest_seq,
                }) => {
                    let inner = if is_ui_queue_query {
                        json!({
                            "status": "resync_required",
                            "earliest_retained_seq": earliest_retained_seq,
                            "latest_seq": latest_seq,
                            "head": Value::Null,
                            "dispatch": Value::Null
                        })
                    } else {
                        json!({
                            "status": "resync_required",
                            "earliest_retained_seq": earliest_retained_seq,
                            "latest_seq": latest_seq
                        })
                    };
                    let payload = if paired_events {
                        wrap_paired_envelope(&store, host_id, inner)
                    } else {
                        inner
                    };
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/export") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/export"),
            );
            let sess = match store.get_session(&id) {
                Ok(Some(s)) => s,
                Ok(None) => {
                    let _ = respond_api_json(
                        req,
                        404,
                        &json!({"error": "not_found", "message": format!("conversation '{id}' not found")}),
                        crypto_tok,
                    );
                    return;
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                    return;
                }
            };
            let title = sess.title;
            let (messages, _) = reconstruct_v2_messages(&store, &id);
            let is_json = parse_query_str(query, "format")
                .is_some_and(|f| f.trim().eq_ignore_ascii_case("json"));
            let sanitized_id: String = id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let safe_id = if sanitized_id.is_empty() {
                "conversation"
            } else {
                sanitized_id.as_str()
            };
            if is_json {
                let payload = json!({
                    "conversationId": id,
                    "title": title,
                    "messages": messages
                });
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "filename": format!("nola-{safe_id}.json"),
                        "mimeType": "application/json; charset=utf-8",
                        "content": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                    }),
                    crypto_tok,
                );
            } else {
                let mut md = format!("# {title}\n\n");
                for m in &messages {
                    let role = m.str_or(&["role"], "unknown");
                    let content = m.str_or(&["content"], "");
                    md.push_str(&format!("## {role}\n\n{content}\n\n"));
                }
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "filename": format!("nola-{safe_id}.md"),
                        "mimeType": "text/markdown; charset=utf-8",
                        "content": md
                    }),
                    crypto_tok,
                );
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/configuration") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/configuration"),
            );
            let paired_q =
                parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            match store.get_session(&id) {
                Ok(Some(sess)) => {
                    let conv = conversation_configuration_json(&store, &sess);
                    let payload = if paired_q {
                        wrap_paired_envelope(&store, host_id, conv)
                    } else {
                        conv
                    };
                    reply_ok(req, &payload, crypto_tok);
                }
                Ok(None) => {
                    reply_err(req, 404, "conversation_not_found", crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Patch, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/configuration") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/configuration"),
            );
            let paired = has_expected_host_id(&body);
            let op = body.str_any(&["operation"]);
            let action_obj = body.get("action").and_then(|v| v.as_object());
            if let Some(act) = action_obj {
                let act_type = act.str_or(&["type"], "read");
                let apply_selection = |sess: &mut Session, sel: Option<&Value>| -> Value {
                    let Some(sel_obj) = sel.and_then(|v| v.as_object()) else {
                        return Value::Null;
                    };
                    let kind = sel_obj.str_or(&["kind"], "inherit");
                    if kind == "model" {
                        if let Some(pid) = sel_obj.str_non_empty(&["profile_id"])
                        {
                            if let Some((ep, m)) = pid.split_once(':') {
                                sess.model_connection = Some(ep.to_string());
                                sess.model_id = Some(m.to_string());
                            } else {
                                sess.model_id = Some(pid.to_string());
                            }
                            return json!(format!("configured:{pid}"));
                        }
                    }
                    sess.model_connection = None;
                    sess.model_id = None;
                    Value::Null
                };
                let current_selection_id = |sess: &Session| -> Value {
                    match (sess.model_connection.as_deref(), sess.model_id.as_deref()) {
                        (Some(c), Some(m)) if !c.is_empty() && !m.is_empty() => {
                            json!(format!("configured:{c}:{m}"))
                        }
                        (_, Some(m)) if !m.is_empty() => json!(format!("configured:{m}")),
                        _ => Value::Null,
                    }
                };
                let res_inner = match act_type {
                    "read" => match store.get_session(&id) {
                        Ok(Some(sess)) => {
                            let meta = store
                                .get_kv(&session_meta_key(&id))
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| json!({}));
                            let rev = meta.i64_any(&["configurationRevision"])
                                .unwrap_or(1)
                                .max(1);
                            let sel_id = meta
                                .get("modelSelectionId")
                                .cloned()
                                .unwrap_or_else(|| current_selection_id(&sess));
                            json!({
                                "status": "read",
                                "configuration_revision": rev,
                                "model_selection_id": sel_id
                            })
                        }
                        _ => json!({"status": "not_found"}),
                    },
                    "create" => {
                        let ts = now_ms();
                        let title = act.str_any(&["title"])
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("Conversation")
                            .to_string();
                        let mut sess = Session {
                            id: id.clone(),
                            title,
                            workspace_root: suite.workspace_root.display().to_string(),
                            model_connection: None,
                            model_id: None,
                            created_at_ms: ts,
                            updated_at_ms: ts,
                        };
                        let sel_id = apply_selection(&mut sess, act.get("selection"));
                        let _ = store.upsert_session(&sess);
                        let _ = store.set_kv(
                            &session_meta_key(&id),
                            &json!({
                                "isPinned": false,
                                "revision": 1,
                                "configurationRevision": 1,
                                "permissionProfile": "workspace_auto",
                                "modelSelectionId": sel_id
                            }),
                        );
                        json!({
                            "status": "created",
                            "configuration_revision": 1,
                            "model_selection_id": sel_id
                        })
                    }
                    "select" => match store.get_session(&id) {
                        Ok(Some(mut sess)) => {
                            let meta_key = session_meta_key(&id);
                            let mut meta = store
                                .get_kv(&meta_key)
                                .ok()
                                .flatten()
                                .unwrap_or_else(|| json!({"configurationRevision": 1}));
                            let cur_rev = meta.i64_any(&["configurationRevision"])
                                .unwrap_or(1)
                                .max(1);
                            let next_rev = cur_rev + 1;
                            let sel_id = apply_selection(&mut sess, act.get("selection"));
                            meta["configurationRevision"] = json!(next_rev);
                            meta["modelSelectionId"] = sel_id.clone();
                            sess.updated_at_ms = now_ms();
                            let _ = store.set_kv(&meta_key, &meta);
                            let _ = store.upsert_session(&sess);
                            json!({
                                "status": "committed",
                                "configuration_revision": next_rev,
                                "model_selection_id": sel_id
                            })
                        }
                        _ => json!({"status": "not_found"}),
                    },
                    _ => json!({"status": "not_found"}),
                };
                let epoch = ensure_source_store_epoch(&store);
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "source_host_id": host_id,
                        "source_store_epoch": epoch,
                        "conversation_id": id,
                        "result": res_inner
                    }),
                    crypto_tok,
                );
                return;
            }
            let is_post_read = method == Method::Post && is_read_only_post(&body);
            if paired && method == Method::Post && op.is_none() {
                // Paired iOS/macOS frontier query: auto-synthesize frontier even for non-existent conversations!
                let client_id = body.str_or(&["client_id"], "nola-client");
                let (cfg_rev_val, parent_msg_val) = match store.get_session(&id) {
                    Ok(Some(_sess)) => {
                        let meta = store
                            .get_kv(&session_meta_key(&id))
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| json!({}));
                        let rev = meta.i64_any(&["configurationRevision"])
                            .unwrap_or(1)
                            .max(1);
                        let (msgs, _) = reconstruct_v2_messages(&store, &id);
                        let last_msg = msgs.last();
                        let last_msg_id = last_msg
                            .and_then(|m| m.str_any(&["id"]))
                            .map(ToString::to_string);
                        let paired_last_id = store
                            .get_kv(&format!("paired_latest:{id}:{client_id}"))
                            .ok()
                            .flatten()
                            .and_then(|v| v.as_str().map(ToString::to_string))
                            .and_then(|run_id| {
                                let seal = store
                                    .get_kv(&format!("run_terminal_seal:{id}:{run_id}"))
                                    .ok()
                                    .flatten()?;
                                if seal.is_null() {
                                    return None;
                                }
                                store
                                    .get_kv(&format!("remote_sub_server_receipt:{id}:{run_id}"))
                                    .ok()
                                    .flatten()
                                    .and_then(|r| {
                                        r.pointer("/identity/assistant_message_id")
                                            .and_then(|v| v.as_str())
                                            .map(ToString::to_string)
                                    })
                            });
                        // When the latest reconstructed message is a synthetic `msg-<seq>` from a
                        // sealed paired turn, return the canonical paired `assistant_message_id`
                        // so iOS/macOS multi-turn frontier validation matches its observed parent.
                        let last_id = match (paired_last_id, last_msg_id) {
                            (Some(paired_id), Some(raw_id))
                                if raw_id.starts_with("msg-")
                                    && last_msg
                                        .and_then(|m| m.str_any(&["role"]))
                                        == Some("assistant") =>
                            {
                                json!(paired_id)
                            }
                            (Some(paired_id), None) => json!(paired_id),
                            (_, Some(raw_id)) => json!(raw_id),
                            (None, None) => Value::Null,
                        };
                        (json!(rev), last_id)
                    }
                    _ => (Value::Null, Value::Null),
                };
                let frontier = json!({
                    "protocol_version": 1,
                    "source_host_id": host_id,
                    "client_id": client_id,
                    "conversation_id": id,
                    "configuration_revision": cfg_rev_val,
                    "parent_message_id": parent_msg_val
                });
                let payload = wrap_paired_result(&store, host_id, &body, frontier);
                reply_ok(req, &payload, crypto_tok);
                return;
            }
            if is_post_read {
                match store.get_session(&id) {
                    Ok(Some(sess)) => {
                        if paired {
                            let conv = conversation_configuration_json(&store, &sess);
                            let rev = conv.i64_any(&["configurationRevision"])
                                .unwrap_or(1)
                                .max(1);
                            let perm = conv.str_or(&["permissionProfile"], "workspace_auto");
                            let settings_snap = build_agent_settings_snapshot(&store, &suite);
                            let perm_cfg = json!({
                                "conversation_id": id,
                                "configuration_revision": rev,
                                "permission_profile": perm,
                                "settings": settings_snap,
                                "active_run_id": Value::Null,
                                "active_policy": Value::Null,
                                "owner": {
                                    "kind": "inactive",
                                    "run_id": Value::Null,
                                    "assistant_message_id": Value::Null,
                                    "identity": Value::Null
                                },
                                "state": "inactive"
                            });
                            let payload = wrap_paired_result(&store, host_id, &body, perm_cfg);
                            reply_ok(req, &payload, crypto_tok);
                        } else {
                            let conv = conversation_configuration_json(&store, &sess);
                            reply_ok(req, &conv, crypto_tok);
                        }
                    }
                    Ok(None) => {
                        if paired {
                            let settings_snap = build_agent_settings_snapshot(&store, &suite);
                            let perm_cfg = json!({
                                "conversation_id": id,
                                "configuration_revision": 1,
                                "permission_profile": "workspace_auto",
                                "settings": settings_snap,
                                "active_run_id": Value::Null,
                                "active_policy": Value::Null,
                                "owner": {
                                    "kind": "inactive",
                                    "run_id": Value::Null,
                                    "assistant_message_id": Value::Null,
                                    "identity": Value::Null
                                },
                                "state": "inactive"
                            });
                            let payload = wrap_paired_result(&store, host_id, &body, perm_cfg);
                            reply_ok(req, &payload, crypto_tok);
                        } else {
                            reply_err(req, 404, "conversation_not_found", crypto_tok);
                        }
                    }
                    Err(e) => {
                        let _ = respond_api_json(
                            req,
                            500,
                            &json!({"error": e.to_string()}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            let perm_opt = body.str_any(&["permissionProfile", "permission_profile"]);
            if let Some(perm) = perm_opt {
                if let Err(err) = PermissionProfile::parse_strict(perm) {
                    reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                    return;
                }
            }
            match store.get_session(&id) {
                Ok(Some(mut sess)) => {
                    let meta_key = session_meta_key(&id);
                    let mut meta = store.get_kv(&meta_key).ok().flatten().unwrap_or_else(
                        || json!({"isPinned": false, "revision": 1, "configurationRevision": 1}),
                    );
                    let current_cfg_rev = meta.i64_any(&["configurationRevision"])
                        .unwrap_or(1);
                    if let Some(expected) = body.i64_any(&["expectedRevision", "expected_revision"])
                    {
                        if expected != current_cfg_rev {
                            let conflict = json!({
                                "status": "conflict",
                                "expected_revision": expected,
                                "actual_revision": current_cfg_rev
                            });
                            let _ = respond_api_json(
                                req,
                                if paired { 409 } else { 200 },
                                &conflict,
                                crypto_tok,
                            );
                            return;
                        }
                    }
                    if let Some(pinned) = body.bool_any(&["isPinned"]) {
                        meta["isPinned"] = json!(pinned);
                    }
                    let model_override = body.str_any(&["selectedModelId"])
                        .map(|mid| (!mid.is_empty()).then_some(mid));
                    let reasoning_effort = body.str_any(&["reasoningEffort"])
                        .map(|effort| (!effort.is_empty()).then_some(effort));
                    if let Some(src) = body.str_any(&["selectedModelSource"]) {
                        sess.model_connection = (!src.is_empty()).then(|| src.to_string());
                    }
                    if let Some(mid) = body.str_any(&["selectedModelId"]) {
                        sess.model_id = (!mid.is_empty()).then(|| mid.to_string());
                    }
                    if let Some(perm) = perm_opt {
                        meta["permissionProfile"] = json!(perm.trim());
                    }
                    if let Some(effort) = body.str_any(&["reasoningEffort"]) {
                        meta["reasoningEffort"] = json!(effort);
                    }
                    match body.get("knowledge") {
                        Some(Value::String(text)) => {
                            let mut current_k = load_conversation_knowledge(&store, &id);
                            if let Some(dst) = current_k.as_object_mut() {
                                dst.insert("keyPointsMarkdown".into(), json!(text));
                                dst.insert("summary".into(), json!(text));
                                dst.insert("updatedAt".into(), json!(now_ms()));
                            }
                            let _ = store.set_kv(&conversation_knowledge_key(&id), &current_k);
                        }
                        Some(Value::Object(k_patch)) => {
                            let mut current_k = load_conversation_knowledge(&store, &id);
                            if let Some(dst) = current_k.as_object_mut() {
                                if let Some(kp) =
                                    k_patch.str_any(&["keyPointsMarkdown"])
                                {
                                    dst.insert("keyPointsMarkdown".into(), json!(kp));
                                    dst.insert("summary".into(), json!(kp));
                                }
                                if let Some(wiki) =
                                    k_patch.str_any(&["wikiMarkdown"])
                                {
                                    dst.insert("wikiMarkdown".into(), json!(wiki));
                                }
                                if let Some(summary) =
                                    k_patch.str_any(&["summary"])
                                {
                                    dst.insert("summary".into(), json!(summary));
                                }
                                if let Some(entries) =
                                    k_patch.arr_any(&["entries"])
                                {
                                    dst.insert("entries".into(), Value::Array(entries.clone()));
                                }
                                dst.insert("updatedAt".into(), json!(now_ms()));
                            }
                            let _ = store.set_kv(&conversation_knowledge_key(&id), &current_k);
                        }
                        _ => {}
                    }
                    let next_cfg_rev = current_cfg_rev + 1;
                    meta["configurationRevision"] = json!(next_cfg_rev);
                    sess.updated_at_ms = now_ms();
                    let _ = store.set_kv(&meta_key, &meta);
                    let _ = store.upsert_session(&sess);
                    crate::runtime_state::sync_control_state_after_legacy_write(
                        &store,
                        &pending_interactions.runtime,
                        &id,
                        model_override,
                        reasoning_effort,
                        perm_opt.map(str::trim),
                        None,
                    );
                    let snapshot = conversation_configuration_json(&store, &sess);
                    let resp_val = if paired {
                        let perm = snapshot.str_or(&["permissionProfile"], "workspace_auto");
                        let settings_snap = build_agent_settings_snapshot(&store, &suite);
                        wrap_paired_result(
                            &store,
                            host_id,
                            &body,
                            json!({
                                "conversation_id": id,
                                "configuration_revision": next_cfg_rev,
                                "permission_profile": perm,
                                "settings": settings_snap,
                                "active_run_id": Value::Null,
                                "active_policy": Value::Null,
                                "owner": {
                                    "kind": "inactive",
                                    "run_id": Value::Null,
                                    "assistant_message_id": Value::Null,
                                    "identity": Value::Null
                                },
                                "state": "inactive"
                            }),
                        )
                    } else {
                        json!({"status": "committed", "snapshot": snapshot})
                    };
                    reply_ok(req, &resp_val, crypto_tok);
                }
                Ok(None) => {
                    if paired {
                        let next_rev = body.i64_any(&["expectedRevision", "expected_revision"])
                            .unwrap_or(0)
                            + 1;
                        let perm = perm_opt.unwrap_or("workspace_auto").trim();
                        let ts = now_ms();
                        let sess = Session {
                            id: id.clone(),
                            title: "Conversation".into(),
                            workspace_root: suite.workspace_root.display().to_string(),
                            model_connection: None,
                            model_id: None,
                            created_at_ms: ts,
                            updated_at_ms: ts,
                        };
                        let _ = store.upsert_session(&sess);
                        let _ = store.set_kv(
                            &session_meta_key(&id),
                            &json!({
                                "isPinned": false,
                                "revision": 1,
                                "configurationRevision": next_rev,
                                "permissionProfile": perm
                            }),
                        );
                        let settings_snap = build_agent_settings_snapshot(&store, &suite);
                        let payload = wrap_paired_result(
                            &store,
                            host_id,
                            &body,
                            json!({
                                "conversation_id": id,
                                "configuration_revision": next_rev,
                                "permission_profile": perm,
                                "settings": settings_snap,
                                "active_run_id": Value::Null,
                                "active_policy": Value::Null,
                                "owner": {
                                    "kind": "inactive",
                                    "run_id": Value::Null,
                                    "assistant_message_id": Value::Null,
                                    "identity": Value::Null
                                },
                                "state": "inactive"
                            }),
                        );
                        reply_ok(req, &payload, crypto_tok);
                    } else {
                        let _ = respond_api_json(
                            req,
                            200,
                            &json!({"status": "not_found", "conversation_id": id}),
                            crypto_tok,
                        );
                    }
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/branch") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/branch"),
            );
            let now = now_ms();
            let new_conv_id = new_id();
            let parent = store.get_session(&id).ok().flatten();
            let title = parent
                .as_ref()
                .map(|s| format!("{} (copy)", s.title))
                .unwrap_or_else(|| "Branched conversation".into());
            let sess = Session {
                id: new_conv_id.clone(),
                title,
                workspace_root: parent
                    .as_ref()
                    .map(|s| s.workspace_root.clone())
                    .unwrap_or_else(|| suite.workspace_root.display().to_string()),
                model_connection: parent.as_ref().and_then(|s| s.model_connection.clone()),
                model_id: parent.as_ref().and_then(|s| s.model_id.clone()),
                created_at_ms: now,
                updated_at_ms: now,
            };
            let through = match parse_message_boundary(&body) {
                Ok(seq) => seq,
                Err(error) => {
                    let _ = respond_api_json(req, 400, &json!({"error": error}), crypto_tok);
                    return;
                }
            };
            if let Err(e) = store.branch_session(&id, &sess, through) {
                let status = if e.is_missing_row() { 404 } else { 500 };
                let _ = respond_api_json(req, status, &json!({"error": e.to_string()}), crypto_tok);
                return;
            }
            let conv = session_to_conversation_json(&store, &sess);
            let _ = respond_api_json(req, 200, &json!({"conversation": conv}), crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/")
                && (p.ends_with("/workspace-review") || p.ends_with("/workspace/diff")) =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/workspace-review")
                    .trim_end_matches("/workspace/diff"),
            );
            let ws_root = store
                .get_session(&id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(s.workspace_root))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let review = build_workspace_review(host_id, &id, &ws_root);
            reply_ok(req, &review, crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/")
                && p.ends_with("/workspace/checkpoints") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/workspace/checkpoints"),
            );
            let ws_root = store
                .get_session(&id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(s.workspace_root))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let checkpoints = list_workspace_checkpoints(&suite, &ws_root);
            let _ = respond_api_json(req, 200, &json!({"checkpoints": checkpoints}), crypto_tok);
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/workspace/undo") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/workspace/undo"),
            );
            let ws_root = store
                .get_session(&id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(s.workspace_root))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let git_bin = nola_modules::local_models_plugins::find_binary_on_path("git")
                .unwrap_or_else(|| std::path::PathBuf::from("git"));
            let out = Command::new(&git_bin)
                .args(["stash", "push", "-u", "-m", "nola-v2-undo"])
                .current_dir(&ws_root)
                .output();
            match out {
                Ok(o) if o.status.success() => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}),
                        crypto_tok,
                    );
                }
                Ok(o) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        500,
                        &json!({"ok": false, "error": e.to_string()}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/workspace/redo") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/workspace/redo"),
            );
            let ws_root = store
                .get_session(&id)
                .ok()
                .flatten()
                .map(|s| PathBuf::from(s.workspace_root))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            match safe_git_stash_pop_nola_undo(&ws_root) {
                Ok(stdout) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "stdout": stdout}),
                        crypto_tok,
                    );
                }
                Err((status, err)) => {
                    let _ = respond_api_json(
                        req,
                        status,
                        &json!({"ok": false, "error": err}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/cancel") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/cancel"),
            );
            if let Some(command_id) = body.str_non_empty(&["command_id", "commandId"])
            {
                let cancelled = store.with_write_tx(|tx| {
                    if let Some(client) = body["client_id"].as_str() {
                        let queue_key = paired_ui_queue_key(&id, client);
                        if tx.get_kv(&queue_key)?.is_some_and(|q| q.as_array()
                            .is_some_and(|rows| rows.iter().any(|r| r["command_id"] == command_id))) {
                            let receipt = tx.get_kv(&format!("remote_sub_server_receipt:{id}:{command_id}"))?
                                .unwrap_or(Value::Null);
                            if receipt["identity"]["client_id"] != client
                                || receipt["identity"]["conversation_id"] != id
                                || receipt["identity"]["source_host_id"] != host_id.as_str()
                                || !body["request_digest"].is_string()
                                || receipt["request_digest"] != body["request_digest"]
                                || !matches!(receipt["phase"].as_str(), Some("rejected" | "cancelled")) {
                                return Err(nola_store::StoreError::Other("queued action receipt mismatch".into()));
                            }
                            nola_modules::a2ui::consume_ui_action(tx, &queue_key, command_id, None, None)?;
                        }
                    }
                    tx.set_kv(&format!("cancelled_ui_command:{id}:{command_id}"), &json!({
                        "command_id":command_id,"request_digest":body["request_digest"],"cancelled_at_ms":now_ms()
                    }))
                });
                if let Err(error) = cancelled {
                    let _ = respond_api_json(req, 409, &json!({"error":error.to_string()}), crypto_tok);
                    return;
                }
                let inner = json!({
                    "cancelled": true,
                    "command_id": command_id
                });
                let payload = if raw_path.starts_with("/api/mobile/") || has_expected_host_id(&body)
                {
                    wrap_paired_envelope(&store, host_id, inner)
                } else {
                    inner
                };
                reply_ok(req, &payload, crypto_tok);
                return;
            }
            if is_paired_task_cancellation_body(&body) {
                let (status, receipt) = handle_paired_task_cancellation(
                    &store,
                    &suite,
                    active_cancels,
                    pending_interactions,
                    Some(subagent_manager),
                    host_id,
                    &id,
                    None,
                    &body,
                );
                let _ = respond_api_json(req, status, &receipt, crypto_tok);
                return;
            }
            if let Some(identity) = body.get("identity") {
                let run = identity["submission_id"].as_str().unwrap_or_default();
                let workers = active_cancels.lock().unwrap();
                let key = format!("remote_sub_server_receipt:{id}:{run}");
                let saved = store.get_kv(&key);
                let current = store.get_kv(&format!("paired_worker:{id}"));
                let (Ok(Some(saved)), Ok(current)) = (saved, current) else {
                    drop(workers);
                    reply_err(req, 409, "submission_not_found", crypto_tok);
                    return;
                };
                if saved["identity"] != *identity || identity["source_host_id"] != host_id.as_str() || identity["conversation_id"] != id {
                    drop(workers);
                    reply_err(req, 409, "submission_identity_mismatch", crypto_tok);
                    return;
                }
                let is_current = current.as_ref().and_then(Value::as_str) == Some(run);
                let flag = workers.get(&id).filter(|_| is_current);
                if let Some(flag) = flag { flag.store(true,Ordering::Release); }
                let worker_cancelled = flag.is_some();
                drop(workers);
                let runtime_cancelled = if is_current {
                    pending_interactions.runtime.request_cancel(&id)
                } else {
                    false
                };
                let cancelled = worker_cancelled || runtime_cancelled;
                let _ = respond_api_json(req,200,&json!({"cancelled":cancelled}),crypto_tok);
                return;
            }
            let runtime_cancelled = pending_interactions.runtime.request_cancel(&id);
            let cancelled = if let Some(flag) = active_cancels.lock().unwrap().get(&id) {
                flag.store(true, Ordering::SeqCst);
                true
            } else {
                runtime_cancelled
            };
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "cancelled": cancelled}),
                crypto_tok,
            );
        }
        (Method::Get, "/api/execution-backends/usage") => {
            let force = parse_query_str(query, "refresh")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let backend = parse_query_str(query, "backend_id");
            reply_ok(
                req,
                &json!({
                    "backends": crate::execution_backends::query_usage(backend.as_deref(), force)
                }),
                crypto_tok,
            );
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-snapshot") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/runtime-snapshot"),
            );
            let snap = crate::runtime_state::hydrated_conversation_snapshot(
                &store,
                &pending_interactions.runtime,
                &id,
            );
            let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Patch, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-state") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/runtime-state"),
            );
            match crate::runtime_state::patch_conversation_control_state(
                &store,
                &pending_interactions.runtime,
                &id,
                &body,
            ) {
                Ok(snap) => {
                    let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, message)) => {
                    let status = match code { "storage_error" => 500, "conversation_not_found" => 404, _ => 400 };
                    let _ = respond_api_json(
                        req,
                        status,
                        &json!({"error": code, "message": message}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/permission") =>
        {
            let req_id = body.val_any(&["request_id", "requestId"])
                .or_else(|| body.pointer("/resolution/request_id"))
                .or_else(|| body.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if body.pointer("/resolution/type") == Some(&json!("intervention")) {
                reply_err(req, 422, "unsupported_permission_intervention", crypto_tok);
                return;
            }
            let Some((allow, scope)) = parse_permission_resolution(&body) else {
                reply_err(req, 422, "invalid_permission_decision", crypto_tok);
                return;
            };
            let conversation_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/permission"),
            );
            if body.get("nonce").is_some_and(|value| value != req_id)
                || body.get("session_id").is_some_and(|value| value != &conversation_id)
                || body.get("host_id").is_some_and(|value| value != host_id.as_str())
            {
                reply_err(req, 409, "permission_owner_mismatch", crypto_tok);
                return;
            }
            let pending_info = if allow && scope == "always" {
                pending_interactions.peek_approval(&conversation_id, req_id)
            } else {
                None
            };
            let resolved =
                pending_interactions.resolve_approval(&conversation_id, req_id, allow, scope);
            if resolved {
                if let Some((tool_name, args, true)) = pending_info {
                    let ws = store
                        .get_session(&conversation_id)
                        .ok()
                        .flatten()
                        .map(|s| PathBuf::from(&s.workspace_root))
                        .filter(|p| p.is_dir())
                        .unwrap_or_else(|| suite.workspace_root.clone());
                    crate::web_api::persist_always_allow_rule(&store, &ws, &tool_name, &args);
                    let _ = nola_engine::policy::persist_session_target_approval(
                        &store,
                        &conversation_id,
                        &ws,
                        &tool_name,
                        &args,
                    );
                }
            }
            let _ = respond_api_json(
                req,
                if resolved { 200 } else { 409 },
                &json!({"ok": resolved, "resolved": resolved, "allow": allow, "scope": scope}),
                crypto_tok,
            );
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/user-input") =>
        {
            let conversation_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/user-input"),
            );
            let req_id = body.str_or(&["request_id", "requestId"], "");
            let answer = body.str_any(&["answer", "text"])
                .map(ToString::to_string);
            let resolved =
                pending_interactions.resolve_question(&conversation_id, req_id, answer);
            let _ = respond_api_json(
                req,
                if resolved { 200 } else { 409 },
                &json!({"ok": resolved, "resolved": resolved}),
                crypto_tok,
            );
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surfaces") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/ui-surfaces"),
            );
            let surfaces: Vec<_> = list_conversation_surfaces(&store, &conv_id)
                .into_iter()
                .filter(|s| s.phase != "deleted")
                .collect();
            let is_mobile = raw_path.starts_with("/api/mobile/");
            let paired = is_mobile
                || has_expected_host_id(&body)
                || parse_query_str(query, "expected_host_id").is_some_and(|s| !s.trim().is_empty());
            let resp_val = if paired {
                wrap_paired_envelope(
                    &store,
                    host_id,
                    serde_json::to_value(&surfaces).unwrap_or_else(|_| json!([])),
                )
            } else {
                json!({"surfaces": surfaces})
            };
            reply_ok(req, &resp_val, crypto_tok);
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-revision") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/ui-surface-revision"),
            );
            let is_mobile = raw_path.starts_with("/api/mobile/");
            let paired = is_mobile || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            match serde_json::from_value::<UiSurfaceRevisionRef>(payload) {
                Ok(reference) if reference.identity.owner.conversation_id == conv_id => {
                    match read_ui_surface_revision(&store, &reference) {
                        Ok(snapshot) => {
                            let resp_val = if paired {
                                wrap_paired_envelope(
                                    &store,
                                    host_id,
                                    serde_json::to_value(&snapshot).unwrap_or(Value::Null),
                                )
                            } else {
                                json!({"snapshot": snapshot})
                            };
                            reply_ok(req, &resp_val, crypto_tok);
                        }
                        Err(e) => {
                            let _ = respond_api_json(req, 409, &json!({"error": e}), crypto_tok);
                        }
                    }
                }
                _ => {
                    reply_err(req, 400, "invalid_ui_revision_ref", crypto_tok);
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-changes") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/ui-surface-changes"),
            );
            let is_mobile = raw_path.starts_with("/api/mobile/");
            let paired = is_mobile || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            let identity = payload
                .get("identity")
                .cloned()
                .and_then(|v| serde_json::from_value::<UiSurfaceIdentity>(v).ok());
            let base_rev = payload.u64_any(&["base_revision"]);
            match identity {
                Some(id) if id.owner.conversation_id == conv_id => {
                    match read_ui_surface_changes(&store, &id, base_rev) {
                        Ok(update) => {
                            let resp_val = if paired {
                                wrap_paired_envelope(&store, host_id, update)
                            } else {
                                json!({"update": update})
                            };
                            reply_ok(req, &resp_val, crypto_tok);
                        }
                        Err(e) => {
                            let _ = respond_api_json(req, 409, &json!({"error": e}), crypto_tok);
                        }
                    }
                }
                _ => {
                    reply_err(req, 400, "invalid_ui_changes_query", crypto_tok);
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-surface-preview") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/ui-surface-preview"),
            );
            let is_mobile = raw_path.starts_with("/api/mobile/");
            let paired = is_mobile || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            match serde_json::from_value::<UiDraftPreviewInput>(payload) {
                Ok(input) if input.identity.owner.conversation_id == conv_id => {
                    match preview_ui_surface(&store, &input) {
                        Ok(preview) => {
                            let resp_val = if paired {
                                wrap_paired_envelope(
                                    &store,
                                    host_id,
                                    serde_json::to_value(&preview).unwrap_or(Value::Null),
                                )
                            } else {
                                json!({"preview": preview})
                            };
                            reply_ok(req, &resp_val, crypto_tok);
                        }
                        Err(e) => {
                            let _ = respond_api_json(req, 409, &json!({"error": e}), crypto_tok);
                        }
                    }
                }
                _ => {
                    reply_err(req, 400, "invalid_ui_preview_input", crypto_tok);
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/ui-interactions") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/ui-interactions"),
            );
            let is_mobile = raw_path.starts_with("/api/mobile/");
            let paired = is_mobile || has_expected_host_id(&body);
            let payload = unwrap_input_envelope(&body);
            let queued_submission_id = payload.str_any(&["submission_id", "submissionId", "request_id", "requestId"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            // Unwrap single or double-nested `interaction.interaction` when present!
            let interaction_val = payload
                .get("interaction")
                .filter(|v| v.is_object())
                .map(|inner| {
                    inner
                        .get("interaction")
                        .filter(|v| v.is_object())
                        .cloned()
                        .unwrap_or_else(|| inner.clone())
                })
                .unwrap_or(payload);
            match serde_json::from_value::<UiInteraction>(interaction_val) {
                Ok(interaction) if interaction.identity.owner.conversation_id == conv_id => {
                    let queue_key = body["client_id"].as_str().filter(|c| paired && !c.is_empty())
                        .map(|client| paired_ui_queue_key(&conv_id, client));
                    match commit_ui_submission(&store, &interaction, queue_key.as_deref().map(|key| (key, queued_submission_id.as_str()))) {
                        Ok(committed) => {
                            let receipt_sub_id = if committed.action_id.is_some() {
                                Some(queued_submission_id)
                            } else {
                                None
                            };
                            let mut inner = json!({
                                "status": "committed",
                                "uiAction": committed.model_action(),
                                "snapshot": committed.snapshot,
                                "dataModel": committed.data_model,
                                "actionId": committed.action_id,
                                "summary": committed.summary,
                                "receipt": {
                                    "snapshot": committed.snapshot,
                                    "submission_text": committed.submission_text,
                                    "queued_submission_id": receipt_sub_id,
                                    "action_id": committed.action_id
                                }
                            });
                            if let Some(ref client_dm) = committed.a2ui_client_data_model {
                                inner["a2uiClientDataModel"] = client_dm.clone();
                            }
                            let resp_val = if paired {
                                wrap_paired_envelope(&store, host_id, inner)
                            } else {
                                inner
                            };
                            reply_ok(req, &resp_val, crypto_tok);
                        }
                        Err(e) => {
                            let is_conflict = e.contains("revision conflict")
                                || e.contains("generation conflict");
                            let status_str = if is_conflict { "conflict" } else { "rejected" };
                            let err_payload = json!({
                                "status": status_str,
                                "message": e,
                                "error": e
                            });
                            if paired {
                                let resp_val = wrap_paired_envelope(&store, host_id, err_payload);
                                reply_ok(req, &resp_val, crypto_tok);
                            } else {
                                let http_status = if is_conflict { 409 } else { 422 };
                                let _ = respond_api_json(req, http_status, &err_payload, crypto_tok);
                            }
                        }
                    }
                }
                _ => {
                    let err_payload = json!({
                        "status": "rejected",
                        "message": "invalid_ui_interaction",
                        "error": "invalid_ui_interaction"
                    });
                    if paired {
                        let resp_val = wrap_paired_envelope(&store, host_id, err_payload);
                        reply_ok(req, &resp_val, crypto_tok);
                    } else {
                        let _ = respond_api_json(req, 400, &err_payload, crypto_tok);
                    }
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/truncate") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/truncate"),
            );
            if active_cancels.lock().unwrap().contains_key(&conv_id) {
                reply_err_msg(req, 409, "active_run_in_progress", "cannot truncate while a run is active", crypto_tok);
                return;
            }
            let boundary = match parse_message_boundary(&body) {
                Ok(Some(seq)) => seq,
                outcome => {
                    let error = outcome.err().unwrap_or("missing_message_boundary");
                    let _ = respond_api_json(req, 400, &json!({"error": error}), crypto_tok);
                    return;
                }
            };
            let keep_message = body.bool_any(&["keepMessage", "keep_message"])
                .unwrap_or(false);
            match store.truncate_at(&conv_id, boundary, keep_message) {
                Ok((from_seq, deleted)) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "deletedEvents": deleted, "fromSeq": from_seq}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let status = if e.is_missing_row() { 404 } else { 500 };
                    let _ =
                        respond_api_json(req, status, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/compact") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/compact"),
            );
            if active_cancels.lock().unwrap().contains_key(&conv_id) {
                reply_err_msg(req, 409, "active_run_in_progress", "cannot compact while a run is active", crypto_tok);
                return;
            }
            let cfg = load_active_config(&store);
            let llm = LlmClient::new(120).ok();
            let route = resolve_model_route(&cfg).ok();
            match compact_session_now(&store, llm.as_ref(), route.as_ref(), &conv_id) {
                Ok(mut report) => {
                    let before_msgs = report.u64_any(&["before_messages"])
                        .unwrap_or(0);
                    let after_msgs = report.u64_any(&["after_messages"])
                        .unwrap_or(0);
                    let replaced_item_count = before_msgs.saturating_sub(after_msgs);
                    let remaining_item_count = after_msgs;
                    let compacted = replaced_item_count > 0;
                    let used_tokens = report.u64_any(&["tokens_after"])
                        .unwrap_or(0);
                    let context_window_tokens = route
                        .as_ref()
                        .map(|r| r.context_window as u64)
                        .unwrap_or(nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS as u64)
                        .max(1);
                    let usage_percent = ((used_tokens as f64 / context_window_tokens as f64)
                        * 100.0)
                        .clamp(0.0, 100.0);
                    let rev_key = format!("conv_compact_rev:{conv_id}");
                    let prev_rev = store
                        .get_kv(&rev_key)
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let checkpoint_revision = prev_rev.saturating_add(1).max(1);
                    let _ = store.set_kv(&rev_key, &json!(checkpoint_revision));
                    let committed_at_ms = now_ms().max(1);
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("compacted".into(), json!(compacted));
                        obj.insert("checkpoint_revision".into(), json!(checkpoint_revision));
                        obj.insert("committed_at_ms".into(), json!(committed_at_ms));
                        obj.insert(
                            "context".into(),
                            json!({
                                "used_tokens": used_tokens,
                                "context_window_tokens": context_window_tokens,
                                "usage_percent": usage_percent,
                                "replaced_item_count": replaced_item_count,
                                "remaining_item_count": remaining_item_count
                            }),
                        );
                    }
                    let payload = wrap_paired_result(&store, host_id, &body, report);
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(e) => {
                    let _ = respond_api_json(req, 500, &json!({"error": e}), crypto_tok);
                }
            }
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/goal") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/goal"),
            );
            let goal = match current_conversation_goal(&store, &conv_id) {
                Ok(goal) => goal,
                Err(err) => {
                    let _ = respond_api_json(req, 500, &json!({"error": err.to_string()}), crypto_tok);
                    return;
                }
            };
            let epoch = ensure_source_store_epoch(&store);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "source_host_id": host_id,
                    "source_store_epoch": epoch,
                    "goal": goal
                }),
                crypto_tok,
            );
        }
        (Method::Post, p) | (Method::Put, p)
            if (p.starts_with("/api/chat/conversations/") && p.ends_with("/goal"))
                || p == "/api/chat/agent/v2/goal" =>
        {
            let conv_id = if p == "/api/chat/agent/v2/goal" {
                body.str_or(&["conversation_id", "conversationId"], "default")
                    .to_string()
            } else {
                percent_decode_path(
                    p.trim_start_matches("/api/chat/conversations/")
                        .trim_end_matches("/goal"),
                )
            };
            let (status, payload) =
                handle_conversation_goal_control(&store, &suite, host_id, &conv_id, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Delete, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/goal") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/goal"),
            );
            match clear_conversation_goal(&store, &conv_id) {
                Ok(()) => { let _ = respond_api_json(req, 200, &json!({"ok": true, "deleted": true}), crypto_tok); }
                Err(err) => { let _ = respond_api_json(req, 500, &json!({"error":err.to_string()}), crypto_tok); }
            }
        }
        (Method::Post, p)
            if (p.starts_with("/api/chat/conversations/") && p.ends_with("/device-tool"))
                || p == "/api/chat/agent/v2/device-tool" =>
        {
            let conv_id = if p == "/api/chat/agent/v2/device-tool" {
                body.str_or(&["conversation_id", "conversationId", "session_id"], "default")
                    .to_string()
            } else {
                percent_decode_path(
                    p.trim_start_matches("/api/chat/conversations/")
                        .trim_end_matches("/device-tool"),
                )
            };
            let req_id = body.str_any(&["request_id", "requestId", "call_id", "callId", "tool_call_id"])
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let resolved = if req_id.is_empty() {
                false
            } else {
                pending_interactions.resolve_device_tool(&conv_id, &req_id, body.clone())
            };
            let _ = store.append_event(
                    &conv_id,
                    "device_tool_result",
                    json!({
                        "request_id": req_id,
                        "resolved": resolved,
                        "ok": body.bool_any(&["ok"]).unwrap_or(true),
                        "tool": body.val_any(&["tool", "name"]).cloned().unwrap_or(Value::Null)
                    }),
                    50_000,
                );
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "resolved": resolved,
                    "request_id": req_id,
                    "conversation_id": conv_id,
                    "source_host_id": host_id
                }),
                crypto_tok,
            );
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/tasks/events") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/tasks/events"),
            );
            let has_after_cursor = parse_query_str(query, "afterCursor").is_some()
                || parse_query_str(query, "after_cursor").is_some();
            let after_cursor = parse_query_i64(query, "after")
                .or_else(|| parse_query_i64(query, "afterCursor"))
                .or_else(|| parse_query_i64(query, "after_cursor"))
                .or_else(|| parse_query_i64(query, "after_seq"))
                .or_else(|| {
                    header_value(&req, "last-event-id").and_then(|s| s.trim().parse::<i64>().ok())
                })
                .unwrap_or(0);
            let timeout_ms = parse_query_i64(query, "timeoutMs")
                .or_else(|| parse_query_i64(query, "timeout_ms"))
                .map(|v| v.clamp(50, 30_000) as u64);
            let oneshot = parse_query_str(query, "oneshot")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let emit_task_projection = raw_path.starts_with("/api/mobile/") || has_after_cursor;
            stream_conversation_task_events(
                req,
                store.clone(),
                conv_id,
                after_cursor,
                oneshot,
                timeout_ms,
                emit_task_projection,
                crypto_tok.map(ToString::to_string),
            );
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/")
                && p.contains("/tasks/")
                && p.ends_with("/stop") =>
        {
            let rest = p
                .trim_start_matches("/api/chat/conversations/")
                .trim_end_matches("/stop");
            if let Some((raw_conv, raw_task)) = rest.split_once("/tasks/") {
                let conv_id = percent_decode_path(raw_conv);
                let task_id = percent_decode_path(raw_task);
                let paired =
                    is_paired_task_cancellation_body(&body) || raw_path.starts_with("/api/mobile/");
                let (status, receipt) = handle_paired_task_cancellation(
                    &store,
                    &suite,
                    active_cancels,
                    pending_interactions,
                    Some(subagent_manager),
                    host_id,
                    &conv_id,
                    Some(&task_id),
                    &body,
                );
                let payload = if paired
                    || status != 200
                    || receipt.str_any(&["status"]) == Some("stopped")
                {
                    receipt
                } else {
                    json!({"ok": true, "stopped": receipt["terminal"], "cancelled": receipt["state"] == "cancelled",
                               "cancelRequested": receipt["cancelRequested"], "conversationId": conv_id, "taskId": task_id})
                };
                let _ = respond_api_json(req, status, &payload, crypto_tok);
            } else {
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({"ok": false, "error": "invalid_task_stop_path"}),
                    crypto_tok,
                );
            }
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/progress") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/progress"),
            );
            let active = active_cancels.lock().unwrap().contains_key(&conv_id);
            let needs_resp = pending_interactions.conversation_needs_response(&conv_id);
            let todos = load_session_todos(&store, &conv_id);
            let plan = load_session_plan(&store, &conv_id);
            let plan_mode = is_plan_mode(&store, &conv_id);
            let goal = current_conversation_goal(&store, &conv_id).unwrap_or(Value::Null);
            let goal_projection = build_goal_projection(&store, &conv_id, &goal);
            let expected_host_q = parse_query_str(query, "expected_host_id")
                .or_else(|| {
                    body.str_any(&["expected_host_id"])
                        .map(ToString::to_string)
                })
                .filter(|s| !s.trim().is_empty());
            if expected_host_q.is_some() {
                let paired_todos: Vec<Value> = todos
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                        .map(|(idx, t)| {
                            json!({
                                "id": t.str_any(&["id"]).map(ToString::to_string).unwrap_or_else(|| format!("todo-{idx}")),
                                "content": t.str_or(&["content", "title"], ""),
                                "status": t.str_or(&["status"], "pending")
                            })
                        })
                        .collect();
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "source_host_id": host_id,
                        "conversation_id": conv_id,
                        "goal_projection": goal_projection,
                        "plan": {
                            "conversation_id": conv_id,
                            "todos": paired_todos
                        }
                    }),
                    crypto_tok,
                );
            } else {
                let usage = session_usage_json(&store, &conv_id);
                let (_, raw_events) = reconstruct_v2_messages(&store, &conv_id);
                let pending_perm = pending_interactions.pending_permission_for(&conv_id);
                let pending_q = pending_interactions.pending_question_for(&conv_id);
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "ok": true,
                        "conversationId": conv_id,
                        "source_host_id": host_id,
                        "active": active,
                        "needsResponse": needs_resp,
                        "pendingPermission": pending_perm,
                        "pendingQuestion": pending_q,
                        "todos": todos,
                        "plan": plan,
                        "planMode": plan_mode,
                        "goal": goal,
                        "goal_projection": goal_projection,
                        "usage": usage,
                        "eventCount": raw_events.len()
                    }),
                    crypto_tok,
                );
            }
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/observe") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/observe"),
            );
            let active = active_cancels.lock().unwrap().contains_key(&conv_id);
            let needs_resp = pending_interactions.conversation_needs_response(&conv_id);
            let expected_host_q = parse_query_str(query, "expected_host_id")
                .or_else(|| {
                    body.str_any(&["expected_host_id"])
                        .map(ToString::to_string)
                })
                .filter(|s| !s.trim().is_empty());
            let client_id_q = parse_query_str(query, "client_id")
                .or_else(|| {
                    body.str_any(&["client_id"])
                        .map(ToString::to_string)
                })
                .filter(|s| !s.trim().is_empty());
            if expected_host_q.is_some() || client_id_q.is_some() {
                let client_id = client_id_q.unwrap_or_else(|| "nola-client".into());
                let expected_run_id = parse_query_str(query, "expected_run_id")
                    .or_else(|| {
                        body.str_any(&["expected_run_id"])
                            .map(ToString::to_string)
                    })
                    .filter(|s| !s.trim().is_empty());
                let expected_asst_id = parse_query_str(query, "assistant_message_id")
                    .or_else(|| {
                        body.str_any(&["assistant_message_id"])
                            .map(ToString::to_string)
                    })
                    .filter(|s| !s.trim().is_empty());
                if expected_host_q.as_deref().is_some_and(|h| h != host_id) {
                    reply_err(req, 409, "host_mismatch", crypto_tok);
                } else {
                    match paired_run_observation(&store,host_id,&conv_id,&client_id,expected_run_id.as_deref(),expected_asst_id.as_deref(),active_cancels,pending_interactions) {
                        Ok(observation) => { reply_ok(req, &observation, crypto_tok); }
                        Err(error) => { let _ = respond_api_json(req,409,&json!({"error":error}),crypto_tok); }
                    }
                }
            } else {
                let events = match store.events_after(&conv_id, 0, 500) {
                    Ok(EventPage::Events(ev)) => ev,
                    _ => Vec::new(),
                };
                let latest_seq = events.last().map(|e| e.seq).unwrap_or(0);
                let recent: Vec<Value> = events
                    .iter()
                    .rev()
                    .take(50)
                    .rev()
                    .filter_map(|e| serde_json::to_value(e).ok())
                    .collect();
                let todos = load_session_todos(&store, &conv_id);
                let plan = load_session_plan(&store, &conv_id);
                let plan_mode = is_plan_mode(&store, &conv_id);
                let goal = current_conversation_goal(&store, &conv_id).unwrap_or(Value::Null);
                let pending_perm = pending_interactions.pending_permission_for(&conv_id);
                let pending_q = pending_interactions.pending_question_for(&conv_id);
                let inner = json!({
                    "ok": true,
                    "conversationId": conv_id,
                    "source_host_id": host_id,
                    "source_store_epoch": ensure_source_store_epoch(&store),
                    "active": active,
                    "needsResponse": needs_resp,
                    "pendingPermission": pending_perm,
                    "pendingQuestion": pending_q,
                    "latestSeq": latest_seq,
                    "eventCount": events.len(),
                    "todos": todos,
                    "plan": plan,
                    "planMode": plan_mode,
                    "goal": goal,
                    "recentEvents": recent
                });
                reply_ok(req, &inner, crypto_tok);
            }
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/recall") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/recall"),
            );
            let recall_body = if method == Method::Get {
                let mut m = serde_json::Map::new();
                if let Some(q) =
                    parse_query_str(query, "q").or_else(|| parse_query_str(query, "query"))
                {
                    m.insert("query".into(), json!(q));
                }
                if let Some(lim) = parse_query_i64(query, "limit") {
                    m.insert("limit".into(), json!(lim));
                }
                if let Some(fs) =
                    parse_query_i64(query, "from_seq").or_else(|| parse_query_i64(query, "fromSeq"))
                {
                    m.insert("from_seq".into(), json!(fs));
                }
                Value::Object(m)
            } else {
                body.clone()
            };
            let res = handle_conversation_recall(&store, &conv_id, &recall_body);
            reply_ok(req, &res, crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/artifacts") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/artifacts"),
            );
            let artifacts = collect_conversation_artifacts(&store, &conv_id);
            let count = artifacts.len();
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "conversationId": conv_id,
                    "artifacts": artifacts,
                    "count": count
                }),
                crypto_tok,
            );
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/plan"),
            );
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "conversationId": conv_id,
                    "planMode": is_plan_mode(&store, &conv_id),
                    "plan": load_session_plan(&store, &conv_id),
                    "todos": load_session_todos(&store, &conv_id)
                }),
                crypto_tok,
            );
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/plan"),
            );
            let (status, payload) = handle_conversation_plan(&store, &conv_id, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, "/api/auxiliary/prepare")
        | (Method::Post, "/api/auxiliary/admit")
        | (Method::Post, "/api/auxiliary/invoke")
        | (Method::Post, "/api/auxiliary/inspect")
        | (Method::Post, "/api/auxiliary/cancel") => {
            let op = path.trim_start_matches("/api/auxiliary/");
            let (status, payload) =
                handle_auxiliary_dispatch(&store, &suite, auxiliary_ops, host_id, op, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/data-sources"),
            );
            match conversation_source_projection(&store, &suite, &conv_id) {
                Ok(payload) => { reply_ok(req, &payload, crypto_tok); }
                Err((code, message)) => {
                    let status = if code == "not_found" {
                        404
                    } else if code.starts_with("invalid_") {
                        400
                    } else {
                        500
                    };
                    let _ = respond_api_json(req, status, &json!({"error":code,"message":message}), crypto_tok);
                }
            }
        }
        (Method::Get, "/api/workspace/directories") => {
            let requested = parse_query_str(query, "path");
            match crate::web_api::list_host_workspace_directories(&store, &suite, requested.as_deref()) {
                Ok(payload) => {
                    reply_ok(req, &payload, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "sensitive_workspace_path"
                        || code == "workspace_outside_shared_roots"
                    {
                        403
                    } else if code == "workspace_not_found" {
                        404
                    } else {
                        400
                    };
                    let _ = respond_api_json(
                        req,
                        status,
                        &json!({"error": code, "message": message}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Patch, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/workspace") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/workspace"),
            );
            let Some(mut sess) = store.get_session(&conv_id).ok().flatten() else {
                reply_err_msg(req, 404, "conversation_not_found", "Conversation not found", crypto_tok);
                return;
            };
            let raw_ws = body.str_any(&["workspace_root", "workspaceRoot", "path"])
                .map(str::trim)
                .unwrap_or("");
            let resolved = if raw_ws.is_empty() || raw_ws.eq_ignore_ascii_case("default") {
                crate::web_api::host_effective_default_workspace(&store, &suite)
            } else {
                match crate::web_api::validate_host_workspace_directory(&store, &suite, raw_ws) {
                    Ok(path) => path,
                    Err((code, message)) => {
                        let status = if code == "sensitive_workspace_path"
                            || code == "workspace_outside_shared_roots"
                        {
                            403
                        } else if code == "workspace_not_found" {
                            404
                        } else {
                            400
                        };
                        let _ = respond_api_json(
                            req,
                            status,
                            &json!({"error": code, "message": message}),
                            crypto_tok,
                        );
                        return;
                    }
                }
            };
            sess.workspace_root = resolved.display().to_string();
            sess.updated_at_ms = now_ms();
            if let Err(e) = store.upsert_session(&sess) {
                reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok);
                return;
            }
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "conversation_id": conv_id,
                    "workspace_root": sess.workspace_root,
                    "is_scratch_workspace": crate::web_api::is_scratch_workspace_path(&resolved)
                }),
                crypto_tok,
            );
        }
        (Method::Patch, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") => {
            let owner = percent_decode_path(p.trim_start_matches("/api/chat/conversations/").trim_end_matches("/data-sources"));
            let result = match (body["sourceId"].as_str().filter(|id| !id.is_empty()), body["enabled"].as_bool()) {
                (Some(id), Some(enabled)) => crate::set_conversation_source(&store, &suite, &owner, id, enabled),
                _ => Err(("invalid_argument", "Expected sourceId and enabled".to_string())),
            };
            match result {
                Ok(_) => { let _ = respond_api_json(req, 200, &json!({"ok":true}), crypto_tok); }
                Err((code, message)) => {
                    let status = match code {
                        "storage_error" => 500,
                        "not_found" => 404,
                        _ => 400,
                    };
                    let _ = respond_api_json(req, status, &json!({"error":code,"message":message}), crypto_tok);
                }
            }
        }
        (Method::Post, p) | (Method::Put, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/data-sources"),
            );
            match nola_modules::source_access::replace_conversation_bindings(&store, &conv_id, &body) {
                Ok(()) => { let _ = respond_api_json(req, 200, &json!({"ok":true,"sources":body}), crypto_tok); }
                Err((code, message)) => {
                    let status = match code { "storage_error" => 500, "not_found" => 404, _ => 400 };
                    let _ = respond_api_json(req, status, &json!({"error":code,"message":message}), crypto_tok);
                }
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/resources") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/resources"),
            );
            let resources = collect_conversation_resources(&store, &conv_id);
            let _ = respond_api_json(
                req,
                200,
                &json!({"conversationId": conv_id, "resources": resources}),
                crypto_tok,
            );
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/resources") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/resources"),
            );
            match store_conversation_resource_upload(&store, &conv_id, &body) {
                Ok(meta) => {
                    reply_ok(req, &meta, crypto_tok);
                }
                Err(msg) => {
                    reply_err_msg(req, 400, "invalid_resource", msg, crypto_tok);
                }
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.contains("/resources/") =>
        {
            let rest = p.trim_start_matches("/api/chat/conversations/");
            if let Some((raw_conv, raw_res)) = rest.split_once("/resources/") {
                let conv_id = percent_decode_path(raw_conv);
                let resource_id = percent_decode_path(raw_res);
                let resources = collect_conversation_resources_raw(&store, &conv_id);
                if let Some(found) = resources.into_iter().find(|r| {
                    let candidates = [
                        r.str_any(&["resourceId"]),
                        r.str_any(&["id"]),
                        r.str_any(&["resource_id"]),
                        r.str_any(&["displayName"]),
                        r.str_any(&["name"]),
                    ];
                    candidates.into_iter().flatten().any(|c| c == resource_id)
                }) {
                    let mime = found.str_any(&["mimeType", "mime_type"])
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("application/pdf");
                    let display_name = found.str_any(&["displayName", "filename", "name"])
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("document.pdf");
                    if let Some(raw_bytes) = extract_resource_raw_bytes(&found) {
                        let safe_name: String = display_name
                            .chars()
                            .filter(|c| *c != '"' && *c != '\\' && !c.is_control())
                            .take(200)
                            .collect();
                        let ct = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes())
                            .unwrap_or_else(|_| {
                                Header::from_bytes(
                                    &b"Content-Type"[..],
                                    &b"application/octet-stream"[..],
                                )
                                .unwrap()
                            });
                        let cd_val = format!("inline; filename=\"{safe_name}\"");
                        let cd = Header::from_bytes(&b"Content-Disposition"[..], cd_val.as_bytes())
                            .unwrap();
                        let nosniff =
                            Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..])
                                .unwrap();
                        let resp = Response::from_data(raw_bytes)
                            .with_status_code(StatusCode(200))
                            .with_header(ct)
                            .with_header(cd)
                            .with_header(nosniff);
                        let _ = req.respond(resp);
                    } else {
                        reply_ok(req, &found, crypto_tok);
                    }
                } else {
                    let _ = respond_api_json(
                        req,
                        404,
                        &json!({"error": "resource_not_found", "resource_id": resource_id}),
                        crypto_tok,
                    );
                }
            } else {
                reply_err(req, 404, "resource_not_found", crypto_tok);
            }
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages/receipt") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/messages/receipt"),
            );
            let resp = handle_task_guidance_http(&store, host_id, &conv_id, &body, true);
            reply_ok(req, &resp, crypto_tok);
        }
        (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/messages") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/messages"),
            );
            let accepts_sse = header_value(&req, "accept")
                .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
            let is_mobile = raw_path.starts_with("/api/mobile/");
            if is_assistant_journal_operation(&body) {
                match handle_assistant_journal_http(&store, &suite, host_id, &body, is_mobile) {
                    Ok(payload) => {
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Err((code, msg)) => {
                        let _ = respond_api_json(
                            req,
                            400,
                            &json!({"error": code, "message": msg}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            if body.str_any(&["operation"]) == Some("task_child_window") {
                let child_conv_id = body
                    .pointer("/destination/child_conversation_id")
                    .or_else(|| body.pointer("/destination/childConversationID"))
                    .or_else(|| body.get("child_conversation_id"))
                    .or_else(|| body.get("conversation_id"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&conv_id);
                let query_args = json!({
                    "conversation_id": child_conv_id,
                    "before_ordinal": body.get("before_ordinal").cloned().unwrap_or(Value::Null),
                    "limit": body.get("limit").cloned().unwrap_or_else(|| json!(80))
                });
                match crate::daemon::dispatch_command(
                    &store,
                    &suite,
                    "load_conversation_projection_window_v1",
                    &query_args,
                ) {
                    Ok(window) => {
                        let payload = if is_mobile
                            || has_expected_host_id(&body)
                            || is_paired_journal_operation(&body)
                        {
                            wrap_paired_envelope(&store, host_id, window)
                        } else {
                            window
                        };
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Err((code, msg)) => {
                        let _ = respond_api_json(
                            req,
                            400,
                            &json!({"error": code, "message": msg}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            if is_task_guidance_post(&body, accepts_sse) {
                let receipt_only = body.bool_any(&["receipt_only", "receiptOnly"])
                    .unwrap_or(false);
                let resp =
                    handle_task_guidance_http(&store, host_id, &conv_id, &body, receipt_only);
                reply_ok(req, &resp, crypto_tok);
                return;
            }
            if is_messages_read_post_with_accept(&body, accepts_sse) {
                let (messages, events) = reconstruct_v2_messages(&store, &conv_id);
                let latest_seq = events
                    .last()
                    .and_then(|e| e.i64_any(&["seq"]))
                    .unwrap_or(0);
                let usage = session_usage_json(&store, &conv_id);
                let inner = json!({
                    "conversationId": conv_id,
                    "messages": messages,
                    "events": events,
                    "usage": usage,
                    "hasMore": false,
                    "projectionRevision": 1,
                    "eventSequence": latest_seq
                });
                let payload = wrap_paired_result(&store, host_id, &body, inner);
                reply_ok(req, &payload, crypto_tok);
                return;
            }
            if let Some(perm) = body.str_any(&["permissionProfile", "permission_profile"])
            {
                if let Err(err) = PermissionProfile::parse_strict(perm) {
                    reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                    return;
                }
            }
            let store_c = store.clone();
            let suite_c = Arc::clone(&suite);
            let cancels_c = Arc::clone(active_cancels);
            let pending_c = Arc::clone(pending_interactions);
            let browser_c = Arc::clone(browser_manager);
            let mcp_c = Arc::clone(mcp_manager);
            let pty_c = Arc::clone(pty_manager);
            let shell_c = Arc::clone(shell_pipeline);
            let subagent_c = Arc::clone(subagent_manager);
            let host_id_c = host_id.clone();
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            // Native clients sign both the canonical and the /mobile alias routes.
            // A detached observer must not cancel a paired, Host-owned generation.
            let paired_mobile = req_authenticated && header_value(&req, "x-nola-mobile-auth").is_some();
            handle_sse_chat_turn(
                req,
                store_c,
                suite_c,
                cancels_c,
                pending_c,
                browser_c,
                mcp_c,
                pty_c,
                shell_c,
                subagent_c,
                host_id_c,
                conv_id,
                body,
                crypto_tok_owned,
                paired_mobile,
                plan_local_trust,
            );
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/")
                && !p
                    .trim_start_matches("/api/chat/conversations/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/chat/conversations/"));
            match store.get_session(&id) {
                Ok(Some(sess)) => {
                    let conv = session_to_conversation_json(&store, &sess);
                    reply_ok(req, &conv, crypto_tok);
                }
                Ok(None) => {
                    reply_err(req, 404, "conversation_not_found", crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Patch, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/")
                && !p
                    .trim_start_matches("/api/chat/conversations/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/chat/conversations/"));
            if method == Method::Post
                && body.get("identity").is_some_and(|v| v.is_object())
                && (body.get("request_digest").is_some_and(|v| v.is_string())
                    || body.str_any(&["operation"]) == Some("prepare"))
            {
                let is_mobile = raw_path.starts_with("/api/mobile/");
                let receipt = handle_remote_submission_reconciliation(
                    &store,
                    active_cancels,
                    host_id,
                    &id,
                    &body,
                );
                if receipt.get("error").is_some() {
                    let status = if receipt["error"] == "storage_error" { 500 } else { 409 };
                    let _ = respond_api_json(req,status,&receipt,crypto_tok);
                    return;
                }
                let payload = if is_mobile
                    || has_expected_host_id(&body)
                    || is_paired_journal_operation(&body)
                {
                    wrap_paired_envelope(&store, host_id, receipt)
                } else {
                    receipt
                };
                reply_ok(req, &payload, crypto_tok);
                return;
            }
            if method == Method::Post && is_read_only_post(&body) {
                match store.get_session(&id) {
                    Ok(Some(sess)) => {
                        let conv = session_to_conversation_json(&store, &sess);
                        let payload = wrap_paired_result(&store, host_id, &body, conv);
                        reply_ok(req, &payload, crypto_tok);
                    }
                    Ok(None) => {
                        reply_err(req, 404, "conversation_not_found", crypto_tok);
                    }
                    Err(e) => {
                        let _ = respond_api_json(
                            req,
                            500,
                            &json!({"error": e.to_string()}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            match store.get_session(&id) {
                Ok(Some(mut sess)) => {
                    let meta_key = session_meta_key(&id);
                    let mut meta = store.get_kv(&meta_key).ok().flatten().unwrap_or_else(
                        || json!({"isPinned": false, "revision": 1, "configurationRevision": 1}),
                    );
                    if let Some(title) = body.str_any(&["title"]) {
                        sess.title = title.to_string();
                        let next_rev =
                            meta.i64_any(&["revision"]).unwrap_or(1) + 1;
                        meta["revision"] = json!(next_rev);
                    }
                    let mut cfg_changed = false;
                    let model_override = body.str_any(&["selectedModelId"])
                        .map(|mid| (!mid.is_empty()).then_some(mid));
                    if let Some(src) = body.str_any(&["selectedModelSource"]) {
                        sess.model_connection = (!src.is_empty()).then(|| src.to_string());
                        cfg_changed = true;
                    }
                    if let Some(mid) = body.str_any(&["selectedModelId"]) {
                        sess.model_id = (!mid.is_empty()).then(|| mid.to_string());
                        cfg_changed = true;
                    }
                    if let Some(pinned) = body.bool_any(&["isPinned"]) {
                        meta["isPinned"] = json!(pinned);
                        cfg_changed = true;
                    }
                    if cfg_changed {
                        let next_cfg = meta.i64_any(&["configurationRevision"])
                            .unwrap_or(1)
                            + 1;
                        meta["configurationRevision"] = json!(next_cfg);
                    }
                    sess.updated_at_ms = now_ms();
                    let _ = store.set_kv(&meta_key, &meta);
                    match store.upsert_session(&sess) {
                        Ok(()) => {
                            if model_override.is_some() {
                                crate::runtime_state::sync_control_state_after_legacy_write(
                                    &store,
                                    &pending_interactions.runtime,
                                    &id,
                                    model_override,
                                    None,
                                    None,
                                    None,
                                );
                            }
                            let conv = session_to_conversation_json(&store, &sess);
                            let payload = if method == Method::Post {
                                wrap_paired_result(&store, host_id, &body, conv)
                            } else {
                                conv
                            };
                            reply_ok(req, &payload, crypto_tok);
                        }
                        Err(e) => {
                            let _ = respond_api_json(
                                req,
                                500,
                                &json!({"error": e.to_string()}),
                                crypto_tok,
                            );
                        }
                    }
                }
                Ok(None) => {
                    reply_err(req, 404, "conversation_not_found", crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/chat/conversations/")
                && !p
                    .trim_start_matches("/api/chat/conversations/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/chat/conversations/"));
            match crate::runtime_state::delete_conversation_control_state(
                &store,
                &pending_interactions.runtime,
                &id,
            ) {
                Ok(()) => {
                    if let Some(flag) = active_cancels.lock().unwrap().get(&id) {
                        flag.store(true, Ordering::SeqCst);
                    }
                    let maybe_mgr = subagent_manager.lock().unwrap().as_ref().cloned();
                    if let Some(mgr) = maybe_mgr {
                        mgr.forget_deleted_parent(&id);
                    }
                    pty_manager.close_for_conversation(&id);
                    shell_pipeline.close_for_conversation(&id);
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "deleted": true, "conversationId": id}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }

        // --- Models & Local Model Runtime ---
        (Method::Get, "/api/models") | (Method::Get, "/api/model-profiles") => {
            let mut payload = build_model_profiles_response(&store);
            if plan_local_trust { chatgpt_plan::add_profiles(&store, &mut payload); }
            let _ = respond_api_json(req, 200, &payload, crypto_tok);
        }
        (Method::Get, "/api/chatgpt-plan/status") | (Method::Post, "/api/chatgpt-plan/start")
        | (Method::Post, "/api/chatgpt-plan/cancel") | (Method::Post, "/api/chatgpt-plan/disconnect")
        | (Method::Post, "/api/chatgpt-plan/refresh-models") => {
            if !plan_local_trust {
                reply_err(req, 403, "chatgpt_plan_local_only", crypto_tok);
                return;
            }
            let action = path.trim_start_matches("/api/chatgpt-plan/");
            let (status, payload) = chatgpt_plan::handle(&store, action, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, "/api/models/config") | (Method::Post, "/api/model-profiles") => {
            let mut cfg = load_active_config(&store);
            let conn_id = body.str_any(&["connection_id", "connectionId"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("default")
                .to_string();
            let endpoint = body.str_any(&["endpoint", "baseUrl", "base_url"])
                .map(ToString::to_string);
            let model = body.str_any(&["model", "modelName", "modelId"])
                .map(ToString::to_string);
            let protocol = body.str_any(&["protocol"])
                .map(ToString::to_string);
            let api_key = body.str_any(&["api_key", "apiKey"])
                .map(ToString::to_string);

            if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                if let Some(ep) = endpoint {
                    existing.endpoint = ep;
                }
                if let Some(proto) = protocol {
                    existing.protocol = Some(proto);
                }
                let clear_key = body.bool_any(&["clear_api_key", "clearApiKey"])
                    .unwrap_or(false);
                if clear_key {
                    existing.api_key = None;
                } else if let Some(key) = api_key {
                    // Preserve existing Vault key when incoming `api_key` is redacted `""`!
                    if !key.trim().is_empty() {
                        existing.api_key = Some(key);
                    }
                }
                if let Some(ref m) = model {
                    if !existing.models.iter().any(|e| e.id == *m) {
                        existing.models.push(ModelEntry {
                            id: m.clone(),
                            context_window: None,
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        });
                    }
                }
            } else if endpoint.is_some() || model.is_some() {
                let models = model
                    .as_ref()
                    .map(|m| {
                        vec![ModelEntry {
                            id: m.clone(),
                            context_window: None,
                            compact_threshold_tokens: None,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        }]
                    })
                    .unwrap_or_default();
                cfg.llm.connections.push(ConnectionConfig {
                    id: conn_id.clone(),
                    endpoint: endpoint.unwrap_or_default(),
                    protocol,
                    provider: None,
                    api_key: api_key.filter(|k| !k.trim().is_empty()),
                    api_key_env: None,
                    models,
                });
            }
            if let Some(m) = model {
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: conn_id,
                    model: m,
                });
            }
            if let Err(e) = save_applied_config(&store, &cfg) {
                let _ = respond_api_json(req, 400, &json!({"error": e}), crypto_tok);
            } else {
                sync_web_model_profiles_cache(&store);
                let _ =
                    respond_api_json(req, 200, &build_model_profiles_response(&store), crypto_tok);
            }
        }
        (Method::Post, "/api/model-profiles/catalog/replace") => {
            if let Some(endpoints) = body.arr_any(&["endpoints"]) {
                let mut cfg = load_active_config(&store);
                let prev_default = cfg.llm.default_model.clone();
                let prev_conns_full = cfg.llm.connections.clone();
                let prev_conns: BTreeMap<_, _> = cfg
                    .llm
                    .connections
                    .iter()
                    .map(|c| {
                        (
                            c.id.clone(),
                            (c.api_key.clone(), c.api_key_env.clone(), c.provider.clone()),
                        )
                    })
                    .collect();
                let existing_managed_profile_ids: HashSet<String> = store
                    .get_kv("web_model_profiles")
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|p| {
                        let has_conn_id = p.str_any(&["connectionId"])
                            .is_some_and(|s| !s.trim().is_empty());
                        if has_conn_id {
                            p.pointer("/endpoint/id")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string)
                        } else {
                            None
                        }
                    })
                    .collect();
                let managed_record_ids: HashSet<String> = suite
                    .list_records::<Value>("model_connection")
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|rec| {
                        let id = rec
                            .get("id")
                            .or_else(|| rec.pointer("/connection/id"))
                            .and_then(|v| v.as_str())?
                            .to_string();
                        let src = rec
                            .get("source")
                            .or_else(|| rec.pointer("/connection/source"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("custom");
                        (src != "manual_legacy").then_some(id)
                    })
                    .collect();
                let is_managed_connection = |c: &ConnectionConfig| -> bool {
                    c.id.starts_with("local:")
                        || c.provider.as_deref().is_some_and(|p| {
                            !p.is_empty() && p != "manual_legacy" && p != "openai-compatible"
                        })
                        || managed_record_ids.contains(&c.id)
                        || existing_managed_profile_ids.contains(&c.id)
                };

                let mut new_conns = Vec::new();
                let mut new_conn_ids: HashSet<String> = HashSet::new();
                let mut flattened_profiles = Vec::new();
                let mut best_default: Option<(i64, String, String)> = None;

                for (ep_idx, ep) in endpoints.iter().enumerate() {
                    let ep_id = ep.str_any(&["id"])
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id);
                    new_conn_ids.insert(ep_id.clone());
                    let ep_name = ep.str_any(&["name"])
                        .unwrap_or(&ep_id)
                        .to_string();
                    let base_url = ep.str_or(&["baseURL", "url"], "")
                        .to_string();
                    let wire_proto = ep.str_or(&["wireProtocol", "protocol"], "chat_completions")
                        .to_string();
                    let ep_enabled = ep.bool_any(&["enabled"]).unwrap_or(true);
                    let rust_proto = match wire_proto.as_str() {
                        "anthropic" => "anthropic",
                        "siwc_responses" => "siwc_responses",
                        "responses" | "openai_responses" => "openai_responses",
                        "gemini" | "google_gemini" => "gemini",
                        "antigravity_acp" | "antigravity" | "agy_acp" | "agy" => "antigravity_acp",
                        _ => "openai_chat",
                    };

                    let mut conn_models = Vec::new();
                    if let Some(models) = ep.arr_any(&["models"]) {
                        for (m_idx, m) in models.iter().enumerate() {
                            let model_name = m.str_or(&["modelName", "modelId"], "")
                                .to_string();
                            if model_name.is_empty() {
                                continue;
                            }
                            let prof_id = m.str_any(&["id"])
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{ep_id}:{model_name}"));
                            let display_name = m.str_any(&["displayName"])
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&model_name)
                                .to_string();
                            let enabled =
                                m.bool_any(&["enabled"]).unwrap_or(true);
                            let priority = m.i64_any(&["priority"]).unwrap_or(50);
                            let caps: Vec<String> = m.arr_any(&["capabilities"])
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|x| x.as_str().map(ToString::to_string))
                                        .collect()
                                })
                                .unwrap_or_else(|| vec!["chat".into()]);
                            let params = m.get("parameters").cloned().unwrap_or_else(|| json!({}));

                            if ep_enabled && enabled && caps.iter().any(|c| c == "chat") {
                                let replace = best_default
                                    .as_ref()
                                    .map(|(p, _, _)| priority > *p)
                                    .unwrap_or(true);
                                if replace {
                                    best_default =
                                        Some((priority, ep_id.clone(), model_name.clone()));
                                }
                            }

                            let inferred = infer_model_capabilities(&model_name, None);
                            let persisted_caps = m
                                .get("executionCapabilities")
                                .and_then(|v| v.as_object())
                                .map(|ec| {
                                    let reasoning_flag = ec.bool_any(&["reasoning"])
                                        .unwrap_or(inferred.reasoning);
                                    let supported_levels = m
                                        .pointer("/reasoning/efforts")
                                        .or_else(|| m.pointer("/reasoning/supportedLevels"))
                                        .and_then(|v| v.as_array())
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(|x| x.as_str().map(ToString::to_string))
                                                .collect::<Vec<_>>()
                                        })
                                        .unwrap_or_else(|| {
                                            if reasoning_flag {
                                                vec!["low".into(), "medium".into(), "high".into()]
                                            } else {
                                                Vec::new()
                                            }
                                        });
                                    let supports_summary = m
                                        .pointer("/reasoning/supportsSummary")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(reasoning_flag);
                                    ModelCapabilities {
                                        tool_calls: ec.bool_any(&["toolCalls"])
                                            .unwrap_or(inferred.tool_calls),
                                        image_input: ec.bool_any(&["imageInput"])
                                            .unwrap_or(inferred.image_input),
                                        native_pdf_input: ec.bool_any(&["nativePdfInput"])
                                            .unwrap_or(inferred.native_pdf_input),
                                        reasoning: reasoning_flag,
                                        sampling_parameters: ec.bool_any(&["samplingParameters"])
                                            .unwrap_or(inferred.sampling_parameters),
                                        stream_reasoning: reasoning_flag,
                                        supported_reasoning_levels: supported_levels,
                                        supports_reasoning_summary: supports_summary,
                                    }
                                });
                            let reasoning_effort = m
                                .pointer("/reasoning/defaultPreference")
                                .or_else(|| m.pointer("/reasoning/defaultEffort"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| {
                                    !s.is_empty()
                                        && !s.eq_ignore_ascii_case("auto")
                                        && !s.eq_ignore_ascii_case("default")
                                })
                                .map(ToString::to_string);
                            if ep_enabled && enabled && caps.iter().any(|c| c == "chat") {
                                conn_models.push(ModelEntry {
                                    id: model_name.clone(),
                                    context_window: params.u64_any(&["maxContextLength"])
                                        .map(|n| n as usize)
                                        .filter(|&n| n >= 512),
                                    compact_threshold_tokens: params.u64_any(&["compactThresholdTokens", "compact_threshold_tokens"])
                                        .map(|n| n as usize)
                                        .filter(|&n| n >= 1_024),
                                    max_output_tokens: params.u64_any(&["maxOutputTokens"])
                                        .map(|n| n as usize),
                                    temperature: params.get("temperature").and_then(|v| v.as_f64()),
                                    top_p: params
                                        .get("topP")
                                        .or_else(|| params.get("top_p"))
                                        .and_then(|v| v.as_f64()),
                                    top_k: params.u64_any(&["topK", "top_k"])
                                        .filter(|&n| n >= 1)
                                        .and_then(|n| u32::try_from(n).ok()),
                                    reasoning_effort,
                                    capabilities: persisted_caps,
                                });
                            }

                            flattened_profiles.push(json!({
                                    "id": prof_id,
                                    "profile_id": prof_id,
                                    "provider": "openai-compatible",
                                    "connectionId": Value::Null,
                                    "modelId": model_name,
                                    "modelName": model_name,
                                    "model_name": model_name,
                                    "displayName": display_name,
                                    "display_name": display_name,
                                    "revision": 2,
                                    "enabled": enabled,
                                    "selected": false,
                                    "priority": priority,
                                    "order": m_idx,
                                    "capabilities": caps,
                                    "executionCapabilities": m.get("executionCapabilities").cloned().unwrap_or_else(|| json!({
                                        "toolCalls": inferred.tool_calls,
                                        "imageInput": inferred.image_input,
                                        "reasoning": inferred.reasoning,
                                        "samplingParameters": inferred.sampling_parameters,
                                        "samplingRequiresNoReasoning": false,
                                        "chatOutputTokenField": "auto"
                                    })),
                                    "executionCapabilityStatus": "tools_enabled",
                                    "reasoning": m.get("reasoning").cloned().unwrap_or_else(|| json!({
                                        "control": if inferred.reasoning { "automatic" } else { "unsupported" }
                                    })),
                                    "parameters": params,
                                    "protocol": wire_proto,
                                    "endpoint": {
                                        "id": ep_id,
                                        "name": ep_name,
                                        "url": base_url,
                                        "baseURL": base_url,
                                        "protocol": wire_proto,
                                        "wireProtocol": wire_proto,
                                        "enabled": ep_enabled,
                                        "order": ep_idx
                                    }
                                }));
                        }
                    }

                    let (prev_key, prev_env, prev_provider) = prev_conns
                        .get(&ep_id)
                        .cloned()
                        .unwrap_or((None, None, None));
                    new_conns.push(ConnectionConfig {
                        id: ep_id.clone(),
                        endpoint: base_url,
                        protocol: Some(rust_proto.into()),
                        provider: prev_provider,
                        api_key: prev_key,
                        api_key_env: prev_env,
                        models: conn_models,
                    });
                    if !ep_name.trim().is_empty() && ep_name != ep_id {
                        cfg.connection_extras.entry(ep_id.clone()).or_default().name =
                            Some(ep_name);
                    }
                }

                // Preserve managed / imported / local connections not included in legacy editable endpoints
                // and NEVER delete their Vault secrets!
                let mut preserved_ids: HashSet<String> = HashSet::new();
                for old_conn in prev_conns_full {
                    if !new_conn_ids.contains(&old_conn.id) && is_managed_connection(&old_conn) {
                        preserved_ids.insert(old_conn.id.clone());
                        new_conn_ids.insert(old_conn.id.clone());
                        new_conns.push(old_conn);
                    }
                }

                if let Some((_, ref def_conn, ref def_model)) = best_default {
                    cfg.llm.default_model = Some(DefaultModelSelection {
                        connection: def_conn.clone(),
                        model: def_model.clone(),
                    });
                    for p in &mut flattened_profiles {
                        let ep_match = p.pointer("/endpoint/id").and_then(|v| v.as_str())
                            == Some(def_conn.as_str());
                        let m_match =
                            p.str_any(&["modelName"]) == Some(def_model.as_str());
                        if ep_match && m_match {
                            p["selected"] = json!(true);
                        }
                    }
                } else if let Some(ref prev_def) = prev_default {
                    if preserved_ids.contains(&prev_def.connection) {
                        cfg.llm.default_model = Some(prev_def.clone());
                    } else {
                        cfg.llm.default_model = None;
                    }
                } else {
                    cfg.llm.default_model = None;
                }
                cfg.llm.connections = new_conns;
                if let Err(e) = save_applied_config(&store, &cfg) {
                    let _ = respond_api_json(req, 400, &json!({"error": e}), crypto_tok);
                    return;
                }
                // Delete orphaned Vault keys ONLY for removed legacy endpoints (never managed/local ones).
                if let Ok(vault) = Vault::open(resolve_vault_path_for_store(&store)) {
                    for old_id in prev_conns.keys() {
                        if !new_conn_ids.contains(old_id) {
                            let _ = vault.delete_secret(&vault_secret_key(old_id));
                        }
                    }
                }
                let _ = store.set_kv("web_model_profiles", &Value::Array(flattened_profiles));
            } else if let Some(profiles) = body.get("profiles") {
                let _ = store.set_kv("web_model_profiles", profiles);
            }
            let _ = respond_api_json(req, 200, &build_model_profiles_response(&store), crypto_tok);
        }

        // --- Local Models (Real Hardware, Engine Probe, Process Lifecycle & Recommendations) ---
        (Method::Get, "/api/local-models") => {
            let llama_status = probe_engine_status("llama.cpp");
            let vllm_status = probe_engine_status("vllm");
            let llama_ready = llama_status.bool_any(&["ready"])
                .unwrap_or(false);
            let vllm_ready = vllm_status.bool_any(&["ready"])
                .unwrap_or(false);
            let hardware = probe_hardware();
            let running = LocalModelProcessManager::global().list_running_models();
            let running_ids: HashSet<String> = running
                .iter()
                .filter_map(|r| {
                    r.str_any(&["id"])
                        .map(ToString::to_string)
                })
                .collect();
            let cfg = load_active_config(&store);
            let selected_local_id = cfg
                .llm
                .default_model
                .as_ref()
                .and_then(|d| d.connection.strip_prefix("local:").map(ToString::to_string));
            let raw_items: Vec<Value> = suite.list_records("local_model").unwrap_or_default();
            let mut disk_usage_bytes: u64 = 0;
            let items: Vec<Value> = raw_items
                .into_iter()
                .map(|mut m| {
                    let id = m.str_or(&["id"], "")
                        .to_string();
                    let is_running = running_ids.contains(&id);
                    let is_selected = selected_local_id.as_deref() == Some(id.as_str());
                    if let Some(obj) = m.as_object_mut() {
                        obj.insert("running".into(), json!(is_running));
                        obj.insert("selected".into(), json!(is_selected));
                        obj.entry("installed".to_string())
                            .or_insert_with(|| json!(true));
                        if !obj.contains_key("runtime") {
                            if let Some(eng) = obj.get("engine").and_then(|v| v.as_str()) {
                                obj.insert("runtime".into(), json!(eng));
                            }
                        }
                        let size_bytes = obj
                            .get("downloadBytes")
                            .or_else(|| obj.get("size_bytes"))
                            .and_then(|v| v.as_u64());
                        if let Some(bytes) = size_bytes {
                            obj.entry("downloadBytes".to_string())
                                .or_insert_with(|| json!(bytes));
                            if obj.get("installed").and_then(|v| v.as_bool()) != Some(false) {
                                disk_usage_bytes = disk_usage_bytes.saturating_add(bytes);
                            }
                        }
                        obj.entry("deviceCompatible".to_string())
                            .or_insert_with(|| json!(true));
                        obj.entry("configurationRevision".to_string())
                            .or_insert_with(|| json!(1));
                        obj.entry("minimumContextWindowTokens".to_string())
                            .or_insert_with(|| json!(2048));
                        let mut default_params = json!({
                            "contextTokens": 8192,
                            "temperature": 0.7,
                            "topP": 0.9,
                            "topK": 40,
                            "minP": 0.05,
                            "batchSize": 512,
                            "threads": 4,
                            "gpuLayers": if matches!(llama_status["backend"].as_str(), Some("cuda" | "vulkan" | "metal")) { Value::Null } else { json!(0) },
                            "flashAttention": false
                        });
                        if let (Some(dp), Some(existing_p)) = (
                            default_params.as_object_mut(),
                            obj.get("parameters").and_then(|v| v.as_object()),
                        ) {
                            for (k, v) in existing_p {
                                dp.insert(k.clone(), v.clone());
                            }
                        }
                        obj.insert("parameters".into(), default_params);
                    }
                    m
                })
                .collect();
            let mut dl_status = ModelDownloadManager::global().current_status(&store);
            enrich_download_status_json(&store, &mut dl_status);
            let acquisition = if dl_status.str_any(&["status"]) == Some("idle") {
                Value::Null
            } else {
                dl_status.clone()
            };
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "models": items,
                    "diskUsageBytes": disk_usage_bytes,
                    "minimumContextWindowTokens": 2048,
                    "binaryAvailable": llama_ready,
                    "engineStatus": llama_status,
                    "runtimes": [
                        { "id": "llama.cpp", "binaryAvailable": llama_ready },
                        { "id": "vllm", "binaryAvailable": vllm_ready }
                    ],
                    "runningRuntimes": running,
                    "hardware": hardware,
                    "acquisition": acquisition,
                    "downloadStatus": dl_status
                }),
                crypto_tok,
            );
        }
        (Method::Get, "/api/local-models/search") => {
            let q = parse_query_str(query, "q")
                .or_else(|| parse_query_str(query, "query"))
                .unwrap_or_default();
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let mirror = parse_query_str(query, "mirror");
            match search_hub_models(&q, &eng, mirror.as_deref()) {
                Ok(results) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "query": q, "engine": eng, "results": results, "models": results}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 400, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }
        (Method::Post, "/api/local-models/search") => {
            let q = body.str_or(&["query", "q"], "");
            let eng = body.str_or(&["engine"], "llama.cpp");
            let src = body.str_or(&["source"], "huggingface");
            let mirror = body.str_any(&["mirror", "mirror_base"]);
            let effective_mirror = mirror.or_else(|| {
                if src.eq_ignore_ascii_case("modelscope") {
                    Some("https://hf-mirror.com")
                } else {
                    None
                }
            });
            let hw = probe_hardware();
            match search_hub_models(q, eng, effective_mirror) {
                Ok(results) => {
                    let resolved_results = if matches!(
                        eng.to_ascii_lowercase().as_str(),
                        "llama.cpp" | "llama" | "lmstudio"
                    ) {
                        let resolved =
                            nola_modules::local_models_plugins::resolve_hub_gguf_candidates_with_base(
                                &results,
                                effective_mirror,
                            );
                        if !resolved.is_empty() {
                            resolved
                        } else {
                            results.clone()
                        }
                    } else {
                        results.clone()
                    };
                    let device_label = if hw.bool_any(&["unifiedMemory"]) == Some(true) {
                        "unified"
                    } else {
                        "cpu"
                    };
                    let candidates: Vec<Value> = resolved_results
                            .iter()
                            .map(|item| {
                                let repo = item.str_or(&["repository", "id"], "")
                                    .to_string();
                                let download_bytes = item.u64_any(&["downloadBytes"])
                                    .unwrap_or(0);
                                let est_mem = item.u64_any(&["estimatedMemoryBytes"])
                                    .unwrap_or(download_bytes);
                                let ctx_tokens = item.u64_any(&["contextTokens"])
                                    .unwrap_or(32_768);
                                let mut plan = item
                                    .get("plan")
                                    .filter(|v| v.is_object())
                                    .cloned()
                                    .unwrap_or_else(|| json!({}));
                                if let Some(pobj) = plan.as_object_mut() {
                                    pobj.entry("engine".to_string()).or_insert_with(|| json!(eng));
                                    pobj.entry("source".to_string()).or_insert_with(|| json!(src));
                                    pobj.entry("repository".to_string()).or_insert_with(|| json!(repo));
                                    pobj.entry("device".to_string()).or_insert_with(|| json!(device_label));
                                    if let Some(variant) = item.str_any(&["variant"]) {
                                        pobj.entry("variant".to_string()).or_insert_with(|| json!(variant));
                                    }
                                }
                                let mut cand = item.clone();
                                if let Some(obj) = cand.as_object_mut() {
                                    obj.entry("repository".to_string()).or_insert_with(|| json!(repo));
                                    obj.entry("source".to_string()).or_insert_with(|| json!(src));
                                    obj.entry("revision".to_string()).or_insert_with(|| json!("main"));
                                    obj.entry("downloadBytes".to_string()).or_insert_with(|| json!(download_bytes));
                                    obj.entry("estimatedMemoryBytes".to_string()).or_insert_with(|| json!(est_mem));
                                    obj.entry("contextTokens".to_string()).or_insert_with(|| json!(ctx_tokens));
                                    obj.insert("plan".into(), plan);
                                }
                                cand
                            })
                            .collect();
                    let rec_source = if results
                        .iter()
                        .any(|r| r.bool_any(&["offlineFallback"]) == Some(false))
                    {
                        "hub"
                    } else {
                        "mixed"
                    };
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({
                            "ok": true,
                            "query": q,
                            "engine": eng,
                            "source": src,
                            "hardware": hw,
                            "candidates": candidates,
                            "recommendationSource": rec_source,
                            "results": results,
                            "models": results
                        }),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 400, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }
        (Method::Get, "/api/local-models/hardware") => {
            let hw = probe_hardware();
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "hardware": hw,
                    "os": hw["os"],
                    "arch": hw["arch"],
                    "cpu": hw["cpu"],
                    "cores": hw["cores"],
                    "cpu_cores": hw["cpu_cores"],
                    "memoryBytes": hw["memoryBytes"],
                    "availableMemoryBytes": hw["availableMemoryBytes"],
                    "freeDiskBytes": hw["freeDiskBytes"],
                    "gpu": hw["gpu"],
                    "gpuMemoryBytes": hw["gpuMemoryBytes"],
                    "unifiedMemory": hw["unifiedMemory"]
                }),
                crypto_tok,
            );
        }
        (Method::Get, "/api/local-models/engine-status") => {
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let st = probe_engine_status(&eng);
            let ready = st.bool_any(&["ready"]).unwrap_or(false);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "engineStatus": st,
                    "ready": ready,
                    "engines": ["llama.cpp", "ollama", "vllm", "mlx"]
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/local-models/setup-engine") => {
            if !local_trust {
                let _ = respond_api_json(
                    req,
                    403,
                    &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"}),
                    crypto_tok,
                );
                return;
            }
            let eng = body.str_non_empty(&["engine"])
                .unwrap_or("llama.cpp");
            let opt_in = body.bool_any(&["opt_in_install", "optInInstall", "autoInstall"])
                .unwrap_or(true);
            let setup = run_engine_setup_with_opt_in(eng, opt_in);
            let ready = setup.bool_any(&["ready"])
                .unwrap_or(false);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "ok": true,
                    "ready": ready,
                    "installed": setup.bool_any(&["installed"]).unwrap_or(ready),
                    "engineStatus": setup.get("status").cloned().unwrap_or(Value::Null),
                    "steps": setup.get("steps").cloned().unwrap_or_else(|| json!([])),
                    "message": setup.get("message").cloned().unwrap_or(Value::Null),
                    "setup": setup
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/local-models/install-plan") => {
            let eng = body
                .get("engine")
                .or_else(|| body.pointer("/plan/engine"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("llama.cpp")
                .to_string();
            let source = body
                .get("source")
                .or_else(|| body.pointer("/plan/source"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("huggingface")
                .to_ascii_lowercase();
            let repo = body
                .get("repository")
                .or_else(|| body.pointer("/plan/repository"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let first_file = body
                .pointer("/plan/files/0")
                .or_else(|| body.pointer("/files/0"));
            let file_name = first_file
                .and_then(|f| {
                    f.str_any(&["filename", "name", "path"])
                })
                .or_else(|| {
                    body.pointer("/plan/variant")
                        .or_else(|| body.get("variant"))
                        .and_then(|v| v.as_str())
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let url = body.val_any(&["url", "downloadUrl", "download_url"])
                .or_else(|| body.pointer("/plan/url"))
                .or_else(|| first_file.and_then(|f| f.get("url")))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| build_local_model_download_url(&source, &repo, file_name.as_deref()));
            let Some(download_url) = url else {
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({"ok": false, "error": "missing_download_url"}),
                    crypto_tok,
                );
                return;
            };
            let model_name = body
                .get("name")
                .or_else(|| body.pointer("/plan/name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| file_name.clone())
                .or_else(|| (!repo.is_empty()).then(|| repo.clone()))
                .unwrap_or_else(|| format!("model-{}", &new_id()[..8]));
            let requested_dest = body.str_any(&["dest_path", "destPath"]);
            let _ = fs::create_dir_all(managed_local_models_dir());
            let dest_path = confined_local_model_dest_path_scoped(
                requested_dest,
                Some(source.as_str()),
                (!repo.is_empty()).then_some(repo.as_str()),
                &model_name,
            )
                .display()
                .to_string();
            let expected_bytes = body.val_any(&["expected_bytes", "expectedBytes", "totalBytes"])
                .or_else(|| first_file.and_then(|f| f.get("bytes")))
                .and_then(|v| v.as_u64());
            let sha256 = body
                .get("sha256")
                .or_else(|| first_file.and_then(|f| f.get("sha256")))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let quantization = body
                .get("quantization")
                .or_else(|| body.pointer("/plan/quantization"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            let plan = ModelDownloadPlan {
                id: body.str_any(&["id", "downloadId"])
                    .map(ToString::to_string),
                name: model_name,
                engine: eng,
                url: download_url,
                dest_path,
                sha256,
                quantization,
                expected_bytes,
            };
            match ModelDownloadManager::global().start_download(&store, plan) {
                Ok(dl_state) => {
                    let _ = store.set_kv(
                        "local_model_download_meta",
                        &json!({
                            "id": dl_state.download_id,
                            "repository": repo,
                            "source": source
                        }),
                    );
                    let mut job = serde_json::to_value(&dl_state).unwrap_or_else(|_| json!({}));
                    if let Some(obj) = job.as_object_mut() {
                        obj.insert("id".into(), json!(dl_state.download_id));
                        obj.insert("repository".into(), json!(repo));
                        obj.insert("source".into(), json!(source));
                        if obj.get("totalBytes").is_none()
                            || obj.get("totalBytes") == Some(&Value::Null)
                        {
                            obj.insert("totalBytes".into(), json!(expected_bytes.unwrap_or(0)));
                        }
                    }
                    let _ =
                        respond_api_json(req, 200, &json!({"ok": true, "job": job}), crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 400, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }
        (Method::Post, "/api/local-models/cancel") => {
            let current = ModelDownloadManager::global().current_status(&store);
            let dl_id = body.str_non_empty(&["id", "downloadId", "download_id"])
                .map(ToString::to_string)
                .or_else(|| {
                    current.str_any(&["downloadId", "id"])
                        .map(ToString::to_string)
                })
                .unwrap_or_default();
            let res = ModelDownloadManager::global()
                .cancel_download(&store, &dl_id)
                .unwrap_or_else(|e| json!({"error": e}));
            let mut updated = ModelDownloadManager::global().current_status(&store);
            enrich_download_status_json(&store, &mut updated);
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "cancelled": true, "result": res, "job": updated}),
                crypto_tok,
            );
        }
        (Method::Post, "/api/local-models/recommend") => {
            let mut hw = body
                .get("hardware")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(probe_hardware);
            hw["llamaBackend"] = probe_engine_status("llama.cpp")["backend"].clone();
            let mut rec = recommend_local_models_for_source(
                &hw, body.str_or(&["source"], "huggingface"),
            );
            let q_filter = body.str_or(&["query"], "")
                .trim()
                .to_ascii_lowercase();
            let engine_filter = body.str_non_empty(&["engine"])
                .map(|s| s.to_ascii_lowercase());
            let source_filter = body.str_non_empty(&["source"])
                .map(|s| s.to_ascii_lowercase());
            if let Some(cands) = rec.get_mut("candidates").and_then(|v| v.as_array_mut()) {
                // Append curated vLLM candidates so `engine == "vllm"` (or unfiltered) includes vLLM options!
                cands.extend(build_vllm_recommend_candidates(&hw));
                cands.retain_mut(|item| {
                    if let Some(ref eng) = engine_filter {
                        let item_eng = item
                            .pointer("/plan/engine")
                            .and_then(|v| v.as_str())
                            .unwrap_or("llama.cpp")
                            .to_ascii_lowercase();
                        if item_eng != *eng {
                            return false;
                        }
                    }
                    if let Some(ref src) = source_filter {
                        if let Some(item_src) = item
                            .pointer("/plan/source")
                            .or_else(|| item.get("source"))
                            .and_then(|v| v.as_str())
                        {
                            if !item_src.eq_ignore_ascii_case(src) {
                                return false;
                            }
                        } else if let Some(plan_obj) =
                            item.get_mut("plan").and_then(|v| v.as_object_mut())
                        {
                            plan_obj.insert("source".into(), json!(src));
                        }
                    }
                    if !q_filter.is_empty() {
                        let repo = item.str_or(&["repository"], "");
                        let variant = item.str_or(&["variant"], "");
                        let hay = format!("{repo} {variant}").to_ascii_lowercase();
                        if !hay.contains(&q_filter) {
                            return false;
                        }
                    }
                    true
                });
            }
            reply_ok(req, &rec, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/start") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/start"),
            );
            let rec = suite.get_record::<Value>("local_model", &id).ok().flatten();
            let engine = body.str_any(&["engine"])
                .or_else(|| {
                    rec.as_ref()
                        .and_then(|r| r.str_any(&["engine"]))
                })
                .unwrap_or("llama.cpp");
            let model_path = body.str_any(&["model_path", "path"])
                .or_else(|| {
                    rec.as_ref()
                        .and_then(|r| r.str_any(&["path"]))
                })
                .unwrap_or("");
            if body.bool_any(&["stopOthers", "stop_others"]).unwrap_or(false) {
                for entry in LocalModelProcessManager::global().list_running_models() {
                    if let Some(other_id) = entry.str_any(&["id"]) {
                        if other_id != id {
                            let _ = LocalModelProcessManager::global().stop_local_model(other_id);
                        }
                    }
                }
            }
            let port_num = match body.get("port") {
                None => {
                    let busy_internal = LocalModelProcessManager::global().list_running_models().iter()
                        .any(|entry| entry["port"] == 8081 && entry["id"] != id);
                    let busy_external = !busy_internal
                        && std::net::TcpListener::bind(("127.0.0.1", 8081)).is_err();
                    if busy_internal || busy_external {
                        match std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|socket| socket.local_addr()) {
                            Ok(address) => address.port(),
                            Err(error) => { let _ = respond_api_json(req, 500, &json!({"error":error.to_string()}), crypto_tok); return; }
                        }
                    } else { 8081 }
                }
                Some(value) => match value.as_u64().and_then(|port| u16::try_from(port).ok()).filter(|port| *port > 0) {
                    Some(port) => port,
                    None => { reply_err(req, 400, "invalid_port", crypto_tok); return; }
                }
            };
            let mut extra_args: Vec<String> = body.arr_any(&["extra_args", "args"])
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let saved_params = body
                .get("parameters")
                .filter(|v| v.is_object())
                .or_else(|| {
                    rec.as_ref()
                        .and_then(|r| r.get("parameters"))
                        .filter(|v| v.is_object())
                });
            if let Some(params) = saved_params {
                if engine.eq_ignore_ascii_case("llama.cpp") || engine.eq_ignore_ascii_case("llama")
                {
                    let param_args = LocalModelProcessManager::llama_server_args_from_parameters(
                        params,
                        &extra_args,
                    );
                    extra_args.extend(param_args);
                } else if engine.eq_ignore_ascii_case("vllm") && !extra_args.iter().any(|a| a == "--max-model-len" || a.starts_with("--max-model-len=")) {
                    if let Some(window) = params["contextTokens"].as_u64().filter(|n| *n > 0) {
                        extra_args.extend(["--max-model-len".into(), window.to_string()]);
                    }
                }
            }
            // Match the catalog's starter context instead of letting llama.cpp
            // allocate the model's full native context for a new installation.
            if matches!(engine.to_ascii_lowercase().as_str(), "llama.cpp" | "llama-server" | "llama") {
                let defaults = LocalModelProcessManager::llama_server_args_from_parameters(
                    &json!({"contextTokens": 8192}),
                    &extra_args,
                );
                extra_args.extend(defaults);
            }
            match LocalModelProcessManager::global().start_local_model(
                &id,
                engine,
                model_path,
                port_num,
                &extra_args,
            ) {
                Ok(started) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "runtime": started}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 400, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/stop") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/stop"),
            );
            match LocalModelProcessManager::global().stop_local_model(&id) {
                Ok(res) => {
                    let _ =
                        respond_api_json(req, 200, &json!({"ok": true, "result": res}), crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"ok": false, "error": e}), crypto_tok);
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/select") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/select"),
            );
            let running = LocalModelProcessManager::global().list_running_models();
            let run_ep = running
                .iter()
                .find(|r| r.str_any(&["id"]) == Some(id.as_str()))
                .and_then(|r| r.str_any(&["endpoint"]))
                .map(|ep| format!("{}/v1", ep.trim_end_matches('/')));
            let rec = suite.get_record::<Value>("local_model", &id).ok().flatten();
            let preferred = rec.as_ref().and_then(|r| r["name"].as_str()).unwrap_or(&id);
            let (endpoint, model_name) = if body["waitReady"] == true {
                match LocalModelProcessManager::global().wait_for_served_model(
                    &id, preferred, std::time::Duration::from_secs(90)
                ) {
                    Ok(route) => route,
                    Err(error) => {
                        let _ = respond_api_json(req, 503, &json!({"error":error}), crypto_tok);
                        return;
                    }
                }
            } else {
                let endpoint = body.str_any(&["endpoint"])
                    .map(str::to_owned).or(run_ep).unwrap_or_else(|| "http://127.0.0.1:8081/v1".into());
                (endpoint, preferred.to_owned())
            };
            let conn_id = format!("local:{id}");
            let saved_params = rec.as_ref().and_then(|r| r.get("parameters"));
            let mut cfg = load_active_config(&store);
            if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                existing.endpoint = endpoint;
                if let Some(m) = existing.models.iter_mut().find(|m| m.id == model_name) {
                    apply_local_parameters_to_model_entry(m, saved_params);
                } else {
                    let mut entry = ModelEntry {
                        id: model_name.clone(),
                        context_window: None,
                        compact_threshold_tokens: None,
                        max_output_tokens: None,
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        capabilities: None,
                    };
                    apply_local_parameters_to_model_entry(&mut entry, saved_params);
                    existing.models.push(entry);
                }
            } else {
                let mut entry = ModelEntry {
                    id: model_name.clone(),
                    context_window: None,
                    compact_threshold_tokens: None,
                    max_output_tokens: None,
                    temperature: None,
                    top_p: None,
                    top_k: None,
                    reasoning_effort: None,
                    capabilities: None,
                };
                apply_local_parameters_to_model_entry(&mut entry, saved_params);
                cfg.llm.connections.push(ConnectionConfig {
                    id: conn_id.clone(),
                    endpoint,
                    protocol: Some("chat_completions".into()),
                    provider: Some("local".into()),
                    api_key: None,
                    api_key_env: None,
                    models: vec![entry],
                });
            }
            cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn_id,
                model: model_name,
            });
            if let Err(error) = save_applied_config(&store, &cfg) {
                let _ = respond_api_json(req, 500, &json!({"error":error}), crypto_tok);
                return;
            }
            sync_web_model_profiles_cache(&store);
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "selectedId": id, "profiles": build_model_profiles_response(&store)}),
                crypto_tok,
            );
        }
        (Method::Post, p) | (Method::Patch, p)
            if p.starts_with("/api/local-models/") && p.ends_with("/configuration") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/configuration"),
            );
            match update_local_model_configuration(&suite, &id, &body) {
                Ok(updated) => {
                    sync_local_model_config_to_applied_config(&store, &id, &updated);
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "model": updated}),
                        crypto_tok,
                    );
                }
                Err((status, payload)) => {
                    let _ = respond_api_json(req, status, &payload, crypto_tok);
                }
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/local-models/") && p.ends_with("/installation") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/installation"),
            );
            let deleted = delete_local_model_installation(
                &store,
                &suite,
                &id,
                &managed_local_models_dir(),
            );
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "deleted": deleted, "id": id}),
                crypto_tok,
            );
        }

        // --- Model Connections, Real Probe, Import & Gateway ---
        (Method::Get, "/api/model-connections") => {
            let inventory = build_model_connections_inventory(&store, &suite);
            reply_ok(req, &inventory, crypto_tok);
        }
        (Method::Post, "/api/model-connections/discover") => {
            let conn_id = body.str_or(&["connection_id", "connectionId"], "");
            let mut cfg = load_active_config(&store);
            let allow_meta_refresh = cfg.network_policy.as_deref() != Some("deny");
            if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                match discover_endpoint_models(conn) {
                    Ok(models) => {
                        for mid in &models {
                            let known = crate::model_catalog::lookup_known_model_metadata(
                                &conn.endpoint,
                                mid,
                                allow_meta_refresh,
                            );
                            let known_ctx = known
                                .as_ref()
                                .and_then(|m| m.context_window)
                                .filter(|&n| n >= 512);
                            let known_out = known
                                .as_ref()
                                .and_then(|m| m.output_limit)
                                .filter(|&n| n > 0);
                            if let Some(existing) = conn.models.iter_mut().find(|m| m.id == *mid) {
                                if existing.context_window.is_none() {
                                    existing.context_window = known_ctx;
                                }
                                if existing.max_output_tokens.is_none() {
                                    existing.max_output_tokens = known_out;
                                }
                            } else {
                                conn.models.push(ModelEntry {
                                    id: mid.clone(),
                                    context_window: known_ctx,
                                    compact_threshold_tokens: None,
                                    max_output_tokens: known_out,
                                    temperature: None,
                                    top_p: None,
                                    top_k: None,
                                    reasoning_effort: None,
                                    capabilities: None,
                                });
                            }
                        }
                        if !models.is_empty() {
                            let _ = save_applied_config(&store, &cfg);
                            sync_web_model_profiles_cache(&store);
                        }
                        let inventory = build_model_connections_inventory(&store, &suite);
                        let _ = respond_api_json(
                            req,
                            200,
                            &json!({
                                "ok": true,
                                "connection_id": conn_id,
                                "models": models,
                                "inventory": inventory
                            }),
                            crypto_tok,
                        );
                    }
                    Err(err) => {
                        let status = if err.contains("empty") || err.contains("invalid") {
                            400
                        } else {
                            502
                        };
                        let _ = respond_api_json(
                            req,
                            status,
                            &json!({
                                "ok": false,
                                "error": "model_discovery_failed",
                                "message": err,
                                "connection_id": conn_id
                            }),
                            crypto_tok,
                        );
                    }
                }
            } else {
                let _ = respond_api_json(
                    req,
                    404,
                    &json!({"error": "connection_not_found", "connection_id": conn_id}),
                    crypto_tok,
                );
            }
        }
        (Method::Post, "/api/model-connections/discover/cancel") => {
            let _ = respond_api_json(req, 200, &json!({"cancelled": true}), crypto_tok);
        }
        (Method::Post, "/api/model-connections") => {
            let cmd_type = body.str_or(&["type"], "");
            if cmd_type == "set_connection_capability_override" {
                let conn_id = body.str_or(&["connection_id", "connectionId"], "");
                let model_id = body.str_or(&["model_id", "modelId"], "");
                let protocol = body.str_or(&["protocol"], "chat_completions");
                let caps = body.get("capabilities").cloned().unwrap_or(Value::Null);
                let kv_key = format!("model_cap_override:{conn_id}:{model_id}");
                if caps.is_null() {
                    let _ = store.set_kv(&kv_key, &Value::Null);
                } else {
                    let _ = store.set_kv(
                        &kv_key,
                        &json!({
                            "model_id": model_id,
                            "protocol": protocol,
                            "user_override": caps,
                            "updated_at_ms": now_ms()
                        }),
                    );
                }
            } else if cmd_type == "configure_connection_models" {
                let conn_id = body.str_or(&["connection_id"], "");
                let enabled_ids: Vec<String> = body.arr_any(&["enabled_model_ids"])
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let selected_id = body.str_any(&["selected_model_id"])
                    .map(ToString::to_string);
                let mut cfg = load_active_config(&store);
                if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                    let normalized_enabled: Vec<String> = enabled_ids
                        .iter()
                        .map(|key| {
                            key.split_once(':')
                                .map(|(_, m)| m)
                                .unwrap_or(key.as_str())
                                .to_string()
                        })
                        .filter(|m| !m.is_empty())
                        .collect();
                    if body.get("enabled_model_ids").is_some() {
                        conn.models.retain(|m| normalized_enabled.contains(&m.id));
                    }
                    for model_id in &normalized_enabled {
                        if !conn.models.iter().any(|m| m.id == *model_id) {
                            conn.models.push(ModelEntry {
                                id: model_id.clone(),
                                context_window: None,
                                compact_threshold_tokens: None,
                                max_output_tokens: None,
                                temperature: None,
                                top_p: None,
                                top_k: None,
                                reasoning_effort: None,
                                capabilities: None,
                            });
                        }
                    }
                    if let Some(sel) = selected_id {
                        let model_id = sel.split_once(':').map(|(_, m)| m).unwrap_or(sel.as_str());
                        if !model_id.is_empty() && conn.models.iter().any(|m| m.id == model_id) {
                            cfg.llm.default_model = Some(DefaultModelSelection {
                                connection: conn_id.to_string(),
                                model: model_id.to_string(),
                            });
                        }
                    } else if cfg.llm.default_model.as_ref().is_some_and(|d| {
                        d.connection == conn_id && !conn.models.iter().any(|m| m.id == d.model)
                    }) {
                        cfg.llm.default_model = None;
                    }
                    let _ = save_applied_config(&store, &cfg);
                }
                let _ = store.set_kv(
                    &format!("model_conn_selections:{conn_id}"),
                    &json!({"enabled": enabled_ids}),
                );
                sync_web_model_profiles_cache(&store);
            } else {
                let conn_id = body.str_any(&["id", "connection_id"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let mut sanitized = body.clone();
                if let Some(obj) = sanitized.as_object_mut() {
                    obj.insert("id".into(), json!(conn_id));
                    obj.remove("api_key");
                    obj.remove("apiKey");
                    obj.insert("updated_at_ms".into(), json!(now_ms()));
                }
                let _ = suite.upsert_record("model_connection", &conn_id, &sanitized);
                if let Some(base_url) = body.str_any(&["base_url", "endpoint"])
                    .filter(|s| !s.trim().is_empty())
                {
                    let mut cfg = load_active_config(&store);
                    let api_key = body.str_any(&["api_key", "apiKey"])
                        .map(ToString::to_string);
                    let protocol = body.str_any(&["protocol"])
                        .map(ToString::to_string);
                    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id)
                    {
                        existing.endpoint = base_url.to_string();
                        if protocol.is_some() {
                            existing.protocol = protocol;
                        }
                        if api_key.is_some() {
                            existing.api_key = api_key;
                        }
                    } else {
                        cfg.llm.connections.push(ConnectionConfig {
                            id: conn_id,
                            endpoint: base_url.to_string(),
                            protocol,
                            provider: None,
                            api_key,
                            api_key_env: None,
                            models: Vec::new(),
                        });
                    }
                    let _ = save_applied_config(&store, &cfg);
                }
                sync_web_model_profiles_cache(&store);
            }
            let inventory = build_model_connections_inventory(&store, &suite);
            reply_ok(req, &inventory, crypto_tok);
        }
        (Method::Post, "/api/model-connections/kimi-login/owners")
        | (Method::Post, "/api/model-connections/opencode-login/owners")
        | (Method::Get, "/api/model-connections/source-login/status")
        | (Method::Post, "/api/model-connections/source-login/start")
        | (Method::Post, "/api/model-connections/source-login/status")
        | (Method::Post, "/api/model-connections/source-login/cancel")
        | (Method::Post, "/api/model-connections/source-accounts/bind")
        | (Method::Post, "/api/model-connections/source-accounts/refresh")
        | (Method::Get, "/api/model-connections/kimi-login/status")
        | (Method::Post, "/api/model-connections/kimi-login/connect")
        | (Method::Post, "/api/model-connections/kimi-login/start")
        | (Method::Post, "/api/model-connections/kimi-login/status")
        | (Method::Post, "/api/model-connections/kimi-login/cancel")
        | (Method::Get, "/api/model-connections/opencode-login/inspect")
        | (Method::Get, "/api/model-connections/opencode-login/callback")
        | (Method::Post, "/api/model-connections/opencode-login/connect")
        | (Method::Post, "/api/model-connections/opencode-login/inspect")
        | (Method::Post, "/api/model-connections/opencode-login/authorize")
        | (Method::Post, "/api/model-connections/opencode-login/callback")
        | (Method::Post, "/api/model-connections/opencode-login/forget") => {
            let (status, payload) =
                handle_source_oauth_route(&store, &suite, oauth_flows, path, query, &body);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, "/api/model-connections/probe") => {
            let probe_res = run_real_model_connection_probe(&store, &body);
            reply_ok(req, &probe_res, crypto_tok);
        }
        (Method::Post, "/api/model-import/plan") => {
            let (status, payload) =
                handle_web_model_import_plan(&store, &suite, &body, is_sensitive_local_path);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, "/api/model-import/commit") => {
            let (status, payload) = handle_web_model_import_commit(
                &store,
                &suite,
                &body,
                sync_web_model_profiles_cache,
            );
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/model-endpoints/") && p.ends_with("/discover") => {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/discover"),
            );
            let cfg = load_active_config(&store);
            if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == ep_id) {
                match discover_endpoint_models(conn) {
                    Ok(models) => {
                        let _ = respond_api_json(req, 200, &json!({"models": models}), crypto_tok);
                    }
                    Err(err) => {
                        let status = if err.contains("empty") || err.contains("invalid") {
                            400
                        } else {
                            502
                        };
                        let _ = respond_api_json(
                            req,
                            status,
                            &json!({
                                "ok": false,
                                "error": "model_discovery_failed",
                                "message": err
                            }),
                            crypto_tok,
                        );
                    }
                }
            } else {
                reply_err(req, 404, "endpoint_not_found", crypto_tok);
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/model-endpoints/") && p.ends_with("/credential") =>
        {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/credential"),
            );
            if let Some(payload) = build_endpoint_credential_response(&store, &ep_id) {
                reply_ok(req, &payload, crypto_tok);
            } else {
                reply_err(req, 404, "endpoint_not_found", crypto_tok);
            }
        }
        (Method::Post, p) | (Method::Put, p)
            if p.starts_with("/api/model-endpoints/") && p.ends_with("/credential") =>
        {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/credential"),
            );
            let action = body.str_or(&["action"], "")
                .trim();
            let api_key = body.str_any(&["apiKey", "api_key", "secret"])
                .map(|s| s.trim().to_string());
            let mut cfg = load_active_config(&store);
            if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) {
                conn.api_key_env = None;
                if action == "clear" {
                    conn.api_key = None;
                } else {
                    conn.api_key = api_key.filter(|s| !s.is_empty());
                }
                if let Some(extras) = cfg.connection_extras.get_mut(&ep_id) {
                    extras.credential_ref = None;
                }
                if let Err(e) = save_applied_config(&store, &cfg) {
                    let _ = respond_api_json(req, 500, &json!({"error": e}), crypto_tok);
                } else {
                    bump_endpoint_credential_revision(&store, &ep_id);
                    let payload = build_endpoint_credential_response(&store, &ep_id)
                        .unwrap_or_else(|| json!({"ok": true, "endpointID": ep_id}));
                    reply_ok(req, &payload, crypto_tok);
                }
            } else {
                reply_err(req, 404, "endpoint_not_found", crypto_tok);
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/model-endpoints/") && p.ends_with("/credential") =>
        {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/credential"),
            );
            let mut cfg = load_active_config(&store);
            if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) {
                conn.api_key = None;
                conn.api_key_env = None;
                if let Some(extras) = cfg.connection_extras.get_mut(&ep_id) {
                    extras.credential_ref = None;
                }
                let _ = save_applied_config(&store, &cfg);
                bump_endpoint_credential_revision(&store, &ep_id);
            }
            let payload = build_endpoint_credential_response(&store, &ep_id).unwrap_or_else(|| {
                json!({
                    "ok": true,
                    "endpointID": ep_id,
                    "endpointId": ep_id,
                    "baseURL": "",
                    "wireProtocol": "chat_completions",
                    "hasCredential": false,
                    "credentialRevision": 1,
                    "expectedRevisions": { &ep_id: 1 },
                    "configured": false,
                    "hasApiKey": false
                })
            });
            reply_ok(req, &payload, crypto_tok);
        }
        (Method::Post, p) | (Method::Patch, p)
            if p.starts_with("/api/model-endpoints/") && p.ends_with("/configuration") =>
        {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/configuration"),
            );
            let new_name = body.str_any(&["name"])
                .map(ToString::to_string);
            let new_enabled = body.bool_any(&["enabled"]);
            let new_url = body.str_any(&["baseURL", "url"])
                .map(ToString::to_string);
            let new_proto = body.str_any(&["wireProtocol", "protocol"])
                .map(ToString::to_string);
            let mut cfg = load_active_config(&store);
            if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) {
                if let Some(ref url) = new_url {
                    conn.endpoint = url.clone();
                }
                if let Some(ref proto) = new_proto {
                    conn.protocol = Some(match proto.as_str() {
                        "anthropic" => "anthropic".into(),
                        "siwc_responses" => "siwc_responses".into(),
                        "responses" | "openai_responses" => "openai_responses".into(),
                        "gemini" | "google_gemini" => "gemini".into(),
                        _ => "openai_chat".into(),
                    });
                }
                if let Some(ref name) = new_name {
                    cfg.connection_extras
                        .entry(ep_id.clone())
                        .or_default()
                        .name = (!name.trim().is_empty()).then(|| name.trim().to_string());
                }
                if new_enabled == Some(false)
                    && cfg
                        .llm
                        .default_model
                        .as_ref()
                        .is_some_and(|d| d.connection == ep_id)
                {
                    cfg.llm.default_model = None;
                }
                let _ = save_applied_config(&store, &cfg);
            }
            if let Ok(Some(Value::Array(mut profiles))) = store.get_kv("web_model_profiles") {
                let mut changed = false;
                for p_val in &mut profiles {
                    if p_val.pointer("/endpoint/id").and_then(|v| v.as_str())
                        == Some(ep_id.as_str())
                    {
                        changed = true;
                        if let Some(ep_obj) =
                            p_val.get_mut("endpoint").and_then(|v| v.as_object_mut())
                        {
                            if let Some(ref n) = new_name {
                                ep_obj.insert("name".into(), json!(n));
                            }
                            if let Some(en) = new_enabled {
                                ep_obj.insert("enabled".into(), json!(en));
                            }
                            if let Some(ref url) = new_url {
                                ep_obj.insert("baseURL".into(), json!(url));
                                ep_obj.insert("url".into(), json!(url));
                            }
                            if let Some(ref proto) = new_proto {
                                ep_obj.insert("wireProtocol".into(), json!(proto));
                                ep_obj.insert("protocol".into(), json!(proto));
                            }
                        }
                        if let Some(p_obj) = p_val.as_object_mut() {
                            if let Some(ref proto) = new_proto {
                                p_obj.insert("protocol".into(), json!(proto));
                            }
                            let rev = p_obj.i64_any(&["revision"]).unwrap_or(1);
                            p_obj.insert("revision".into(), json!(rev + 1));
                        }
                    }
                }
                if changed {
                    let _ = store.set_kv("web_model_profiles", &Value::Array(profiles));
                }
            }
            let _ = respond_api_json(req, 200, &build_model_profiles_response(&store), crypto_tok);
        }
        (Method::Get, "/api/model-gateway/clients") => {
            let clients = store
                .get_kv("model_gateway_clients")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!([]));
            reply_ok(req, &clients, crypto_tok);
        }
        (Method::Post, "/api/model-gateway/clients/plan") => {
            let source = body.str_or(&["source"], "open_code");
            let path_str = body.str_or(&["path"], "")
                .trim();
            let model_id = body.str_or(&["model_id"], "");
            let plan_id = new_id();
            let expires_at_ms = now_ms().saturating_add(300_000);
            let plan = json!({
                "plan_id": plan_id,
                "source": source,
                "path": path_str,
                "model_id": model_id,
                "owned_fields": ["base_url", "api_key", "model"],
                "expires_at_ms": expires_at_ms
            });
            let _ = store.set_kv(&format!("gateway_client_plan:{plan_id}"), &plan);
            reply_ok(req, &plan, crypto_tok);
        }
        (Method::Post, "/api/model-gateway/clients/commit") => {
            let plan_id = body.str_or(&["plan_id"], "");
            let Some(plan) = store
                .get_kv(&format!("gateway_client_plan:{plan_id}"))
                .ok()
                .flatten()
            else {
                reply_err(req, 404, "gateway_client_plan_not_found", crypto_tok);
                return;
            };
            let receipt = json!({
                "receipt_id": new_id(),
                "source": plan.get("source").cloned().unwrap_or_else(|| json!("open_code")),
                "path": plan.get("path").cloned().unwrap_or_else(|| json!("")),
                "model_id": plan.get("model_id").cloned().unwrap_or_else(|| json!("")),
                "owned_fields": plan.get("owned_fields").cloned().unwrap_or_else(|| json!(["base_url", "api_key", "model"]))
            });
            let mut clients: Vec<Value> = store
                .get_kv("model_gateway_clients")
                .ok()
                .flatten()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            clients.push(receipt.clone());
            let _ = store.set_kv("model_gateway_clients", &Value::Array(clients));
            reply_ok(req, &receipt, crypto_tok);
        }
        (Method::Post, "/api/model-gateway/clients/disconnect") => {
            let receipt_id = body.str_or(&["receipt_id"], "");
            let mut clients: Vec<Value> = store
                .get_kv("model_gateway_clients")
                .ok()
                .flatten()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let before = clients.len();
            clients.retain(|c| c.str_any(&["receipt_id"]) != Some(receipt_id));
            let removed = clients.len() < before;
            let _ = store.set_kv("model_gateway_clients", &Value::Array(clients));
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "disconnected": removed, "receipt_id": receipt_id}),
                crypto_tok,
            );
        }
        (Method::Get, "/api/model-gateway/access") => {
            let access = store
                .get_kv("model_gateway_access")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({"revision": 1, "enabled": false}));
            reply_ok(req, &access, crypto_tok);
        }
        (Method::Post, "/api/model-gateway/access") => {
            let revoke = body.bool_any(&["revoke"])
                .unwrap_or(false);
            let prev_rev = store
                .get_kv("model_gateway_access")
                .ok()
                .flatten()
                .and_then(|v| v.i64_any(&["revision"]))
                .unwrap_or(1);
            let next_rev = prev_rev + 1;
            let saved = json!({"revision": next_rev, "enabled": !revoke});
            let _ = store.set_kv("model_gateway_access", &saved);
            if revoke {
                let _ = store.set_kv("gateway_token_hash", &Value::Null);
                reply_ok(req, &saved, crypto_tok);
            } else {
                let token = format!("nola_gw_{}", generate_hex_token_32());
                let token_hash = sha256_hex(token.as_bytes());
                let _ = store.set_kv("gateway_token_hash", &json!(token_hash));
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({"revision": next_rev, "enabled": true, "token": token}),
                    crypto_tok,
                );
            }
        }
        (Method::Get, "/api/model-gateway/attempts") => {
            let records: Vec<Value> = suite
                .list_records::<Value>("gateway_attempt")
                .unwrap_or_default()
                .into_iter()
                .take(MAX_GATEWAY_ATTEMPTS)
                .map(|rec| json!({ "record": rec }))
                .collect();
            let _ = respond_api_json(req, 200, &Value::Array(records), crypto_tok);
        }
        (Method::Get, "/api/agent/skill-settings-review") => {
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "pending": false,
                    "expected_revision": 1,
                    "previous": Value::Null,
                    "current": [],
                    "items": []
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/agent/skill-settings-review") => {
            let _ = respond_api_json(req, 200, &json!({"ok": true, "pending": false}), crypto_tok);
        }

        // --- Agent Settings, Tools, Defaults & Permission Rules ---
        (Method::Get, "/api/agent/settings") => {
            let expected_host = header_value(&req, "x-nola-expected-host-id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    parse_query_str(query, "expected_host_id")
                        .or_else(|| parse_query_str(query, "expectedHostId"))
                        .filter(|s| !s.trim().is_empty())
                });
            if let Some(exp) = expected_host {
                if exp != host_id.as_str() {
                    let _ = respond_api_json(
                        req,
                        403,
                        &json!({
                            "error": "host_identity_mismatch",
                            "source_host_id": host_id
                        }),
                        crypto_tok,
                    );
                    return;
                }
            }
            let _ = respond_api_json(
                req,
                200,
                &build_agent_settings_snapshot(&store, &suite),
                crypto_tok,
            );
        }
        (Method::Post, "/api/agent/settings") => {
            let expected_host = header_value(&req, "x-nola-expected-host-id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    parse_query_str(query, "expected_host_id")
                        .or_else(|| parse_query_str(query, "expectedHostId"))
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    body.str_non_empty(&["expected_host_id", "expectedHostId"])
                        .map(ToString::to_string)
                });
            if let Some(exp) = expected_host {
                if exp != host_id.as_str() {
                    let _ = respond_api_json(
                        req,
                        403,
                        &json!({
                            "error": "host_identity_mismatch",
                            "source_host_id": host_id
                        }),
                        crypto_tok,
                    );
                    return;
                }
            }
            for key in ["permission_profile", "permissionProfile"] {
                if let Some(raw_val) = body.get(key) {
                    let Some(perm) = raw_val.as_str() else {
                        let _ = respond_api_json(
                            req,
                            400,
                            &json!({
                                "error": "invalid_permission_profile",
                                "message": format!("{key} must be a string ('workspace_auto', 'cautious', or 'allow_all')")
                            }),
                            crypto_tok,
                        );
                        return;
                    };
                    if let Err(err) = PermissionProfile::parse_strict(perm) {
                        reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                        return;
                    }
                }
            }
            let base = nola_modules::skills::discover_skills_with_store(
                Some(&store),
                &suite.workspace_root,
                suite.user_home.as_deref(),
            );
            let skills = if let Some(rows) = body.get("skills") {
                let Some(entries) = rows.as_array() else {
                    let _ =
                        respond_api_json(req, 400, &json!({"error":"invalid_skills"}), crypto_tok);
                    return;
                };
                let saved = store
                    .get_kv("agent_settings")
                    .ok()
                    .flatten()
                    .unwrap_or(Value::Null);
                match nola_modules::skills::skill_settings_edits(
                    &base,
                    entries,
                    body["skill_baseline"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    saved["skills"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                ) {
                    Ok(edits) => Some(edits),
                    Err(reason) => {
                        let _ = respond_api_json(req, 400, &json!({"error":reason}), crypto_tok);
                        return;
                    }
                }
            } else {
                None
            };
            if body.get("mcp_servers").is_some_and(|rows| !rows.is_array() || rows.as_array().is_some_and(|items| {
                let mut ids = HashSet::new();
                items.iter().any(|item| !item.is_object() || item["server_id"].as_str().or(item["id"].as_str()).is_some_and(|id| !ids.insert(id)))
            })) {
                reply_err(req, 400, "invalid_mcp_servers", crypto_tok);
                return;
            }
            if let Some(raw_default) = body.get("default_workspace_dir") {
                if let Some(s) = raw_default.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Err((code, message)) = crate::web_api::validate_host_shared_root_candidate(s) {
                        let status = if code == "sensitive_workspace_path" { 403 } else { 400 };
                        let _ = respond_api_json(
                            req,
                            status,
                            &json!({"error": code, "message": message}),
                            crypto_tok,
                        );
                        return;
                    }
                } else if !raw_default.is_null() && !raw_default.is_string() {
                    reply_err_msg(req, 400, "invalid_workspace_path", "default_workspace_dir must be a string or null", crypto_tok);
                    return;
                }
            }
            let validated_shared_roots: Option<Vec<String>> = if let Some(raw_roots) =
                body.val_any(&["shared_root_dirs", "allowed_dirs"])
            {
                let Some(arr) = raw_roots.as_array() else {
                    reply_err_msg(req, 400, "invalid_shared_root_dirs", "shared_root_dirs must be an array of directory paths", crypto_tok);
                    return;
                };
                let mut out = Vec::new();
                for item in arr {
                    let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    match crate::web_api::validate_host_shared_root_candidate(s) {
                        Ok(canon) => {
                            let p = canon.display().to_string();
                            if !out.contains(&p) {
                                out.push(p);
                            }
                        }
                        Err((code, message)) => {
                            let status = if code == "sensitive_workspace_path" { 403 } else { 400 };
                            let _ = respond_api_json(
                                req,
                                status,
                                &json!({"error": code, "message": message}),
                                crypto_tok,
                            );
                            return;
                        }
                    }
                }
                Some(out)
            } else {
                None
            };
            let mut changed_servers = Vec::new();
            let mut removed_servers = Vec::new();
            let saved = store.with_write_tx(|tx| {
                let mut merged = tx.get_kv("agent_settings")?.unwrap_or_else(|| json!({}));
                if let (Some(dst), Some(src)) = (merged.as_object_mut(), body.as_object()) {
                    for (key, value) in src {
                        if !key.ends_with("_baseline")
                            && !matches!(key.as_str(), "mcp_servers" | "skills" | "expected_host_id")
                        {
                            dst.insert(key.clone(), value.clone());
                        }
                    }
                    if let Some(roots) = &validated_shared_roots {
                        dst.insert("shared_root_dirs".into(), json!(roots));
                        dst.insert("allowed_dirs".into(), json!(roots));
                    }
                }
                let current = tx.list_mcp_servers_with_revisions()?;
                if let Some(baseline) = body.get("mcp_baseline") {
                    if !mcp_baseline_matches(baseline, &merged["mcp_servers"], &current) {
                        return Ok(Some("mcp_settings_conflict"));
                    }
                }
                if let Some(edits) = skills {
                    let revision = tx
                        .get_kv("skill_settings_revision")?
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1);
                    if body["skill_baseline"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .any(|row| row["revision"].as_u64().is_some_and(|r| r != revision))
                    }) {
                        return Ok(Some("skill_settings_conflict"));
                    }
                    tx.set_kv(
                        "skill_settings_revision",
                        &json!(revision.saturating_add(1)),
                    )?;
                    merged["skills"] = json!(edits);
                }
                if let Some(entries) = body["mcp_servers"].as_array() {
                    let (rows, changed, removed) = replace_settings_mcp_servers(tx, entries, &merged["mcp_servers"], &current)?;
                    merged["mcp_servers"] = Value::Array(rows);
                    changed_servers = changed;
                    removed_servers = removed;
                }
                if let Some(obj) = merged.as_object_mut() {
                    obj.remove("uploaded_skills");
                }
                if let Some(rows) = body["skills"].as_array() {
                    for row in rows {
                        let name = row["name"].as_str().or(row["id"].as_str()).unwrap_or("");
                        let key = nola_modules::skills::skill_disabled_kv_key(name);
                        tx.set_kv(&key, &json!(!row["enabled"].as_bool().unwrap_or(true)))?;
                    }
                }
                if let Some(disabled) = body["disabled_skills"].as_array() {
                    let names: HashSet<_> = disabled
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .collect();
                    for name in base
                        .iter()
                        .map(|s| s.name.as_str())
                        .chain(
                            merged["skills"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|s| s["name"].as_str()),
                        )
                        .chain(names.iter().map(String::as_str))
                    {
                        tx.set_kv(
                            &nola_modules::skills::skill_disabled_kv_key(name),
                            &json!(names.contains(&name.to_ascii_lowercase())),
                        )?;
                    }
                }
                tx.set_kv("agent_settings", &merged)?;
                Ok(None)
            });
            if let Ok(Some(code)) = saved {
                let _ = respond_api_json(
                    req,
                    409,
                    &json!({"error":code}),
                    crypto_tok,
                );
                return;
            }
            if let Err(e) = saved {
                reply_err_msg(req, 500, "settings_write_failed", e.to_string(), crypto_tok);
                return;
            }
            for id in removed_servers {
                mcp_manager.disconnect(&id);
            }
            for id in changed_servers {
                mcp_manager.evict(&id);
            }
            let _ = respond_api_json(
                req,
                200,
                &build_agent_settings_snapshot(&store, &suite),
                crypto_tok,
            );
        }
        (Method::Get, "/api/agent/permission_rules") => {
            let rules = store
                .get_kv("permission_rules")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!([]));
            let _ = respond_api_json(req, 200, &json!({"rules": rules}), crypto_tok);
        }
        (Method::Post, "/api/agent/permission_rules") => {
            let _ = store.set_kv("permission_rules", &body);
            let _ = respond_api_json(req, 200, &json!({"ok": true}), crypto_tok);
        }
        (Method::Get, "/api/agent/tools") => {
            let mut reg = ToolRegistry::with_builtin_tools();
            suite.register_tools(&mut reg);
            let specs = reg.all_specs();
            let flat: Vec<Value> = specs
                .iter()
                .map(|s| {
                    json!({
                        "name": s.schema.name,
                        "description": s.schema.description,
                        "parameters": s.schema.parameters,
                        "tier": s.tier,
                        "domain": s.domain,
                        "read_only": s.read_only
                    })
                })
                .collect();
            let _ = respond_api_json(
                req,
                200,
                &json!({"count": flat.len(), "tools": flat}),
                crypto_tok,
            );
        }
        (Method::Get, "/api/assistant/memory-default") => {
            let enabled = store
                .get_kv("assistant_memory_default")
                .ok()
                .flatten()
                .and_then(|v| {
                    v.bool_any(&["enabled"])
                        .or_else(|| v.as_bool())
                })
                .unwrap_or(true);
            let _ = respond_api_json(
                req,
                200,
                &json!({"enabled": enabled, "hostAllowed": true}),
                crypto_tok,
            );
        }
        (Method::Put, "/api/assistant/memory-default") => {
            let enabled = body.bool_any(&["enabled"])
                .unwrap_or(true);
            let saved = json!({"enabled": enabled, "hostAllowed": true});
            let _ = store.set_kv("assistant_memory_default", &saved);
            reply_ok(req, &saved, crypto_tok);
        }
        (Method::Get, "/api/assistant/retrieval-default") => {
            let val = store
                .get_kv("assistant_retrieval_default")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({"enabled": true}));
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Put, "/api/assistant/retrieval-default") => {
            let _ = store.set_kv("assistant_retrieval_default", &body);
            reply_ok(req, &body, crypto_tok);
        }

        // --- Business Modules (Skills, Memory, Goals, Rooms, Experts, Automations, DataSources, MCP) ---
        (Method::Get, "/api/skills") | (Method::Get, "/api/automation-skills") => {
            let skills = host_skills(&store, &suite);
            let _ = respond_api_json(req, 200, &json!({"skills": skills}), crypto_tok);
        }
        (Method::Get, "/api/skills/github/search") => {
            let q = parse_query_str(query, "q")
                .or_else(|| parse_query_str(query, "query"))
                .unwrap_or_default();
            let trimmed_q = q.trim();
            if trimmed_q.is_empty() {
                let _ = respond_api_json(req, 400, &json!({"ok": false, "error": "invalid_argument", "message": "query parameter 'q' must not be empty"}), crypto_tok);
                return;
            }
            let limit = parse_query_str(query, "limit").and_then(|s| s.parse::<usize>().ok());
            match crate::daemon::github_skills_search(&store, trimmed_q, limit) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((code, message)) => {
                    let status = match code {
                        "invalid_argument" => 400,
                        "network_denied" => 403,
                        _ => 502,
                    };
                    let _ = respond_api_json(req, status, &json!({"ok": false, "error": code, "message": message}), crypto_tok);
                }
            }
        }
        (Method::Post, "/api/skills/github/install") => {
            let Some(source) = body.str_non_empty(&["source", "repo", "url"]) else {
                let _ = respond_api_json(req, 400, &json!({"ok": false, "error": "invalid_source", "message": "missing 'source' (owner/repo or https://github.com/...)"}), crypto_tok);
                return;
            };
            let skill_path = body.str_any(&["skill_path", "skillPath"]);
            let git_ref = body.str_any(&["ref", "branch"]);
            let name = body.str_any(&["name"]);
            match crate::daemon::github_skills_install(&store, &suite, source, skill_path, git_ref, name) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((code, message)) => {
                    let status = match code {
                        "invalid_source" | "invalid_path" | "invalid_ref" | "invalid_name"
                        | "invalid_manifest_json" | "invalid_manifest_files" | "symlink_rejected" => 400,
                        "network_denied" => 403,
                        "write_error" => 500,
                        _ => 502,
                    };
                    let _ = respond_api_json(req, status, &json!({"ok": false, "error": code, "message": message}), crypto_tok);
                }
            }
        }
        (Method::Get, "/api/memory") => {
            let q = parse_query_str(query, "q").unwrap_or_default();
            let raw_items = store.search_memory(&q, None, 2000).unwrap_or_default();
            let (records, items) = filter_superseded_memories(&store, raw_items);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "type": "memory_records",
                    "limit": 2000,
                    "records": records,
                    "items": items
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/memory") => {
            let ts = now_ms();
            let op = body.str_any(&["operation"]);
            let prev_id = body
                .get("id")
                .or_else(|| body.pointer("/draft/id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if op == Some("promote") {
                let Some(target_id) = prev_id else {
                    reply_err_msg(req, 400, "missing_memory_id", "promote requires 'id'", crypto_tok);
                    return;
                };
                let existing = store
                    .search_memory("", None, 2000)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|m| m.id == target_id);
                let Some(mut item) = existing else {
                    let _ = respond_api_json(
                        req,
                        404,
                        &json!({"error": "memory_not_found", "id": target_id}),
                        crypto_tok,
                    );
                    return;
                };
                let existing_kind = item
                    .namespace
                    .split_once(':')
                    .map(|(_, k)| k.to_string())
                    .filter(|k| !k.is_empty())
                    .unwrap_or_else(|| {
                        if item.namespace.is_empty() {
                            "preference".to_string()
                        } else {
                            item.namespace.clone()
                        }
                    });
                let target_scope = body
                    .get("scope")
                    .or_else(|| body.pointer("/draft/scope"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("global");
                let target_kind = body
                    .get("kind")
                    .or_else(|| body.pointer("/draft/kind"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&existing_kind);
                item.namespace = format!("{target_scope}:{target_kind}");
                item.updated_at_ms = ts;
                match store.upsert_memory(&item) {
                    Ok(()) => {
                        let record = memory_item_to_record_with_store(&store, &item);
                        let _ = respond_api_json(
                            req,
                            200,
                            &json!({
                                "type": "memory_promoted",
                                "ok": true,
                                "record": record,
                                "item": item
                            }),
                            crypto_tok,
                        );
                    }
                    Err(e) => {
                        let _ = respond_api_json(
                            req,
                            500,
                            &json!({"error": e.to_string()}),
                            crypto_tok,
                        );
                    }
                }
                return;
            }
            let src = body.get("draft").unwrap_or(&body);
            let scope = src.str_or(&["scope"], "global");
            let kind = src.str_or(&["kind"], "preference");
            let namespace = src.str_any(&["namespace"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{scope}:{kind}"));
            let tags = src.arr_any(&["tags"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let new_rec_id = if op == Some("revise") {
                new_id()
            } else {
                prev_id.clone().unwrap_or_else(new_id)
            };
            let mut supersedes: Vec<String> = src.arr_any(&["supersedes"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| {
                            x.as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let (Some("revise"), Some(ref pid)) = (op, &prev_id) {
                if !supersedes.iter().any(|s| s == pid) {
                    supersedes.push(pid.clone());
                }
            }
            let confidence = src
                .get("confidence")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
                .unwrap_or(1.0);
            let importance = src
                .get("importance")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
                .unwrap_or(0.5);
            let sensitivity = src.str_non_empty(&["sensitivity"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            let expires_at = src.str_non_empty(&["expires_at"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            let source = src.str_non_empty(&["source"])
                .unwrap_or("user");
            let item = MemoryItem {
                id: new_rec_id.clone(),
                namespace,
                title: src.str_or(&["summary", "title"], "")
                    .trim()
                    .to_string(),
                content: src.str_or(&["content"], "")
                    .trim()
                    .to_string(),
                tags,
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            match store.upsert_memory(&item) {
                Ok(()) => {
                    let meta = json!({
                        "supersedes": supersedes,
                        "confidence": confidence,
                        "importance": importance,
                        "sensitivity": sensitivity,
                        "expires_at": expires_at,
                        "source": source
                    });
                    let _ = store.set_kv(&memory_meta_key(&new_rec_id), &meta);
                    persist_memory_v2_metadata(&store, &new_rec_id, scope, kind, &meta);
                    let record = memory_item_to_record_with_store(&store, &item);
                    if let (Some("revise"), Some(ref pid)) = (op, &prev_id) {
                        let _ = respond_api_json(
                            req,
                            200,
                            &json!({
                                "type": "memory_revised",
                                "previous_id": pid,
                                "record": record,
                                "ok": true,
                                "item": item
                            }),
                            crypto_tok,
                        );
                    } else {
                        let _ = respond_api_json(
                            req,
                            200,
                            &json!({
                                "type": "memory_created",
                                "record": record,
                                "ok": true,
                                "item": item
                            }),
                            crypto_tok,
                        );
                    }
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Delete, p) if p.starts_with("/api/memory/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/memory/"));
            let _ = store.delete_kv(&memory_meta_key(&id));
            let _ = store.delete_module_record(nola_modules::memory::KIND_MEMORY_META, &id);
            match store.delete_memory(&id) {
                Ok(deleted) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"type": "memory_deleted", "ok": true, "deleted": deleted, "id": id}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }

        // --- MCP Server Full CRUD ---
        (Method::Get, "/api/mcp") => {
            let servers = effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default();
            let _ = respond_api_json(req, 200, &json!({"servers": servers}), crypto_tok);
        }
        (Method::Post, "/api/mcp") => {
            let cfg = parse_mcp_server_config(&body, None);
            match store.upsert_mcp_server(&cfg) {
                Ok(()) => {
                    mcp_manager.evict(&cfg.id);
                    sync_agent_settings_mcp_servers(&store);
                    let _ =
                        respond_api_json(req, 200, &json!({"ok": true, "server": cfg}), crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Put, p)
            if p.starts_with("/api/mcp/") && !p.trim_start_matches("/api/mcp/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/mcp/"));
            let cfg = parse_mcp_server_config(&body, Some(&id));
            match store.upsert_mcp_server(&cfg) {
                Ok(()) => {
                    mcp_manager.evict(&cfg.id);
                    sync_agent_settings_mcp_servers(&store);
                    let _ =
                        respond_api_json(req, 200, &json!({"ok": true, "server": cfg}), crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/mcp/") && !p.trim_start_matches("/api/mcp/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/mcp/"));
            mcp_manager.disconnect(&id);
            match store.delete_mcp_server(&id) {
                Ok(deleted) => {
                    sync_agent_settings_mcp_servers(&store);
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "deleted": deleted, "id": id}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }

        (Method::Get, "/api/goals") => {
            let items: Vec<Value> = suite.list_records("goal").unwrap_or_default();
            let _ = respond_api_json(
                req,
                200,
                &json!({"goals": items, "items": items}),
                crypto_tok,
            );
        }
        (Method::Post, "/api/goals") => {
            let mut val = body;
            let id = val.str_any(&["id"])
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            val["id"] = json!(id);
            match suite.upsert_record("goal", &id, &val) {
                Ok(()) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"ok": true, "id": id, "goal": val}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Get, "/api/sops") => {
            let items: Vec<Value> = suite.list_records("sop").unwrap_or_default();
            let _ = respond_api_json(
                req,
                200,
                &json!({"sops": items, "items": items}),
                crypto_tok,
            );
        }
        (Method::Get, "/api/automations") | (Method::Get, "/api/scheduled-actions") => {
            let raw_items: Vec<Value> = suite.list_records("automation").unwrap_or_default();
            let mut seen_ids: HashSet<String> = HashSet::new();
            let actions: Vec<Value> = raw_items
                .iter()
                .map(normalize_automation_record)
                .filter(|rec| {
                    rec.str_any(&["id"])
                        .is_some_and(|id| !id.is_empty() && seen_ids.insert(id.to_string()))
                })
                .collect();
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "actions": actions,
                    "automations": actions,
                    "items": actions,
                    "executionCapabilities": {
                        "manualRun": true,
                        "scheduledDispatch": true,
                        "promptAutomations": true
                    }
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/scheduled-actions") => {
            let norm = normalize_automation_record(&body);
            let id = norm["id"].as_str().unwrap_or("").to_string();
            match suite.upsert_record("automation", &id, &norm) {
                Ok(()) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"success": true, "ok": true, "action": norm}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Patch, p)
            if p.starts_with("/api/scheduled-actions/")
                && !p
                    .trim_start_matches("/api/scheduled-actions/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/scheduled-actions/"));
            let existing_opt = suite
                .list_records::<Value>("automation")
                .unwrap_or_default()
                .into_iter()
                .find(|v| v.str_any(&["id"]) == Some(id.as_str()));
            let Some(mut existing) = existing_opt else {
                let _ = respond_api_json(
                    req,
                    404,
                    &json!({"error": "not_found", "message": format!("scheduled action '{id}' not found")}),
                    crypto_tok,
                );
                return;
            };
            let current_rev = existing.i64_any(&["revision"])
                .unwrap_or(1);
            if let Some(expected_rev) = body.i64_any(&["expectedRevision", "expected_revision"])
            {
                if expected_rev != current_rev {
                    let _ = respond_api_json(
                        req,
                        409,
                        &json!({
                            "error": "revision_conflict",
                            "code": "automation_revision_conflict",
                            "expectedRevision": expected_rev,
                            "actualRevision": current_rev
                        }),
                        crypto_tok,
                    );
                    return;
                }
            }
            let patch_src = body
                .get("definition")
                .filter(|v| v.is_object())
                .unwrap_or(&body);
            let prev_format =
                canonical_automation_format(existing.str_any(&["format"]));
            let next_format = match patch_src.str_any(&["format"]) {
                Some(raw_fmt) => canonical_automation_format(Some(raw_fmt)),
                None => prev_format.clone(),
            };
            let prev_freq = existing.str_or(&["frequency"], "daily")
                .to_string();
            let next_freq = patch_src.str_any(&["frequency"])
                .unwrap_or(&prev_freq)
                .to_string();
            let script_updated = patch_src.get("script").is_some()
                || patch_src.get("cwd").is_some()
                || patch_src.get("scriptCwd").is_some()
                || (next_format == "script" && prev_format != "script");
            if let (Some(dst), Some(src)) = (existing.as_object_mut(), patch_src.as_object()) {
                // Clear incompatible fields when `format` or `frequency` changes!
                if next_format != prev_format {
                    dst.remove("url");
                    dst.remove("path");
                    dst.remove("query");
                    dst.remove("script");
                    dst.remove("cwd");
                    dst.insert("scriptApproved".into(), Value::Null);
                    dst.insert("scriptCwd".into(), Value::Null);
                }
                if next_freq != "weekly" {
                    dst.insert("weekday".into(), Value::Null);
                }
                for (k, v) in src {
                    if !matches!(
                        k.as_str(),
                        "expectedRevision"
                            | "expected_revision"
                            | "revision"
                            | "scriptApproved"
                            | "script_approved"
                    ) {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                dst.insert("format".into(), json!(next_format));
                if next_format == "agent" {
                    dst.insert("url".into(), json!(""));
                    dst.insert("scriptApproved".into(), Value::Null);
                    dst.insert("scriptCwd".into(), Value::Null);
                    dst.remove("script");
                    dst.remove("cwd");
                } else if next_format == "script" {
                    dst.insert("url".into(), json!(""));
                    if script_updated {
                        dst.insert("scriptApproved".into(), json!(false));
                    }
                } else {
                    dst.insert("scriptApproved".into(), Value::Null);
                    dst.insert("scriptCwd".into(), Value::Null);
                    dst.remove("script");
                    dst.remove("cwd");
                }
                if next_freq != "weekly" {
                    dst.insert("weekday".into(), Value::Null);
                }
                dst.insert("id".into(), json!(id));
                dst.insert("revision".into(), json!(current_rev + 1));
                dst.insert("updatedAt".into(), json!(Utc::now().to_rfc3339()));
            }
            let norm = normalize_automation_record(&existing);
            let (status, payload) = save_automation_revision(&store, &id, current_rev, &norm);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Delete, p)
            if p.starts_with("/api/scheduled-actions/")
                && !p
                    .trim_start_matches("/api/scheduled-actions/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/scheduled-actions/"));
            let expected = body.val_any(&["expectedRevision", "expected_revision"]);
            let outcome = store.with_write_tx(|tx| {
                let Some(row) = tx.get_module_record::<Value>("automation", &id)? else {
                    return Ok((404, json!({"error":"not_found"})));
                };
                if expected.is_some_and(|value| value.as_i64() != Some(row["revision"].as_i64().unwrap_or(1))) {
                    return Ok((409, json!({"error":"automation_revision_conflict","code":"automation_revision_conflict"})));
                }
                tx.delete_module_record("automation", &id)?;
                tx.delete_module_record(nola_modules::scheduler::KIND_AUTOMATION_STATS, &id)?;
                Ok((200, json!({"success":true,"ok":true,"deleted":true,"id":id})))
            });
            let (status, result) = outcome.unwrap_or_else(|e| (500, json!({"error":e.to_string()})));
            let _ = respond_api_json(req, status, &result, crypto_tok);
        }
        (Method::Post, p)
            if p.starts_with("/api/scheduled-actions/") && p.ends_with("/approve-script") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/scheduled-actions/")
                    .trim_end_matches("/approve-script"),
            );
            let confirmed = body.bool_any(&["confirmSafety", "confirm_safety"])
                == Some(true);
            if !confirmed {
                reply_err_msg(req, 400, "confirm_safety_required", "confirmSafety must be true", crypto_tok);
                return;
            }
            let Some(mut existing) = suite
                .list_records::<Value>("automation")
                .unwrap_or_default()
                .into_iter()
                .find(|v| v.str_any(&["id"]) == Some(id.as_str()))
            else {
                let _ =
                    respond_api_json(req, 404, &json!({"error": "action_not_found"}), crypto_tok);
                return;
            };
            let current_rev = existing.i64_any(&["revision"])
                .unwrap_or(1);
            if let Some(expected_rev) = body.i64_any(&["expectedRevision", "expected_revision"])
            {
                if expected_rev != current_rev {
                    let _ = respond_api_json(
                        req,
                        409,
                        &json!({
                            "error": "revision_conflict",
                            "code": "automation_revision_conflict",
                            "expectedRevision": expected_rev,
                            "actualRevision": current_rev
                        }),
                        crypto_tok,
                    );
                    return;
                }
            }
            if let Some(dst) = existing.as_object_mut() {
                dst.insert("scriptApproved".into(), json!(true));
                dst.insert("revision".into(), json!(current_rev + 1));
                dst.insert("updatedAt".into(), json!(Utc::now().to_rfc3339()));
            }
            let norm = normalize_automation_record(&existing);
            let (status, payload) = save_automation_revision(&store, &id, current_rev, &norm);
            let _ = respond_api_json(req, status, &payload, crypto_tok);
        }
        (Method::Post, p)
            if p.starts_with("/api/scheduled-actions/") && p.ends_with("/run-now") =>
        {
            let action_id = percent_decode_path(
                p.trim_start_matches("/api/scheduled-actions/")
                    .trim_end_matches("/run-now"),
            );
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            let Some(mut action) = suite
                .list_records::<Value>("automation")
                .unwrap_or_default()
                .into_iter()
                .find(|v| v.str_any(&["id"]) == Some(action_id.as_str()))
            else {
                let _ = respond_api_json(
                    req,
                    404,
                    &json!({"error": "action_not_found"}),
                    crypto_tok_owned.as_deref(),
                );
                return;
            };
            let rev = action.i64_any(&["revision"])
                .unwrap_or(1)
                .max(1);
            if let Some(expected_rev) = body.i64_any(&["expectedRevision", "expected_revision"])
            {
                if expected_rev != rev {
                    let _ = respond_api_json(
                        req,
                        409,
                        &json!({
                            "error": "revision_conflict",
                            "code": "automation_revision_conflict",
                            "expectedRevision": expected_rev,
                            "actualRevision": rev
                        }),
                        crypto_tok_owned.as_deref(),
                    );
                    return;
                }
            }
            let format = action.str_or(&["format"], "agent")
                .to_string();
            if format == "script"
                && action.bool_any(&["scriptApproved"]) != Some(true)
            {
                let _ = respond_api_json(
                    req,
                    403,
                    &json!({"error": "script_not_approved", "message": "script automation must be approved before execution"}),
                    crypto_tok_owned.as_deref(),
                );
                return;
            }
            let name = action.str_any(&["name"])
                .unwrap_or(&action_id)
                .to_string();
            let exec_spec = action.pointer("/executionSpec/spec");
            let ws_root_path = exec_spec
                .and_then(|s| s.pointer("/execution_scope/root"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let spec_perm = exec_spec
                .and_then(|s| s.get("permission_profile"))
                .and_then(|v| v.as_str())
                .and_then(|s| PermissionProfile::parse_strict(s).ok())
                .unwrap_or(PermissionProfile::WorkspaceAuto);
            let prompt = exec_spec
                .and_then(|s| s.get("prompt"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    action.str_any(&["userPrompt", "prompt"])
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or("Run scheduled automation check")
                .to_string();
            let schedule = nola_modules::scheduler::parse_automation_value(&action, &ws_root_path)
                .map(|r| r.schedule)
                .unwrap_or_else(|| "0 9 * * *".into());
            let run_id = new_id();
            let occ_id = body.str_non_empty(&["occurrenceKey", "occurrence_key"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("occ-{run_id}"));
            let conv_id = format!("auto-{run_id}");
            let now_ts = now_ms();
            let now_dt = Utc::now();
            let now_iso = now_dt.to_rfc3339();
            // Upsert conversation Session BEFORE running so `/chat?conversation=auto-...` never 404s!
            let _ = store.upsert_session(&Session {
                id: conv_id.clone(),
                title: format!("Automation: {name}"),
                workspace_root: ws_root_path.display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: now_ts,
                updated_at_ms: now_ts,
            });
            let _ = store.append_event(
                &conv_id,
                "chat_user",
                json!({"content": &prompt, "attachments": []}),
                50_000,
            );

            let exec_result: Result<(String, &'static str), String> = if format == "script" {
                let parsed_script = action.str_any(&["userPrompt"])
                    .and_then(|s| serde_json::from_str::<Value>(s).ok());
                let script_body = parsed_script
                    .as_ref()
                    .and_then(|v| v.str_any(&["script"]))
                    .or_else(|| action.str_any(&["script"]))
                    .unwrap_or("")
                    .to_string();
                if script_body.trim().is_empty() {
                    Err("script automation has empty script body".into())
                } else {
                    let script_cwd = parsed_script
                        .as_ref()
                        .and_then(|v| v.str_any(&["cwd"]))
                        .or_else(|| action.str_any(&["scriptCwd"]))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .filter(|p| p.is_dir())
                        .unwrap_or_else(|| ws_root_path.clone());
                    run_automation_bash_script(&script_body, &script_cwd)
                        .map(|out| (out, "action_completed"))
                }
            } else {
                let cfg = load_active_config(&store);
                resolve_model_route(&cfg).and_then(|route| {
                    let caller: Arc<dyn ModelCaller> =
                        Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
                    let trusted = spec_perm == PermissionProfile::AllowAll;
                    let policy = EffectivePolicy::load(
                        &ws_root_path,
                        suite.user_home.as_deref(),
                        trusted,
                        Some(spec_perm),
                        true,
                    );
                    let hooks =
                        HookRunner::load(&ws_root_path, suite.user_home.as_deref(), trusted);
                    let mut reg = ToolRegistry::with_builtin_tools();
                    suite.register_tools(&mut reg);
                    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller);
                    let mut ctx = ToolContext::new(&ws_root_path);
                    ctx.permission_profile = policy.profile;
                    let run_cfg = AgentRunConfig {
                        session_id: Some(conv_id.clone()),
                        resume: false,
                        route,
                        frozen_system_blocks: build_frozen_system_blocks(&ws_root_path, &cfg),
                        host_capabilities: HostCapabilities {
                            interactive_user_input: false,
                            network_allowed: true,
                        },
                        policy,
                        hooks,
                        approval: None,
                        max_steps: 12,
                        force_tool_set: ForceToolSet::Auto,
                        stream: false,
                        json_schema: None,
                        cancel: Arc::new(AtomicBool::new(false)),
                        auto_recall_memory: true,
                        inbox: None,
                    };
                    let res = engine
                        .run(&ctx, &prompt, run_cfg, |_| {})
                        .map_err(|e| e.to_string())?;
                    Ok((res.final_text, "answered"))
                })
            };

            match exec_result {
                Ok((summary, terminal_kind)) => {
                    let _ = store.append_event(
                            &conv_id,
                            "chat_assistant",
                            json!({"content": &summary, "reasoning": "", "toolCalls": [], "uiSurfaces": []}),
                            50_000,
                        );
                    let _ = nola_modules::scheduler::record_automation_run_stats(
                        &store, &action_id, &schedule, now_dt, true, None,
                    );
                    let result_id = new_id();
                    let rec = json!({
                        "resultId": result_id,
                        "sourceId": action_id,
                        "sourceName": name,
                        "sourceUrl": action.str_or(&["url"], ""),
                        "sourceFormat": format,
                        "conversationId": conv_id,
                        "runId": run_id,
                        "status": terminal_kind,
                        "scheduledAt": now_iso,
                        "createdAt": now_iso,
                        "fetchedAt": now_iso,
                        "previewText": summary.chars().take(240).collect::<String>(),
                        "llmSummaryText": summary,
                        "ackCount": 0,
                        "expired": false,
                        "events": []
                    });
                    let _ = suite.upsert_record("automation_result", &result_id, &rec);
                    // Write `latestResult` back onto the automation record!
                    action["latestResult"] = json!({
                        "resultId": result_id,
                        "status": terminal_kind,
                        "createdAt": now_iso
                    });
                    let norm_action = normalize_automation_record(&action);
                    let _ = suite.upsert_record("automation", &action_id, &norm_action);
                    let binding = json!({
                        "occurrence_id": occ_id,
                        "definition_revision": rev,
                        "conversation_id": conv_id,
                        "run_id": run_id
                    });
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({
                            "success": true,
                            "ok": true,
                            "occurrenceId": occ_id,
                            "execution": { "binding": binding },
                            "receipt": {
                                "binding": binding,
                                "terminal": {
                                    "result": {
                                        "value": { "kind": terminal_kind }
                                    }
                                }
                            },
                            "result": rec
                        }),
                        crypto_tok_owned.as_deref(),
                    );
                }
                Err(e) => {
                    let _ = store.append_event(
                            &conv_id,
                            "chat_assistant",
                            json!({"content": format!("Automation failed: {e}"), "reasoning": "", "toolCalls": [], "uiSurfaces": []}),
                            50_000,
                        );
                    let _ = nola_modules::scheduler::record_automation_run_stats(
                        &store,
                        &action_id,
                        &schedule,
                        now_dt,
                        false,
                        Some(&e),
                    );
                    let result_id = new_id();
                    action["latestResult"] = json!({
                        "resultId": result_id,
                        "status": "failed",
                        "createdAt": now_iso
                    });
                    let norm_action = normalize_automation_record(&action);
                    let _ = suite.upsert_record("automation", &action_id, &norm_action);
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"error": e}),
                        crypto_tok_owned.as_deref(),
                    );
                }
            }
        }

        // --- Data Sources (Real Usage + Real Connection Probing) ---
        (Method::Get, "/api/data-sources/usage") => {
            let sources: Vec<Value> = suite.list_records("data_source").unwrap_or_default();
            let title_by_id: BTreeMap<String, String> = sources
                .iter()
                .filter_map(|s| {
                    let sid = s.str_any(&["id"])?.to_string();
                    let title = s.str_any(&["title", "name"])
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or(&sid)
                        .to_string();
                    Some((sid, title))
                })
                .collect();
            let usage: Vec<Value> = list_data_source_usage(&store)
                .into_iter()
                .map(|r| {
                    let rec_id = r.str_or(&["id"], "")
                        .to_string();
                    let source_id = r.str_or(&["source_id", "sourceId"], "")
                        .to_string();
                    let summary = r.str_or(&["summary", "purpose"], "")
                        .to_string();
                    let conv_id = r.str_or(&["conversation_id", "conversationId"], "")
                        .to_string();
                    let used_at = r.i64_any(&["used_at_ms"])
                        .map(ms_to_rfc3339)
                        .or_else(|| {
                            r.str_any(&["usedAt"])
                                .map(ToString::to_string)
                        })
                        .unwrap_or_else(|| Utc::now().to_rfc3339());
                    let title = title_by_id
                        .get(&source_id)
                        .cloned()
                        .unwrap_or_else(|| source_id.clone());
                    json!({
                        "id": rec_id,
                        "sourceId": source_id,
                        "sourceTitle": title,
                        "consumer": "agent",
                        "purpose": summary,
                        "conversationId": conv_id,
                        "usedAt": used_at,
                        "disclosedToCloud": Value::Null
                    })
                })
                .collect();
            let _ = respond_api_json(req, 200, &json!({"usageRecords": usage}), crypto_tok);
        }
        (Method::Get, "/api/data-sources") => {
            let raw_items: Vec<Value> = suite.list_records("data_source").unwrap_or_default();
            let mut seen_ids: HashSet<String> = HashSet::new();
            let items: Vec<Value> = raw_items
                .iter()
                .map(normalize_data_source_record)
                .filter(|s| {
                    s.str_any(&["id"])
                        .is_some_and(|id| !id.is_empty() && seen_ids.insert(id.to_string()))
                })
                .collect();
            let wrapped: Vec<Value> = items.iter().map(|s| json!({"source": s})).collect();
            let _ = respond_api_json(
                req,
                200,
                &json!({"sources": wrapped, "data_sources": items, "items": items}),
                crypto_tok,
            );
        }
        (Method::Post, "/api/data-sources") => {
            let mut ds_body = normalize_data_source_record(&body);
            if is_sensitive_data_source_record(&suite, &ds_body) {
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({
                        "ok": false,
                        "error": "sensitive_local_path_forbidden",
                        "message": "access to sensitive local path is forbidden"
                    }),
                    crypto_tok,
                );
                return;
            }
            let id = ds_body["id"].as_str().unwrap_or("").to_string();
            let (ok, probe) = probe_and_attach_data_source_validation(&suite, &id, &mut ds_body);
            let ds_body = normalize_data_source_record(&ds_body);
            match suite.upsert_record("data_source", &id, &ds_body) {
                Ok(()) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"source": ds_body, "tested": true, "ok": ok, "probe": probe}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Patch, p)
            if p.starts_with("/api/data-sources/")
                && !p.trim_start_matches("/api/data-sources/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/data-sources/"));
            let mut ds_body = suite
                .list_records::<Value>("data_source")
                .unwrap_or_default()
                .into_iter()
                .find(|v| v.str_any(&["id"]) == Some(id.as_str()))
                .unwrap_or_else(|| json!({"id": id}));
            if let (Some(dst), Some(src)) = (ds_body.as_object_mut(), body.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            ds_body["id"] = json!(id);
            let mut ds_body = normalize_data_source_record(&ds_body);
            if is_sensitive_data_source_record(&suite, &ds_body) {
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({
                        "ok": false,
                        "error": "sensitive_local_path_forbidden",
                        "message": "access to sensitive local path is forbidden"
                    }),
                    crypto_tok,
                );
                return;
            }
            let (ok, probe) = probe_and_attach_data_source_validation(&suite, &id, &mut ds_body);
            let ds_body = normalize_data_source_record(&ds_body);
            match suite.upsert_record("data_source", &id, &ds_body) {
                Ok(()) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"source": ds_body, "tested": true, "ok": ok, "probe": probe}),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/data-sources/")
                && !p.trim_start_matches("/api/data-sources/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/data-sources/"));
            let deleted = suite.delete_record("data_source", &id).unwrap_or(false);
            let _ = store.delete_source_chunks(&id);
            let _ = respond_api_json(req, 200, &json!({"deleted": deleted, "id": id}), crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/index") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/data-sources/")
                    .trim_end_matches("/index"),
            );
            match index_data_source(&store, &id) {
                Ok(chunks) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({
                            "ok": true,
                            "sourceId": id,
                            "indexedChunks": chunks
                        }),
                        crypto_tok,
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"ok": false, "sourceId": id, "error": e}),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/test") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/data-sources/")
                    .trim_end_matches("/test"),
            );
            let raw_existing = suite
                    .list_records::<Value>("data_source")
                    .unwrap_or_default()
                    .into_iter()
                    .find(|v| v.str_any(&["id"]) == Some(id.as_str()))
                    .unwrap_or_else(|| {
                        json!({"id": id, "name": id, "kind": "localFile", "location": "", "accessPolicy": "conversationOptIn"})
                    });
            let mut existing = normalize_data_source_record(&raw_existing);
            existing["id"] = json!(id);
            let (ok, probe) = probe_and_attach_data_source_validation(&suite, &id, &mut existing);
            let existing = normalize_data_source_record(&existing);
            let _ = suite.upsert_record("data_source", &id, &existing);
            let _ = respond_api_json(
                req,
                200,
                &json!({"source": existing, "tested": true, "ok": ok, "probe": probe}),
                crypto_tok,
            );
        }

        // --- Messaging Channels & Worker (Full Schema + Fail-Closed Inbound Webhook) ---
        (Method::Get, "/api/messaging-channels") => {
            let items: Vec<Value> = suite
                .list_records::<Value>("messaging_channel")
                .unwrap_or_default()
                .into_iter()
                .map(|c| normalize_messaging_channel(&store, &c))
                .collect();
            let _ = respond_api_json(
                req,
                200,
                &json!({"channels": items, "items": items}),
                crypto_tok,
            );
        }
        (Method::Put, "/api/messaging-channels") => {
            if let Some(arr) = body.arr_any(&["channels"]) {
                for ch in arr {
                    let norm = persist_channel_secret_and_normalize(&store, ch);
                    let id = norm["connection_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id);
                    let _ = suite.upsert_record("messaging_channel", &id, &norm);
                }
                let items: Vec<Value> = suite
                    .list_records::<Value>("messaging_channel")
                    .unwrap_or_default()
                    .into_iter()
                    .map(|c| normalize_messaging_channel(&store, &c))
                    .collect();
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({"channels": items, "ok": true}),
                    crypto_tok,
                );
            } else {
                // Single channel draft object (matching `MessagingSettings.svelte` `channelReceipt`)
                let norm = persist_channel_secret_and_normalize(&store, &body);
                let id = norm["connection_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                if let Err(e) = suite.upsert_record("messaging_channel", &id, &norm) {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                } else {
                    reply_ok(req, &norm, crypto_tok);
                }
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/messaging-channels/")
                && !p
                    .trim_start_matches("/api/messaging-channels/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/messaging-channels/"));
            if let Ok(vault) = Vault::open(resolve_vault_path_for_store(&store)) {
                let _ = vault.delete_secret(&format!("msg_webhook_secret:{id}"));
            }
            let deleted = suite
                .delete_record("messaging_channel", &id)
                .unwrap_or(false);
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "deleted": deleted, "id": id}),
                crypto_tok,
            );
        }
        (Method::Post, p) if p.starts_with("/api/messaging-channels/") && p.ends_with("/test") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/messaging-channels/")
                    .trim_end_matches("/test"),
            );
            let Some(ch) = suite
                .get_record::<Value>("messaging_channel", &id)
                .ok()
                .flatten()
            else {
                let _ = respond_api_json(
                    req,
                    404,
                    &json!({"ok": false, "error": "channel_not_found", "id": id}),
                    crypto_tok,
                );
                return;
            };
            let norm = normalize_messaging_channel(&store, &ch);
            let has_secret = norm.bool_any(&["has_webhook_secret"])
                .unwrap_or(false)
                || !resolve_channel_webhook_secret(&store, &ch)
                    .trim()
                    .is_empty();
            let has_ref = [
                "credential_ref",
                "webhook_secret_ref",
                "verify_token_ref",
                "account_id",
            ]
            .iter()
            .any(|k| {
                norm.get(*k)
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty())
            });
            let has_provider_cfg = norm
                .get("provider_config")
                .and_then(|v| v.as_object())
                .is_some_and(|m| {
                    m.values()
                        .any(|val| val.as_str().is_some_and(|s| !s.trim().is_empty()))
                });
            if has_secret || has_ref || has_provider_cfg {
                let _ = respond_api_json(
                    req,
                    200,
                    &json!({
                        "ok": true,
                        "status": "verified",
                        "channelId": id,
                        "testedAt": Utc::now().to_rfc3339()
                    }),
                    crypto_tok,
                );
            } else {
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({
                        "ok": false,
                        "status": "invalid",
                        "error": "missing_channel_configuration",
                        "message": "Configure a webhook secret, credential, token, or endpoint URL before testing this messaging channel."
                    }),
                    crypto_tok,
                );
            }
        }
        (Method::Post, p)
            if (p.starts_with("/api/messaging-channels/") && p.ends_with("/inbound"))
                || p.starts_with("/api/messaging/webhooks/")
                || p.starts_with("/v1/channels/webhook/")
                || p.starts_with("/api/v1/channels/webhook/") =>
        {
            let (id, kind_override) = if p.starts_with("/api/messaging-channels/") {
                (
                    percent_decode_path(
                        p.trim_start_matches("/api/messaging-channels/")
                            .trim_end_matches("/inbound"),
                    ),
                    None,
                )
            } else if p.starts_with("/api/messaging/webhooks/") {
                (
                    percent_decode_path(
                        p.trim_start_matches("/api/messaging/webhooks/")
                            .trim_end_matches('/'),
                    ),
                    None,
                )
            } else {
                let rest = p
                    .trim_start_matches("/api")
                    .trim_start_matches("/v1/channels/webhook/");
                match rest.split_once('/') {
                    Some((k, cid)) => (
                        percent_decode_path(cid.trim_end_matches('/')),
                        Some(percent_decode_path(k)),
                    ),
                    None => (String::new(), None),
                }
            };
            if id.is_empty() {
                let _ = respond_json(req, 404, &json!({"error": "channel_not_found"}));
                return;
            }
            let channel = suite
                .get_record::<Value>("messaging_channel", &id)
                .ok()
                .flatten();
            let Some(ch) = channel else {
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
            let provided = header_value(&req, "x-nola-webhook-token")
                .or_else(|| header_value(&req, "x-webhook-secret"))
                .or_else(|| extract_bearer_token(&req))
                .unwrap_or("");
            if !verify_inbound_webhook_token(&expected_secret, provided) {
                let _ = respond_json(req, 401, &json!({"error": "invalid_webhook_token"}));
                return;
            }
            let kind = ch.str_or(&["kind"], "webhook");
            match parse_inbound_webhook_payload(kind, &body) {
                Ok(parsed) => {
                    let mut updated = normalize_messaging_channel(&store, &ch);
                    updated["last_received_at"] = json!(Utc::now().to_rfc3339());
                    let _ = suite.upsert_record("messaging_channel", &id, &updated);
                    let _ = store.append_event(
                        &format!("channel:{id}"),
                        "inbound_webhook",
                        parsed.clone(),
                        10_000,
                    );
                    // Spawn background AgentEngine turn so inbound messages trigger real replies.
                    let cfg = load_active_config(&store);
                    let turn_scheduled = if let Ok(route) = resolve_model_route(&cfg) {
                        let store_bg = store.clone();
                        let ws_bg = suite.workspace_root.clone();
                        let id_bg = id.clone();
                        let body_bg = body.clone();
                        let secret_bg =
                            (!expected_secret.trim().is_empty()).then(|| expected_secret.clone());
                        let _ = std::thread::Builder::new()
                            .name(format!("nola-webhook-{}", id_bg.chars().take(8).collect::<String>()))
                            .spawn(move || {
                                let _ = handle_inbound_webhook_turn_with_secret(
                                    &store_bg,
                                    route,
                                    &ws_bg,
                                    &id_bg,
                                    &body_bg,
                                    secret_bg.as_deref(),
                                );
                            });
                        true
                    } else {
                        false
                    };
                    let _ = respond_json(
                        req,
                        200,
                        &json!({"ok": true, "event": parsed, "turnScheduled": turn_scheduled}),
                    );
                }
                Err(e) => {
                    let _ = respond_json(req, 400, &json!({"error": e}));
                }
            }
        }
        (Method::Get, "/api/messaging-channel-worker") => {
            let mut val = load_messaging_worker_snapshot(&store);
            let running = messaging_worker
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some();
            if let Some(obj) = val.as_object_mut() {
                obj.insert("running".into(), json!(running));
            }
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Put, "/api/messaging-channel-worker") => {
            let mut current = load_messaging_worker_snapshot(&store);
            let has_token = if body.bool_any(&["clear_access_token"])
                .unwrap_or(false)
            {
                if let Ok(vault) = Vault::open(resolve_vault_path_for_store(&store)) {
                    let _ = vault.delete_secret("messaging_worker_access_token");
                }
                false
            } else if let Some(tok) = body.str_non_empty(&["access_token"])
            {
                if let Ok(vault) = Vault::open(resolve_vault_path_for_store(&store)) {
                    let _ = vault.set_secret("messaging_worker_access_token", tok);
                }
                true
            } else {
                current.bool_any(&["has_access_token"])
                    .unwrap_or(false)
            };
            if let Some(dst) = current.as_object_mut() {
                if let Some(v) = body.bool_any(&["enabled"]) {
                    dst.insert("enabled".into(), json!(v));
                }
                if let Some(v) = body.str_any(&["backend_url"]) {
                    dst.insert("backend_url".into(), json!(v));
                }
                if let Some(v) = body.str_any(&["execution_backend"]) {
                    dst.insert("execution_backend".into(), json!(v));
                }
                if let Some(v) = body.i64_any(&["turn_timeout_seconds"]) {
                    dst.insert("turn_timeout_seconds".into(), json!(v.clamp(30, 14400)));
                }
                if let Some(v) = body.i64_any(&["poll_seconds", "poll_interval_secs"])
                {
                    let clamped = v.clamp(1, 300);
                    dst.insert("poll_seconds".into(), json!(clamped));
                    dst.insert("poll_interval_secs".into(), json!(clamped));
                }
                if body.get("project_root").is_some() {
                    let pr = body.str_non_empty(&["project_root"])
                        .map(|s| json!(s))
                        .unwrap_or(Value::Null);
                    dst.insert("project_root".into(), pr);
                }
                dst.insert("has_access_token".into(), json!(has_token));
                dst.remove("access_token");
            }
            let _ = store.set_kv("messaging_channel_worker", &current);
            let worker_root = current.str_any(&["project_root"])
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let running = reconcile_messaging_worker(messaging_worker, &store, &worker_root);
            if let Some(dst) = current.as_object_mut() {
                dst.insert("running".into(), json!(running));
            }
            reply_ok(req, &current, crypto_tok);
        }

        // --- Agent Rooms & Expert Prompt Templates ---
        (Method::Get, "/api/agent-rooms") => {
            let rooms: Vec<Value> = suite.list_records("agent_room").unwrap_or_default();
            let experts: Vec<Value> = suite.list_records("expert_peer").unwrap_or_default();
            let role_templates = built_in_role_templates();
            let source_store_epoch = ensure_source_store_epoch(&store);
            let _ = respond_api_json(
                req,
                200,
                &json!({
                    "host_id": host_id,
                    "source_store_epoch": source_store_epoch,
                    "rooms": rooms,
                    "experts": experts,
                    "roleTemplates": role_templates
                }),
                crypto_tok,
            );
        }
        (Method::Post, "/api/agent-rooms") => {
            let cmd = body
                .get("command")
                .filter(|v| v.is_object())
                .unwrap_or(&body);
            let action = cmd.str_or(&["type", "action", "operation"], "");
            let has_explicit_command =
                body.get("command").is_some_and(|v| v.is_object()) || !action.trim().is_empty();
            let dispatch_res = if has_explicit_command {
                crate::daemon::dispatch_agent_room_command(&store, &suite, &body)
            } else {
                Ok(json!({}))
            };
            match dispatch_res {
                Err((code, err)) => {
                    let status = if code == "not_found" { 404 } else { 400 };
                    let _ = respond_api_json(
                        req,
                        status,
                        &json!({"ok": false, "code": code, "error": err}),
                        crypto_tok,
                    );
                }
                Ok(result) => {
                    let rooms: Vec<Value> = suite.list_records("agent_room").unwrap_or_default();
                    let experts: Vec<Value> = suite.list_records("expert_peer").unwrap_or_default();
                    let role_templates = built_in_role_templates();
                    let source_store_epoch = ensure_source_store_epoch(&store);
                    let mutated_item = result
                        .get("room")
                        .or_else(|| result.get("expert"))
                        .or_else(|| result.get("submission"))
                        .cloned();
                    let req_client_id = body
                        .get("client_id")
                        .or_else(|| cmd.get("client_id"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({
                            "ok": true,
                            "host_id": host_id,
                            "client_id": req_client_id,
                            "source_store_epoch": source_store_epoch,
                            "source_matches": true,
                            "result": result,
                            "rooms": rooms,
                            "experts": experts,
                            "roleTemplates": role_templates,
                            "item": mutated_item,
                            "requestType": cmd.val_any(&["type", "action", "operation"])
                                .cloned()
                                .unwrap_or(Value::Null)
                        }),
                        crypto_tok,
                    );
                }
            }
        }
        (Method::Get, "/api/expert-prompt-templates") => {
            // SECURITY: Return ONLY {id, name} — NEVER expose `system_prompt` bodies!
            let mut seen: HashSet<String> = HashSet::new();
            let mut templates: Vec<Value> = Vec::new();
            for tpl in built_in_role_templates() {
                if let (Some(id), Some(name)) = (
                    tpl.str_any(&["id"]),
                    tpl.str_any(&["name"]),
                ) {
                    if seen.insert(id.to_string()) {
                        templates.push(json!({"id": id, "name": name}));
                    }
                }
            }
            for item in suite
                .list_records::<Value>("expert_peer")
                .unwrap_or_default()
            {
                if let (Some(id), Some(name)) = (
                    item.str_any(&["id"]),
                    item.str_any(&["name"]),
                ) {
                    if seen.insert(id.to_string()) {
                        templates.push(json!({"id": id, "name": name}));
                    }
                }
            }
            let _ = respond_api_json(
                req,
                200,
                &json!({"revision": 1, "templates": templates}),
                crypto_tok,
            );
        }
        (Method::Delete, p)
            if p.starts_with("/api/agent-rooms/experts/")
                && !p
                    .trim_start_matches("/api/agent-rooms/experts/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/agent-rooms/experts/"));
            let deleted = crate::daemon::rooms::delete_expert_and_prune_rooms(&store, &suite, &id)
                .unwrap_or(false);
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "deleted": deleted, "id": id}),
                crypto_tok,
            );
        }
        (Method::Delete, p)
            if p.starts_with("/api/agent-rooms/")
                && !p.trim_start_matches("/api/agent-rooms/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/agent-rooms/"));
            let deleted = suite.delete_record("agent_room", &id).unwrap_or(false);
            let _ = respond_api_json(
                req,
                200,
                &json!({"ok": true, "deleted": deleted, "id": id}),
                crypto_tok,
            );
        }
        (Method::Post, p) if p.starts_with("/api/agent-rooms/") && p.ends_with("/messages") => {
            let room_id = percent_decode_path(
                p.trim_start_matches("/api/agent-rooms/")
                    .trim_end_matches("/messages"),
            );
            let msg = body.str_or(&["content"], "")
                .to_string();
            let target_recipient = body.str_non_empty(&["to", "recipient", "target_recipient"])
                .map(ToString::to_string);
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            let cfg = load_active_config(&store);
            match resolve_model_route(&cfg).and_then(|route| {
                let caller: Arc<dyn ModelCaller> =
                    Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    true,
                );
                RoomRuntime::send_message_to(
                    &suite,
                    caller,
                    route,
                    policy,
                    &room_id,
                    &msg,
                    target_recipient.as_deref(),
                )
            }) {
                Ok(replies) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"replies": replies}),
                        crypto_tok_owned.as_deref(),
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"error": e}),
                        crypto_tok_owned.as_deref(),
                    );
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/goals/") && p.ends_with("/run") => {
            let goal_id =
                percent_decode_path(p.trim_start_matches("/api/goals/").trim_end_matches("/run"));
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            let cfg = load_active_config(&store);
            match resolve_model_route(&cfg).and_then(|route| {
                let caller: Arc<dyn ModelCaller> =
                    Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    true,
                );
                GoalWorker::execute_goal(
                    &suite,
                    caller,
                    route,
                    policy,
                    &goal_id,
                    32,
                    Arc::new(AtomicBool::new(false)),
                )
            }) {
                Ok(goal) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"goal": goal}),
                        crypto_tok_owned.as_deref(),
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"error": e}),
                        crypto_tok_owned.as_deref(),
                    );
                }
            }
        }
        (Method::Post, "/api/automations/tick") => {
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            let cfg = load_active_config(&store);
            match resolve_model_route(&cfg).and_then(|route| {
                let caller: Arc<dyn ModelCaller> =
                    Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    true,
                );
                Ok(AutomationScheduler::run_due(
                    &suite,
                    caller,
                    route,
                    policy,
                    Utc::now(),
                ))
            }) {
                Ok(results) => {
                    let _ = respond_api_json(
                        req,
                        200,
                        &json!({"triggered": results.len()}),
                        crypto_tok_owned.as_deref(),
                    );
                }
                Err(e) => {
                    let _ = respond_api_json(
                        req,
                        400,
                        &json!({"error": e}),
                        crypto_tok_owned.as_deref(),
                    );
                }
            }
        }

        // --- Chrome Native Browser Extension Bridge ---
        (Method::Get, "/api/native-browser/status") => {
            let mut st = native_browser.status();
            if let Some(obj) = st.as_object_mut() {
                obj.entry("hosts").or_insert_with(|| json!([]));
            }
            reply_ok(req, &st, crypto_tok);
        }
        (Method::Post, "/api/native-browser/command") => {
            let id = native_browser.enqueue(body);
            let _ = respond_api_json(req, 200, &json!({"command_id": id}), crypto_tok);
        }
        (Method::Post, "/api/native-browser/host/poll") => {
            if let Some(next) = native_browser.poll_next() {
                let _ = respond_json(req, 200, &json!({"type": "command", "command": next}));
            } else {
                let _ = respond_json(req, 200, &json!({"type": "idle", "retry_ms": 500}));
            }
        }
        (Method::Post, "/api/native-browser/host/result") => {
            if let Some(id) = body.str_any(&["command_id"]) {
                native_browser.submit_result(id.to_string(), body);
            }
            let _ = respond_json(req, 200, &json!({"ok": true}));
        }

        // --- Generic Unified Module CRUD (/api/modules/<kind>) with SEC-7 Allowlist ---
        (Method::Get, p) if p.starts_with("/api/modules/") => {
            let kind = p.trim_start_matches("/api/modules/");
            if !is_allowed_module_kind(kind) {
                let _ = respond_api_json(
                    req,
                    403,
                    &json!({"error": "module_kind_forbidden", "kind": kind}),
                    crypto_tok,
                );
                return;
            }
            let items: Vec<Value> = suite.list_records(kind).unwrap_or_default();
            let _ = respond_api_json(req, 200, &json!({"kind": kind, "items": items}), crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/modules/") => {
            let kind = p.trim_start_matches("/api/modules/").to_string();
            if !is_allowed_module_kind(&kind) {
                let _ = respond_api_json(
                    req,
                    403,
                    &json!({"error": "module_kind_forbidden", "kind": kind}),
                    crypto_tok,
                );
                return;
            }
            let id = body.str_any(&["id"])
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            match suite.upsert_record(&kind, &id, &body) {
                Ok(()) => {
                    let _ = respond_api_json(req, 200, &json!({"ok": true, "id": id}), crypto_tok);
                }
                Err(e) => {
                    let _ =
                        respond_api_json(req, 500, &json!({"error": e.to_string()}), crypto_tok);
                }
            }
        }
        (Method::Delete, p) if p.starts_with("/api/modules/") => {
            let rest = p.trim_start_matches("/api/modules/");
            if let Some((kind, id)) = rest.split_once('/') {
                if !is_allowed_module_kind(kind) {
                    let _ = respond_api_json(
                        req,
                        403,
                        &json!({"error": "module_kind_forbidden", "kind": kind}),
                        crypto_tok,
                    );
                    return;
                }
                let id = percent_decode_path(id);
                let deleted = suite.delete_record(kind, &id).unwrap_or(false);
                let _ = respond_api_json(req, 200, &json!({"deleted": deleted}), crypto_tok);
            } else {
                let _ =
                    respond_api_json(req, 400, &json!({"error": "missing module id"}), crypto_tok);
            }
        }

        // --- Unknown API endpoints never fall through to static assets ---
        (_, p) if p.starts_with("/api/") => {
            reply_err(req, 404, "not_found", crypto_tok);
        }
        // --- SPA Convenience Redirect: `/automations` -> `/scheduled-actions` ---
        (Method::Get, "/automations") | (Method::Get, "/ui/automations") => {
            let loc = Header::from_bytes(&b"Location"[..], &b"/scheduled-actions"[..]).unwrap();
            let resp = Response::empty(StatusCode(302)).with_header(loc);
            let _ = req.respond(resp);
        }
        // --- Static frontend assets (/ui/*, /static/*, and SPA fallback) ---
        (Method::Get, p) => {
            serve_static_asset(req, ui_dir, static_dir, p);
        }
        _ => {
            let _ = respond_json(req, 404, &json!({"error": "not_found"}));
        }
    }
}
