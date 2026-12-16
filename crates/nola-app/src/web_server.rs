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
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::{
    compact_session_now, is_plan_mode, load_session_plan, load_session_todos, AgentEngine,
    AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
    SubagentManager,
};
use nola_llm::LlmClient;
use nola_mcp::McpManager;
use nola_modules::a2ui::{
    commit_ui_submission, list_conversation_surfaces, preview_ui_surface, read_ui_surface_changes,
    read_ui_surface_revision, UiDraftPreviewInput, UiInteraction, UiSurfaceIdentity,
    UiSurfaceRevisionRef,
};
use nola_modules::automations_messaging::handle_inbound_webhook_turn_with_secret;
use nola_modules::{
    cancel_managed_engine_setup, check_for_update,
    current_engine_setup_status, effective_mcp_servers,
    install_plugin_package, list_data_source_usage, list_harness_plugins, list_plugin_pages,
    parse_inbound_webhook_payload, patch_plugin_page_sidebar, plugin_storage_delete,
    plugin_storage_get, plugin_storage_set, probe_engine_status, probe_hardware,
    read_plugin_page_asset, read_plugin_page_document, reconcile_enabled_plugins, remove_managed_engine_runtime,
    run_engine_setup_with_opt_in_and_variant, search_hub_models, spawn_background_goal_worker,
    start_managed_engine_setup_async, test_plugin, verify_inbound_webhook_token,
    AutomationScheduler, GoalWorker, LocalModelProcessManager, ModelDownloadManager, ModulesSuite,
    RoomRuntime,
};
use nola_store::{EventPage, Store, Vault};
use nola_tools::{
    BrowserManager, NativeBrowserBridge, PtyManager, ShellExecutionPipeline, ToolContext,
};
use nola_types::{
    new_id, now_ms, sha256_hex, HostCapabilities, PermissionProfile,
    PluginRecord, Session,
};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::config::{
    build_frozen_system_blocks, default_home_dir, load_active_config,
    resolve_model_route, resolve_vault_path_for_store, save_applied_config,
    DefaultModelSelection,
};
use crate::web_api::{
    build_agent_settings_snapshot, build_dashboard_snapshot, build_model_profiles_response,
    build_workspace_review,
    conversation_configuration_json,
    ensure_host_id, ensure_source_store_epoch,
    ms_to_rfc3339, normalize_data_source_record,
    host_skills, reconstruct_v2_messages,
    session_meta_key,
    session_to_conversation_json, session_usage_json,
    sync_web_model_profiles_cache,
};

mod activity;
pub(crate) use activity::build_conversation_task_projection_items;
mod attachments;
mod auth;
mod chat_sse;
pub(super) use crate::model_control::chatgpt_plan;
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
use model_inventory::*;
use network_guard::*;
use oauth::*;
use paired::*;
use static_assets::*;
use tailcat::*;

const MAX_CONCURRENT_SSE_REQUESTS: usize = 32;
const MAX_CONCURRENT_API_REQUESTS: usize = 64;
const MAX_CONCURRENT_CONTROL_REQUESTS: usize = 32;
const AGENT_SETTINGS_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AgentSettingsCacheKey {
    db_path: String,
    workspace_path: String,
}

static AGENT_SETTINGS_CACHE_GEN: AtomicU64 = AtomicU64::new(0);

fn agent_settings_cache() -> &'static Mutex<HashMap<AgentSettingsCacheKey, (Instant, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<AgentSettingsCacheKey, (Instant, Value)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn agent_settings_cache_key(
    store: &Store,
    workspace_root: &std::path::Path,
) -> Option<AgentSettingsCacheKey> {
    let db_path = store
        .database_path()
        .ok()
        .flatten()
        .map(|p| p.display().to_string())?;
    Some(AgentSettingsCacheKey {
        db_path,
        workspace_path: workspace_root.display().to_string(),
    })
}

fn cached_agent_settings_snapshot(
    store: &Store,
    suite: &ModulesSuite,
    force_refresh: bool,
) -> Value {
    let key = agent_settings_cache_key(store, &suite.workspace_root);
    if !force_refresh {
        if let Some(ref k) = key {
            if let Ok(guard) = agent_settings_cache().lock() {
                if let Some((ts, cached)) = guard.get(k) {
                    if ts.elapsed() < AGENT_SETTINGS_CACHE_TTL {
                        return cached.clone();
                    }
                }
            }
        }
    }
    let gen_before = AGENT_SETTINGS_CACHE_GEN.load(Ordering::SeqCst);
    let snapshot = build_agent_settings_snapshot(store, suite);
    if let Some(k) = key {
        if AGENT_SETTINGS_CACHE_GEN.load(Ordering::SeqCst) == gen_before {
            if let Ok(mut guard) = agent_settings_cache().lock() {
                guard.insert(k, (Instant::now(), snapshot.clone()));
            }
        }
    }
    snapshot
}

fn invalidate_agent_settings_cache(store: &Store, workspace_root: &std::path::Path) {
    AGENT_SETTINGS_CACHE_GEN.fetch_add(1, Ordering::SeqCst);
    if let Some(k) = agent_settings_cache_key(store, workspace_root) {
        if let Ok(mut guard) = agent_settings_cache().lock() {
            guard.remove(&k);
        }
    }
}

fn should_invalidate_agent_settings_cache(method: &Method, path: &str) -> bool {
    if matches!(method, Method::Get | Method::Head | Method::Options) {
        return false;
    }
    path == "/api/agent/settings"
        || path.starts_with("/api/agent/settings/")
        || path == "/api/agent/skill-settings-review"
        || path == "/api/skills"
        || path.starts_with("/api/skills/")
        || path == "/api/mcp"
        || path.starts_with("/api/mcp/")
        || path == "/api/plugins"
        || path.starts_with("/api/plugins/")
        || path == "/api/harness-plugins"
        || path.starts_with("/api/harness-plugins/")
        || path == "/api/harness/plugins"
        || path.starts_with("/api/harness/plugins/")
        || path == "/api/models"
        || path.starts_with("/api/models/")
        || path == "/api/model-profiles"
        || path.starts_with("/api/model-profiles/")
        || path == "/api/messaging-channels"
        || path.starts_with("/api/messaging-channels/")
        || path == "/api/messaging-channel-worker"
        || path == "/api/native-browser"
        || path.starts_with("/api/native-browser/")
}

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
    conversation_runtime: Arc<nola_engine::ConversationRuntime>,
    native_browser: Arc<NativeBrowserBridge>,
    browser_manager: Arc<BrowserManager>,
    import_plans: crate::model_import::ImportPlans,
    tool_plans: ToolPlans,
    mcp_manager: Arc<McpManager>,
    pty_manager: Arc<PtyManager>,
    shell_pipeline: Arc<ShellExecutionPipeline>,
    subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>>,
    tailcat: TailcatConfig,
    tailcat_leases: Arc<TailcatLeaseManager>,
    messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    oauth_flows: Arc<Mutex<BTreeMap<String, OAuthFlowState>>>,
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
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()));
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
        } else {
            (dist_ui, suite.workspace_root.join("apps/web/app/static"))
        }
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
    let conversation_runtime = crate::shared_conversation_runtime();
    let native_browser = Arc::new(NativeBrowserBridge::default());
    let browser_manager = Arc::new(BrowserManager::with_native_bridge(Arc::clone(
        &native_browser,
    )));
    let tailcat_leases = Arc::new(TailcatLeaseManager::default());
    let messaging_worker: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
    let oauth_flows: Arc<Mutex<BTreeMap<String, OAuthFlowState>>> =
        Arc::new(Mutex::new(BTreeMap::new()));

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
        conversation_runtime,
        native_browser,
        browser_manager,
        import_plans: Default::default(),
        tool_plans: ToolPlans::default(),
        mcp_manager,
        pty_manager,
        shell_pipeline,
        subagent_manager,
        tailcat,
        tailcat_leases: Arc::clone(&tailcat_leases),
        messaging_worker: Arc::clone(&messaging_worker),
        oauth_flows,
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
    if let Some(stop) = scheduler_stop {
        stop.store(true, Ordering::Relaxed);
    }
    goal_worker_stop.store(true, Ordering::Relaxed);
    if let Ok(mut guard) = messaging_worker.lock() {
        if let Some(stop) = guard.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
    let mut cancel_convs: std::collections::BTreeSet<String> = state
        .conversation_runtime
        .active_conversation_ids()
        .into_iter()
        .collect();
    for pending in state.conversation_runtime.interactions().all_pending() {
        cancel_convs.insert(pending.conversation_id().to_string());
    }
    for conv_id in cancel_convs {
        state.conversation_runtime.request_cancel(&conv_id);
        state
            .conversation_runtime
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
    let oauth_flows = &state.oauth_flows;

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

    struct AgentSettingsCacheInvalidator<'a> {
        store: &'a Store,
        workspace_root: &'a std::path::Path,
        active: bool,
    }
    impl Drop for AgentSettingsCacheInvalidator<'_> {
        fn drop(&mut self) {
            if self.active {
                invalidate_agent_settings_cache(self.store, self.workspace_root);
            }
        }
    }
    let _agent_settings_invalidator = AgentSettingsCacheInvalidator {
        store: &store,
        workspace_root: &suite.workspace_root,
        active: should_invalidate_agent_settings_cache(&method, path),
    };

    let reply = |request, status, payload: &Value| {
        let _ = respond_api_json(request, status, payload, crypto_tok);
    };
    let core_command = |request, command: &'static str, args: Value| {
        match crate::daemon::dispatch_command(&store, &suite, command, &args) {
            Ok(result) => reply(request, 200, &result),
            Err((code, message)) => {
                let status = match code {
                    "not_found" => 404,
                    "invalid_params" | "invalid_argument" | "invalid_cron" => 400,
                    "revision_conflict" => 409,
                    "orchestration_error" => match command {
                        "orchestration_merge" => 409,
                        "orchestration_discard" => 400,
                        _ => 404,
                    },
                    _ => 500,
                };
                reply(request, status, &json!({"ok": false, "error": message}));
            }
        }
    };
    let save_source = |request, operation| {
        let (status, payload) = save_data_source(&suite, &body, operation)
            .unwrap_or_else(|error| (500, json!({"error": error})));
        reply(request, status, &payload);
    };

    match (method.clone(), path) {
        // --- Health, Session, Auth & Software Update ---
        (Method::Get, "/api/health") => {
            reply(req, 200, &json!({
                "ok": true,
                "version": "2.0.0",
                "service": "nola-v2",
                "mode": "web",
                "host": {
                    "id": host_id,
                    "permissionProtocolVersion": 1
                }
            }));
        }
        (Method::Get, "/api/lan/hosts") => {
            let discovered = crate::lan_discovery::discover_lan_hosts(350);
            let hosts = crate::lan_discovery::merge_discovered_hosts(
                discovered,
                state.self_lan_host.clone(),
            );
            reply(req, 200, &json!({
                "ok": true,
                "hosts": hosts
            }));
        }
        (Method::Get, "/api/me") => {
            let authed = local_trust || req_authenticated;
            reply(req, 200, &json!({
                "authenticated": authed,
                "hostId": host_id,
                "version": "2.0.0",
                "workspaceRoot": suite.workspace_root.display().to_string()
            }));
        }
        (Method::Get, "/api/web/session") => {
            let session_auth = is_valid_session_cookie(&req, sessions);
            let bearer_auth = !session_auth && req_authenticated;
            let authed = session_auth || local_trust || bearer_auth;
            let desktop_platform = std::env::var("NOLA_DESKTOP_PLATFORM")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            reply(req, 200, &json!({
                "authenticated": authed,
                "sessionAuthenticated": session_auth,
                "bearerAuthenticated": bearer_auth,
                "localTrust": local_trust,
                "tailcatAvailable": tailcat.is_available(),
                "transportIngress": if tailcat.ingress { "tailcat" } else { "direct" },
                "desktopPlatform": desktop_platform,
                "hostId": host_id,
                "version": "2.0.0"
            }));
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
                    reply(req, err.status, &payload);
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
                reply(req, 401, &json!({
                    "authenticated": false,
                    "sessionAuthenticated": false,
                    "error": "invalid_token"
                }));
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
                            reply(req, 200, report);
                        }
                        Err(error) => { reply(req, 500, &json!({"error":error.to_string()})); }
                    }
                }
                Err(error) => { reply(req, 500, &json!({"error":error})); }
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
                        Err(error) => { reply(req, 500, &json!({"error":error.to_string()})); }
                    }
                }
                Err(error) => {
                    let _ = store.delete_kv("latest_update_snapshot");
                    reply(req, 502, &json!({"error":error}));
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
                Err(error) => { reply(req, 502, &json!({"error":error})); return; }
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
                        reply(req, 500, &json!({"ok": false, "error": "downloaded package path missing"}));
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
                            reply(req, 500, &json!({"ok": false, "error": format!("failed opening downloaded package: {e}")}));
                        }
                    }
                }
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": e}));
                }
            }
        }

        // --- iOS / macOS REST Parity: Tool Plan, Web Handoff, Attachments Parse ---
        (Method::Post, "/api/agent/tool-plan/prepare" | "/api/agent/tool-plan/read") => {
            if has_expected_host_id(&body) && body["expected_host_id"] != host_id.as_str() {
                reply(req, 409, &json!({"error": "transport_host_identity_mismatch"}));
                return;
            }
            let plan = state.tool_plans.resolve(&suite, host_id, &body, path.ends_with("/read"));
            let payload = wrap_paired_result(&store, host_id, &body, plan);
            reply_ok(req, &payload, crypto_tok);
        }
        (Method::Post, "/api/web-handoff") => {
            let raw_target = body.str_or(&["target"], "/settings");
            let (code, safe_path) = mint_web_handoff(handoffs, raw_target, Instant::now());
            let handoff_path = format!("/auth/mobile-handoff/{code}");
            reply(req, 200, &json!({
                "ok": true,
                "path": handoff_path,
                "code": code,
                "target": safe_path,
                "expiresIn": HANDOFF_TTL_SECS,
                "hostId": host_id
            }));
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
                    let parsed = parse_attachment_payload(filename, mime_type, &bytes, body["operation"].as_str());
                    reply_ok(req, &parsed, crypto_tok);
                }
                Err(e) => {
                    reply_err_msg(req, 400, "invalid_base64", e, crypto_tok);
                }
            }
        }

        // --- Dashboard, Home, Today, Activity, Results ---
        (Method::Get, "/api/home") => {
            reply(req, 200, &build_dashboard_snapshot(&suite));
        }
        (Method::Get, "/api/workspace/today") => {
            let offset = parse_query_i64(query, "offset").unwrap_or(0).max(0) as usize;
            let sessions_list = store.list_root_sessions(50).unwrap_or_default();
            let active_ids: HashSet<String> = conversation_runtime
                .active_conversation_ids()
                .into_iter()
                .collect();
            let waiting = pending_interactions.waiting_conversation_ids();
            let to_fact = |s: &Session| {
                let needs_resp = waiting.contains(&s.id);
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
            let needs_attention = !waiting.is_empty();
            reply(req, 200, &json!({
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
            }));
        }
        (Method::Post, "/api/activity") => core_command(req, "list_activity", body),
        (Method::Post, "/api/activity/detail") => core_command(req, "load_activity_detail", body),
        (Method::Get, "/api/results") => {
            let results: Vec<Value> = suite.list_records("automation_result").unwrap_or_default();
            reply(req, 200, &json!({"results": results}));
        }
        (Method::Get, p)
            if p.starts_with("/api/results/")
                && !p.trim_start_matches("/api/results/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/results/"));
            if let Ok(Some(rec)) = suite.get_record::<Value>("automation_result", &id) {
                reply_ok(req, &rec, crypto_tok);
            } else {
                reply(req, 404, &json!({"error": "result_not_found"}));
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
            reply(req, status, &payload);
        }
        (Method::Post, "/api/workspace/worktrees") => {
            let (status, payload) = handle_workspace_worktrees(&suite.workspace_root, true, &body);
            reply(req, status, &payload);
        }
        (Method::Get, "/api/workspace/diff") => {
            let review = build_workspace_review(host_id, "workspace", &suite.workspace_root);
            reply_ok(req, &review, crypto_tok);
        }
        (Method::Get, "/api/workspace/checkpoints") => {
            let checkpoints: Vec<Value> = suite
                .list_records("workspace_checkpoint")
                .unwrap_or_default();
            reply(req, 200, &json!({"checkpoints": checkpoints}));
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
                    reply(req, 200, &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}));
                }
                Ok(o) => {
                    reply(req, 400, &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"ok": false, "error": e.to_string()}));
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
                    reply(req, 200, &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}));
                }
                Ok(o) => {
                    reply(req, 400, &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"ok": false, "error": e.to_string()}));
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
                        reply(req, 400, &json!({"ok": false, "error": "missing_plugin_source"}));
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
                                reply(req, 400, &json!({"ok": false, "error": e}));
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
                        reply(req, status, &json!({"error":"plugin_scope_mismatch"}));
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
                        Err(error) => { reply(req, 500, &json!({"error":error.to_string()})); return; }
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
        (Method::Get, "/api/plugins/pages") => {
            if let Some(req_id) = parse_query_str(query, "id") {
                match read_plugin_page_document(&store, &suite.workspace_root, &req_id) {
                    Ok(doc) => reply_ok(req, &doc, crypto_tok),
                    Err(err) => {
                        let status = if err.starts_with("plugin_page_not_found") { 404 } else { 400 };
                        reply(req, status, &json!({"error": "plugin_page_not_found", "message": err, "id": req_id}));
                    }
                }
            } else {
                let pages = list_plugin_pages(&store, &suite.workspace_root);
                reply_ok(req, &json!({"ok": true, "pages": pages}), crypto_tok);
            }
        }
        (Method::Get, p)
            if p.starts_with("/api/plugins/") && p.contains("/pages/") && p.contains("/asset/") =>
        {
            let rest = p.trim_start_matches("/api/plugins/");
            let parsed = rest.split_once("/pages/").and_then(|(raw_pid, after_pages)| {
                after_pages
                    .split_once("/asset/")
                    .map(|(raw_slug, raw_entry)| (raw_pid, raw_slug, raw_entry))
            });
            let Some((raw_pid, raw_slug, raw_entry)) = parsed else {
                reply(req, 400, &json!({"ok": false, "error": "invalid_plugin_asset_route"}));
                return;
            };
            let plugin_id = percent_decode_path(raw_pid);
            let page_slug = percent_decode_path(raw_slug);
            let mut decoded_segments: Vec<String> = Vec::new();
            let mut invalid_segment = false;
            for seg in raw_entry.split('/') {
                if seg.is_empty() {
                    continue;
                }
                let dec = percent_decode_path(seg);
                if dec.is_empty()
                    || dec == "."
                    || dec == ".."
                    || dec.contains('/')
                    || dec.contains('\\')
                    || dec.contains('\0')
                {
                    invalid_segment = true;
                    break;
                }
                decoded_segments.push(dec);
            }
            if invalid_segment || decoded_segments.is_empty() {
                reply(req, 400, &json!({"ok": false, "error": "invalid_plugin_asset_path"}));
                return;
            }
            let entry_rel = decoded_segments.join("/");
            match read_plugin_page_asset(
                &store,
                &suite.workspace_root,
                &plugin_id,
                &page_slug,
                &entry_rel,
            ) {
                Ok((bytes, content_type)) => {
                    let mut resp = Response::from_data(bytes).with_status_code(StatusCode(200));
                    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes())
                    {
                        resp = resp.with_header(h);
                    }
                    if let Ok(h) = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..])
                    {
                        resp = resp.with_header(h);
                    }
                    let _ = req.respond(resp);
                }
                Err((status, err)) => {
                    reply(req, status, &json!({"ok": false, "error": err}));
                }
            }
        }
        (Method::Patch, p) if p.starts_with("/api/plugins/pages/") && p.ends_with("/sidebar") => {
            let raw_id = p
                .trim_start_matches("/api/plugins/pages/")
                .trim_end_matches("/sidebar")
                .trim_matches('/');
            let page_id = percent_decode_path(raw_id);
            let pinned = body.get("pinned").and_then(Value::as_bool);
            let order = body.get("order").and_then(Value::as_i64);
            match patch_plugin_page_sidebar(&store, &page_id, pinned, order) {
                Ok(res) => reply_ok(req, &res, crypto_tok),
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": e}));
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/plugins/") && p.ends_with("/test") => {
            let raw_id = p
                .trim_start_matches("/api/plugins/")
                .trim_end_matches("/test")
                .trim_matches('/');
            let plugin_id = percent_decode_path(raw_id);
            let report = test_plugin(&store, &suite.workspace_root, &plugin_id);
            reply_ok(req, &report, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/plugins/") && p.ends_with("/rpc") => {
            let raw_id = p
                .trim_start_matches("/api/plugins/")
                .trim_end_matches("/rpc")
                .trim_matches('/');
            let plugin_id = percent_decode_path(raw_id);
            let method = body
                .str_any(&["method", "action"])
                .unwrap_or("")
                .trim();
            let params = body.get("params").unwrap_or(&body);
            match method {
                "storage.get" => {
                    let key = params
                        .str_any(&["key"])
                        .or_else(|| body.str_any(&["key"]))
                        .unwrap_or("");
                    match plugin_storage_get(&store, &plugin_id, key) {
                        Ok(val) => reply_ok(
                            req,
                            &json!({"ok": true, "plugin_id": plugin_id, "key": key, "value": val}),
                            crypto_tok,
                        ),
                        Err(e) => {
                            reply(req, 400, &json!({"ok": false, "error": e}));
                        }
                    }
                }
                "storage.set" => {
                    let key = params
                        .str_any(&["key"])
                        .or_else(|| body.str_any(&["key"]))
                        .unwrap_or("");
                    let value = params
                        .get("value")
                        .or_else(|| body.get("value"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    match plugin_storage_set(&store, &plugin_id, key, value) {
                        Ok(saved) => reply_ok(
                            req,
                            &json!({"ok": true, "plugin_id": plugin_id, "key": key, "value": saved}),
                            crypto_tok,
                        ),
                        Err(e) => {
                            reply(req, 400, &json!({"ok": false, "error": e}));
                        }
                    }
                }
                "storage.delete" => {
                    let key = params
                        .str_any(&["key"])
                        .or_else(|| body.str_any(&["key"]))
                        .unwrap_or("");
                    match plugin_storage_delete(&store, &plugin_id, key) {
                        Ok(deleted) => reply_ok(
                            req,
                            &json!({"ok": true, "plugin_id": plugin_id, "key": key, "deleted": deleted}),
                            crypto_tok,
                        ),
                        Err(e) => {
                            reply(req, 400, &json!({"ok": false, "error": e}));
                        }
                    }
                }
                "context.get" => {
                    let workspace_name = suite
                        .workspace_root
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace");
                    let theme = store
                        .get_kv("appearance")
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_str().map(ToString::to_string))
                        .unwrap_or_else(|| "system".to_string());
                    let locale = store
                        .get_kv("locale")
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_str().map(ToString::to_string))
                        .unwrap_or_else(|| "en".to_string());
                    reply_ok(
                        req,
                        &json!({
                            "ok": true,
                            "context": {
                                "plugin_id": plugin_id,
                                "workspace_name": workspace_name,
                                "theme": theme,
                                "locale": locale
                            }
                        }),
                        crypto_tok,
                    );
                }
                _ => {
                    reply(req, 400, &json!({"ok": false, "error": "unsupported_plugin_rpc_method", "method": method}));
                }
            }
        }

        // --- Conversations & Live Streaming Chat (v2 Native) ---
        (Method::Get, "/api/chat/conversations") | (Method::Get, "/api/sessions") => {
            let directory = if path == "/api/sessions" { store.list_sessions(200) } else { store.list_root_directory(200) };
            match directory {
                Ok(list) => {
                    let project = if parse_query_str(query, "header_only").as_deref() == Some("true") {
                        crate::web_api::session_header_json
                    } else {
                        session_to_conversation_json
                    };
                    let conversations: Vec<Value> = list
                        .iter()
                        .map(|s| project(&store, s))
                        .collect();
                    reply(req, 200, &json!({"conversations": conversations, "sessions": list}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e.to_string()}));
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
                        reply(req, 400, &json!({"error": code, "message": msg}));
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
                        reply(req, 500, &json!({"error": e.to_string()}));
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
                        reply(req, status, &json!({"error": code, "message": message}));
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
                title: body.str_or(&["title"], "").trim().to_owned(),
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
                    reply(req, 500, &json!({"error": e.to_string()}));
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
            if parse_query_str(query, "preview_only").as_deref() == Some("true") {
                reply_ok(req, &crate::web_api::conversation_preview(&store, &id), crypto_tok);
                return;
            }
            if parse_query_str(query, "window_only").as_deref() == Some("true") {
                let page = crate::web_api::conversation_message_window(
                    &store, &id, parse_query_i64(query, "before_ordinal"),
                    parse_query_i64(query, "from_ordinal"), parse_query_i64(query, "limit"),
                );
                reply_ok(req, &page, crypto_tok);
                return;
            }
            let (messages, events) = reconstruct_v2_messages(&store, &id);
            let latest_seq = events
                .last()
                .and_then(|e| e.i64_any(&["seq"]))
                .unwrap_or(0);
            let usage = session_usage_json(&store, &id);
            reply(req, 200, &json!({
                "conversationId": id,
                "messages": messages,
                "events": events,
                "usage": usage,
                "hasMore": false,
                "projectionRevision": 1,
                "eventSequence": latest_seq
            }));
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
                    Ok(state) => { reply(req, 200, &wrap_paired_envelope(&store, host_id, state)); }
                    Err(e) => { reply(req, 500, &json!({"error":e.to_string()})); }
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
                    reply(req, 500, &json!({"error": e.to_string()}));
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
                    reply(req, 404, &json!({"error": "not_found", "message": format!("conversation '{id}' not found")}));
                    return;
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e.to_string()}));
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
                reply(req, 200, &json!({
                    "filename": format!("nola-{safe_id}.json"),
                    "mimeType": "application/json; charset=utf-8",
                    "content": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                }));
            } else {
                let mut md = format!("# {title}\n\n");
                for m in &messages {
                    let role = m.str_or(&["role"], "unknown");
                    let content = m.str_or(&["content"], "");
                    md.push_str(&format!("## {role}\n\n{content}\n\n"));
                }
                reply(req, 200, &json!({
                    "filename": format!("nola-{safe_id}.md"),
                    "mimeType": "text/markdown; charset=utf-8",
                    "content": md
                }));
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
                    let conv = if !paired_q && parse_query_str(query, "header_only").as_deref() == Some("true") {
                        crate::web_api::session_header_json(&store, &sess)
                    } else {
                        conversation_configuration_json(&store, &sess)
                    };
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
                    reply(req, 500, &json!({"error": e.to_string()}));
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
            if paired && body.str_any(&["expected_host_id"]) != Some(host_id) {
                reply_err(req, 409, "host_identity_mismatch", crypto_tok);
                return;
            }
            // A directory read is scoped to already-known conversations on this Host.
            if paired && op == Some("read") && body.get("pin_ids").is_some() {
                let Some(ids) = body.arr_any(&["pin_ids"]).filter(|ids| ids.len() <= 256) else {
                    reply_err(req, 400, "invalid_pin_ids", crypto_tok);
                    return;
                };
                let mut pins = serde_json::Map::new();
                for value in ids {
                    let Some(key) = value.as_str().filter(|key| !key.is_empty() && key.len() <= 256) else {
                        reply_err(req, 400, "invalid_pin_ids", crypto_tok);
                        return;
                    };
                    match store.get_session(key) {
                        Ok(None) => continue,
                        Ok(Some(_)) => {}
                        Err(_) => {
                            reply_err(req, 500, "storage_error", crypto_tok);
                            return;
                        }
                    }
                    let Ok(meta) = store.get_kv(&session_meta_key(key)) else {
                        reply_err(req, 500, "storage_error", crypto_tok);
                        return;
                    };
                    let meta = meta.unwrap_or(Value::Null);
                    pins.insert(key.to_string(), json!({
                        "isPinned": meta.bool_any(&["isPinned"]).unwrap_or(false),
                        "configurationRevision": meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1)
                    }));
                }
                reply_ok(req, &wrap_paired_result(&store, host_id, &body, json!({"pins": pins})), crypto_tok);
                return;
            }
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
                        let patch = json!({
                            "selectedModelSource": sess.model_connection.as_deref().unwrap_or(""),
                            "selectedModelId": sess.model_id, "modelSelectionId": sel_id,
                        });
                        match crate::runtime_state::configure_session(
                            &store, conversation_runtime, &id, &patch, Some(sess),
                        ) {
                            Ok((_, revision)) => json!({"status":"created","configuration_revision":revision,"model_selection_id":sel_id}),
                            Err((code, _)) => json!({"status":"rejected","error":code}),
                        }
                    }
                    "select" => match store.get_session(&id) {
                        Ok(Some(mut sess)) => {
                            let sel_id = apply_selection(&mut sess, act.get("selection"));
                            let mut patch = json!({
                                "selectedModelId": sess.model_id, "modelSelectionId": sel_id,
                            });
                            if sel_id.is_null() || act.get("selection").and_then(|v| v["profile_id"].as_str()).is_some_and(|v| v.contains(':')) {
                                patch["selectedModelSource"] = json!(sess.model_connection.as_deref().unwrap_or(""));
                            }
                            if let Some(expected) = act.i64_any(&["expected_revision", "expectedRevision"]) {
                                patch["expectedRevision"] = json!(expected);
                            }
                            match crate::runtime_state::configure_session(
                                &store, conversation_runtime, &id, &patch, None,
                            ) {
                                Ok((_, revision)) => json!({"status":"committed","configuration_revision":revision,"model_selection_id":sel_id}),
                                Err(("revision_conflict", detail)) => serde_json::from_str(&detail).unwrap_or_else(|_| json!({"status":"conflict"})),
                                Err((code, _)) => json!({"status":"rejected","error":code}),
                            }
                        }
                        Ok(None) => json!({"status":"not_found"}),
                        Err(_) => json!({"status":"rejected","error":"storage_error"}),
                    },
                    _ => json!({"status": "not_found"}),
                };
                let epoch = ensure_source_store_epoch(&store);
                reply(req, 200, &json!({
                    "source_host_id": host_id,
                    "source_store_epoch": epoch,
                    "conversation_id": id,
                    "result": res_inner
                }));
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
                        reply(req, 500, &json!({"error": e.to_string()}));
                    }
                }
                return;
            }
            let mut config = body.clone();
            let create = if paired && matches!(store.get_session(&id), Ok(None)) {
                let ts = now_ms();
                Some(Session {
                    id: id.clone(), title: "Conversation".into(),
                    workspace_root: suite.workspace_root.display().to_string(),
                    model_connection: None, model_id: None,
                    created_at_ms: ts, updated_at_ms: ts,
                })
            } else { None };
            if let Some(fields) = config.as_object_mut() {
                fields.remove("title");
                fields.remove("modelSelectionId");
            }
            match crate::runtime_state::configure_session(
                &store, conversation_runtime, &id, &config, create,
            ) {
                Ok((sess, next_cfg_rev)) => {
                    let snapshot = conversation_configuration_json(&store, &sess);
                    let resp_val = if paired && body.get("isPinned").is_some() {
                        wrap_paired_result(&store, host_id, &body, json!({
                            "conversation_id": id, "configurationRevision": next_cfg_rev,
                            "isPinned": snapshot["isPinned"]
                        }))
                    } else if paired {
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
                Err(("revision_conflict", message)) => {
                    let conflict = serde_json::from_str::<Value>(&message).unwrap_or_else(|_| json!({"status":"conflict"}));
                    reply(req, if paired { 409 } else { 200 }, &conflict);
                }
                Err(("conversation_not_found", _)) if !paired => {
                    reply(req, 200, &json!({"status":"not_found","conversation_id":id}));
                }
                Err((code, message)) => {
                    let status = match code {
                        "storage_error" => 500, "conversation_not_found" => 404,
                        "conversation_exists" => 409, _ => 400,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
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
                    reply(req, 400, &json!({"error": error}));
                    return;
                }
            };
            if let Err(e) = store.branch_session(&id, &sess, through) {
                let status = if e.is_missing_row() { 404 } else { 500 };
                reply(req, status, &json!({"error": e.to_string()}));
                return;
            }
            let conv = session_to_conversation_json(&store, &sess);
            reply(req, 200, &json!({"conversation": conv}));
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
            reply(req, 200, &json!({"checkpoints": checkpoints}));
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
                    reply(req, 200, &json!({"ok": true, "stdout": String::from_utf8_lossy(&o.stdout)}));
                }
                Ok(o) => {
                    reply(req, 400, &json!({"ok": false, "error": String::from_utf8_lossy(&o.stderr)}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"ok": false, "error": e.to_string()}));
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
                    reply(req, 200, &json!({"ok": true, "stdout": stdout}));
                }
                Err((status, err)) => {
                    reply(req, status, &json!({"ok": false, "error": err}));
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
                    reply(req, 409, &json!({"error":error.to_string()}));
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
                    conversation_runtime,
                    Some(subagent_manager),
                    host_id,
                    &id,
                    None,
                    &body,
                );
                reply(req, status, &receipt);
                return;
            }
            if let Some(identity) = body.get("identity") {
                let run = identity["submission_id"].as_str().unwrap_or_default();
                let key = format!("remote_sub_server_receipt:{id}:{run}");
                let saved = store.get_kv(&key);
                let current = store.get_kv(&format!("paired_worker:{id}"));
                let (Ok(Some(saved)), Ok(current)) = (saved, current) else {
                    reply_err(req, 409, "submission_not_found", crypto_tok);
                    return;
                };
                if saved["identity"] != *identity || identity["source_host_id"] != host_id.as_str() || identity["conversation_id"] != id {
                    reply_err(req, 409, "submission_identity_mismatch", crypto_tok);
                    return;
                }
                let is_current = current.as_ref().and_then(Value::as_str) == Some(run);
                let cancelled = if is_current {
                    conversation_runtime.request_cancel(&id)
                } else {
                    false
                };
                reply(req, 200, &json!({"cancelled": cancelled}));
                return;
            }
            let cancelled = conversation_runtime.request_cancel(&id);
            reply(req, 200, &json!({"ok": true, "cancelled": cancelled}));
        }
        (Method::Get, "/api/execution-backends") => {
            let with_usage = parse_query_str(query, "with_usage")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            reply_ok(
                req,
                &json!({
                    "backends": crate::execution_backends::inventory_with_usage(false, with_usage)
                }),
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
        (Method::Get, "/api/notifications") => {
            let req_locale = parse_query_str(query, "locale").or_else(|| {
                req.headers()
                    .iter()
                    .find(|h| h.field.equiv("Accept-Language"))
                    .map(|h| h.value.as_str().to_string())
            });
            let unread_only = parse_query_str(query, "unread_only")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            core_command(req, "notifications_list", json!({
                "locale": req_locale, "unread_only": unread_only,
                "tier": parse_query_str(query, "tier"),
                "limit": parse_query_str(query, "limit").and_then(|v| v.parse::<u64>().ok()),
            }));
        }
        (Method::Post, "/api/notifications/read") => core_command(req, "notifications_mark_read", body),
        (Method::Post, "/api/notifications/clear") => core_command(req, "notifications_clear", json!({})),
        (Method::Delete, p) if p.strip_prefix("/api/notifications/").is_some_and(|id| !id.contains('/')) => {
            let id = percent_decode_path(p.trim_start_matches("/api/notifications/"));
            core_command(req, "notifications_delete", json!({"id": id}));
        }
        (Method::Get, "/api/notifications/preferences") => core_command(req, "notifications_preferences_get", json!({})),
        (Method::Patch, "/api/notifications/preferences") => core_command(req, "notifications_preferences_patch", body),
        (Method::Post, "/api/notifications/focus") => core_command(req, "notifications_report_focus", body),
        (Method::Get, "/api/orchestration/runs") => core_command(req, "orchestration_list", json!({
            "conversation_id": parse_query_str(query, "conversation_id"),
        })),
        (Method::Post, "/api/orchestration/runs") => {
            let title = body
                .str_or(&["title"], "External Agent Orchestration")
                .to_string();
            let conversation_id = body
                .str_non_empty(&["conversation_id", "conversationId"])
                .map(ToString::to_string);
            let merge_policy =
                crate::orchestrator::MergePolicy::parse(body.str_any(&["merge_policy", "mergePolicy"]));
            let Some(raw_items) = body.arr_any(&["items", "work_items", "workItems"]) else {
                reply(req, 400, &json!({"ok": false, "error": "missing_work_items"}));
                return;
            };
            let specs: Result<Vec<crate::orchestrator::WorkItemSpec>, _> = raw_items
                .iter()
                .map(|v| serde_json::from_value(v.clone()))
                .collect();
            match specs {
                Ok(specs) => match crate::orchestrator::ExternalAgentOrchestrator::global()
                    .create_and_start_run(
                        &store,
                        title,
                        conversation_id,
                        suite.workspace_root.clone(),
                        merge_policy,
                        specs,
                    ) {
                    Ok((run, items)) => {
                        reply(req, 200, &json!({"ok": true, "run": run, "work_items": items}));
                    }
                    Err(e) => {
                        reply(req, 400, &json!({"ok": false, "error": e}));
                    }
                },
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": format!("invalid work items: {e}")}));
                }
            }
        }
        (Method::Get, p) if p.starts_with("/api/orchestration/runs/") && !p.ends_with("/cancel") => {
            let run_id = percent_decode_path(p.trim_start_matches("/api/orchestration/runs/"));
            match crate::orchestrator::ExternalAgentOrchestrator::global().get_run_detail(&store, &run_id) {
                Some(detail) => reply_ok(req, &detail, crypto_tok),
                None => reply_err(req, 404, "orchestration_run_not_found", crypto_tok),
            }
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/runs/") && p.ends_with("/cancel") => {
            let run_id = percent_decode_path(
                p.trim_start_matches("/api/orchestration/runs/")
                    .trim_end_matches("/cancel"),
            );
            core_command(req, "orchestration_cancel", json!({"run_id": run_id}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/followup") => {
            let work_id = percent_decode_path(
                p.trim_start_matches("/api/orchestration/work/")
                    .trim_end_matches("/followup"),
            );
            let prompt = body.str_or(&["prompt", "message"], "");
            if prompt.trim().is_empty() {
                reply(req, 400, &json!({"ok": false, "error": "missing_prompt"}));
                return;
            }
            match crate::orchestrator::ExternalAgentOrchestrator::global()
                .send_followup(&store, &work_id, prompt)
            {
                Ok(item) => reply_ok(req, &json!({"ok": true, "work_item": item}), crypto_tok),
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": e}));
                }
            }
        }
        (Method::Get, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/diff") => {
            let work_id = percent_decode_path(
                p.trim_start_matches("/api/orchestration/work/")
                    .trim_end_matches("/diff"),
            );
            core_command(req, "orchestration_diff", json!({"work_id": work_id}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/merge") => {
            let work_id = percent_decode_path(
                p.trim_start_matches("/api/orchestration/work/")
                    .trim_end_matches("/merge"),
            );
            core_command(req, "orchestration_merge", json!({"work_id": work_id}));
        }
        (Method::Post, p) if p.starts_with("/api/orchestration/work/") && p.ends_with("/discard") => {
            let work_id = percent_decode_path(
                p.trim_start_matches("/api/orchestration/work/")
                    .trim_end_matches("/discard"),
            );
            core_command(req, "orchestration_discard", json!({"work_id": work_id}));
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/access") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/access"),
            );
            match crate::daemon::conversation_access::command(
                &store,
                &json!({"conversation_id": id}),
                false,
            ) {
                Ok(val) => reply_ok(req, &val, crypto_tok),
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Patch, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/access") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/access"),
            );
            // The route owns the conversation even for an enveloped command.
            let mut merged = body.get("input").unwrap_or(&body).clone();
            if let Some(obj) = merged.as_object_mut() {
                obj.remove("input");
                obj.insert("conversation_id".into(), json!(id));
            } else {
                merged = json!({"conversation_id": id});
            }
            match crate::daemon::conversation_access::command(&store, &merged, true) {
                Ok(val) => reply_ok(req, &val, crypto_tok),
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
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
                conversation_runtime,
                &id,
            );
            let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Get, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/runtime-state") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/runtime-state"),
            );
            let control = crate::runtime_state::load_conversation_control_state(&store, &id);
            let val = serde_json::to_value(&control).unwrap_or_else(|_| json!({}));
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
                conversation_runtime,
                &id,
                &body,
            ) {
                Ok(snap) => {
                    let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, message)) => {
                    let status = match code { "storage_error" => 500, "conversation_not_found" => 404, _ => 400 };
                    reply(req, status, &json!({"error": code, "message": message}));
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
                pending_interactions.peek_approval_with_reason(&conversation_id, req_id)
            } else {
                None
            };
            let resolved =
                pending_interactions.resolve_approval(
                    &conversation_id, req_id, nola_engine::ApprovalResolution::from_allow_and_scope(allow, scope),
                );
            if resolved {
                if let Some((tool_name, args, reason, true)) = pending_info {
                    let ws = store
                        .get_session(&conversation_id)
                        .ok()
                        .flatten()
                        .map(|s| PathBuf::from(&s.workspace_root))
                        .filter(|p| p.is_dir())
                        .unwrap_or_else(|| suite.workspace_root.clone());
                    let active_profile = crate::web_api::effective_conversation_permission_profile(
                        &store,
                        &conversation_id,
                    );
                    crate::web_api::persist_always_allow_rule_with_context(
                        &store,
                        &ws,
                        &tool_name,
                        &args,
                        &reason,
                        active_profile,
                    );
                    let _ = nola_engine::policy::persist_session_target_approval(
                        &store,
                        &conversation_id,
                        &ws,
                        &tool_name,
                        &args,
                    );
                }
            }
            reply(req, if resolved { 200 } else { 409 },
            &json!({"ok": resolved, "resolved": resolved, "allow": allow, "scope": scope}));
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
                pending_interactions.resolve_question(Some(&conversation_id), req_id, answer);
            reply(req, if resolved { 200 } else { 409 },
            &json!({"ok": resolved, "resolved": resolved}));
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
                            reply(req, 409, &json!({"error": e}));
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
                            reply(req, 409, &json!({"error": e}));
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
                            reply(req, 409, &json!({"error": e}));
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
                                reply(req, http_status, &err_payload);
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
                        reply(req, 400, &err_payload);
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
            if conversation_runtime.is_conversation_active(&conv_id) {
                reply_err_msg(req, 409, "active_run_in_progress", "cannot truncate while a run is active", crypto_tok);
                return;
            }
            let boundary = match parse_message_boundary(&body) {
                Ok(Some(seq)) => seq,
                outcome => {
                    let error = outcome.err().unwrap_or("missing_message_boundary");
                    reply(req, 400, &json!({"error": error}));
                    return;
                }
            };
            let keep_message = body.bool_any(&["keepMessage", "keep_message"])
                .unwrap_or(false);
            match store.truncate_at(&conv_id, boundary, keep_message) {
                Ok((from_seq, deleted)) => {
                    reply(req, 200, &json!({"ok": true, "deletedEvents": deleted, "fromSeq": from_seq}));
                }
                Err(e) => {
                    let status = if e.is_missing_row() { 404 } else { 500 };
                    reply(req, status, &json!({"error": e.to_string()}));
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
            if conversation_runtime.is_conversation_active(&conv_id) {
                reply_err_msg(req, 409, "active_run_in_progress", "cannot compact while a run is active", crypto_tok);
                return;
            }
            let cfg = load_active_config(&store);
            let llm = LlmClient::new(120).ok();
            let route = resolve_model_route(&cfg).ok();
            match compact_session_now(&store, llm.as_ref(), route.as_ref(), &conv_id) {
                Ok(mut report) => {
                    let before = report["before_messages"].as_u64().unwrap_or_default();
                    let after = report["after_messages"].as_u64().unwrap_or_default();
                    let ctx = crate::daemon::context::build_context_usage_json(
                        &store, &conv_id, report["checkpoint_revision"].as_i64().unwrap_or_default(),
                    );
                    report["context"] = json!({
                        "used_tokens": ctx["used_tokens"],
                        "context_window_tokens": ctx["context_window_tokens"],
                        "usage_percent": ctx["usage_percent"],
                        "replaced_item_count": before.saturating_sub(after),
                        "remaining_item_count": after,
                    });
                    let payload = wrap_paired_result(&store, host_id, &body, report);
                    reply_ok(req, &payload, crypto_tok);
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e}));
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
                    reply(req, 500, &json!({"error": err.to_string()}));
                    return;
                }
            };
            let epoch = ensure_source_store_epoch(&store);
            reply(req, 200, &json!({
                "ok": true,
                "source_host_id": host_id,
                "source_store_epoch": epoch,
                "goal": goal
            }));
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
            reply(req, status, &payload);
        }
        (Method::Delete, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/goal") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/goal"),
            );
            match clear_conversation_goal(&store, &conv_id) {
                Ok(()) => { reply(req, 200, &json!({"ok": true, "deleted": true})); }
                Err(err) => { reply(req, 500, &json!({"error":err.to_string()})); }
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
                pending_interactions.resolve_device_tool(Some(&conv_id), &req_id, body.clone())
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
            reply(req, 200, &json!({
                "ok": true,
                "resolved": resolved,
                "request_id": req_id,
                "conversation_id": conv_id,
                "source_host_id": host_id
            }));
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
                    conversation_runtime,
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
                reply(req, status, &payload);
            } else {
                reply(req, 400, &json!({"ok": false, "error": "invalid_task_stop_path"}));
            }
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/progress") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/progress"),
            );
            let active = conversation_runtime.is_conversation_active(&conv_id);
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
                reply(req, 200, &json!({
                    "source_host_id": host_id,
                    "conversation_id": conv_id,
                    "goal_projection": goal_projection,
                    "plan": {
                        "conversation_id": conv_id,
                        "todos": paired_todos
                    }
                }));
            } else {
                let usage = session_usage_json(&store, &conv_id);
                let (_, raw_events) = reconstruct_v2_messages(&store, &conv_id);
                let (needs_resp, pending_perm, pending_q) = pending_prompts(&pending_interactions, &conv_id);
                reply(req, 200, &json!({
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
                }));
            }
        }
        (Method::Get, p) | (Method::Post, p)
            if p.starts_with("/api/chat/conversations/") && p.ends_with("/observe") =>
        {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/observe"),
            );
            let active = conversation_runtime.is_conversation_active(&conv_id);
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
                    match paired_run_observation(&store,host_id,&conv_id,&client_id,expected_run_id.as_deref(),expected_asst_id.as_deref(),conversation_runtime) {
                        Ok(observation) => { reply_ok(req, &observation, crypto_tok); }
                        Err(error) => { reply(req, 409,&json!({"error":error})); }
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
                let (needs_resp, pending_perm, pending_q) = pending_prompts(&pending_interactions, &conv_id);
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
            reply(req, 200, &json!({
                "ok": true,
                "conversationId": conv_id,
                "artifacts": artifacts,
                "count": count
            }));
        }
        (Method::Get, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/plan"),
            );
            reply(req, 200, &json!({
                "ok": true,
                "conversationId": conv_id,
                "planMode": is_plan_mode(&store, &conv_id),
                "plan": load_session_plan(&store, &conv_id),
                "todos": load_session_todos(&store, &conv_id)
            }));
        }
        (Method::Post, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/plan") => {
            let conv_id = percent_decode_path(
                p.trim_start_matches("/api/chat/conversations/")
                    .trim_end_matches("/plan"),
            );
            let (status, payload) = handle_conversation_plan(&store, &conv_id, &body);
            reply(req, status, &payload);
        }
        (Method::Post, "/api/auxiliary/prepare")
        | (Method::Post, "/api/auxiliary/admit")
        | (Method::Post, "/api/auxiliary/invoke")
        | (Method::Post, "/api/auxiliary/inspect")
        | (Method::Post, "/api/auxiliary/cancel") => {
            let op = path.trim_start_matches("/api/auxiliary/");
            let (status, payload) =
                handle_auxiliary_dispatch(&store, &suite, host_id, op, &body);
            reply(req, status, &payload);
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
                    reply(req, status, &json!({"error":code,"message":message}));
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
                    reply(req, status, &json!({"error": code, "message": message}));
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
                        reply(req, status, &json!({"error": code, "message": message}));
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
            reply(req, 200, &json!({
                "ok": true,
                "conversation_id": conv_id,
                "workspace_root": sess.workspace_root,
                "is_scratch_workspace": crate::web_api::is_scratch_workspace_path(&resolved)
            }));
        }
        (Method::Patch, p) if p.starts_with("/api/chat/conversations/") && p.ends_with("/data-sources") => {
            let owner = percent_decode_path(p.trim_start_matches("/api/chat/conversations/").trim_end_matches("/data-sources"));
            let result = match (body["sourceId"].as_str().filter(|id| !id.is_empty()), body["enabled"].as_bool()) {
                (Some(id), Some(enabled)) => crate::set_conversation_source(&store, &suite, &owner, id, enabled),
                _ => Err(("invalid_argument", "Expected sourceId and enabled".to_string())),
            };
            match result {
                Ok(_) => { reply(req, 200, &json!({"ok":true})); }
                Err((code, message)) => {
                    let status = match code {
                        "storage_error" => 500,
                        "not_found" => 404,
                        _ => 400,
                    };
                    reply(req, status, &json!({"error":code,"message":message}));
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
                Ok(()) => { reply(req, 200, &json!({"ok":true,"sources":body})); }
                Err((code, message)) => {
                    let status = match code { "storage_error" => 500, "not_found" => 404, _ => 400 };
                    reply(req, status, &json!({"error":code,"message":message}));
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
            reply(req, 200, &json!({"conversationId": conv_id, "resources": resources}));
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
                    reply(req, 404, &json!({"error": "resource_not_found", "resource_id": resource_id}));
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
                        reply(req, 400, &json!({"error": code, "message": msg}));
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
                        reply(req, 400, &json!({"error": code, "message": msg}));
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
            let runtime_c = Arc::clone(conversation_runtime);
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
                runtime_c,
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
                    let conv = if parse_query_str(query, "header_only").as_deref() == Some("true") {
                        crate::web_api::session_header_json(&store, &sess)
                    } else {
                        session_to_conversation_json(&store, &sess)
                    };
                    reply_ok(req, &conv, crypto_tok);
                }
                Ok(None) => {
                    reply_err(req, 404, "conversation_not_found", crypto_tok);
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e.to_string()}));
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
                    conversation_runtime,
                    host_id,
                    &id,
                    &body,
                );
                if receipt.get("error").is_some() {
                    let status = if receipt["error"] == "storage_error" { 500 } else { 409 };
                    reply(req, status,&receipt);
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
                        reply(req, 500, &json!({"error": e.to_string()}));
                    }
                }
                return;
            }
            let mut patch = json!({});
            for field in ["title", "selectedModelId", "selectedModelSource", "isPinned"] {
                if let Some(value) = body.get(field) {
                    patch[field] = value.clone();
                }
            }
            match crate::runtime_state::configure_session(
                &store, conversation_runtime, &id, &patch, None,
            ) {
                Ok((sess, _)) => {
                    let conv = session_to_conversation_json(&store, &sess);
                    let payload = if method == Method::Post {
                        wrap_paired_result(&store, host_id, &body, conv)
                    } else { conv };
                    reply_ok(req, &payload, crypto_tok);
                }
                Err((code, message)) => {
                    let status = match code {
                        "storage_error" => 500, "conversation_not_found" => 404, _ => 400,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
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
                conversation_runtime,
                &id,
            ) {
                Ok(()) => {
                    let maybe_mgr = subagent_manager.lock().unwrap().as_ref().cloned();
                    if let Some(mgr) = maybe_mgr {
                        mgr.forget_deleted_parent(&id);
                    }
                    browser_manager.close_for_conversation(&id);
                    pty_manager.close_for_conversation(&id);
                    shell_pipeline.close_for_conversation(&id);
                    reply(req, 200, &json!({"ok": true, "deleted": true, "conversationId": id}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e.to_string()}));
                }
            }
        }

        // --- Models & Local Model Runtime ---
        (Method::Get, "/api/models") | (Method::Get, "/api/model-profiles") => {
            let mut payload = build_model_profiles_response(&store);
            if plan_local_trust { chatgpt_plan::add_profiles(&store, &mut payload); }
            reply(req, 200, &payload);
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
            reply(req, status, &payload);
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

            let clear = body.bool_any(&["clear_api_key", "clearApiKey"]).unwrap_or(false);
            if cfg.llm.edit_connection(&conn_id, endpoint, protocol, model.as_deref(), api_key, clear).is_err() {
                reply_err(req, 400, "missing_endpoint", crypto_tok);
                return;
            }
            if let Some(m) = model {
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: conn_id,
                    model: m,
                });
            }
            if let Err(e) = save_applied_config(&store, &cfg) {
                reply(req, 400, &json!({"error": e}));
            } else {
                sync_web_model_profiles_cache(&store);
                reply(req, 200, &build_model_profiles_response(&store));
            }
        }
        (Method::Post, "/api/model-profiles/catalog/replace") => {
            match crate::model_control::remote::replace_remote_catalog(&store, &body) {
                Ok(resp) => {
                    reply(req, 200, &resp);
                }
                Err((status, payload)) => {
                    reply(req, status, &payload);
                }
            }
        }

        // --- Local Models (Real Hardware, Engine Probe, Process Lifecycle & Recommendations) ---
        (Method::Get, "/api/local-models") => {
            let snapshot = crate::model_control::local::list_local_models_snapshot(&store, &suite);
            reply(req, 200, &snapshot);
        }
        (Method::Get, "/api/local-models/search") => {
            let q = parse_query_str(query, "q")
                .or_else(|| parse_query_str(query, "query"))
                .unwrap_or_default();
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let mirror = parse_query_str(query, "mirror");
            match search_hub_models(&q, &eng, mirror.as_deref()) {
                Ok(results) => {
                    reply(req, 200,
                    &json!({"ok": true, "query": q, "engine": eng, "results": results, "models": results}));
                }
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": e}));
                }
            }
        }
        (Method::Post, "/api/local-models/search") => {
            let q = body.str_or(&["query", "q"], "");
            let eng = body.str_or(&["engine"], "llama.cpp");
            let src = body.str_or(&["source"], "huggingface");
            let mirror = body.str_any(&["mirror", "mirror_base"]);
            match crate::model_control::local::search_local_models_response(q, eng, src, mirror) {
                Ok(payload) => {
                    reply(req, 200, &payload);
                }
                Err(e) => {
                    reply(req, 400, &json!({"ok": false, "error": e}));
                }
            }
        }
        (Method::Get, "/api/local-models/hardware") => {
            let hw = probe_hardware();
            reply(req, 200, &json!({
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
            }));
        }
        (Method::Get, "/api/local-models/engine-status") => {
            let eng = parse_query_str(query, "engine").unwrap_or_else(|| "llama.cpp".into());
            let st = probe_engine_status(&eng);
            let ready = st.bool_any(&["ready"]).unwrap_or(false);
            reply(req, 200, &json!({
                "engineStatus": st,
                "ready": ready,
                "engines": ["llama.cpp", "ollama", "vllm", "mlx"]
            }));
        }
        (Method::Get, "/api/local-models/setup-engine/status") => {
            let setup_state = current_engine_setup_status();
            let eng = parse_query_str(query, "engine")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if setup_state.engine.trim().is_empty() {
                        "llama.cpp".into()
                    } else {
                        setup_state.engine.clone()
                    }
                });
            let engine_status = probe_engine_status(&eng);
            let ready = engine_status.bool_any(&["ready"]).unwrap_or(false);
            reply(req, 200, &json!({
                "ok": true,
                "ready": ready,
                "engineSetup": setup_state,
                "engineStatus": engine_status
            }));
        }
        (Method::Post, "/api/local-models/setup-engine/cancel") => {
            if !local_trust {
                reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"}));
                return;
            }
            let setup_state = cancel_managed_engine_setup();
            reply(req, 200, &json!({
                "ok": true,
                "cancelled": true,
                "engineSetup": setup_state
            }));
        }
        (Method::Post, "/api/local-models/setup-engine") => {
            if !local_trust {
                reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"}));
                return;
            }
            let eng = body.str_non_empty(&["engine"])
                .unwrap_or("llama.cpp");
            let opt_in = body.bool_any(&["opt_in_install", "optInInstall", "autoInstall"])
                .unwrap_or(true);
            let async_mode = body.bool_any(&["async", "asyncMode", "async_mode"])
                .unwrap_or(true);
            let variant = body
                .str_non_empty(&["variant", "runtimeVariant", "runtime_variant"])
                .map(ToString::to_string);
            if opt_in && async_mode {
                let engine_setup = start_managed_engine_setup_async(eng, true, variant.as_deref());
                let engine_status = probe_engine_status(eng);
                let ready = engine_status.bool_any(&["ready"]).unwrap_or(false);
                let failed = engine_setup.status == "failed";
                let status_code = if failed { 500 } else { 200 };
                reply(req, status_code, &json!({
                    "ok": !failed,
                    "async": true,
                    "ready": ready,
                    "installed": ready,
                    "error": engine_setup.error,
                    "message": engine_setup.message,
                    "engineSetup": engine_setup,
                    "engineStatus": engine_status
                }));
                return;
            }
            let setup = run_engine_setup_with_opt_in_and_variant(eng, opt_in, variant.as_deref());
            let ready = setup.bool_any(&["ready"]).unwrap_or(false);
            let err_opt = setup.str_non_empty(&["error"]).map(ToString::to_string);
            let ok = err_opt.is_none() && (!opt_in || ready);
            let status_code = if ok { 200 } else { 500 };
            reply(req, status_code, &json!({
                "ok": ok,
                "ready": ready,
                "installed": setup.bool_any(&["installed"]).unwrap_or(ready),
                "error": err_opt,
                "engineStatus": setup.get("status").cloned().unwrap_or(Value::Null),
                "engineSetup": current_engine_setup_status(),
                "steps": setup.get("steps").cloned().unwrap_or_else(|| json!([])),
                "message": setup.get("message").cloned().unwrap_or(Value::Null),
                "setup": setup
            }));
        }
        (Method::Delete, "/api/local-models/engine-runtime") => {
            if !local_trust {
                reply(req, 403, &json!({"ok": false, "code": "install_on_host", "error": "install_on_host"}));
                return;
            }
            let eng = parse_query_str(query, "engine")
                .or_else(|| body.str_non_empty(&["engine"]).map(ToString::to_string))
                .unwrap_or_else(|| "llama.cpp".into());
            match remove_managed_engine_runtime(&eng) {
                Ok(status) => {
                    let ready = status.bool_any(&["ready"]).unwrap_or(false);
                    reply(req, 200, &json!({
                        "ok": true,
                        "removed": true,
                        "engine": status.get("engine").cloned().unwrap_or_else(|| json!(eng)),
                        "ready": ready,
                        "engineStatus": status
                    }));
                }
                Err(err) => {
                    reply(req, 400, &json!({
                        "ok": false,
                        "removed": false,
                        "error": err
                    }));
                }
            }
        }
        (Method::Post, "/api/local-models/install-plan") => {
            match crate::model_control::local::start_local_model_install_plan(&store, &suite, &body) {
                Ok(payload) => {
                    reply(req, 200, &payload);
                }
                Err((status, payload)) => {
                    reply(req, status, &payload);
                }
            }
        }
        (Method::Post, "/api/local-models/cancel") => {
            let dl_id = body
                .str_non_empty(&["id", "downloadId", "download_id"])
                .map(ToString::to_string);
            match ModelDownloadManager::global().cancel_download(&store, dl_id.as_deref()) {
                Ok(res) => {
                    let mut updated = ModelDownloadManager::global().current_status(&store);
                    enrich_download_status_json(&store, &mut updated);
                    reply(req, 200, &json!({"ok": true, "cancelled": true, "result": res, "job": updated}));
                }
                Err(e) => {
                    let lower = e.to_ascii_lowercase();
                    let status = if lower.contains("not found")
                        || lower.contains("invalid")
                        || lower.contains("no active")
                    {
                        400
                    } else {
                        500
                    };
                    reply(req, status, &json!({"ok": false, "cancelled": false, "error": e}));
                }
            }
        }
        (Method::Post, "/api/local-models/recommend") => {
            let rec = crate::model_control::local::recommend_local_models_response(&body);
            reply_ok(req, &rec, crypto_tok);
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/start") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/start"),
            );
            match crate::model_control::local::start_local_model(&suite, &id, &body) {
                Ok(payload) => {
                    reply(req, 200, &payload);
                }
                Err((status, payload)) => {
                    reply(req, status, &payload);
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
                    reply(req, 200, &json!({"ok": true, "result": res}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"ok": false, "error": e}));
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/local-models/") && p.ends_with("/select") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/select"),
            );
            match crate::model_control::local::select_local_model(&store, &suite, &id, &body) {
                Ok(payload) => {
                    reply(req, 200, &payload);
                }
                Err((status, payload)) => {
                    reply(req, status, &payload);
                }
            }
        }
        (Method::Post, p) | (Method::Patch, p)
            if p.starts_with("/api/local-models/") && p.ends_with("/configuration") =>
        {
            let id = percent_decode_path(
                p.trim_start_matches("/api/local-models/")
                    .trim_end_matches("/configuration"),
            );
            match crate::model_control::local::update_local_model_configuration(
                &store, &suite, &id, &body,
            ) {
                Ok(updated) => {
                    reply(req, 200, &json!({"ok": true, "model": updated}));
                }
                Err((status, payload)) => {
                    reply(req, status, &payload);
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
            reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id}));
        }

        // --- Model Connections, Real Probe, Import & Gateway ---
        (Method::Get, "/api/model-connections") => {
            let inventory = build_model_connections_inventory(&store, &suite);
            reply_ok(req, &inventory, crypto_tok);
        }
        (Method::Post, "/api/model-connections/discover") => {
            let conn_id = body.str_or(&["connection_id", "connectionId"], "");
            let cfg = load_active_config(&store);
            let allow_meta_refresh = cfg.network_policy.as_deref() != Some("deny");
            if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == conn_id) {
                match crate::model_control::discovery::discover(conn, allow_meta_refresh) {
                    Ok((_, rows)) => {
                        let models: Vec<_> = rows.iter().map(|row| &row["model_id"]).collect();
                        if let Err(err) = crate::model_control::discovery::save_discovered(&store, conn, &rows) {
                            if err == "revision_conflict" { reply_err(req, 409, "revision_conflict", crypto_tok); }
                            else { reply_err(req, 500, "storage_error", crypto_tok); }
                            return;
                        }
                        let inventory = build_model_connections_inventory(&store, &suite);
                        reply(req, 200, &json!({
                            "ok": true,
                            "connection_id": conn_id,
                            "models": models,
                            "inventory": inventory
                        }));
                    }
                    Err(err) => {
                        let status = if err.contains("empty") || err.contains("invalid") {
                            400
                        } else {
                            502
                        };
                        reply(req, status, &json!({
                            "ok": false,
                            "error": "model_discovery_failed",
                            "message": err,
                            "connection_id": conn_id
                        }));
                    }
                }
            } else {
                reply(req, 404, &json!({"error": "connection_not_found", "connection_id": conn_id}));
            }
        }
        (Method::Post, "/api/model-connections/discover/cancel") => {
            reply(req, 200, &json!({"cancelled": true}));
        }
        (Method::Post, "/api/model-connections") => {
            let cmd_type = body.str_or(&["type"], "");
            if matches!(cmd_type, "configure_connection_models" | "set_connection_capability_override") {
                let result = if cmd_type == "configure_connection_models" {
                    crate::model_control::profiles::configure(&store, &body, &body, false)
                } else {
                    crate::model_control::profiles::set_connection_capability_override(&store, &body, &body)
                };
                if let Err((code, message)) = result {
                    let status = match code {
                        "not_found" => 404,
                        "revision_conflict" => 409,
                        "storage_error" => 500,
                        _ => 400,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
                    return;
                }
                sync_web_model_profiles_cache(&store);
            } else {
                let conn_id = body.str_any(&["id", "connection_id"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                let mut cfg = load_active_config(&store);
                let endpoint = body.str_non_empty(&["base_url", "endpoint"]).map(str::to_owned);
                let protocol = body.str_non_empty(&["protocol"]).map(str::to_owned);
                let key = body.str_non_empty(&["api_key", "apiKey"]).map(str::to_owned);
                if cfg.llm.edit_connection(&conn_id, endpoint, protocol, None, key, false).is_err() {
                    reply_err(req, 400, "invalid_connection", crypto_tok);
                    return;
                }
                if let Some(name) = body.str_non_empty(&["display_name", "name"]) {
                    cfg.connection_extras.entry(conn_id.clone()).or_default().name = Some(name.to_owned());
                }
                if save_applied_config(&store, &cfg).is_err()
                    || crate::model_control::connections::persist_config_connection(&store, &cfg, &conn_id, "manual").is_err()
                {
                    reply_err(req, 500, "storage_error", crypto_tok);
                    return;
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
            reply(req, status, &payload);
        }
        (Method::Post, "/api/model-connections/probe") => {
            let probe_res = run_real_model_connection_probe(&store, &suite, &body);
            let ok = probe_res.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let status = if ok {
                200
            } else {
                let err_str = probe_res
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if err_str == "model_not_found"
                    || err_str.contains("missing")
                    || err_str.contains("invalid")
                    || err_str.contains("blocked")
                    || err_str.contains("rejected")
                    || err_str.contains("http://")
                {
                    400
                } else {
                    502
                }
            };
            reply(req, status, &probe_res);
        }
        (Method::Post, "/api/model-import/plan") => {
            let (status, payload) =
                handle_web_model_import_plan(&store, &state.import_plans, &body, is_sensitive_local_path);
            reply(req, status, &payload);
        }
        (Method::Post, "/api/model-import/commit") => {
            let (status, payload) = handle_web_model_import_commit(
                &store,
                &state.import_plans,
                &body,
                sync_web_model_profiles_cache,
            );
            reply(req, status, &payload);
        }
        (Method::Post, p) if p.starts_with("/api/model-endpoints/") && p.ends_with("/discover") => {
            let ep_id = percent_decode_path(
                p.trim_start_matches("/api/model-endpoints/")
                    .trim_end_matches("/discover"),
            );
            let cfg = load_active_config(&store);
            if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == ep_id) {
                match crate::model_control::discovery::discover(conn, false) {
                    Ok((_, rows)) => {
                        let models: Vec<_> = rows.iter().map(|row| &row["model_id"]).collect();
                        reply(req, 200, &json!({"models": models}));
                    }
                    Err(err) => {
                        let status = if err.contains("empty") || err.contains("invalid") {
                            400
                        } else {
                            502
                        };
                        reply(req, status, &json!({
                            "ok": false,
                            "error": "model_discovery_failed",
                            "message": err
                        }));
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
            match crate::model_control::remote::update_endpoint_credential(&store, &ep_id, &body) {
                Ok(payload) => reply_ok(req, &payload, crypto_tok),
                Err((status, payload)) => reply(req, status, &payload),
            }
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
            reply(req, 200, &json!({"ok": true, "disconnected": removed, "receipt_id": receipt_id}));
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
            if let Some(expected_rev) = body.i64_any(&["expected_revision", "expectedRevision"]) {
                if expected_rev != prev_rev {
                    reply(req, 409, &json!({
                        "ok": false,
                        "error": "revision_conflict",
                        "expected_revision": expected_rev,
                        "current_revision": prev_rev
                    }));
                    return;
                }
            }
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
                reply(req, 200, &json!({"revision": next_rev, "enabled": true, "token": token}));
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
            reply(req, 200, &Value::Array(records));
        }
        (Method::Get, "/api/agent/skill-settings-review") => {
            reply(req, 200, &json!({
                "pending": false,
                "expected_revision": 1,
                "previous": Value::Null,
                "current": [],
                "items": []
            }));
        }
        (Method::Post, "/api/agent/skill-settings-review") => {
            reply(req, 200, &json!({"ok": true, "pending": false}));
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
                    reply(req, 403, &json!({
                        "error": "host_identity_mismatch",
                        "source_host_id": host_id
                    }));
                    return;
                }
            }
            let force_refresh = parse_query_str(query, "refresh")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            reply(req, 200, &cached_agent_settings_snapshot(&store, &suite, force_refresh));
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
                    reply(req, 403, &json!({
                        "error": "host_identity_mismatch",
                        "source_host_id": host_id
                    }));
                    return;
                }
            }
            for key in ["permission_profile", "permissionProfile"] {
                if let Some(raw_val) = body.get(key) {
                    let Some(perm) = raw_val.as_str() else {
                        reply(req, 400, &json!({
                            "error": "invalid_permission_profile",
                            "message": format!("{key} must be a string ('workspace_auto', 'cautious', or 'allow_all')")
                        }));
                        return;
                    };
                    if let Err(err) = PermissionProfile::parse_strict(perm) {
                        reply_err_msg(req, 400, "invalid_permission_profile", err, crypto_tok);
                        return;
                    }
                }
            }
            let skill_changes = if body.get("skills").is_some() || body.get("disabled_skills").is_some() {
                match nola_modules::skills::SkillChanges::prepare(&suite, &body) {
                    Ok(changes) => Some(changes),
                    Err(code) => {
                        reply(req, if code == "skill_settings_conflict" { 409 } else { 400 }, &json!({"error":code}));
                        return;
                    }
                }
            } else { None };
            let mut mcp = match body.get("mcp_servers") {
                None => None,
                Some(value) => {
                    let mut seen = HashSet::new();
                    let parsed = value.as_array().and_then(|items| items.iter().map(|v| {
                        let row = crate::mcp_control::parse_mcp_record(v, None).ok()?;
                        seen.insert(row.config.id.clone()).then_some(row)
                    }).collect::<Option<Vec<_>>>());
                    if parsed.is_none() {
                        reply_err(req, 400, "invalid_mcp_servers", crypto_tok);
                        return;
                    }
                    parsed
                }
            };
            if let Some(raw_default) = body.get("default_workspace_dir") {
                if let Some(s) = raw_default.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Err((code, message)) = crate::web_api::validate_host_shared_root_candidate(s) {
                        let status = if code == "sensitive_workspace_path" { 403 } else { 400 };
                        reply(req, status, &json!({"error": code, "message": message}));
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
                            reply(req, status, &json!({"error": code, "message": message}));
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
                let current = if mcp.is_some() || body.get("mcp_baseline").is_some() {
                    tx.mcp_records()?
                } else { Vec::new() };
                if let Some(baseline) = body.get("mcp_baseline") {
                    if !mcp_baseline_matches(baseline, &current) {
                        return Ok(Some("mcp_settings_conflict"));
                    }
                }
                if let Some(entries) = &mcp {
                    for row in entries {
                        if tx.mcp_deleted(&row.config.id)? {
                            return Ok(Some("mcp_settings_conflict"));
                        }
                    }
                }
                if let Some(changes) = skill_changes {
                    if !changes.apply(tx, &mut merged)? {
                        return Ok(Some("skill_settings_conflict"));
                    }
                }
                if let Some(entries) = &mut mcp {
                    (changed_servers, removed_servers) = replace_settings_mcp_servers(tx, entries, &current)?;
                }
                if let Some(obj) = merged.as_object_mut() {
                    obj.remove("uploaded_skills");
                }
                let auto_recall_sync = body
                    .bool_any(&[
                        "auto_recall_memory",
                        "auto_recall_memory_default",
                        "memory_auto_recall",
                    ]);
                if let Some(enabled) = auto_recall_sync {
                    merged["auto_recall_memory"] = json!(enabled);
                    tx.set_kv("assistant_memory_default", &json!({"enabled": enabled}))?;
                }
                if let Some(ret_val) = body
                    .get("retrieval_default")
                    .or_else(|| body.get("retrieval_enabled"))
                {
                    if let Some(enabled) = ret_val.as_bool() {
                        tx.set_kv("assistant_retrieval_default", &json!({"enabled": enabled}))?;
                    } else if ret_val.is_object() {
                        tx.set_kv("assistant_retrieval_default", ret_val)?;
                    }
                }
                if body.get("enable_local_dev_tools").is_none() {
                    if let Some(enabled) = body.bool_any(&["local_dev_tools_enabled"]) {
                        merged["enable_local_dev_tools"] = json!(enabled);
                    }
                }
                tx.set_kv("agent_settings", &merged)?;
                Ok(None)
            });
            if let Ok(Some(code)) = saved {
                reply(req, 409, &json!({"error":code}));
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
            invalidate_agent_settings_cache(&store, &suite.workspace_root);
            reply(req, 200, &build_agent_settings_snapshot(&store, &suite));
        }
        (Method::Get, "/api/security/policy") => {
            let cfg = load_active_config(&store);
            let snap = crate::security_policy::load_security_policy(&store, &cfg);
            let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
            reply_ok(req, &val, crypto_tok);
        }
        (Method::Patch, "/api/security/policy") | (Method::Post, "/api/security/policy") => {
            match crate::security_policy::patch_security_policy(&store, &body) {
                Ok(snap) => {
                    let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Delete, "/api/security/policy/rules") => {
            match crate::security_policy::revoke_permission_rule(&store, None) {
                Ok(snap) => {
                    let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Delete, p) if p.starts_with("/api/security/policy/rules/") => {
            let rule_id = percent_decode_path(p.trim_start_matches("/api/security/policy/rules/"));
            match crate::security_policy::revoke_permission_rule(&store, Some(&rule_id)) {
                Ok(snap) => {
                    let val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
                    reply_ok(req, &val, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Get, "/api/agent/permission_rules") => {
            let rules = store
                .get_kv("permission_rules")
                .ok()
                .flatten()
                .unwrap_or_else(|| json!([]));
            reply(req, 200, &json!({"rules": rules}));
        }
        (Method::Post, "/api/agent/permission_rules") => {
            if let Err((code, message)) =
                crate::web_api::validate_permission_rules_payload(&body, &suite.workspace_root)
            {
                reply_err_msg(req, 400, code, message, crypto_tok);
            } else if let Err(e) = store.set_kv("permission_rules", &body) {
                reply_err_msg(req, 500, "storage_error", e.to_string(), crypto_tok);
            } else {
                reply(req, 200, &json!({"ok": true}));
            }
        }
        (Method::Get, "/api/agent/tools") => {
            let flat = tool_catalog(&suite, false);
            reply(req, 200, &json!({"count": flat.len(), "tools": flat}));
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
            reply(req, 200, &json!({"enabled": enabled, "hostAllowed": true}));
        }
        (Method::Put, "/api/assistant/memory-default") => {
            let enabled = body.bool_any(&["enabled"])
                .unwrap_or(true);
            match crate::security_policy::patch_security_policy(
                &store,
                &json!({"data_boundary": {"auto_recall_memory_default": enabled}}),
            ) {
                Ok(_) => {
                    let saved = json!({"enabled": enabled, "hostAllowed": true});
                    reply_ok(req, &saved, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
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
            match crate::security_policy::patch_security_policy(
                &store,
                &json!({"data_boundary": {"retrieval_default": body}}),
            ) {
                Ok(snap) => {
                    reply_ok(req, &snap.data_boundary.retrieval_default, crypto_tok);
                }
                Err((code, message)) => {
                    let status = if code == "storage_error" { 500 } else { 400 };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }

        // --- Business Modules (Skills, Memory, Goals, Rooms, Experts, Automations, DataSources, MCP) ---
        (Method::Get, "/api/skills") | (Method::Get, "/api/automation-skills") => {
            let skills = host_skills(&store, &suite);
            reply(req, 200, &json!({"skills": skills}));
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
                    reply(req, status, &json!({"ok": false, "error": code, "message": message}));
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
                    reply(req, status, &json!({"ok": false, "error": code, "message": message}));
                }
            }
        }
        (Method::Get, "/api/tools/custom") => core_command(req, "custom_tools_list", json!({})),
        (Method::Post, "/api/tools/custom") => core_command(req, "custom_tool_create", json!({"tool": body})),
        (Method::Patch, p) if p.starts_with("/api/tools/custom/") && !p.ends_with("/test") => {
            let id = percent_decode_path(p.trim_start_matches("/api/tools/custom/").trim_matches('/'));
            core_command(req, "custom_tool_update", json!({"id": id, "tool": body}));
        }
        (Method::Delete, p) if p.starts_with("/api/tools/custom/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/tools/custom/").trim_matches('/'));
            core_command(req, "custom_tool_delete", json!({"id": id}));
        }
        (Method::Post, p) if p.starts_with("/api/tools/custom/") && p.ends_with("/test") => {
            let id = percent_decode_path(p.trim_start_matches("/api/tools/custom/").trim_end_matches("/test").trim_matches('/'));
            // HTTP callers supply tool arguments only. The host owns the workspace.
            let arguments = body.get("arguments").cloned().unwrap_or_else(|| json!({}));
            core_command(req, "custom_tool_test", json!({"id": id, "arguments": arguments}));
        }
        (Method::Get, "/api/toolsets") => core_command(req, "toolsets_list", json!({})),
        (Method::Post, "/api/toolsets") => core_command(req, "toolset_create", json!({"toolset": body})),
        (Method::Post, "/api/toolsets/import") => core_command(req, "toolset_import", json!({"bundle": body})),
        (Method::Get, p) if p.starts_with("/api/toolsets/") && p.ends_with("/export") => {
            let id = percent_decode_path(p.trim_start_matches("/api/toolsets/").trim_end_matches("/export").trim_matches('/'));
            core_command(req, "toolset_export", json!({"id": id}));
        }
        (Method::Patch, p) if p.starts_with("/api/toolsets/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/toolsets/").trim_matches('/'));
            core_command(req, "toolset_update", json!({"id": id, "toolset": body}));
        }
        (Method::Delete, p) if p.starts_with("/api/toolsets/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/toolsets/").trim_matches('/'));
            core_command(req, "toolset_delete", json!({"id": id}));
        }
        (Method::Get, "/api/settings/compaction") => {
            let pct = store.get_auto_compact_percent().unwrap_or(85);
            reply(req, 200, &json!({
                "ok": true,
                "autoCompactTriggerPercent": pct,
                "auto_compact_percent": pct,
                "defaultPercent": 85,
                "minPercent": 50,
                "maxPercent": 92
            }));
        }
        (Method::Patch, "/api/settings/compaction") => {
            let requested = body
                .u64_any(&["autoCompactTriggerPercent", "auto_compact_percent"])
                .and_then(|v| u8::try_from(v.clamp(50, 92)).ok());
            match requested {
                Some(pct) => match store.set_auto_compact_percent(pct) {
                    Ok(saved) => {
                        reply(req, 200, &json!({
                            "ok": true,
                            "autoCompactTriggerPercent": saved,
                            "auto_compact_percent": saved
                        }));
                    }
                    Err(e) => {
                        reply(req, 500, &json!({"ok": false, "error": e.to_string()}));
                    }
                },
                None => {
                    reply(req, 400, &json!({"ok": false, "error": "missing or invalid auto_compact_percent (50..=92)"}));
                }
            }
        }
        (Method::Get, "/api/memory/core-profile") => {
            let built = nola_modules::memory::build_core_profile_block(&store, None, false, 400);
            let (profile_text, items) = match built {
                Some((text, recs)) => (text, recs),
                None => (String::new(), Vec::new()),
            };
            reply(req, 200, &json!({
                "ok": true,
                "profileText": profile_text,
                "count": items.len(),
                "items": items
            }));
        }
        (Method::Post, "/api/memory/consolidate") => {
            match nola_modules::memory::MemoryWorker::run_sleep_consolidation(&store) {
                Ok(report) => {
                    reply(req, 200, &json!({
                        "ok": true,
                        "backfilledEmbeddings": report.backfilled_embeddings,
                        "mergedDuplicates": report.merged_duplicates,
                        "promotedCoreProfile": report.promoted_core_profile
                    }));
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e}));
                }
            }
        }
        (Method::Get, p) if p.starts_with("/api/memory/") && p.ends_with("/history") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/memory/")
                    .trim_end_matches("/history"),
            );
            let history = nola_modules::memory::get_memory_history_chain(&store, &id);
            reply(req, 200, &json!({
                "ok": true,
                "id": id,
                "count": history.len(),
                "history": history
            }));
        }
        (Method::Get, "/api/memory") => {
            let q = parse_query_str(query, "q").unwrap_or_default();
            let (records, items) = match crate::memory_control::active_memories(&store, &q) {
                Ok(projected) => projected,
                Err(error) => return reply(req, 500, &json!({"error":error.to_string()})),
            };
            reply(req, 200, &json!({
                "type": "memory_records",
                "limit": records.len().max(2000),
                "records": records,
                "items": items
            }));
        }
        (Method::Post, "/api/memory") => {
            let op = body.str_or(&["operation"], "create");
            let kind = match op {
                "create" => "memory_created",
                "promote" => "memory_promoted",
                "revise" => "memory_revised",
                _ => return reply_err(req, 400, "invalid_argument", crypto_tok),
            };
            match crate::memory_control::edit(&store, op, &body, &Value::Null, None) {
                Ok((item, meta)) => {
                    let record = crate::memory_control::memory_record(&item, meta.as_ref());
                    let mut result = json!({"type":kind,"record":record,"ok":true,"item":item});
                    if op == "revise" {
                        result["previous_id"] = body.get("id").unwrap_or(&body["draft"]["id"]).clone();
                    }
                    reply(req, 200, &result);
                }
                Err((code, message)) => {
                    let status = match code {
                        "memory_snapshot_conflict" => 409,
                        "memory_not_found" => 404,
                        "invalid_argument" => 400,
                        _ => 500,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }
        (Method::Delete, p) if p.starts_with("/api/memory/") => {
            let id = percent_decode_path(p.trim_start_matches("/api/memory/"));
            let expected = parse_query_str(query, "expected_updated_at");
            match crate::memory_control::delete(&store, &id, &[&json!({"expected_updated_at":expected})]) {
                Ok(deleted) => reply(req, 200, &json!({"type":"memory_deleted","ok":true,"deleted":deleted,"id":id})),
                Err((code, message)) => {
                    let status = match code {
                        "memory_snapshot_conflict" => 409,
                        "invalid_argument" => 400,
                        _ => 500,
                    };
                    reply_err_msg(req, status, code, message, crypto_tok);
                }
            }
        }

        // --- MCP Server Full CRUD ---
        (Method::Get, "/api/mcp") => {
            let servers = effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default();
            reply(req, 200, &json!({"servers": servers}));
        }
        (Method::Post, "/api/mcp") | (Method::Put | Method::Delete, _)
            if (method == Method::Post && path == "/api/mcp")
                || (method != Method::Post && path.strip_prefix("/api/mcp/")
                    .is_some_and(|id| !id.is_empty() && !id.contains('/'))) =>
        {
            let id = path.strip_prefix("/api/mcp/").map(percent_decode_path);
            let op = if method == Method::Delete { "delete" } else { "upsert" };
            let expected = body["expected_revision"].as_u64();
            match crate::mcp_control::mutate(&store, &suite, op, &body, id.as_deref(), expected) {
                Ok(deleted) if method == Method::Delete => {
                    if let Some(id) = &id {
                        mcp_manager.disconnect(id);
                    }
                    reply(req, 200, &json!({"ok":true, "deleted":deleted, "id":id}));
                }
                Ok(mut result) => {
                    if let Some(id) = result["id"].as_str() {
                        mcp_manager.evict(id);
                    }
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
            let id = val.str_any(&["id"])
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            val["id"] = json!(id);
            match suite.upsert_record("goal", &id, &val) {
                Ok(()) => {
                    reply(req, 200, &json!({"ok": true, "id": id, "goal": val}));
                }
                Err(e) => {
                    reply(req, 500, &json!({"error": e.to_string()}));
                }
            }
        }
        (Method::Get, "/api/sops") => {
            let items: Vec<Value> = suite.list_records("sop").unwrap_or_default();
            reply(req, 200, &json!({"sops": items, "items": items}));
        }
        (Method::Get, "/api/automations") | (Method::Get, "/api/scheduled-actions") => {
            let raw_items: Vec<Value> = suite.list_records("automation").unwrap_or_default();
            let mut seen_ids: HashSet<String> = HashSet::new();
            let actions: Vec<Value> = raw_items
                .iter()
                .map(|raw| crate::automation_definition::response(&store, raw))
                .filter(|rec| {
                    rec.str_any(&["id"])
                        .is_some_and(|id| !id.is_empty() && seen_ids.insert(id.to_string()))
                })
                .collect();
            reply(req, 200, &json!({
                "actions": actions,
                "executionCapabilities": {
                    "manualRun": true,
                    "scheduledDispatch": true,
                    "promptAutomations": true
                }
            }));
        }
        (Method::Post, "/api/scheduled-actions") | (Method::Post, "/api/automations") => {
            let (status, value) = crate::automation_definition::http(&store, None, "create", &body);
            reply(req, status, &value);
        }
        (Method::Patch | Method::Delete | Method::Post, p) if p.starts_with("/api/scheduled-actions/")
            && !p.ends_with("/run-now") => {
            let path = p.trim_start_matches("/api/scheduled-actions/");
            let (key, suffix) = path.split_once('/').unwrap_or((path, ""));
            let operation = match (&method, suffix) {
                (Method::Patch, "") => "patch",
                (Method::Delete, "") => "delete",
                (Method::Post, "authorize" | "approve-script") => suffix,
                _ => {
                    reply(req, 404, &json!({"error":"not_found"}));
                    return;
                }
            };
            let id = percent_decode_path(key);
            let (status, value) = crate::automation_definition::http(&store, Some(&id), operation, &body);
            reply(req, status, &value);
        }
        (Method::Post, p)
            if (p.starts_with("/api/scheduled-actions/") && p.ends_with("/run-now"))
                || (p.starts_with("/api/automations/") && p.ends_with("/trigger")) =>
        {
            let action_id = if p.starts_with("/api/automations/") {
                percent_decode_path(
                    p.trim_start_matches("/api/automations/")
                        .trim_end_matches("/trigger"),
                )
            } else {
                percent_decode_path(
                    p.trim_start_matches("/api/scheduled-actions/")
                        .trim_end_matches("/run-now"),
                )
            };
            let crypto_tok_owned = crypto_tok.map(ToString::to_string);
            let action = match suite.get_record::<Value>("automation", &action_id) {
                Ok(Some(record)) => record,
                Ok(None) => {
                    reply(req, 404, &json!({"error":"action_not_found"}));
                    return;
                }
                Err(e) => {
                    reply(req, 500, &json!({"error":e.to_string()}));
                    return;
                }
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
            if !nola_modules::scheduler::authorized(&action) {
                let code = if format == "script" { "script_not_approved" } else { "approval_required" };
                reply(req, 403, &json!({"error":code}));
                return;
            }
            let active_caps = nola_modules::automations_messaging::active_automation_approved_capabilities(
                &store,
                &action_id,
                &action,
            );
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
            let base_prompt = body
                .str_any(&["promptOverride", "prompt_override"])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    exec_spec
                        .and_then(|s| s.get("prompt"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                })
                .or_else(|| {
                    action.str_any(&["userPrompt", "prompt"])
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or("Run scheduled automation check")
                .to_string();
            let prompt = if let Some(trigger_payload) = body.get("payload").filter(|v| !v.is_null()) {
                format!("{base_prompt}\n\nTrigger payload:\n{trigger_payload}")
            } else {
                base_prompt
            };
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
            let cfg = load_active_config(&store);
            let turn_policy = crate::turn_context::resolve_turn_policy(
                &store, &cfg, Some(&conv_id), None, Some(spec_perm),
            );
            let network_allowed = turn_policy.network_allowed && active_caps.iter().any(|c| c == "network");
            if format == "script" && !turn_policy.security_policy.tool_policy.domain_policies
                .script_allowed(turn_policy.enable_local_dev_tools, &active_caps) {
                reply(req, 403, &json!({"error":"approval_required"}));
                return;
            }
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
            let display_prompt = if format == "script" { &name } else { &prompt };
            let _ = store.append_event(
                &conv_id,
                "chat_user",
                json!({"content": display_prompt, "attachments": []}),
                50_000,
            );

            let exec_result: Result<(String, &'static str), String> = if format == "script" {
                nola_modules::scheduler::execute_script(&action, &suite.workspace_root, &ws_root_path,
                    turn_policy.effective_permission_profile, network_allowed, Arc::new(AtomicBool::new(false)), 60)
                    .map(|out| (out, "action_completed"))
            } else if format == "webhook" {
                nola_modules::scheduler::deliver_webhook(action.str_or(&["url"], ""), network_allowed, json!({
                    "automationId": action_id, "name": name, "prompt": prompt,
                    "payload": body.get("payload"), "triggeredAt": now_iso,
                })).map(|out| (out, "action_completed"))
            } else {
                let mut effective_prompt = prompt.clone();
                if format == "data_source" {
                    let ds_id = action.str_or(&["url"], "").trim();
                    if !ds_id.is_empty() {
                        match nola_modules::data_sources::index_data_source(&store, ds_id) {
                            Ok(chunks) => {
                                effective_prompt.push_str(&format!(
                                    "\n\n[DataSource '{ds_id}' refreshed: {chunks} chunk(s) indexed. Use document_search with source_id='{ds_id}' to inspect the latest content.]"
                                ));
                            }
                            Err(e) => {
                                effective_prompt.push_str(&format!(
                                    "\n\n[DataSource '{ds_id}' refresh note: {e}]"
                                ));
                            }
                        }
                    }
                }
                resolve_model_route(&cfg).and_then(|route| {
                    let caller: Arc<dyn ModelCaller> =
                        Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
                    let effective_profile = turn_policy.effective_permission_profile;
                    let trusted = effective_profile == PermissionProfile::AllowAll;
                    let mut policy = EffectivePolicy::load(
                        &ws_root_path,
                        suite.user_home.as_deref(),
                        trusted,
                        Some(effective_profile),
                        network_allowed,
                    );
                    crate::web_api::apply_store_user_permission_rules(&store, &mut policy);
                    nola_modules::tool_policy::apply_grants(&mut policy, &active_caps);
                    crate::turn_context::apply_local_dev_tools_policy(
                        &mut policy,
                        turn_policy.enable_local_dev_tools,
                    );
                    crate::turn_context::apply_security_domain_policies(&mut policy, &turn_policy);
                    let hooks =
                        HookRunner::load(&ws_root_path, suite.user_home.as_deref(), trusted);
                    let reg = suite.tool_registry();
                    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller);
                    let mut ctx = ToolContext::new(&ws_root_path);
                    ctx.permission_profile = policy.profile;
                    ctx.network_allowed = network_allowed;
                    let run_cfg = AgentRunConfig {
                        session_id: Some(conv_id.clone()),
                        resume: false,
                        route,
                        frozen_system_blocks: build_frozen_system_blocks(&ws_root_path, &cfg),
                        host_capabilities: HostCapabilities {
                            interactive_user_input: false,
                            network_allowed,
                        },
                        policy,
                        hooks,
                        approval: None,
                        max_steps: 12,
                        force_tool_set: ForceToolSet::Auto,
                        stream: false,
                        json_schema: None,
                        cancel: Arc::new(AtomicBool::new(false)),
                        auto_recall_memory: turn_policy.auto_recall_memory,
                        inbox: None,
                    };
                    let res = engine
                        .run(&ctx, &effective_prompt, run_cfg, |_| {})
                        .map_err(|e| e.to_string())?;
                    Ok((res.final_text, "answered"))
                })
            };

            let (summary, terminal_kind, failure) = match exec_result {
                Ok((text, kind)) => (text, kind, None),
                Err(e) => (format!("Automation failed: {e}"), "failed", Some(e)),
            };
            let _ = store.append_event(&conv_id, "chat_assistant",
                json!({"content": &summary, "reasoning": "", "toolCalls": [], "uiSurfaces": []}), 50_000);
            let result_id = new_id();
            let mut rec = json!({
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
            if let Some(reason) = &failure { rec["failureReason"] = json!(reason); }
            if let Err(err) = store.with_write_tx(|tx| {
                nola_modules::scheduler::save_automation_result(tx, &action_id, &rec, &schedule, now_dt, failure.as_deref())
            }) {
                reply(req, 500, &json!({"error":err.to_string()}));
                return;
            }
            if let Some(ch_id) = action.str_non_empty(&["notifyChannelId", "notify_channel_id"]) {
                if suite.get_record::<Value>("automation", &action_id).ok().flatten()
                    .is_some_and(|v| v["revision"].as_i64() == Some(rev)) {
                    nola_modules::scheduler::notify_result(&suite, ch_id, &name, &summary, failure.is_some());
                }
            }
            if let Some(error) = failure {
                reply(req, 400, &json!({"error":error}));
                return;
            }
            let binding = json!({
                "occurrence_id": occ_id, "definition_revision": rev,
                "conversation_id": conv_id, "run_id": run_id
            });
            reply(req, 200, &json!({
                "success": true, "ok": true, "occurrenceId": occ_id,
                "execution": { "binding": binding },
                "receipt": { "binding": binding, "terminal": { "result": { "value": { "kind": terminal_kind } } } },
                "result": rec
            }));
        }

        // --- Data Sources (Real Usage + Real Connection Probing + Connector Presets) ---
        (Method::Get, "/api/data-sources/presets") => {
            let _ = respond_api_json(
                req,
                200,
                &json!({"presets": nola_modules::imap_source::builtin_connector_presets()}),
                crypto_tok,
            );
        }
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
                    let consumer = r.str_non_empty(&["consumer"]).unwrap_or("agent");
                    let disclosed_to_cloud = r
                        .get("disclosed_to_cloud")
                        .or_else(|| r.get("disclosedToCloud"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    json!({
                        "id": rec_id,
                        "sourceId": source_id,
                        "sourceTitle": title,
                        "consumer": consumer,
                        "purpose": summary,
                        "conversationId": conv_id,
                        "usedAt": used_at,
                        "disclosedToCloud": disclosed_to_cloud
                    })
                })
                .collect();
            reply(req, 200, &json!({"usageRecords": usage}));
        }
        (Method::Get, "/api/data-sources") => {
            let raw_items = match suite.list_records::<Value>("data_source") {
                Ok(items) => items,
                Err(_) => return reply(req, 500, &json!({"error":"storage_error"})),
            };
            let items = raw_items.iter().filter(|r| r["deleted_at_ms"].is_null())
                .map(normalize_data_source_record).collect::<Vec<_>>();
            reply(req, 200, &json!({"data_sources":items}));
        }
        (Method::Post, "/api/data-sources") => save_source(req, SourceWrite::Create),
        (Method::Patch, p)
            if p.starts_with("/api/data-sources/")
                && !p.trim_start_matches("/api/data-sources/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/data-sources/"));
            save_source(req, SourceWrite::Patch(id));
        }
        (Method::Delete, p)
            if p.starts_with("/api/data-sources/")
                && !p.trim_start_matches("/api/data-sources/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/data-sources/"));
            let value = parse_query_str(query, "expected_revision");
            let expected = match value.as_deref().map(str::parse::<u64>).transpose() {
                Ok(v) => v,
                Err(_) => return reply(req, 400, &json!({"error":"invalid_argument"})),
            };
            let (status, payload) = save_data_source(&suite, &json!({"expected_revision":expected}), SourceWrite::Delete(id))
                .unwrap_or_else(|error| (500, json!({"error":error})));
            reply(req, status, &payload);
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/index") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/data-sources/")
                    .trim_end_matches("/index"),
            );
            match nola_modules::data_sources::index_source_revision(&store, &id, body["expected_revision"].as_u64()) {
                Ok(chunks) => {
                    reply(req, 200, &json!({
                        "ok": true,
                        "sourceId": id,
                        "indexedChunks": chunks
                    }));
                }
                Err(e) => {
                    let status = if e == "revision_conflict" { 409 } else { 400 };
                    reply(req, status, &json!({"ok": false, "sourceId": id, "error": e}));
                }
            }
        }
        (Method::Post, p) if p.starts_with("/api/data-sources/") && p.ends_with("/test") => {
            let id = percent_decode_path(
                p.trim_start_matches("/api/data-sources/")
                    .trim_end_matches("/test"),
            );
            save_source(req, SourceWrite::Validate(id));
        }

        // --- Messaging Channels & Worker (Full Schema + Fail-Closed Inbound Webhook) ---
        (Method::Get, "/api/messaging-channels") => {
            let items: Vec<Value> = suite
                .list_records::<Value>("messaging_channel")
                .unwrap_or_default()
                .into_iter()
                .map(|c| normalize_messaging_channel(&store, &c))
                .collect();
            reply(req, 200, &json!({"channels": items, "items": items}));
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
                reply(req, 200, &json!({"channels": items, "ok": true}));
            } else {
                // Single channel draft object (matching `MessagingSettings.svelte` `channelReceipt`)
                let norm = persist_channel_secret_and_normalize(&store, &body);
                let id = norm["connection_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(new_id);
                if let Err(e) = suite.upsert_record("messaging_channel", &id, &norm) {
                    reply(req, 500, &json!({"error": e.to_string()}));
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
                for key in nola_modules::automations_messaging::channel_secret_vault_keys(&id) {
                    let _ = vault.delete_secret(&key);
                }
            }
            let deleted = suite
                .delete_record("messaging_channel", &id)
                .unwrap_or(false);
            reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id}));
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
                reply(req, 404, &json!({"ok": false, "error": "channel_not_found", "id": id}));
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
            let endpoint_url = norm
                .str_non_empty(&["endpoint"])
                .or_else(|| {
                    norm.get("provider_config").and_then(|pc| {
                        pc.str_non_empty(&[
                            "endpoint",
                            "webhook_url",
                            "webhookUrl",
                            "url",
                            "base_url",
                        ])
                    })
                })
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(url_str) = endpoint_url {
                use crate::model_control::endpoint::{http_client, Scope};
                let builder = match http_client(url_str, Scope::ChannelProbe, std::time::Duration::from_secs(8)) {
                    Ok(builder) => builder,
                    Err(ssrf_err) => {
                        reply(req, 400, &json!({
                            "ok": false,
                            "status": "invalid",
                            "connectivity_checked": false,
                            "error": ssrf_err,
                            "channelId": id
                        }));
                        return;
                    }
                };
                let client = match builder.build() {
                    Ok(c) => c,
                    Err(e) => {
                        reply(req, 500, &json!({
                            "ok": false,
                            "status": "unreachable",
                            "connectivity_checked": false,
                            "error": e.to_string(),
                            "channelId": id
                        }));
                        return;
                    }
                };
                match client.head(url_str).send() {
                    Ok(resp) => {
                        let code = resp.status().as_u16();
                        let reachable = resp.status().is_success()
                            || resp.status().is_redirection()
                            || code == 405;
                        if reachable {
                            reply(req, 200, &json!({
                                "ok": true,
                                "status": "verified",
                                "connectivity_checked": true,
                                "httpStatus": code,
                                "channelId": id,
                                "testedAt": Utc::now().to_rfc3339()
                            }));
                        } else {
                            reply(req, 502, &json!({
                                "ok": false,
                                "status": "unreachable",
                                "connectivity_checked": true,
                                "httpStatus": code,
                                "error": format!("endpoint returned HTTP {code}"),
                                "channelId": id,
                                "testedAt": Utc::now().to_rfc3339()
                            }));
                        }
                    }
                    Err(e) => {
                        reply(req, 502, &json!({
                            "ok": false,
                            "status": "unreachable",
                            "connectivity_checked": true,
                            "error": e.to_string(),
                            "channelId": id,
                            "testedAt": Utc::now().to_rfc3339()
                        }));
                    }
                }
            } else if has_secret || has_ref || has_provider_cfg {
                reply(req, 200, &json!({
                    "ok": true,
                    "status": "configured",
                    "connectivity_checked": false,
                    "channelId": id,
                    "testedAt": Utc::now().to_rfc3339()
                }));
            } else {
                reply(req, 400, &json!({
                    "ok": false,
                    "status": "invalid",
                    "connectivity_checked": false,
                    "error": "missing_channel_configuration",
                    "message": "Configure a webhook secret, credential, token, or endpoint URL before testing this messaging channel."
                }));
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
        (Method::Get | Method::Post, "/api/agent-rooms") => {
            let cmd = body.get("command").filter(|v| v.is_object()).unwrap_or(&body);
            let action = cmd.val_any(&["type", "action", "operation"]);
            let mut response = json!({
                "host_id": host_id, "source_store_epoch": ensure_source_store_epoch(&store),
                "executionBackends": crate::execution_backends::execution_backend_catalog()
            });
            if method == Method::Post {
                let dispatched = if body.get("command").is_some_and(Value::is_object)
                    || action.and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
                    crate::daemon::dispatch_agent_room_command(&store, &suite, &body)
                } else {
                    Ok(json!({}))
                };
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
            match crate::daemon::rooms::directory_records(&store, &suite) {
                Ok((rooms, experts)) => {
                    response["rooms"] = json!(rooms);
                    response["experts"] = Value::Array(experts);
                    response["roleTemplates"] = json!(nola_modules::rooms_peers::built_in_role_templates());
                    reply(req, 200, &response);
                }
                Err((code, err)) => reply(req, 500, &json!({"ok":false,"code":code,"error":err})),
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/agent-rooms/experts/")
                && !p
                    .trim_start_matches("/api/agent-rooms/experts/")
                    .contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/agent-rooms/experts/"));
            match crate::daemon::rooms::delete_expert_and_prune_rooms(&store, &id) {
                Ok(deleted) => reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id})),
                Err(error) => reply(req, 500, &json!({"ok": false, "code": "storage_error", "error": error.to_string()})),
            }
        }
        (Method::Delete, p)
            if p.starts_with("/api/agent-rooms/")
                && !p.trim_start_matches("/api/agent-rooms/").contains('/') =>
        {
            let id = percent_decode_path(p.trim_start_matches("/api/agent-rooms/"));
            let deleted = suite.delete_record("agent_room", &id).unwrap_or(false);
            reply(req, 200, &json!({"ok": true, "deleted": deleted, "id": id}));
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
            reply(req, 200, &json!({"command_id": id}));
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
                reply(req, 403, &json!({"error": "module_kind_forbidden", "kind": kind}));
                return;
            }
            core_command(req, "module_list", json!({"kind":kind}));
        }
        (Method::Post, p) if p.starts_with("/api/modules/") => {
            let kind = p.trim_start_matches("/api/modules/").to_string();
            if !is_allowed_module_kind(&kind) {
                reply(req, 403, &json!({"error": "module_kind_forbidden", "kind": kind}));
                return;
            }
            core_command(req, "module_upsert", json!({"kind":kind, "record":body}));
        }
        (Method::Delete, p) if p.starts_with("/api/modules/") => {
            let rest = p.trim_start_matches("/api/modules/");
            if let Some((kind, id)) = rest.split_once('/') {
                if !is_allowed_module_kind(kind) {
                    reply(req, 403, &json!({"error": "module_kind_forbidden", "kind": kind}));
                    return;
                }
                core_command(req, "module_delete", json!({"kind":kind, "id":percent_decode_path(id)}));
            } else {
                reply(req, 400, &json!({"error": "missing module id"}));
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
