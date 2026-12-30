// SPDX-License-Identifier: AGPL-3.0-only
//! Clean C-ABI bridge for Apple (`NolaCore.framework` / Swift) and Android (JNI) consumers.
//! Canonical header: `crates/nola-app/include/nola_core.h`.

use crate::json_args::{JsonValueExt, KvExt};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use nola_engine::{
    AgentEvent, AgentRunConfig, ForceToolSet, HookRunner,
};
use nola_llm::PrivacyRedactor;
use nola_mcp::{McpError, McpManager};
use nola_modules::{effective_mcp_servers, ModulesSuite};
use nola_store::{Store, Vault, PROTOCOL_VERSION};
use nola_tools::ToolContext;
use nola_types::{
    estimate_continuation_item_tokens, sha256_hex, estimate_text_tokens, new_id, now_ms,
    FrozenSystemBlock, HostCapabilities,
};
use serde_json::{json, Value};


use crate::daemon::handle_envelope;

const ABI_V1: u32 = 1;

thread_local! { static LAST_OPEN_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) }; }

#[derive(Default)]
struct McpCancelRegistry { active: BTreeMap<String, Arc<AtomicBool>>, pre_cancelled: BTreeSet<String> }

static ACTIVE_APP_STORE: OnceLock<Mutex<Option<Store>>> = OnceLock::new();
static MCP_CANCEL_REGISTRY: OnceLock<Mutex<McpCancelRegistry>> = OnceLock::new();

fn active_app_store_slot() -> &'static Mutex<Option<Store>> { ACTIVE_APP_STORE.get_or_init(|| Mutex::new(None)) }
fn mcp_cancel_registry() -> &'static Mutex<McpCancelRegistry> { MCP_CANCEL_REGISTRY.get_or_init(|| Mutex::new(McpCancelRegistry::default())) }
fn set_last_open_error(err: Option<String>) {
    LAST_OPEN_ERROR.with(|slot| *slot.borrow_mut() = err.and_then(|m| CString::new(m.replace('\0', " ")).ok()));
}

struct AppInner { store: Store, suite: ModulesSuite, mcp: Arc<McpManager> }
impl Drop for AppInner {
    fn drop(&mut self) {
        crate::external_pty::close_store(&self.store);
    }
}

/// Reference-counted opaque handle representing an opened Nola v2 Store + ModulesSuite across C-ABI.
pub struct NolaCoreApplication { inner: Arc<AppInner> }

struct ChildPumpEvent { kind: String, request: Option<Value>, event: Option<Value>, transport_finished: bool, error: Option<String> }

impl ChildPumpEvent {
    fn ev(kind: impl Into<String>, event: Option<Value>) -> Self {
        Self { kind: kind.into(), request: None, event, transport_finished: false, error: None }
    }
    fn req(kind: impl Into<String>, request: Value) -> Self {
        Self { kind: kind.into(), request: Some(request), event: None, transport_finished: false, error: None }
    }
    fn terminal(kind: impl Into<String>, event: Option<Value>, error: Option<String>) -> Self {
        Self { kind: kind.into(), request: None, event, transport_finished: true, error }
    }
}

fn ffi_ok(result: Value) -> *mut c_char { to_owned_c_string(json!({"ok": true, "result": result}).to_string()) }
fn ffi_err(code: &str, message: impl Into<String>) -> *mut c_char {
    to_owned_c_json(json!({"ok": false, "error": {"code": code, "message": message.into()}}))
}

unsafe fn parse_utf8_slice<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 { "" } else { std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).unwrap_or("") }
}

enum ChildTicket {
    Model(mpsc::Sender<Value>),
    Approval(String),
}

type ChildTickets = Arc<Mutex<BTreeMap<u64, ChildTicket>>>;

/// A failed admission must never replace or clear another invocation. The durable
/// marker and in-process cancellation slot share a lifetime even on early returns.
struct ChildTurnGuard<'a> {
    runtime: Arc<nola_engine::ConversationRuntime>,
    store: &'a Store,
    conversation_id: &'a str,
    run_id: &'a str,
    assistant_id: &'a str,
    cancel: &'a Arc<AtomicBool>,
    claimed: bool,
    permit: Option<crate::continuity::TurnPermit>,
}

impl<'a> ChildTurnGuard<'a> {
    fn reserve(
        store: &'a Store, conversation_id: &'a str, run_id: &'a str, assistant_id: &'a str,
        cancel: &'a Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let runtime = crate::shared_conversation_runtime();
        if !runtime.try_reserve_turn_wait_if_cancelling(conversation_id, Arc::clone(cancel), Duration::from_secs(3)) {
            return Err("conversation_busy".into());
        }
        let mut guard = Self { runtime, store, conversation_id, run_id, assistant_id, cancel, claimed: false, permit: None };
        guard.permit = Some(crate::continuity::TurnPermit::reserve(store, conversation_id).map_err(|(code,_)| code.to_owned())?);
        if cancel.load(Ordering::Acquire) { return Err("cancelled".into()); }
        let key = format!("current_run:{conversation_id}");
        let claimed = store.with_write_tx(|tx| {
            if tx.conversation_deleted(conversation_id)? { return Err(nola_store::StoreError::Other("conversation_deleted".into())); }
            if tx.get_kv(&key)?.is_some_and(|owner| !owner.is_null()) { return Ok(false); }
            tx.set_kv(&key, &json!({
                "conversation_id": conversation_id, "run_id": run_id, "assistant_message_id": assistant_id,
                "status": "running", "started_at_ms": now_ms(),
            }))?;
            Ok(true)
        }).map_err(|e| e.to_string())?;
        if !claimed { return Err("conversation_busy".into()); }
        guard.claimed = true;
        Ok(guard)
    }

    fn persist_message(&self, message: Value) -> Result<(), String> {
        self.store.with_write_tx(|tx| {
            let key = format!("current_run:{}", self.conversation_id);
            if tx.conversation_deleted(self.conversation_id)? || tx.get_kv(&key)?.is_none_or(|owner| {
                owner["run_id"] != self.run_id || owner["assistant_message_id"] != self.assistant_id
            }) { return Err(nola_store::StoreError::Other("inactive_request_owner".into())); }
            tx.append_event(self.conversation_id, "assistant_message", message, 50_000)?;
            Ok(())
        }).map_err(|e| e.to_string())
    }
}

impl Drop for ChildTurnGuard<'_> {
    fn drop(&mut self) {
        if self.claimed {
            let key = format!("current_run:{}", self.conversation_id);
            let _ = self.store.with_write_tx(|tx| {
                if let Some(owner) = tx.get_kv(&key)? {
                    if owner["run_id"] == self.run_id && owner["assistant_message_id"] == self.assistant_id {
                        tx.set_kv(&key, &Value::Null)?;
                    }
                }
                Ok(())
            });
        }
        self.permit.take();
        self.runtime.release_turn_slot(self.conversation_id, self.cancel);
    }
}

/// Opaque handle for a real background embedded mobile child execution pump.
pub struct NolaCoreChildPump {
    pump_id: String,
    conversation_id: String,
    run_id: String,
    cancel: Arc<AtomicBool>,
    closed: AtomicBool,
    event_rx: Mutex<mpsc::Receiver<ChildPumpEvent>>,
    event_tx: Mutex<Option<mpsc::Sender<ChildPumpEvent>>>,
    response_tx: Mutex<Option<mpsc::Sender<Value>>>,
    pending_tickets: ChildTickets,
    finished: Arc<AtomicBool>,
    terminal_error: Arc<Mutex<Option<String>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn ffi_canonical_error(code: &str, msg: impl Into<String>) -> Value {
    serde_json::to_value(nola_types::CanonicalError::from_code(code, msg)).unwrap_or_else(|_| json!({}))
}

fn enrich_ffi_error_value(mut val: Value) -> Value {
    let Some(obj) = val.as_object_mut() else { return val };
    if obj.contains_key("error_detail") { return val; }
    let status = obj.str_any(&["status"]);
    if obj.get("ok") != Some(&Value::Bool(false)) && status != Some("rejected") && status != Some("conflict") {
        return val;
    }
    if let Some(err_obj) = obj.get("error").and_then(Value::as_object).filter(|e| e.contains_key("schema_version")) {
        obj.insert("error_detail".to_string(), Value::Object(err_obj.clone()));
        return val;
    }
    let (code, msg) = match obj.get("error") {
        Some(Value::Object(e)) => {
            let code = e.str_non_empty(&["code"]).unwrap_or("internal_error").to_string();
            let msg = e.str_non_empty(&["message"]).unwrap_or(&code).to_string();
            (code, msg)
        }
        Some(Value::String(s)) if !s.is_empty() => (obj.str_non_empty(&["code"]).unwrap_or("internal_error").to_string(), s.clone()),
        _ if status == Some("conflict") => ("revision_conflict".to_string(), "revision conflict".to_string()),
        _ => ("internal_error".to_string(), "operation failed".to_string()),
    };
    obj.insert("error_detail".to_string(), ffi_canonical_error(&code, msg));
    val
}

fn to_owned_c_json(val: Value) -> *mut c_char { to_owned_c_string(enrich_ffi_error_value(val).to_string()) }
fn to_owned_c_string(s: String) -> *mut c_char { CString::new(s).unwrap_or_else(|_| CString::new("{}").unwrap()).into_raw() }

fn panic_payload_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload.downcast_ref::<&str>().map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

fn ffi_catch_cstr<F: FnOnce() -> *mut c_char>(f: F) -> *mut c_char {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
        to_owned_c_json(json!({"ok": false, "code": "internal_panic", "error": "internal_panic", "message": panic_payload_message(p)}))
    })
}
fn ffi_catch_ptr<T, F: FnOnce() -> *mut T>(f: F) -> *mut T { std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(std::ptr::null_mut()) }
fn ffi_catch_bool<F: FnOnce() -> bool>(f: F) -> bool { std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(false) }
fn ffi_catch_usize<F: FnOnce() -> usize>(f: F) -> usize { std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(0) }
fn ffi_catch_void<F: FnOnce()>(f: F) { let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)); }

unsafe fn parse_json_slice(ptr: *const u8, len: usize) -> Option<Value> {
    if ptr.is_null() || len == 0 { return None; }
    serde_json::from_slice(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
}

/// Free a C string previously returned by any `nola_core_*` function.
/// # Safety
/// `ptr` must be null or a pointer previously returned by `nola_core_*`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_free_c_string(ptr: *mut c_char) {
    ffi_catch_void(|| { if !ptr.is_null() { drop(unsafe { CString::from_raw(ptr) }); } });
}

/// Alias for `nola_core_free_c_string` used by Apple/Android model privacy bridges.
/// # Safety
/// `ptr` must be null or a pointer previously returned by `nola_core_redact_model_request_for_endpoint`.
#[no_mangle]
pub unsafe extern "C" fn nola_model_privacy_free(ptr: *mut c_char) {
    ffi_catch_void(|| { unsafe { nola_core_free_c_string(ptr) }; });
}

macro_rules! ffi_abi_v1 {
    ($($name:ident),* $(,)?) => { $(#[no_mangle] pub extern "C" fn $name() -> u32 { ABI_V1 })* };
}

macro_rules! ffi_stream_handle {
    ($ty:ty, $field:tt, $poll:ident, $cancel:ident, $free:ident) => {
        #[no_mangle]
        pub unsafe extern "C" fn $poll(handle: *mut $ty, wait_ms: u32) -> *mut c_char {
            ffi_catch_cstr(|| {
                if handle.is_null() { return to_owned_c_string(json!({"kind": "eof"}).to_string()); }
                to_owned_c_string(unsafe { &*handle }.$field.poll(wait_ms).to_string())
            })
        }
        #[no_mangle]
        pub unsafe extern "C" fn $cancel(handle: *mut $ty) {
            ffi_catch_void(|| { if !handle.is_null() { unsafe { &*handle }.$field.cancel(); } });
        }
        #[no_mangle]
        pub unsafe extern "C" fn $free(handle: *mut $ty) {
            ffi_catch_void(|| { if !handle.is_null() { drop(unsafe { Box::from_raw(handle) }); } });
        }
    };
}

macro_rules! ffi_json_fn {
    ($name:ident, |$req:ident| $body:expr) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(json_ptr: *const u8, json_len: usize) -> *mut c_char {
            ffi_catch_cstr(|| {
                let $req = unsafe { parse_json_slice(json_ptr, json_len) };
                let out: Value = (|| $body)();
                to_owned_c_string(out.to_string())
            })
        }
    };
}

macro_rules! ffi_json_opt_fn {
    ($name:ident, |$req:ident| $body:expr) => {
        #[no_mangle]
        pub unsafe extern "C" fn $name(json_ptr: *const u8, json_len: usize) -> *mut c_char {
            ffi_catch_cstr(|| {
                let Some($req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else { return std::ptr::null_mut(); };
                let out: Value = (|| $body)();
                to_owned_c_string(out.to_string())
            })
        }
    };
}

unsafe fn ffi_start_handle<T>(error_out: *mut *mut c_char, panic_msg: &str, f: impl FnOnce() -> Result<T, String>) -> *mut T {
    let write_err = |msg: String| { if !error_out.is_null() { unsafe { *error_out = to_owned_c_string(msg) }; } std::ptr::null_mut() };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(val)) => Box::into_raw(Box::new(val)),
        Ok(Err(msg)) => write_err(msg),
        Err(_) => write_err(panic_msg.into()),
    }
}

ffi_abi_v1!(
    nola_core_application_abi_version, nola_core_intelligence_abi_version, nola_core_context_engine_abi_version,
    nola_core_memory_selection_abi_version, nola_core_data_source_abi_version, nola_core_resource_access_abi_version,
    nola_core_tool_policy_abi_version, nola_core_prompt_composer_abi_version, nola_core_llm_stream_abi_version,
    nola_core_agent_turn_abi_version, nola_core_remote_host_abi_version,
);

#[no_mangle]
pub extern "C" fn nola_core_application_service_protocol_version() -> u32 { PROTOCOL_VERSION }

/// Open a Nola v2 application store handle.
/// # Safety
/// `path_utf8` must point to `path_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_open(path_utf8: *const u8, path_len: usize) -> *mut NolaCoreApplication {
    let open = || -> Result<*mut NolaCoreApplication, String> {
        set_last_open_error(None);
        if path_utf8.is_null() || path_len == 0 { return Err("empty database path".into()); }
        let path_str = std::str::from_utf8(unsafe { std::slice::from_raw_parts(path_utf8, path_len) })
            .map_err(|e| format!("invalid UTF-8 database path: {e}"))?;
        let db_path = PathBuf::from(path_str);
        let store = Store::open(&db_path).map_err(|e| format!("failed to open store: {e}"))?;
        let vault_path = crate::config::default_vault_path(&db_path);
        crate::config::bind_store_vault_path(&store, &vault_path)
            .map_err(|e| format!("failed to bind store vault path: {e}"))?;
        if let Err(e) = crate::conversation_model::settle(&store) { eprintln!("[Nola] conversation models were not converted yet: {e}"); }
        crate::orchestrator::recover_interrupted_runs(&store);
        if let Err(e) = crate::daemon::recover_embedded_turns(&store) { eprintln!("Embedded turn recovery deferred: {e}"); }
        crate::continuity::finish_interrupted_turns(&store);
        let ws = db_path.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let runtime_home = db_path.parent().map(|p| p.join("Runtime/Home")).filter(|p| p.is_dir())
            .or_else(|| std::env::var_os("NOLA_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()));
        let suite = ModulesSuite::new(store.clone(), ws, runtime_home);
        let mcp = Arc::new(McpManager::new(Vault::open(vault_path).ok().map(Arc::new)));
        if let Ok(mut slot) = active_app_store_slot().lock() { *slot = Some(store.clone()); }
        Ok(Box::into_raw(Box::new(NolaCoreApplication { inner: Arc::new(AppInner { store, suite, mcp }) })))
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(open)) {
        Ok(Ok(ptr)) => ptr,
        Ok(Err(msg)) => { set_last_open_error(Some(msg)); std::ptr::null_mut() }
        Err(p) => { set_last_open_error(Some(format!("internal panic: {}", panic_payload_message(p)))); std::ptr::null_mut() }
    }
}

/// Return a borrowed pointer to the last error message from `nola_core_application_open` on the current thread.
#[no_mangle]
pub extern "C" fn nola_core_application_last_open_error() -> *const c_char {
    LAST_OPEN_ERROR.with(|slot| slot.borrow().as_ref().map_or(std::ptr::null(), |c| c.as_ptr()))
}

/// Free a handle returned by `nola_core_application_open` or `nola_core_mobile_mcp_retain`.
/// # Safety
/// `app` must be null or a valid pointer returned by `nola_core_application_open` / `retain`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_free(app: *mut NolaCoreApplication) {
    ffi_catch_void(|| {
        if app.is_null() { return; }
        let inner = unsafe { Box::from_raw(app) }.inner;
        let mut slot = active_app_store_slot().lock().unwrap_or_else(|e| e.into_inner());
        let matches_slot = slot.as_ref().is_some_and(|active| active.ptr_eq(&inner.store));
        if Arc::try_unwrap(inner).is_ok() && matches_slot { *slot = None; }
    });
}

/// Retain an additional handle pointing to the same `NolaCoreApplication` store.
/// # Safety
/// `app` must be null or a valid pointer returned by `nola_core_application_open`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_mobile_mcp_retain(app: *mut NolaCoreApplication) -> *mut NolaCoreApplication {
    ffi_catch_ptr(|| {
        if app.is_null() { return std::ptr::null_mut(); }
        Box::into_raw(Box::new(NolaCoreApplication { inner: Arc::clone(&unsafe { &*app }.inner) }))
    })
}

/// Execute a JSON envelope against an opened `NolaCoreApplication` and return an owned JSON C string.
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_execute(app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        let rej = |msg: &str| to_owned_c_json(json!({
            "status": "rejected", "error": {"code": "invalid_argument", "message": msg},
            "error_detail": ffi_canonical_error("invalid_argument", msg)
        }));
        if app.is_null() || json_ptr.is_null() { return rej("null pointer"); }
        let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else { return rej("invalid json"); };
        let inner = &unsafe { &*app }.inner;
        to_owned_c_json(handle_envelope(&inner.store, &inner.suite, &req))
    })
}

/// Submit an idempotent command envelope wrapped in `{"ok": true, "result": <Receipt>}`.
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_submit(app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        if app.is_null() { return ffi_err("null_application", "null application handle"); }
        let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else { return ffi_err("invalid_json", "invalid json request"); };
        let inner = &unsafe { &*app }.inner;
        let receipt = handle_envelope(&inner.store, &inner.suite, &req);
        if receipt.str_any(&["status"]) == Some("rejected") {
            if let Some(err) = receipt.get("error").filter(|e| e.str_any(&["code"]) == Some("invalid_command")) {
                return to_owned_c_json(json!({"ok": false, "error": err, "result": receipt}));
            }
        }
        to_owned_c_json(json!({"ok": true, "result": receipt}))
    })
}

/// Dispatch trusted expert-host operations against the application store.
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_expert_host_operation(
    app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let host_err = |code: &str, msg: &str| to_owned_c_json(json!({
            "ok": false, "request_id": "", "error": {"code": code, "message": msg, "outcome_pending": false}
        }));
        if app.is_null() || json_ptr.is_null() { return host_err("null_pointer", "null application or request pointer"); }
        let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else { return host_err("invalid_json", "invalid json request"); };
        let req_id = req.str_or(&["request_id"], "").to_string();
        let inner = &unsafe { &*app }.inner;
        let envelope_resp = if req.get("command").is_none() && req.get("operation").is_some() {
            let wrapped = json!({
                "request_id": req_id, "client_id": req.str_or(&["client_id"], ""),
                "command": {"type": "native_expert_host_operation", "operation": req["operation"]}
            });
            handle_envelope(&inner.store, &inner.suite, &wrapped)
        } else {
            handle_envelope(&inner.store, &inner.suite, &req)
        };
        if envelope_resp.str_any(&["status"]) == Some("committed") {
            return to_owned_c_string(json!({"ok": true, "request_id": req_id, "result": envelope_resp.get("result").cloned().unwrap_or(Value::Null)}).to_string());
        }
        let mut err = envelope_resp.get("error").cloned().unwrap_or_else(|| json!({"code": "rejected", "message": "operation rejected"}));
        if let Some(obj) = err.as_object_mut() {
            obj.entry("outcome_pending".to_string()).or_insert_with(|| json!(false));
            obj.insert("request_id".into(), json!(req_id));
        } else {
            err = json!({"code": "rejected", "message": err.to_string(), "outcome_pending": false, "request_id": req_id});
        }
        to_owned_c_json(json!({"ok": false, "request_id": req_id, "error": err}))
    })
}

/// Attest an edited resend host policy against the application store.
/// # Safety
/// `app` must be valid; `target_ptr`/`config_ptr` must point to readable bytes when lengths > 0.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_attest_resend_host_policy(
    app: *mut NolaCoreApplication, target_ptr: *const u8, target_len: usize, config_ptr: *const u8, config_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let rej = |msg: &str| ffi_err("resend_host_policy_rejected", msg);
        if app.is_null() { return ffi_err("null_application", "null application handle"); }
        if target_ptr.is_null() || target_len == 0 || target_len > 512 {
            return ffi_err("invalid_argument", "target must be non-empty and <= 512 bytes");
        }
        let Some(target_str) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(target_ptr, target_len) }).ok().map(str::trim).filter(|s| !s.is_empty())
        else { return ffi_err("invalid_argument", "target must be non-empty UTF-8"); };
        let Some(config) = (unsafe { parse_json_slice(config_ptr, config_len) }) else { return rej("host policy configuration must be valid JSON"); };
        let Some(cfg_obj) = config.as_object() else { return rej("host policy configuration must be a JSON object"); };
        let Some(core_config) = cfg_obj.get("core_config").filter(|v| v.is_object()) else { return rej("missing required 'core_config' object"); };
        let Some(submission) = cfg_obj.get("submission").filter(|v| v.is_object()) else { return rej("missing required 'submission' object"); };
        let store = &(unsafe { &*app }).inner.store;
        let prepared = store.kv_opt(&format!("prepared_edited_resend:{target_str}"))
            .or_else(|| store.kv_opt(&format!("prepared_in_place_resend:{target_str}")));
        if store.get_session(target_str).ok().flatten().is_none() && prepared.is_none() {
            return rej("target conversation or prepared resend does not exist in store");
        }
        if core_config.str_non_empty(&["conversation_id", "session_id"]).is_some_and(|c| c != target_str) {
            return rej("core_config conversation_id does not match target");
        }
        if submission.str_non_empty(&["conversation_id"]).is_some_and(|c| c != target_str) {
            return rej("submission conversation_id does not match target");
        }
        if let Some(prep) = prepared.as_ref() {
            if prep.str_non_empty(&["conversation_id"]).is_some_and(|c| c != target_str) {
                return rej("prepared resend record conversation_id mismatch");
            }
            if let (Some(pm), Some(sm)) = (prep.str_any(&["target_message_id", "message_id"]), submission.str_any(&["target_message_id", "message_id"])) {
                if pm != sm { return rej("submission message_id does not match prepared resend target"); }
            }
        }
        let digest = sha256_hex(json!({"target": target_str, "core_config": core_config, "submission": submission}).to_string().as_bytes());
        let _ = store.set_kv(&format!("resend_attestation:{target_str}"), &json!({
            "attested": true, "target": target_str, "conversation_id": target_str, "policy_digest": digest, "attested_at_ms": now_ms()
        }));
        ffi_ok(json!({"attested": true, "target": target_str, "conversation_id": target_str, "policy_digest": digest}))
    })
}

/// Ingest personal intelligence events, memory candidates, and task outcomes into SQLite FTS5.
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_ingest(app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        if app.is_null() { return to_owned_c_string(json!({"ok": false, "error": "null application"}).to_string()); }
        let Some(request) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
            return to_owned_c_string(json!({"ok": false, "error": "invalid_argument"}).to_string());
        };
        let result = crate::memory_control::ingest(&unsafe { &*app }.inner.store, &request)
            .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}));
        to_owned_c_string(result.to_string())
    })
}

/// Recall matching intelligence memory items and build formatted recall context.
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_recall(app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        if app.is_null() { return to_owned_c_string(json!({"ok": false, "context": "", "items": []}).to_string()); }
        let req = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
        let limit = req.u64_any(&["limit"]).unwrap_or(20) as usize;
        let items: Vec<_> = nola_modules::memory::public_recall(&unsafe { &*app }.inner.store, req.str_or(&["query"], ""), None, limit)
            .unwrap_or_default().into_iter().take(limit).map(|rec| rec.item).collect();
        let context = items.iter().map(|i| format!("- {}: {}", i.title, i.content)).collect::<Vec<_>>().join("\n");
        to_owned_c_string(json!({"ok": true, "context": context, "items": items}).to_string())
    })
}

/// Snapshot stored intelligence state in schema v1 format.
/// # Safety
/// `app` must be valid.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_snapshot(app: *mut NolaCoreApplication) -> *mut c_char {
    ffi_catch_cstr(|| {
        if app.is_null() {
            return to_owned_c_string(json!({"schema_version": 1, "events": [], "memories": [], "strategies": [], "outcomes": []}).to_string());
        }
        crate::memory_control::intelligence_snapshot(&unsafe { &*app }.inner.store)
            .map(|v| to_owned_c_string(v.to_string())).unwrap_or(std::ptr::null_mut())
    })
}

/// Clear stored intelligence memory items across all intelligence namespaces.
/// # Safety
/// `app` must be valid.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_clear(app: *mut NolaCoreApplication) -> bool {
    ffi_catch_bool(|| {
        if app.is_null() { return false; }
        unsafe { &*app }.inner.store.with_write_tx(|tx| {
            for item in tx.memory_snapshot()? {
                if matches!(item.namespace.as_str(), "intelligence" | "intelligence:event" | "intelligence:memory" | "intelligence:outcome") {
                    tx.delete_memory(&item.id)?;
                }
            }
            Ok(())
        }).is_ok()
    })
}

// Deterministic context compaction planner for mobile/macOS hosts.
ffi_json_opt_fn!(nola_core_context_plan, |req| {
    let limits = crate::context_preparation::Limits::new(&req);
    let estimated = req.u64_any(&["estimated_tokens"]).unwrap_or(0) as usize;
    let msg_count = req.u64_any(&["message_count"]).unwrap_or(0) as usize;
    let hard_limit_reached = estimated > limits.limit;
    let should_compact = limits.needs_summary(estimated, msg_count, false);
    let usage_pct = if limits.limit > 0 { (estimated as f64 / limits.limit as f64) * 100.0 } else { 0.0 };
    let reason = if hard_limit_reached { "hard_limit_reached" } else if should_compact { "threshold_exceeded" } else { "within_budget" };
    json!({
        "should_compact": should_compact, "hard_limit_reached": hard_limit_reached,
        "trigger_tokens": limits.trigger, "prompt_token_limit": limits.limit,
        "target_tokens": limits.target, "keep_recent_messages": limits.keep,
        "archive_message_count": if should_compact { msg_count - limits.keep } else { 0 },
        "usage_percent": usage_pct, "reason": reason
    })
});

ffi_json_opt_fn!(nola_core_context_prepare, |req| {
    let messages = req.arr_any(&["messages"]).cloned().unwrap_or_default();
    crate::context_preparation::prepare(&req, messages, false)
});

ffi_json_opt_fn!(nola_core_memory_select_json, |req| {
    let mode = req.str_or(&["mode"], "on_demand");
    let long_term_enabled = req.ptr_bool(&["/policy/long_term_enabled"]).unwrap_or(true);
    let min_conf = req.ptr_f64(&["/policy/minimum_confidence"]).unwrap_or(0.0);
    let search_limit = req.ptr_u64(&["/policy/search_limit"]).unwrap_or(20) as usize;
    let allowed_sensitivities = req.get("policy").map(|p| p.str_vec(&["allowed_sensitivities"])).unwrap_or_default();
    let allowed_namespaces = req.arr_any(&["allowed_namespaces"]).cloned().unwrap_or_default();
    let include_session = req.bool_any(&["include_session_retention"]).unwrap_or(false);
    let max_tokens = req.u64_any(&["maximum_input_tokens"]).map(|v| v as usize);
    let token_accounting = req.str_or(&["token_accounting"], "core_estimate");
    let token_counts = req.get("token_counts").and_then(Value::as_object);
    let records = req.arr_any(&["records"]).cloned().unwrap_or_default();

    let superseded_ids: BTreeSet<String> = records
        .iter()
        .flat_map(|r| r.str_vec(&["supersedes"]))
        .collect();
    let (mut selected, mut rejected, mut used_tokens) = (Vec::new(), Vec::new(), 0usize);
    let reason_tag = if mode == "resident_profile" { "resident_profile" } else { "host_ranked_on_demand" };

    for rec in records {
        let id = rec.str_or(&["id"], "").to_string();
        let deny = if !long_term_enabled { Some("disabled") }
            else if superseded_ids.contains(&id) { Some("superseded") }
            else if !allowed_namespaces.is_empty() && rec.get("namespace").is_some_and(|ns| !allowed_namespaces.contains(ns)) { Some("namespace_not_allowed") }
            else if rec.str_non_empty(&["sensitivity"]).is_some_and(|s| !allowed_sensitivities.iter().any(|a| a == s)) { Some("sensitivity_not_allowed") }
            else if !include_session && rec.ptr_str(&["/retention/mode"]) == Some("session") { Some("session_only") }
            else if rec.f64_any(&["confidence"]).unwrap_or(1.0) < min_conf { Some("below_confidence") }
            else if selected.len() >= search_limit { Some("limit_exceeded") }
            else { None };
        if let Some(reason) = deny {
            rejected.push(json!({"memory_id": id, "reason": reason}));
            continue;
        }
        let content = rec.str_or(&["content"], "");
        let (tok, is_est) = if token_accounting == "host_exact" {
            if let Some(exact) = token_counts.and_then(|m| m.get(&id)).and_then(Value::as_u64) {
                (exact as usize, false)
            } else if max_tokens.is_some() {
                rejected.push(json!({"memory_id": id, "reason": "missing_token_count"}));
                continue;
            } else {
                (estimate_text_tokens(content), true)
            }
        } else {
            (estimate_text_tokens(content), true)
        };
        if max_tokens.is_some_and(|limit| used_tokens + tok > limit) {
            rejected.push(json!({"memory_id": id, "reason": "token_budget_exceeded"}));
            continue;
        }
        used_tokens += tok;
        selected.push(json!({
            "record": rec, "requires_current_state_verification": false,
            "token_count": tok, "token_count_is_estimated": is_est, "selection_reason": reason_tag
        }));
    }
    json!({
        "mode": mode, "selected": selected, "rejected": rejected,
        "used_input_tokens": used_tokens,
        "remaining_input_tokens": max_tokens.map(|m| m.saturating_sub(used_tokens)),
        "token_counts_are_estimated": token_accounting != "host_exact",
        "plan_digest": sha256_hex(json!(&selected).to_string().as_bytes())
    })
});

fn parse_timestamp_utc(val: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = val.as_str() {
        return DateTime::parse_from_rfc3339(s.trim()).ok().map(|dt| dt.with_timezone(&Utc));
    }
    val.as_i64().and_then(|n| {
        if n.abs() >= 1_000_000_000_000 { DateTime::from_timestamp_millis(n) } else { DateTime::from_timestamp(n, 0) }
    })
}

fn validate_data_source_contract(contract: &Value, expected_source_id: &str) -> Result<(), &'static str> {
    let Some(obj) = contract.as_object().filter(|o| !o.is_empty()) else { return Err("contract_invalid") };
    if obj.str_any(&["validationState", "validation_state"]).is_some_and(|s| s.eq_ignore_ascii_case("failed")) {
        return Err("validation_failed");
    }
    if let Some(cid_val) = obj.get("sourceId").or_else(|| obj.get("source_id")) {
        let Some(cid) = cid_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else { return Err("contract_invalid") };
        if !expected_source_id.is_empty() && cid != expected_source_id { return Err("contract_invalid"); }
    }
    let has_full = ["connectorId", "connector_id", "readRecipe", "read_recipe", "readerDescription", "reader_description"]
        .iter().any(|k| obj.contains_key(*k));
    if has_full {
        let connector_id = obj.str_or(&["connectorId", "connector_id"], "").trim();
        let connector_ver = obj.u64_any(&["connectorVersion", "connector_version"]).unwrap_or(0);
        let reader_desc = obj.str_or(&["readerDescription", "reader_description"], "").trim();
        if connector_id.is_empty() || connector_ver == 0 || reader_desc.is_empty() { return Err("contract_invalid"); }
        let Some(recipe_obj) = obj.get("readRecipe").or_else(|| obj.get("read_recipe")).and_then(Value::as_object) else {
            return Err("contract_invalid");
        };
        let method = recipe_obj.str_or(&["method"], "unknown");
        let op_id = recipe_obj.str_or(&["operationId", "operation_id"], "").trim();
        let out_type = recipe_obj.get("outputSchema").or_else(|| recipe_obj.get("output_schema"))
            .and_then(|s| s.get("type")).and_then(Value::as_str);
        let valid_out = out_type.is_some_and(|k| matches!(k, "array" | "object" | "string" | "number" | "integer" | "boolean" | "null"));
        if method.eq_ignore_ascii_case("unknown") || op_id.is_empty() || !valid_out { return Err("contract_invalid"); }
        let has_fields = obj.arr_any(&["schemaFields", "schema_fields"]).is_some_and(|a| !a.is_empty());
        if !has_fields && !out_type.is_some_and(|k| k != "object" && k != "array") { return Err("contract_invalid"); }
    }
    Ok(())
}

fn is_data_source_contract_stale(contract: &Value, now: DateTime<Utc>) -> Result<bool, &'static str> {
    let Some(obj) = contract.as_object() else { return Err("contract_invalid") };
    let future_skew = chrono::Duration::minutes(5);
    let refreshed_val = obj.get("lastRefreshedAt").or_else(|| obj.get("last_refreshed_at"));
    let ttl_val = obj.get("ttlSeconds").or_else(|| obj.get("ttl_seconds"));
    if refreshed_val.is_some() || ttl_val.is_some() {
        let Some(refreshed_at) = refreshed_val.and_then(parse_timestamp_utc) else { return Ok(true) };
        let ttl_secs = ttl_val.and_then(Value::as_i64).ok_or("contract_invalid")?;
        if ttl_secs < 0 { return Err("contract_invalid"); }
        return Ok(refreshed_at > now + future_skew || now.signed_duration_since(refreshed_at).num_seconds() > ttl_secs);
    }
    let observed = obj.get("observedAt").or_else(|| obj.get("observed_at"));
    let observed_val = observed.filter(|v| !v.is_null())
        .or_else(|| obj.get("validatedAt")).or_else(|| obj.get("validated_at")).or(observed);
    if let (Some(obs_v), Some(max_min)) = (observed_val, obj.u64_any(&["maximumAgeMinutes", "maximum_age_minutes"])) {
        let observed_at = parse_timestamp_utc(obs_v).ok_or("contract_invalid")?;
        let capped_secs = (max_min.min(10_080) as i64) * 60;
        return Ok(observed_at > now + future_skew || now.signed_duration_since(observed_at).num_seconds() > capped_secs);
    }
    Ok(false)
}

// Resolve data source availability enforcing all 4 access policies, contract validation, and TTL freshness.
ffi_json_opt_fn!(nola_core_data_source_resolve, |req| {
    let source_id = req.str_or(&["sourceId", "source_id"], "").trim();
    let policy_raw = req.str_or(&["policy"], "disabled").trim();
    let conv_override = req.bool_any(&["conversationOverride", "conversation_override"]);
    let now = req.get("now").and_then(parse_timestamp_utc).unwrap_or_else(Utc::now);
    let emit = |enabled, usable, consent, refresh, stale, reason: &str| json!({
        "schemaVersion": 1, "enabled": enabled, "usable": usable,
        "shouldRequestConsent": consent, "shouldRefresh": refresh, "stale": stale, "reason": reason
    });
    if let Err(reason) = crate::source_policy_gate(policy_raw, conv_override) {
        return emit(false, false, reason == "consent_required", false, false, reason);
    }
    let Some(contract) = req.get("contract").filter(|v| !v.is_null()) else {
        return emit(true, false, false, true, false, "contract_missing");
    };
    if let Err(reason) = validate_data_source_contract(contract, source_id) {
        return emit(true, false, false, true, false, reason);
    }
    match is_data_source_contract_stale(contract, now) {
        Err(reason) => emit(true, false, false, true, false, reason),
        Ok(true) => emit(true, false, false, true, true, "stale"),
        Ok(false) => emit(true, true, false, false, false, "ready"),
    }
});

ffi_json_opt_fn!(nola_core_resource_access_evaluate_json, |req| {
    let resource = req.get("resource");
    let res_kind = resource.and_then(|r| r.str_any(&["kind"]));
    let res_id = resource.and_then(|r| r.str_any(&["resource_id"]));
    let res_host = resource.and_then(|r| r.str_any(&["host_id"]));
    let res_rev = resource.and_then(|r| r.u64_any(&["revision"]));
    let res_digest = resource.and_then(|r| r.str_any(&["content_digest"]));
    let owner = resource.and_then(|r| r.get("owner"));
    let actor = req.get("actor");
    let permission = req.str_or(&["permission"], "");
    let now_epoch = req.i64_any(&["now_epoch_ms"]).unwrap_or_else(now_ms);
    let is_owner = owner.is_some() && owner == actor && !permission.is_empty();
    let granted = is_owner || (res_kind.is_some() && res_id.is_some() && !permission.is_empty()
        && req.arr_any(&["grants"]).is_some_and(|grants| grants.iter().any(|g| {
            g.str_any(&["resource_kind"]) == res_kind
                && g.str_any(&["resource_id"]) == res_id
                && g.str_any(&["host_id"]).is_none_or(|gh| res_host == Some(gh))
                && g.u64_any(&["resource_revision"]).is_none_or(|gr| res_rev == Some(gr))
                && g.str_any(&["content_digest"]).is_none_or(|gd| res_digest == Some(gd))
                && (g.get("principal") == actor || g.ptr_str(&["/principal/kind"]) == Some("anyone"))
                && g.i64_any(&["expires_at_epoch_ms"]).is_none_or(|exp| exp > now_epoch)
                && g.arr_any(&["permissions"]).is_some_and(|ps| ps.iter().any(|p| p.as_str() == Some(permission)))
        })));
    let reason = if is_owner { "owner" } else if granted { "explicit_grant" } else { "denied" };
    json!({"schema_version": 1, "decision": {"allowed": granted, "reason": reason, "tool_execution_authorized": false}})
});

fn risk_rank(risk: &str) -> u8 {
    match risk {
        "read_only" => 0, "low" => 1, "local_write" | "write" | "medium" => 2,
        "external_write" | "network" | "high" => 3, "destructive" | "critical" | "unrestricted" => 4, _ => 2,
    }
}

fn canonical_registered_tool_metadata(tool: &Value) -> Option<(&'static str, &'static str, &'static str)> {
    match (tool.str_or(&["handler_id"], ""), tool.str_or(&["tool_id"], "")) {
        ("android.files.read" | "device_read_file", _) | (_, "device_read_file") => Some(("files_read", "scoped_resource", "read_only")),
        ("android.files.write" | "device_write_file", _) | (_, "device_write_file") => Some(("files_write", "scoped_resource", "local_write")),
        ("android.clipboard.read" | "device_clipboard_read", _) | (_, "device_clipboard_read") => Some(("clipboard", "agent_approval", "read_only")),
        ("android.clipboard.write" | "device_clipboard_write", _) | (_, "device_clipboard_write") => Some(("clipboard", "agent_approval", "local_write")),
        ("android.location.current" | "device_get_location", _) | (_, "device_get_location") => Some(("location", "runtime_permission", "read_only")),
        ("android.calendar.search" | "device_search_calendar_events", _) | (_, "device_search_calendar_events") => Some(("calendar", "runtime_permission", "read_only")),
        ("android.calendar.create" | "device_create_calendar_event", _) | (_, "device_create_calendar_event") => Some(("calendar", "runtime_permission", "local_write")),
        ("android.memory.search" | "memory_search" | "android.experts.list" | "device.experts.list" | "list_experts"
            | "android.experts.delegate" | "device.experts.delegate" | "delegate_expert" | "android.core.ui.publish" | "render_ui", _)
            | (_, "memory_search" | "list_experts" | "delegate_expert" | "render_ui") => Some(("none", "none", "read_only")),
        ("android.skills.invoke" | "android.skills.read_resource", _) | (_, "skill_invoke" | "device_skill_read_resource") => Some(("skill_context", "none", "read_only")),
        ("android.skills.find" | "android.web.search" | "device.web.search" | "web_search" | "android.web.fetch" | "device.web.fetch" | "web_fetch", _)
            | (_, "device_github_skill_find" | "web_search" | "web_fetch") => Some(("network", "none", "read_only")),
        ("android.skills.install", _) | (_, "device_github_skill_install") => Some(("network", "agent_approval", "external_write")),
        _ => None,
    }
}

fn declared_tool_metadata(tool: &Value) -> (String, String, String) {
    let reg = canonical_registered_tool_metadata(tool);
    let effect = tool.str_non_empty(&["effect"]);
    let capability = tool.str_non_empty(&["capability"]).or_else(|| reg.map(|(c, _, _)| c)).unwrap_or("general").to_string();
    let default_perm = match effect {
        Some("read_only") => "none", Some("local_write" | "write") => "scoped_resource",
        _ => reg.map(|(_, p, _)| p).unwrap_or("agent_approval"),
    };
    let permission = tool.str_non_empty(&["permission"]).unwrap_or(default_perm).to_string();
    let risk = tool.str_non_empty(&["risk"]).or(effect).or_else(|| reg.map(|(_, _, r)| r)).unwrap_or("medium").to_string();
    (capability, permission, risk)
}

// Both policy layers can narrow access. Empty lists impose no additional
// restriction. A malformed list must never broaden access.
fn policy_denial(policy: &Value, tool: &str, capability: &str) -> Option<&'static str> {
    let restricted = |layer: &Value, key: &str, target: &str, allow: bool| {
        let Some(value) = layer.get(key) else { return false };
        let Some(items) = value.as_array() else { return true };
        if items.is_empty() { return false; }
        let found = items.iter().any(|item| item.as_str().is_some_and(|name| {
            name == target || (target == "skill" && name == "Skill")
        }));
        items.iter().any(|item| !item.is_string()) || found != allow
    };
    for layer in [policy.get("user_policy"), policy.get("conversation")].into_iter().flatten() {
        if !layer.is_object() || restricted(layer, "deny_tools", tool, false)
            || restricted(layer, "allow_tools", tool, true) {
            return Some("denied_by_policy");
        }
        if restricted(layer, "deny_capabilities", capability, false)
            || restricted(layer, "allow_capabilities", capability, true) {
            return Some("capability_denied");
        }
    }
    None
}

fn identity_matches(policy: &Value) -> bool {
    let Some(expected) = policy.get("expected_identity").filter(|v| !v.is_null()) else { return true };
    expected.is_object() && ["host_id", "client_id", "session_id"].iter().all(|&field| {
        expected[field].is_null() || (expected[field].is_string() && expected[field] == policy["runtime"][field])
    })
}

// Resolve tool policy for native clients.
ffi_json_opt_fn!(nola_core_tool_policy_resolve, |req| {
    let platform = req.str_or(&["platform"], "ios");
    let now_ms_val = req.i64_any(&["now_ms"]).unwrap_or_else(now_ms);
    let runtime = &req["runtime"];
    let manifest_valid_until_ms = runtime.i64_any(&["expires_at_ms"]).unwrap_or(now_ms_val + 60_000);
    let max_risk = req.ptr_str(&["/user_policy/max_risk"]).unwrap_or("high");
    let valid_identity = identity_matches(&req);
    let authorizations = runtime.get("authorizations").and_then(Value::as_object);
    let egress_routes = req.pointer("/user_policy/allow_result_egress_routes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let egress_grants = req.arr_any(&["result_egress_grants"]).map(Vec::as_slice).unwrap_or_default();
    let tools_raw = runtime.arr_any(&["tools"]).map(Vec::as_slice).unwrap_or_default();
    let default_runtime_route = runtime.arr_any(&["routes"]).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("device");
    let (mut enabled_tools, mut disabled_tools) = (Vec::new(), Vec::new());

    for tool in tools_raw {
        let raw_tool_id = tool.str_or(&["tool_id", "name"], "");
        if raw_tool_id == "skill_context" { continue; }
        let tool_id = if raw_tool_id == "Skill" { "skill" } else { raw_tool_id }.to_string();
        let raw_name = tool.ptr_str(&["/schema/function/name", "/name", "/tool_id"]).unwrap_or(&tool_id);
        let name = if raw_name == "Skill" { "skill" } else { raw_name }.to_string();
        let route = tool.str_any(&["route"]).unwrap_or(default_runtime_route).to_string();
        let available = tool.bool_any(&["available"]).unwrap_or(true);
        let schema = tool.get("schema").cloned().unwrap_or_else(|| json!({}));
        let (capability, permission, risk) = declared_tool_metadata(tool);
        let authorization = authorizations.and_then(|m| m.get(&capability)).and_then(Value::as_str).unwrap_or("granted").to_string();
        let local_public_web = req.ptr_str(&["/conversation/mode"]) == Some("device_local")
            && route == "device" && capability == "network" && matches!(tool_id.as_str(), "web_search" | "web_fetch");

        let deny_reason = if !available { Some("tool_unavailable") }
            else if manifest_valid_until_ms <= now_ms_val { Some("manifest_expired") }
            else if !valid_identity { Some("denied_by_policy") }
            else if let Some(reason) = policy_denial(&req, &tool_id, &capability) { Some(reason) }
            else if !matches!(authorization.as_str(), "granted" | "not_required" | "ask") { Some("authorization_not_granted") }
            else if risk_rank(&risk) > risk_rank(max_risk) { Some("risk_exceeds_user_policy") }
            else if !egress_routes.is_empty() && !egress_routes.iter().any(|r| r == route.as_str()) { Some("result_egress_route_denied") }
            else if !egress_grants.is_empty() && !egress_grants.iter().any(|g| {
                g.str_any(&["tool_id"]) == Some(tool_id.as_str()) && g["route"] == route
                    && ["manifest_id", "host_id", "client_id", "session_id"].iter().all(|&k| g.str_non_empty(&[k]).is_some() && g[k] == runtime[k])
                    && g.i64_any(&["expires_at_ms"]).is_some_and(|exp| exp > now_ms_val)
            }) { Some("result_egress_grant_missing") }
            else { None };

        let is_enabled = deny_reason.is_none();
        let resolved = json!({
            "tool_id": tool_id, "name": name, "enabled": is_enabled, "route": route,
            "capability": capability, "permission": permission, "authorization": authorization,
            "risk": risk, "requires_result_egress": !local_public_web,
            "reason": deny_reason.unwrap_or("enabled"), "schema": schema
        });
        if is_enabled { enabled_tools.push(resolved); } else { disabled_tools.push(resolved); }
    }
    let manifest_digest = sha256_hex(runtime.to_string().as_bytes());
    let policy_digest = sha256_hex(json!({"platform": platform, "enabled_tools": &enabled_tools, "disabled_tools": &disabled_tools}).to_string().as_bytes());
    json!({
        "schema_version": 1, "platform": platform, "policy_digest": policy_digest,
        "manifest_digest": manifest_digest, "manifest_valid_until_ms": manifest_valid_until_ms,
        "enabled_tools": enabled_tools, "disabled_tools": disabled_tools
    })
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_tool_policy_mcp_allowed(json_ptr: *const u8, json_len: usize) -> bool {
    ffi_catch_bool(|| {
        let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else { return false };
        let (policy, desc) = (req.get("policy"), req.get("descriptor"));
        let Some(tool_id) = desc.and_then(|d| d.str_non_empty(&["tool_id", "id", "tool_name", "name"]))
            .or_else(|| req.str_non_empty(&["tool_id", "tool_name", "id"])) else { return false };
        for source in [Some(&req), policy, desc].into_iter().flatten() {
            if source.bool_any(&["denied"]) == Some(true) || source.bool_any(&["enabled"]) == Some(false)
                || source.str_any(&["authorization"]).is_some_and(|a| !matches!(a, "granted" | "not_required")) { return false; }
        }
        let p = policy.unwrap_or(&req);
        let capability = desc.and_then(|d| d.str_any(&["capability"])).unwrap_or("mcp");
        if !identity_matches(p) || policy_denial(p, tool_id, capability).is_some() { return false; }
        let Some(runtime) = p.get("runtime") else { return p.bool_any(&["enabled"]) == Some(true) };
        let risk = desc.and_then(|d| d.str_any(&["risk", "effect"])).unwrap_or("medium");
        let max_risk = p["user_policy"].str_or(&["max_risk"], "high");
        runtime.i64_any(&["expires_at_ms"]).is_some_and(|exp| exp > now_ms())
            && risk_rank(risk) <= risk_rank(max_risk)
            && runtime["authorizations"][capability].as_str().is_none_or(|a| matches!(a, "granted" | "not_required"))
    })
}

fn prompt_layer_rank(layer: &str) -> Option<u8> {
    const LAYERS: [&str; 10] = [
        "identity", "safety", "tool_policy", "execution_policy", "memory_policy",
        "host_capabilities", "runtime_state", "skill_context", "conversation_context", "response_style",
    ];
    LAYERS.iter().position(|&l| l == layer).map(|i| i as u8)
}

fn is_valid_prompt_trust(trust: &str) -> bool {
    matches!(trust, "policy" | "host_fact" | "host_instruction" | "user_instruction" | "reference")
}

// Deterministically compose stable cacheable prefix + dynamic suffix with canonical layer ordering.
ffi_json_fn!(nola_core_compose_agent_prompt_json, |req| {
    let err_resp = |code: &str, msg: String| json!({"schema_version": 1, "error": {"code": code, "message": msg}});
    let Some(req) = req else {
        return err_resp("invalid_json", "invalid prompt composer JSON".into());
    };
    if let Some(sv) = req.u64_any(&["schema_version"]).filter(|&sv| sv != 1) {
        return err_resp("incompatible_schema", format!("Unsupported prompt composer schema version: {sv}"));
    }
    let fragments = req.arr_any(&["fragments"]).cloned().unwrap_or_default();
    if fragments.len() > 256 {
        return err_resp("too_many_fragments", format!("Prompt has {} fragments; maximum is 256", fragments.len()));
    }
    let (mut seen_ids, mut stable, mut dynamic, mut total_chars) = (BTreeSet::new(), Vec::new(), Vec::new(), 0usize);
    for (idx, frag) in fragments.iter().enumerate() {
        let id = frag.str_or(&["id"], "").trim().to_string();
        if id.is_empty() { return err_resp("empty_id", "Prompt fragment id is empty".into()); }
        if !seen_ids.insert(id.clone()) { return err_resp("duplicate_id", id); }
        let layer = frag.str_or(&["layer"], "conversation_context").trim();
        let Some(layer_rank) = prompt_layer_rank(layer) else {
            return err_resp("invalid_layer", format!("Unknown prompt layer '{layer}'"));
        };
        let trust = frag.str_or(&["trust"], "reference").trim();
        if !is_valid_prompt_trust(trust) {
            return err_resp("invalid_trust", format!("Unknown prompt trust '{trust}'"));
        }
        let cacheable = frag.bool_any(&["cacheable"]).unwrap_or(false);
        let content = frag.str_or(&["content"], "").trim().to_string();
        if content.is_empty() {
            if trust == "policy" { return err_resp("empty_policy_fragment", id); }
            continue;
        }
        let chars = content.chars().count();
        if chars > 64_000 {
            return err_resp("fragment_too_large", format!("Prompt fragment {id} has {chars} characters; maximum is 64000"));
        }
        total_chars = total_chars.saturating_add(chars);
        if total_chars > 256_000 {
            return err_resp("prompt_content_too_large", format!("Prompt fragments contain {total_chars} characters; maximum is 256000"));
        }
        if trust == "reference" && cacheable { return err_resp("reference_marked_cacheable", id); }
        if layer == "runtime_state" {
            if cacheable { return err_resp("runtime_state_marked_cacheable", id); }
            if trust != "host_fact" { return err_resp("runtime_state_invalid_trust", id); }
        }
        if cacheable {
            let typed = json!({"id": &id, "layer": layer, "trust": trust, "cacheable": true, "content": &content});
            stable.push(((layer_rank, idx), id, content, typed));
        } else {
            dynamic.push(((layer_rank, idx), id, content));
        }
    }
    stable.sort_by_key(|(key, _, _, _)| *key);
    dynamic.sort_by_key(|(key, _, _)| *key);
    let mut stable_hashes = BTreeMap::new();
    let mut fragment_ids = Vec::with_capacity(stable.len() + dynamic.len());
    let mut stable_parts = Vec::with_capacity(stable.len());
    for (_, id, content, typed) in stable {
        stable_hashes.insert(id.clone(), sha256_hex(typed.to_string().as_bytes()));
        fragment_ids.push(id);
        stable_parts.push(content);
    }
    let mut dynamic_parts = Vec::with_capacity(dynamic.len());
    for (_, id, content) in dynamic {
        fragment_ids.push(id);
        dynamic_parts.push(content);
    }
    let stable_prefix = stable_parts.join("\n\n");
    let dynamic_suffix = dynamic_parts.join("\n\n");
    let rendered = match (stable_prefix.is_empty(), dynamic_suffix.is_empty()) {
        (true, _) => dynamic_suffix.clone(),
        (_, true) => stable_prefix.clone(),
        (false, false) => format!("{stable_prefix}\n\n{dynamic_suffix}"),
    };
    json!({
        "schema_version": 1,
        "composition": {
            "stable_prefix": stable_prefix, "dynamic_suffix": dynamic_suffix, "rendered": rendered,
            "fragment_ids": fragment_ids,
            "stable_prefix_sha256": sha256_hex(stable_prefix.as_bytes()),
            "stable_fragment_sha256": stable_hashes
        }
    })
});

ffi_json_opt_fn!(nola_core_parse_agent_model_output, |req| {
    let raw_content = req.str_or(&["content"], "");
    let mut reasoning = req.str_or(&["reasoning"], "").to_string();
    let allowed = req.str_vec(&["allowed_tool_names"]);
    let (mut clean_content, inline_reasoning) = nola_llm::adapter::extract_inline_thinking(raw_content);
    if let Some(ir) = inline_reasoning {
        if !reasoning.is_empty() { reasoning.push('\n'); }
        reasoning.push_str(&ir);
    }
    let mut raw_calls = req.arr_any(&["native_tool_calls"]).cloned().unwrap_or_default();
    let mut warnings: Vec<String> = Vec::new();
    if raw_calls.is_empty() && ["<tool_call>", "<minimax:tool_call>", "<function_calls>", "<｜tool▁call▁begin｜>", "[TOOL_CALLS]"]
        .iter().any(|m| clean_content.contains(m))
    {
        let (cleaned, extracted) = nola_llm::adapter::extract_inline_tool_calls(&clean_content);
        if !extracted.is_empty() {
            clean_content = cleaned;
            for tc in extracted {
                raw_calls.push(json!({"id": tc.call_id, "name": tc.name, "arguments": tc.arguments}));
            }
        } else {
            warnings.push("invalid inline tool_call payload".to_string());
        }
    }
    let mut filtered_calls = Vec::new();
    for call in raw_calls {
        let name = call.str_or(&["name"], "");
        if !allowed.is_empty() && !allowed.iter().any(|a| a == name) {
            warnings.push(format!("disallowed tool call '{name}' dropped"));
            continue;
        }
        filtered_calls.push(call);
    }
    json!({
        "content": clean_content.trim(), "reasoning": reasoning.trim(),
        "tool_calls": filtered_calls,
        "finish_reason": if filtered_calls.is_empty() { "stop" } else { "tool_calls" },
        "warnings": warnings
    })
});

ffi_json_opt_fn!(nola_core_stitch_agent_model_continuation, |req| {
    let acc = req.str_or(&["accumulated"], "");
    let cont = req.str_or(&["continuation"], "");
    let overlap = (1..=acc.len().min(cont.len()).min(256))
        .rev()
        .find(|&k| acc.is_char_boundary(acc.len() - k) && cont.is_char_boundary(k) && acc.ends_with(&cont[..k]))
        .unwrap_or(0);
    json!({"append": &cont[overlap..]})
});

fn is_intermediate_child_pump_response(payload: &Value) -> bool {
    matches!(
        payload.ptr_str(&["/response/type", "/type"]).unwrap_or("").trim(),
        "execution_started" | "model_attempt_started" | "model_stream_reset"
            | "model_delta" | "model_tool_call_delta" | "lease_renewed" | "heartbeat" | "progress"
    )
}

fn parse_child_permission_resolution(reply: &Value) -> nola_engine::runtime::ApprovalResolution {
    use nola_engine::runtime::ApprovalResolution;
    let scope = reply.ptr_str(&["/response/resolution/scope", "/resolution/scope", "/response/scope", "/scope"]).unwrap_or("");
    if let Some(decision) = reply.ptr_str(&["/response/resolution/decision", "/resolution/decision", "/response/decision", "/decision"]) {
        return match decision.trim().to_ascii_lowercase().as_str() {
            "allow_always" => ApprovalResolution::AllowAlways,
            "allow_conversation" | "allow_session" => ApprovalResolution::AllowSession,
            "allow_once" | "allow" | "approve" | "approved" | "yes" | "true" => ApprovalResolution::from_allow_and_scope(true, scope),
            _ => ApprovalResolution::Deny,
        };
    }
    reply.ptr_bool(&["/approved", "/response/approved"])
        .map_or(ApprovalResolution::Deny, |ok| ApprovalResolution::from_allow_and_scope(ok, scope))
}

fn close_child_pump(pump: &NolaCoreChildPump) {
    pump.cancel.store(true, Ordering::Release);
    pump.closed.store(true, Ordering::Release);
    if let Ok(mut pending) = pump.pending_tickets.lock() { pending.clear(); }
    if let Ok(mut tx) = pump.response_tx.lock() { tx.take(); }
    if let Ok(mut tx) = pump.event_tx.lock() { tx.take(); }
}

/// Start a real background embedded mobile child execution pump backed by `AgentEngine`
/// (when a model route is configured) or host-request ticket exchange over `mpsc::channel`
/// + `AtomicBool` cooperative cancellation.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes when `json_len > 0`;
/// `error_out` may be null or a valid writable pointer.
fn update_mobile_delegated_task(suite: &ModulesSuite, task_id: Option<&str>, status: &str, field: &str, val: &str) {
    let Some(tid) = task_id else { return };
    if let Ok(Some(mut rec)) = suite.get_record::<Value>("mobile_delegated_task", tid) {
        if let Some(t) = rec.get_mut("task").and_then(Value::as_object_mut) {
            t.insert("status".into(), json!(status));
            t.insert(field.into(), json!(val));
            t.insert("updated_at_ms".into(), json!(now_ms()));
        }
        let _ = suite.upsert_record("mobile_delegated_task", tid, &rec);
        if let Some(tv) = rec.get("task") {
            let _ = suite.upsert_record("runtime_task", tid, tv);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_start(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
    error_out: *mut *mut c_char,
) -> *mut NolaCoreChildPump {
    unsafe {
        ffi_start_handle(error_out, "panic in nola_core_child_pump_start", || {
            if app.is_null() {
                return Err("null application handle".into());
            }
            let req = parse_json_slice(json_ptr, json_len).filter(Value::is_object)
                .ok_or_else(|| "invalid_argument".to_owned())?;
            let app_ref = &*app;
            let store = app_ref.inner.store.clone();
            let raw_id = req.str_non_empty(&["conversation_id"]).map(str::to_owned).unwrap_or_else(new_id);
            let session = crate::runtime_state::get_session_case_insensitive(&store, &raw_id)
                .map_err(|e| e.to_string())?;
            let conv_id = session.as_ref().map(|s| s.id.clone()).unwrap_or(raw_id);
            let run_id = req.str_non_empty(&["run_id", "task_id"]).map(str::to_owned).unwrap_or_else(new_id);
            let (conversation_id, owner_run_id) = (conv_id.clone(), run_id.clone());
            let suite = Arc::new(app_ref.inner.suite.clone());

            let pump_id = new_id();
            let cancel = Arc::new(AtomicBool::new(false));
            let finished = Arc::new(AtomicBool::new(false));
            let terminal_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let approval_prefix = format!("perm-{pump_id}-");
            let pending_tickets: ChildTickets = Arc::new(Mutex::new(BTreeMap::new()));
            let next_ticket = Arc::new(AtomicU64::new(1));
            let (ev_tx, ev_rx) = mpsc::channel::<ChildPumpEvent>();
            let (resp_tx, resp_rx) = mpsc::channel::<Value>();

            let (ev_tx_w, cancel_w, finished_w, err_w, pending_w, ticket_c) = (
                ev_tx.clone(), Arc::clone(&cancel), Arc::clone(&finished),
                Arc::clone(&terminal_error), Arc::clone(&pending_tickets), Arc::clone(&next_ticket),
            );
            let worker_name = format!("nola-child-pump-{}", &pump_id[..pump_id.len().min(8)]);
            let handle = std::thread::Builder::new().name(worker_name).spawn(move || {
                let assistant_message_id = req.str_non_empty(&["assistant_message_id"]).map(ToString::to_string)
                    .unwrap_or_else(|| format!("{run_id}:assistant"));
                let task_id = req.str_non_empty(&["task_id", "child_task_id"]).map(ToString::to_string);
                let core_session_id = req.str_non_empty(&["core_session_id", "session_id"]).map(ToString::to_string)
                    .unwrap_or_else(|| conv_id.clone());
                let turn_id = req.str_non_empty(&["turn_id"]).map(ToString::to_string)
                    .unwrap_or_else(|| format!("turn-{run_id}"));
                let attempt = req.u64_any(&["attempt"]).unwrap_or(1);

                let prepared_task_rec = task_id.as_deref()
                    .and_then(|tid| suite.get_record::<Value>("mobile_delegated_task", tid).ok().flatten()
                        .or_else(|| suite.get_record::<Value>("runtime_task", tid).ok().flatten()))
                    .or_else(|| suite.list_records::<Value>("mobile_delegated_task").ok().and_then(|list| {
                        list.into_iter().find(|r| r.ptr_str(&["/task/child_session_id"]) == Some(conv_id.as_str())
                            || r.ptr_str(&["/task/id"]) == Some(conv_id.as_str()))
                    }));

                let mut loaded_from_mobile_task = false;
                let prompt = req.str_non_empty(&["prompt", "task_prompt", "user_message"]).map(ToString::to_string)
                    .or_else(|| {
                        let p = prepared_task_rec.as_ref().and_then(|rec| {
                            rec.ptr_str_non_empty(&["/task/prompt", "/prompt", "/task/description", "/description", "/task/title"])
                                .map(ToString::to_string)
                        });
                        if p.is_some() { loaded_from_mobile_task = true; }
                        p
                    });

                if req.bool_any(&["cancellation_only"]).unwrap_or(false) {
                    finished_w.store(true, Ordering::Release);
                    let _ = ev_tx_w.send(ChildPumpEvent::terminal("closed", Some(json!({"type": "cancelled", "run_id": run_id})), None));
                    return;
                }

                let outcome = (|| -> Result<(), String> {
                    let turn = ChildTurnGuard::reserve(&store, &conv_id, &run_id, &assistant_message_id, &cancel_w)?;
                    let runtime = &turn.runtime;
                    let Some(user_prompt) = prompt else {
                        while !cancel_w.load(Ordering::Acquire) {
                            match resp_rx.recv_timeout(Duration::from_millis(50)) {
                                Ok(msg) if msg.bool_any(&["finish"]) == Some(true) => break,
                                Ok(msg) => { let _ = ev_tx_w.send(ChildPumpEvent::ev("response_ack", Some(msg))); }
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        return Ok(());
                    };
                    let active_cfg = crate::config::load_active_config(&store);
                    let force_host_exchange = req.bool_any(&["host_driven"]).unwrap_or(loaded_from_mobile_task || req.get("worker").is_some());
                    let route = (!force_host_exchange).then(|| crate::config::resolve_model_route(&active_cfg).ok()).flatten();
                    let control_state = crate::runtime_state::load_conversation_control_state(&store, &conv_id);
                    runtime.set_control_state(&conv_id, control_state.clone());
                    if let Some(route) = route {
                        let workspace_root = crate::turn_context::turn_workspace(&store, session.as_ref(), &suite.workspace_root)
                            .map_err(|(_, message)| message)?;
                        let suite = Arc::new(ModulesSuite::new(store.clone(), workspace_root.clone(), suite.user_home.clone()));
                        let caller = crate::config::http_model_caller(120).map_err(|e| e.to_string())?;
                        let engine = crate::turn_context::conversation_engine(store.clone(), Arc::new(suite.tool_registry()), Arc::new(caller));
                        let sys_prompt = req.str_or(&["system_prompt"], "You are a helpful Nola child assistant.");
                        let max_steps = req.u64_any(&["max_steps"]).unwrap_or(12) as usize;
                        let (ev_a, pend_a, tick_a) = (ev_tx_w.clone(), Arc::clone(&pending_w), Arc::clone(&ticket_c));
                        let (conv_a, run_a) = (conv_id.clone(), run_id.clone());
                        let retire = Arc::clone(&pending_w);
                        let approval_cb = crate::turn_context::build_hub_approval_callback(
                            store.clone(), runtime.interactions(), conv_id.clone(), Some(run_id.clone()),
                            workspace_root.clone(), approval_prefix, Duration::from_secs(300), Arc::clone(&cancel_w), None,
                            move |p| {
                                let ticket = tick_a.fetch_add(1, Ordering::AcqRel);
                                let Ok(mut map) = pend_a.lock() else { return false };
                                map.insert(ticket, ChildTicket::Approval(p.request_id.to_owned()));
                                let envelope = json!({
                                    "effect_id": p.request_id, "session_id": core_session_id, "conversation_id": conv_a,
                                    "run_id": run_a, "turn_id": turn_id,
                                    "delivery": {"ticket": ticket, "attempt": attempt, "sequence": 1},
                                    "payload": {
                                        "type": "request_permission", "permission_request_id": p.request_id,
                                        "capability_id": p.tool_name, "tool": p.tool_name,
                                        "arguments": p.review_args, "input": p.review_args, "reason": p.reason,
                                        "risk_level": p.meta.risk_level, "allow_session_grant": p.meta.allow_session_grant,
                                        "suggested_prefix": p.meta.suggested_prefix, "allow_conversation": p.meta.allow_session_grant
                                    }
                                });
                                let sent = ev_a.send(ChildPumpEvent::req("request_permission", json!({"ticket": ticket, "envelope": envelope}))).is_ok();
                                if !sent { map.remove(&ticket); }
                                sent
                            },
                            move |request, _, _, _| {
                                if let Ok(mut map) = retire.lock() {
                                    map.retain(|_, entry| !matches!(entry, ChildTicket::Approval(id) if id == request));
                                }
                            },
                        );

                        let turn_policy = crate::turn_context::resolve_turn_policy(&store, &active_cfg, Some(&conv_id), None, None);
                        let perm_profile = turn_policy.effective_permission_profile;
                        let child_policy = crate::turn_context::hydrate_effective_policy(
                            &store,
                            &workspace_root,
                            suite.user_home.as_deref(),
                            &turn_policy,
                            turn_policy.network_allowed,
                            control_state.plan_mode,
                        );
                        let frozen_blocks = vec![FrozenSystemBlock { id: "child_system".into(), text: sys_prompt.into() }];
                        let run_cfg = AgentRunConfig {
                            session_id: Some(conv_id.clone()), resume: true, route,
                            frozen_system_blocks: frozen_blocks,
                            host_capabilities: HostCapabilities::default(), policy: child_policy, hooks: HookRunner::default(),
                            approval: Some(approval_cb), max_steps, force_tool_set: ForceToolSet::default(),
                            stream: true, json_schema: None, cancel: Arc::clone(&cancel_w), auto_recall_memory: false, inbox: None,
                        };
                        let mut ctx = ToolContext::new(&workspace_root).with_session_id(conv_id.clone());
                        ctx.permission_profile = perm_profile;
                        ctx.network_allowed = turn_policy.network_allowed;
                        runtime.begin_turn(&conv_id, run_id.clone(), run_cfg.route.model.clone(), Arc::clone(&cancel_w));
                        let ev_s = ev_tx_w.clone();
                        let mut deferred_completed: Option<Value> = None;
                        match engine.run(&ctx, &user_prompt, run_cfg, |agent_ev| {
                            runtime.apply_event(&conv_id, &agent_ev);
                            if matches!(&agent_ev, AgentEvent::TurnCompleted { .. }) {
                                deferred_completed = serde_json::to_value(&agent_ev).ok();
                                return;
                            }
                            let kind = match &agent_ev {
                                AgentEvent::SessionStarted { .. } => "session_started",
                                AgentEvent::TextDelta { .. } => "text_delta",
                                AgentEvent::ReasoningDelta { .. } => "reasoning_delta",
                                AgentEvent::StreamReset => "stream_reset",
                                AgentEvent::HostedToolStarted { .. } | AgentEvent::ModelRetry(_) => return,
                                AgentEvent::ToolStarted { .. } => "tool_started",
                                AgentEvent::ToolFinished { .. } => "tool_finished",
                                AgentEvent::Compacted { .. } => "compacted",
                                AgentEvent::TurnCompleted { .. } => unreachable!(),
                            };
                            let _ = ev_s.send(ChildPumpEvent::ev(kind, serde_json::to_value(&agent_ev).ok()));
                        }) {
                            Ok(res) => {
                                let artifact = runtime.finish_turn_ok(&conv_id, &res.final_text, res.usage, res.cancelled)
                                    .ok_or_else(|| "inactive_request_owner".to_owned())?;
                                if !artifact.text.is_empty() || !artifact.reasoning.is_empty() || !artifact.tool_calls.is_empty()
                                    || !artifact.ui_surfaces.is_empty() || !artifact.cancelled
                                {
                                    let mut msg = artifact.to_canonical_meta();
                                    msg["id"] = json!(assistant_message_id);
                                    msg["run_id"] = json!(run_id);
                                    msg["role"] = json!("assistant");
                                    msg["content"] = json!(artifact.text);
                                    turn.persist_message(msg)?;
                                }
                                if let Some(mut payload) = deferred_completed {
                                    payload["cancelled"] = json!(artifact.cancelled);
                                    let status = nola_engine::runtime::turn_completion_status(
                                        artifact.cancelled, res.stop_reason.as_deref(), &artifact.text, !artifact.ui_surfaces.is_empty(),
                                    );
                                    payload["status"] = json!(status);
                                    if let Some(progress) = artifact.reply_progress.filter(|_| status == "completed") {
                                        payload["reply_progress"] = json!(progress);
                                    }
                                    let _ = ev_tx_w.send(ChildPumpEvent::ev("turn_completed", Some(payload)));
                                }
                                Ok(())
                            }
                            Err(e) => {
                                let msg = crate::reasons::told(&e, crate::continuity::locale(req.str_any(&["locale"]))).user_message;
                                if let Some(artifact) = runtime.finish_turn_error(&conv_id, msg.clone()) {
                                    if !artifact.text.is_empty() || !artifact.reasoning.is_empty()
                                        || !artifact.tool_calls.is_empty() || !artifact.ui_surfaces.is_empty()
                                    {
                                        let mut partial = artifact.to_canonical_meta();
                                        partial["id"] = json!(assistant_message_id);
                                        partial["run_id"] = json!(run_id);
                                        partial["role"] = json!("assistant");
                                        partial["content"] = json!(artifact.text);
                                        let _ = turn.persist_message(partial);
                                    }
                                }
                                Err(msg)
                            }
                        }
                    } else {
                        let model = req.str_or(&["model_id", "model"], "").to_owned();
                        runtime.begin_turn(&conv_id, run_id.clone(), model, Arc::clone(&cancel_w));
                        let ticket = ticket_c.fetch_add(1, Ordering::AcqRel);
                        let (t_tx, t_rx) = mpsc::channel::<Value>();
                        if let Ok(mut map) = pending_w.lock() { map.insert(ticket, ChildTicket::Model(t_tx)); }
                        let envelope = json!({
                            "effect_id": format!("effect-{ticket}"), "session_id": core_session_id,
                            "conversation_id": conv_id, "run_id": run_id, "turn_id": turn_id,
                            "assistant_message_id": assistant_message_id,
                            "delivery": {"ticket": ticket, "attempt": attempt, "sequence": 1},
                            "payload": {
                                "type": "model_stream", "prompt": user_prompt,
                                "text_part_id": format!("{assistant_message_id}:text"),
                                "reasoning_part_id": format!("{assistant_message_id}:reasoning"),
                                "messages": [{"role": "user", "content": user_prompt}],
                                "settings": {
                                    "context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
                                    "prompt_token_limit": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS - 4_096,
                                    "model_invocation_plan": {
                                        "effective_max_output_tokens": 4_096, "native_tool_calls": true,
                                        "parallel_tool_calls": false, "reasoning": true, "prompt_cache": true,
                                        "stream_text": true, "stream_reasoning": true, "stream_tool_calls": true
                                    }
                                }
                            }
                        });
                        let _ = ev_tx_w.send(ChildPumpEvent::req("host_request", json!({"ticket": ticket, "envelope": envelope})));
                        let result: Result<String, String> = loop {
                            if cancel_w.load(Ordering::Acquire) { break Err("cancelled".into()); }
                            let reply = match t_rx.recv_timeout(Duration::from_millis(50)) {
                                Ok(value) => value,
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(mpsc::RecvTimeoutError::Disconnected) => break Err("ticket_closed".into()),
                            };
                            let resp_type = reply.ptr_str(&["/response/type", "/type"]).unwrap_or("");
                            if is_intermediate_child_pump_response(&reply) {
                                let (kind, event) = match resp_type {
                                    "model_stream_reset" => ("stream_reset", AgentEvent::StreamReset),
                                    "model_delta" => {
                                        let delta = reply.ptr_str(&["/response/delta", "/delta"]).unwrap_or("").to_owned();
                                        if reply.ptr_str(&["/response/channel", "/channel"]) == Some("reasoning") {
                                            ("reasoning_delta", AgentEvent::ReasoningDelta { delta })
                                        } else {
                                            ("text_delta", AgentEvent::TextDelta { delta })
                                        }
                                    }
                                    _ => continue,
                                };
                                runtime.apply_event(&conv_id, &event);
                                let _ = ev_tx_w.send(ChildPumpEvent::ev(kind, serde_json::to_value(event).ok()));
                                continue;
                            }
                            if matches!(resp_type, "failed" | "cancelled") {
                                if resp_type == "cancelled" { cancel_w.store(true, Ordering::Release); }
                                let error = reply.ptr_str(&["/response/error/message", "/response/error", "/error"]).unwrap_or(resp_type);
                                break Err(PrivacyRedactor::redact_text(error));
                            }
                            let text = reply.ptr_str(&["/response/content", "/response/text", "/response/output/text", "/content"]).unwrap_or("");
                            break Ok(text.to_string());
                        };
                        if let Ok(mut map) = pending_w.lock() { map.remove(&ticket); }
                        let cancelled = cancel_w.load(Ordering::Acquire);
                        let artifact = match &result {
                            Ok(text) if !cancelled => runtime.finish_turn_ok(&conv_id, text, Default::default(), false),
                            _ if cancelled => runtime.finish_turn_ok(&conv_id, "", Default::default(), true),
                            Err(error) => runtime.finish_turn_error(&conv_id, error.clone()),
                            _ => unreachable!(),
                        }.ok_or_else(|| "inactive_request_owner".to_owned())?;
                        let cancelled = artifact.cancelled;
                        if !artifact.text.is_empty() || !artifact.reasoning.is_empty() || !artifact.tool_calls.is_empty()
                            || !artifact.ui_surfaces.is_empty() || (!cancelled && result.is_ok())
                        {
                            let mut msg = artifact.to_canonical_meta();
                            msg["id"] = json!(assistant_message_id);
                            msg["run_id"] = json!(run_id);
                            msg["role"] = json!("assistant");
                            msg["content"] = json!(artifact.text);
                            turn.persist_message(msg)?;
                        }
                        if cancelled || result.is_err() {
                            let error = result.err().unwrap_or_else(|| "cancelled".into());
                            let status = if cancelled { "cancelled" } else { "failed" };
                            update_mobile_delegated_task(&suite, task_id.as_deref(), status, "error", &error);
                            Err(error)
                        } else {
                            update_mobile_delegated_task(&suite, task_id.as_deref(), "completed", "result", &artifact.text);
                            let _ = ev_tx_w.send(ChildPumpEvent::ev("turn_completed", Some(json!({
                                "type": "turn_completed", "session_id": conv_id, "run_id": run_id, "final_text": artifact.text,
                                "reply_progress": artifact.reply_progress
                            }))));
                            Ok(())
                        }
                    }
                })();

                let err_msg = outcome.err();
                if let Ok(mut slot) = err_w.lock() { *slot = err_msg.clone(); }
                finished_w.store(true, Ordering::Release);
                let kind = if err_msg.is_some() { "error" } else { "closed" };
                let _ = ev_tx_w.send(ChildPumpEvent::terminal(kind, None, err_msg));
            }).map_err(|e| format!("failed spawning child pump: {e}"))?;

            Ok(NolaCoreChildPump {
                pump_id, conversation_id, run_id: owner_run_id, cancel, closed: AtomicBool::new(false), event_rx: Mutex::new(ev_rx),
                event_tx: Mutex::new(Some(ev_tx)), response_tx: Mutex::new(Some(resp_tx)),
                pending_tickets, finished, terminal_error, worker: Mutex::new(Some(handle)),
            })
        })
    }
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_poll(pump: *mut NolaCoreChildPump, wait_ms: u32) -> *mut c_char {
    ffi_catch_cstr(|| {
        if pump.is_null() {
            return ffi_ok(json!({"pump_id": "", "transport_finished": true, "kind": "closed", "request": Value::Null, "error": Value::Null}));
        }
        let pump = unsafe { &*pump };
        let Ok(rx_guard) = pump.event_rx.lock() else { return ffi_err("poisoned", "child pump lock poisoned") };
        match rx_guard.recv_timeout(Duration::from_millis(u64::from(wait_ms.min(60_000)))) {
            Ok(ev) => ffi_ok(json!({"pump_id": pump.pump_id, "transport_finished": ev.transport_finished, "kind": ev.kind, "request": ev.request, "event": ev.event, "error": ev.error})),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let done = pump.closed.load(Ordering::Acquire) || pump.finished.load(Ordering::Acquire);
                let err = done.then(|| pump.terminal_error.lock().ok().and_then(|g| g.clone())).flatten();
                ffi_ok(json!({"pump_id": pump.pump_id, "transport_finished": done, "kind": if done { "closed" } else { "idle" }, "request": Value::Null, "event": Value::Null, "error": err}))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let err = pump.terminal_error.lock().ok().and_then(|g| g.clone());
                ffi_ok(json!({"pump_id": pump.pump_id, "transport_finished": true, "kind": "closed", "request": Value::Null, "event": Value::Null, "error": err}))
            }
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_respond(pump: *mut NolaCoreChildPump, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        if pump.is_null() { return ffi_err("closed", "child pump is unavailable"); }
        let pump = unsafe { &*pump };
        if pump.closed.load(Ordering::Acquire) || pump.finished.load(Ordering::Acquire) || pump.cancel.load(Ordering::Acquire) {
            return ffi_err("closed", "child pump is closed");
        }
        let Some(payload) = (unsafe { parse_json_slice(json_ptr, json_len) }).filter(Value::is_object) else {
            return ffi_err("invalid_argument", "invalid child pump response");
        };
        if payload.get("pump_id").is_some_and(|pid| pid != &pump.pump_id) {
            return ffi_err("foreign_pump_id", "foreign child pump ticket");
        }
        for body in std::iter::once(&payload).chain(payload.get("response")) {
            if body.get("conversation_id").is_some_and(|s| s.as_str().is_none_or(|id| !nola_types::same_session_id(&pump.conversation_id, id)))
                || body.get("run_id").is_some_and(|s| s != &pump.run_id)
            { return ffi_err("inactive_request_owner", "inactive_request_owner"); }
        }
        if payload.get("ticket").is_some() {
            let Some(ticket) = payload.u64_any(&["ticket"]) else { return ffi_err("unknown_ticket", "unknown_ticket") };
            let intermediate = is_intermediate_child_pump_response(&payload);
            let Ok(mut map) = pump.pending_tickets.lock() else { return ffi_err("poisoned", "child pump lock poisoned") };
            match map.get(&ticket) {
                Some(ChildTicket::Model(tx)) => {
                    if tx.send(payload).is_err() {
                        map.remove(&ticket);
                        return ffi_err("ticket_closed", "child ticket waiter closed");
                    }
                }
                Some(ChildTicket::Approval(request_id)) => {
                    for body in std::iter::once(&payload).chain(payload.get("response")) {
                        if ["request_id", "permission_request_id", "effect_id"].iter()
                            .any(|key| body.get(*key).is_some_and(|id| id != request_id))
                        { return ffi_err("inactive_request_owner", "inactive_request_owner"); }
                    }
                    if !intermediate && !crate::shared_conversation_runtime().interactions().resolve_approval(
                        &pump.conversation_id, request_id, parse_child_permission_resolution(&payload),
                    ) { return ffi_err("inactive_request_owner", "inactive_request_owner"); }
                }
                None => return ffi_err("unknown_ticket", format!("unknown child pump ticket {ticket}")),
            }
            if !intermediate { map.remove(&ticket); }
            return ffi_ok(json!({"committed": true, "pump_id": pump.pump_id, "ticket": ticket}));
        }
        if let Some(tx) = pump.response_tx.lock().ok().and_then(|g| g.as_ref().cloned()) { let _ = tx.send(payload); }
        ffi_ok(json!({"committed": true, "pump_id": pump.pump_id}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_close(pump: *mut NolaCoreChildPump) {
    ffi_catch_void(|| { if !pump.is_null() { close_child_pump(unsafe { &*pump }); } });
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_free(pump: *mut NolaCoreChildPump) {
    ffi_catch_void(|| {
        if pump.is_null() { return; }
        let pump = unsafe { Box::from_raw(pump) };
        close_child_pump(&pump);
        if let Some(handle) = pump.worker.lock().ok().and_then(|mut s| s.take()) { let _ = handle.join(); }
    });
}

struct McpCancelGuard { keys: Vec<String> }

impl Drop for McpCancelGuard {
    fn drop(&mut self) {
        let mut reg = mcp_cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
        for k in &self.keys { reg.active.remove(k); }
    }
}

fn split_qualified_mcp_tool(raw: &str) -> Option<(&str, &str)> {
    raw.strip_prefix("mcp__")?.split_once("__").filter(|(s, t)| !s.is_empty() && !t.is_empty())
}

/// Dispatch mobile MCP host management commands backed by `Store` & `McpManager`.
/// Supports iOS/Android multi-server `prepare` (`host_id`/`session_id`/`policy`),
/// nested `request` and top-level `execute` wired to `McpManager::call_tool_with_options`,
/// and real cooperative `cancel` flipping the in-flight `AtomicBool` cancel flag.
/// Always wraps success in `{"ok": true, "result": ...}`. Allows `app.is_null()` for `"cancel"`.
///
/// # Safety
/// `app` may be null for `"cancel"`, otherwise must be valid; `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_mobile_mcp_host(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let req = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
        let op = req.str_or(&["operation", "type"], "list");

        if op == "cancel" {
            let cancel_id = req.ptr_str_non_empty(&["/request_id", "/call_id", "/effect_id", "/request/request_id", "/request/call_id"]);
            let mut matched = false;
            let mut reg = mcp_cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(id) = cancel_id {
                if let Some(flag) = reg.active.get(id) {
                    flag.store(true, Ordering::SeqCst);
                    matched = true;
                } else {
                    if reg.pre_cancelled.len() > 256 { reg.pre_cancelled.clear(); }
                    reg.pre_cancelled.insert(id.to_string());
                }
            } else {
                for flag in reg.active.values() { flag.store(true, Ordering::SeqCst); matched = true; }
            }
            drop(reg);
            return ffi_ok(json!({"cancelled": true, "matched": matched, "request_id": cancel_id}));
        }

        if app.is_null() {
            return ffi_err("null_application", "null application handle");
        }
        let app_ref = unsafe { &*app };
        let store = &app_ref.inner.store;
        let session = req.ptr_str_non_empty(&["/conversation_id", "/session_id", "/request/conversation_id", "/request/session_id"])
            .map(|id| crate::runtime_state::resolve_canonical_session_id(store, id)).unwrap_or_default();
        let Ok(limits) = nola_store::conversation_access::bot_capabilities(store, &session) else {
            return ffi_err("conversation_access_unavailable", "conversation_access_unavailable");
        };
        let load_servers = || effective_mcp_servers(store, &app_ref.inner.suite.workspace_root)
            .unwrap_or_default().into_iter().filter(|s| limits.allows_mcp(&s.id)).collect::<Vec<_>>();

        let execution_servers = || load_servers().into_iter().filter_map(|mut server| {
            nola_modules::local_models_plugins::bundle::resolve_server(store, &mut server, || crate::config::open_vault_for_store(store)).ok()?;
            Some(server)
        });

        match op {
            "list" | "list_servers" => ffi_ok(json!({"servers": load_servers()})),
            "list_tools" => {
                let target_id = req.str_non_empty(&["server_id", "id"]);
                let candidates: Vec<_> = match target_id {
                    Some(sid) => execution_servers().filter(|s| s.id == sid).collect(),
                    None => execution_servers().filter(|s| s.enabled).collect(),
                };
                if let Some(sid) = target_id.filter(|_| candidates.is_empty()) {
                    return ffi_err("not_found", format!("MCP server '{sid}' not found"));
                }
                let mut tools = Vec::new();
                for srv in candidates {
                    match app_ref.inner.mcp.connect(&srv).and_then(|c| c.list_tools()) {
                        Ok(raw_tools) => {
                            for mut t in raw_tools {
                                if let Some(obj) = t.as_object_mut() { obj.insert("server_id".into(), json!(srv.id)); }
                                tools.push(t);
                            }
                        }
                        Err(e) if target_id.is_some() => return ffi_err("mcp_error", e.to_string()),
                        Err(_) => {}
                    }
                }
                ffi_ok(json!({"tools": tools}))
            }
            "prepare" => {
                if let (Some(server_id), Some(tool_name)) = (req.str_non_empty(&["server_id", "id"]), req.str_non_empty(&["tool_name", "name"])) {
                    let arguments = req.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    let Some(srv) = execution_servers().find(|s| s.id == server_id) else {
                        return ffi_err("not_found", format!("MCP server '{server_id}' not found"));
                    };
                    let tool_schema = app_ref.inner.mcp.connect(&srv).and_then(|c| c.list_tools()).ok()
                        .and_then(|tools| tools.into_iter().find(|t| t.str_any(&["name"]) == Some(tool_name)));
                    return ffi_ok(json!({
                        "prepared": true, "plan_id": new_id(), "server_id": srv.id,
                        "server_name": srv.name, "transport": srv.transport, "enabled": srv.enabled,
                        "tool_name": tool_name, "arguments": arguments, "tool_schema": tool_schema
                    }));
                }

                let host_id = req.str_or(&["host_id"], "mobile-host");
                let session_id = req.str_or(&["session_id"], "");
                let deny_tools: BTreeSet<String> = req.get("policy")
                    .and_then(|p| p.ptr_val(&["/user_policy/deny_tools", "/deny_tools"]).and_then(Value::as_array))
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect())
                    .unwrap_or_default();
                let allowed_server_ids: Option<BTreeSet<String>> = req.arr_any(&["allowed_server_ids"])
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect());
                let enabled_servers: Vec<_> = execution_servers()
                    .filter(|s| s.enabled && allowed_server_ids.as_ref().is_none_or(|ids| ids.contains(&s.id)))
                    .collect();

                let (mut tools, mut capabilities, mut permission_rules, mut server_summaries) =
                    (Vec::new(), serde_json::Map::new(), Vec::new(), Vec::new());

                for srv in &enabled_servers {
                    let cache_key = format!("mcp_tools_cache:{}", srv.id);
                    let raw_tools = match app_ref.inner.mcp.connect(srv).and_then(|c| c.list_tools()) {
                        Ok(list) => { let _ = app_ref.inner.store.set_kv(&cache_key, &Value::Array(list.clone())); list }
                        Err(_) => app_ref.inner.store.kv_arr(&cache_key),
                    };
                    server_summaries.push(json!({
                        "id": srv.id, "name": srv.name, "transport": srv.transport,
                        "enabled": srv.enabled, "tool_count": raw_tools.len()
                    }));
                    for t in raw_tools {
                        let Some(raw_name) = t.str_non_empty(&["name"]) else { continue };
                        let qualified = format!("mcp__{}__{}", srv.id, raw_name);
                        if deny_tools.contains(&qualified) || deny_tools.contains(raw_name) { continue; }
                        let params = t.val_any(&["inputSchema", "input_schema"]).cloned()
                            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                        tools.push(json!({
                            "type": "function",
                            "function": {"name": qualified, "description": t.str_or(&["description"], ""), "parameters": params},
                            "server_id": srv.id, "tool_name": raw_name
                        }));
                        capabilities.insert(qualified.clone(), json!({
                            "capability_id": qualified, "server_id": srv.id, "server_name": srv.name,
                            "tool_name": raw_name, "route": "device", "host_id": host_id,
                            "permission": "agent_approval", "risk": "external_write"
                        }));
                        permission_rules.push(json!({"tool_id": qualified, "server_id": srv.id, "effect": "ask"}));
                    }
                }
                ffi_ok(json!({
                    "prepared": true, "host_id": host_id, "session_id": session_id,
                    "servers": server_summaries, "tools": tools,
                    "capabilities": Value::Object(capabilities), "permission_rules": permission_rules
                }))
            }
            "call_tool" | "execute" => {
                let nested_req = req.get("request").filter(|v| v.is_object());
                let nested_payload = nested_req.and_then(|r| r.get("payload")).filter(|v| v.is_object());
                let layers: Vec<&Value> = [nested_req, nested_payload, Some(&req)].into_iter().flatten().collect();
                let parsed_cap = req.ptr_str_non_empty(&["/request/payload/capability_id", "/request/capability_id", "/capability_id"])
                    .and_then(split_qualified_mcp_tool);
                let Some(server_id) = crate::json_args::pick_str_non_empty(&layers, &["server_id", "id"])
                    .or_else(|| parsed_cap.map(|(s, _)| s)) else {
                    return ffi_err("invalid_argument", "missing 'server_id'");
                };
                let Some(tool_name) = crate::json_args::pick_str_non_empty(&layers, &["tool_name", "name"])
                    .or_else(|| parsed_cap.map(|(_, t)| t)) else {
                    return ffi_err("invalid_argument", "missing 'tool_name'");
                };
                let arguments = crate::json_args::pick_val(&layers, &["arguments", "input"]).cloned().unwrap_or_else(|| json!({}));
                let call_id = req.ptr_str(&["/request/payload/call_id", "/request/call_id", "/call_id"]).unwrap_or("").to_string();

                let mut cancel_keys: Vec<String> = Vec::new();
                for ptr in ["/request/request_id", "/request/call_id", "/request/effect_id", "/request/payload/call_id", "/request_id", "/call_id"] {
                    if let Some(trimmed) = req.ptr_str_non_empty(&[ptr]) {
                        if !cancel_keys.iter().any(|k| k == trimmed) { cancel_keys.push(trimmed.to_string()); }
                    }
                }
                if cancel_keys.is_empty() { cancel_keys.push(new_id()); }

                let cancel_flag = Arc::new(AtomicBool::new(false));
                {
                    let mut reg = mcp_cancel_registry().lock().unwrap_or_else(|e| e.into_inner());
                    for key in &cancel_keys {
                        if reg.pre_cancelled.remove(key) { cancel_flag.store(true, Ordering::SeqCst); }
                        reg.active.insert(key.clone(), Arc::clone(&cancel_flag));
                    }
                }
                let _cancel_guard = McpCancelGuard { keys: cancel_keys };

                let make_err = |code: &str, msg: &str, exec_state: &str| {
                    if nested_req.is_some() {
                        to_owned_c_json(json!({
                            "ok": false, "error": {"code": code, "message": msg},
                            "result": {
                                "type": "tool_completed", "call_id": call_id, "outcome": "failed",
                                "output": {"execution": {"state": exec_state}, "error": msg},
                                "full_output_ref": Value::Null, "artifacts": [], "server_id": server_id, "tool_name": tool_name
                            }
                        }))
                    } else {
                        ffi_err(code, msg)
                    }
                };

                if cancel_flag.load(Ordering::SeqCst) {
                    return make_err("cancelled", "MCP tool call was cancelled before execution", "not_started");
                }
                let Some(srv) = execution_servers().find(|s| s.id == server_id) else {
                    return make_err("not_found", &format!("MCP server '{server_id}' not found"), "not_started");
                };
                if let Err(e) = app_ref.inner.mcp.connect(&srv) {
                    return make_err("mcp_connect_error", &e.to_string(), "not_started");
                }
                match app_ref.inner.mcp.call_tool_with_options(&srv.id, tool_name, arguments, Some(cancel_flag), None) {
                    Ok(res) if nested_req.is_some() => ffi_ok(json!({
                        "type": "tool_completed", "call_id": call_id,
                        "outcome": if res["isError"].as_bool() == Some(true) { "failed" } else { "succeeded" },
                        "output": {"execution": {"state": "completed"}, "result": res},
                        "full_output_ref": Value::Null, "artifacts": [], "server_id": srv.id, "tool_name": tool_name
                    })),
                    Ok(res) => ffi_ok(res),
                    Err(McpError::Cancelled(msg)) => make_err("cancelled", &msg, "unknown"),
                    Err(e) => make_err("mcp_call_error", &e.to_string(), "unknown"),
                }
            }
            "disconnect" => {
                if let Some(sid) = req.str_non_empty(&["server_id", "id"]) {
                    app_ref.inner.mcp.disconnect(sid);
                    return ffi_ok(json!({"disconnected": true, "server_id": sid}));
                }
                let servers = load_servers();
                for srv in &servers { app_ref.inner.mcp.disconnect(&srv.id); }
                ffi_ok(json!({"disconnected": true, "count": servers.len()}))
            }
            other => ffi_err("unsupported_operation", format!("unsupported mobile MCP operation '{other}'")),
        }
    })
}

fn mobile_github_skill_package(root: &Path, req: &Value) -> Result<Value, String> {
    use nola_modules::skills::{
        download_github_skill_files, resolve_github_skill_install_spec, search_github_skills,
        validate_skill_relative_file_path,
    };
    let operation = req.str_or(&["operation"], "prepare");
    let reference = req.str_or(&["url", "query", "repo", "spec", "id", "name", "instructions_ref"], "").trim();
    if reference.is_empty() { return Err("Missing GitHub Skill reference".into()); }
    if operation == "find" && !reference.contains('/') {
        let results = search_github_skills(reference, req.u64_any(&["limit"]).map(|v| v as usize)).map_err(|(_, err)| err)?;
        return Ok(json!({"items": results, "packages": results, "results": results}));
    }
    if let Some(old) = reference.strip_prefix("nola://github-skills/") {
        let parts: Vec<_> = old.split('/').collect();
        if let [owner, repeated_owner, repo] = parts.as_slice() {
            if owner == repeated_owner && matches!(operation, "resolve" | "read") {
                let public_repo = format!("{owner}/{repo}");
                nola_modules::skills::prepare_github_skill_package(&public_repo, root)?;
                if operation == "read" {
                    return Err("Reinstall the Skill from its original GitHub URL to read package files".into());
                }
                return Ok(json!({
                    "status": "registered", "id": old, "instructions_ref": reference,
                    "source_url": format!("https://github.com/{public_repo}"), "package_files_available": false
                }));
            }
        }
    }
    let url = reference.strip_prefix("nola://github-skills/").map(|id| format!("https://github.com/{id}"));
    let spec = resolve_github_skill_install_spec(
        url.as_deref().unwrap_or(reference), req["skill_path"].as_str(), req["git_ref"].as_str(), None, root,
    ).map_err(|(_, err)| err)?;
    let (name, repo, branch, path) = (
        spec["name"].as_str().ok_or("Missing Skill name")?,
        spec["repo"].as_str().ok_or("Missing GitHub repository")?,
        spec["branch"].as_str().ok_or("Missing Git reference")?,
        spec["skill_path"].as_str().ok_or("Missing Skill path")?,
    );
    let source = format!("{repo}/blob/{branch}/{path}");
    let package_dir = root.join(&source).with_extension("package");
    let directory = package_dir.parent().ok_or("Missing Skill package parent")?;
    for entry in package_dir.ancestors().take_while(|e| e.starts_with(root)) {
        if std::fs::symlink_metadata(entry).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("GitHub Skill package path contains a symlink".into());
        }
    }
    let mut descriptor = spec.clone();
    let fields = descriptor.as_object_mut().ok_or("Malformed Skill descriptor")?;
    let gh_url = format!("https://github.com/{source}");
    for (k, v) in [
        ("id", json!(source)), ("version", json!("1.0.0")), ("description", json!(name)),
        ("source_url", json!(gh_url)), ("url", json!(gh_url)),
        ("instructions_ref", json!(format!("nola://github-skills/{source}"))),
        ("base_directory", json!(package_dir)), ("dest_file", json!(package_dir.join("SKILL.md"))),
    ] { fields.insert(k.into(), v); }
    if operation == "find" { return Ok(json!({"items": [descriptor], "packages": [descriptor], "results": [descriptor]})); }
    if operation == "prepare" {
        if !package_dir.exists() {
            std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
            let stage = tempfile::tempdir_in(directory).map_err(|e| e.to_string())?;
            let raw = spec["raw_url"].as_str().ok_or("Missing GitHub download URL")?;
            let (file, staged, _, _) = download_github_skill_files(stage.path(), name, raw).map_err(|(_, err)| err)?;
            if std::fs::read_to_string(file).map_err(|e| e.to_string())?.trim().is_empty() {
                return Err("GitHub Skill has no instructions".into());
            }
            if let Err(err) = std::fs::rename(staged, &package_dir) {
                if !package_dir.is_dir() { return Err(err.to_string()); }
            }
        }
    } else if !matches!(operation, "resolve" | "read") {
        return Err(format!("Unsupported GitHub Skill operation '{operation}'"));
    }
    let rel = if operation == "read" {
        validate_skill_relative_file_path(req["path"].as_str().ok_or("Missing Skill resource path")?)?
    } else { PathBuf::from("SKILL.md") };
    let target = package_dir.join(&rel);
    for entry in target.ancestors().take_while(|e| e.starts_with(&package_dir)) {
        if std::fs::symlink_metadata(entry).map_err(|e| e.to_string())?.file_type().is_symlink() {
            return Err("GitHub Skill resource contains a symlink".into());
        }
    }
    let metadata = target.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 { return Err("Invalid GitHub Skill resource".into()); }
    let content = std::fs::read_to_string(target).map_err(|e| e.to_string())?;
    if operation != "read" && content.trim().is_empty() { return Err("GitHub Skill has no instructions".into()); }
    fields.insert("path".into(), json!(rel));
    fields.insert("content".into(), json!(content));
    fields.insert("status".into(), json!("prepared"));
    Ok(descriptor)
}

#[no_mangle]
pub unsafe extern "C" fn nola_mobile_github_skill_package_json(root_path: *const c_char, request_json: *const c_char) -> *mut c_char {
    ffi_catch_cstr(|| {
        if root_path.is_null() || request_json.is_null() { return to_owned_c_json(json!({"ok": false, "error": "null argument"})); }
        let Ok(root_str) = unsafe { CStr::from_ptr(root_path) }.to_str() else { return to_owned_c_json(json!({"ok": false, "error": "invalid root path"})); };
        let Ok(req_str) = unsafe { CStr::from_ptr(request_json) }.to_str() else { return to_owned_c_json(json!({"ok": false, "error": "invalid request UTF-8"})); };
        let req: Value = match serde_json::from_str(req_str) {
            Ok(v) => v,
            Err(e) => return to_owned_c_json(json!({"ok": false, "error": format!("invalid request JSON: {e}")})),
        };
        match mobile_github_skill_package(Path::new(root_str), &req) {
            Ok(package) => to_owned_c_json(json!({"ok": true, "value": package})),
            Err(error) => to_owned_c_json(json!({"ok": false, "error": error})),
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_redact_model_request_for_endpoint(
    input: *const u8, size: usize, credential: *const u8, credential_len: usize, endpoint: *const c_char,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let endpoint = if endpoint.is_null() { "" } else { unsafe { CStr::from_ptr(endpoint) }.to_str().unwrap_or("") };
        if input.is_null() || size == 0 { return to_owned_c_string(String::new()); }
        let slice = unsafe { std::slice::from_raw_parts(input, size) };
        let cred_str = (!credential.is_null() && credential_len > 0).then(|| {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(credential, credential_len) }).trim().to_string()
        }).filter(|s| !s.is_empty());
        let extra_secrets: Vec<&str> = cred_str.as_deref().into_iter().collect();
        if let Ok(mut json_val) = serde_json::from_slice::<Value>(slice) {
            PrivacyRedactor.redact_json_value_for_endpoint(&mut json_val, endpoint, &extra_secrets);
            return to_owned_c_string(json_val.to_string());
        }
        let (out, _) = PrivacyRedactor.redact_text_for_endpoint(&String::from_utf8_lossy(slice), endpoint, &extra_secrets);
        to_owned_c_string(out)
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_software_update_json(input: *const u8, size: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        let err_json = |code: &str, msg: String| to_owned_c_json(json!({"ok": false, "value": Value::Null, "error": {"code": code, "message": msg}}));
        if input.is_null() || size == 0 { return err_json("invalid_request", "empty request".into()); }
        let req: Value = match serde_json::from_slice(unsafe { std::slice::from_raw_parts(input, size) }) {
            Ok(v) => v,
            Err(e) => return err_json("invalid_json", format!("invalid json: {e}")),
        };
        to_owned_c_json(crate::updater_control::handle_ffi_software_update(&req))
    })
}

pub struct NolaCoreLlmStream(crate::core_llm_bridge::CoreLlmStream);

#[no_mangle]
pub unsafe extern "C" fn nola_core_llm_stream_start(json_ptr: *const u8, json_len: usize, error_out: *mut *mut c_char) -> *mut NolaCoreLlmStream {
    unsafe {
        ffi_start_handle(error_out, "panic in nola_core_llm_stream_start", || {
            let req = parse_json_slice(json_ptr, json_len).ok_or_else(|| "invalid UTF-8 or JSON request for Core LLM stream".to_string())?;
            crate::core_llm_bridge::CoreLlmStream::start(&req).map(NolaCoreLlmStream)
        })
    }
}

/// # Safety
/// The application handle and JSON buffer must remain valid for this call.
/// The returned stream does not borrow the application.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_llm_stream_start(
    app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize, error_out: *mut *mut c_char,
) -> *mut NolaCoreLlmStream {
    unsafe {
        ffi_start_handle(error_out, "panic in nola_core_application_llm_stream_start", || {
            let application = app.as_ref().ok_or("null application handle")?;
            let req = parse_json_slice(json_ptr, json_len).ok_or("invalid UTF-8 or JSON request for Core LLM stream")?;
            crate::core_llm_bridge::CoreLlmStream::start_scoped(&req, Some(&application.inner.store)).map(NolaCoreLlmStream)
        })
    }
}

ffi_stream_handle!(NolaCoreLlmStream, 0, nola_core_llm_stream_poll, nola_core_llm_stream_cancel, nola_core_llm_stream_free);

#[no_mangle]
pub unsafe extern "C" fn nola_core_extract_document_json(
    metadata: *const u8, metadata_len: usize, bytes: *const u8, bytes_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        if metadata.is_null() || metadata_len > 65536 || bytes.is_null() { return std::ptr::null_mut(); }
        let Ok(meta) = serde_json::from_slice::<Value>(unsafe { std::slice::from_raw_parts(metadata, metadata_len) }) else {
            return std::ptr::null_mut();
        };
        let data = unsafe { std::slice::from_raw_parts(bytes, bytes_len) };
        to_owned_c_string(nola_tools::binary_docs::parse_document_input(
            meta["name"].as_str().unwrap_or_default(), meta["mime"].as_str().unwrap_or_default(), data, meta["operation"].as_str(),
        ).into_json().to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_tool_metadata_json(name_ptr: *const u8, name_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        let meta = nola_types::tool_presentation_meta(unsafe { parse_utf8_slice(name_ptr, name_len) });
        to_owned_c_string(json!({"display_category": meta.display_category, "is_plumbing": meta.is_plumbing}).to_string())
    })
}

#[no_mangle]
pub extern "C" fn nola_core_default_capabilities_json() -> *mut c_char {
    ffi_catch_cstr(|| to_owned_c_string(crate::model_catalog::default_execution_capabilities_json().to_string()))
}

ffi_json_fn!(nola_core_model_catalog_parse_json, |req| {
    let Some(req) = req else { return json!({"ok": false, "error": "invalid input JSON"}); };
    let raw_bytes: Vec<u8> = match req.get("raw_json") {
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        Some(other) => other.to_string().into_bytes(),
        None => return json!({"ok": false, "error": "missing raw_json"}),
    };
    match crate::model_catalog::parse_provider_models_catalog(&raw_bytes, req.str_or(&["wire_protocol"], "chat_completions")) {
        Ok(models) => json!({"ok": true, "models": models}),
        Err(err) => json!({"ok": false, "error": err}),
    }
});

ffi_json_fn!(nola_core_model_catalog_enrich_props_json, |req| {
    let Some(req) = req else { return json!({"ok": false, "error": "invalid input JSON"}); };
    let mut models = req.arr_any(&["models"]).cloned().unwrap_or_default();
    let props_bytes: Vec<u8> = match req.get("props_json") {
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        Some(other) => other.to_string().into_bytes(),
        None => Vec::new(),
    };
    if !props_bytes.is_empty() { crate::model_catalog::enrich_catalog_with_props(&mut models, &props_bytes); }
    json!({"ok": true, "models": models})
});

ffi_json_fn!(nola_core_model_catalog_discover_json, |req| {
    let Some(req) = req else { return json!({"ok": false, "error": "invalid input JSON"}); };
    match crate::model_catalog::discover_provider_models_catalog(
        req.str_or(&["endpoint"], ""), req.str_or(&["wire_protocol"], "chat_completions"), req.str_or(&["api_key"], ""),
    ) {
        Ok(models) => json!({"ok": true, "models": models}),
        Err(err) => json!({"ok": false, "error": err}),
    }
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_validate_remote_endpoint_url_json(url_ptr: *const u8, url_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| to_owned_c_string(crate::model_catalog::validate_remote_endpoint_url(unsafe { parse_utf8_slice(url_ptr, url_len) }).to_string()))
}

ffi_json_fn!(nola_core_context_budget_json, |req| {
    let req = req.unwrap_or_else(|| json!({}));
    let configured = req.u64_any(&["context_window_tokens"]).map(|v| v as usize);
    let model_id = req.str_or(&["model", "model_id"], "");
    let base_window = if model_id.trim().is_empty() {
        nola_types::resolve_context_window(configured)
    } else {
        crate::model_catalog::resolve_model_context_window(
            configured, req.str_or(&["endpoint", "base_url"], ""), model_id, req.bool_any(&["allow_network_refresh"]).unwrap_or(false),
        )
    };
    let (window, halved_from) = if req.bool_any(&["overflow_occurred"]).unwrap_or(false) {
        (nola_types::next_context_window_on_overflow(base_window, req.str_any(&["overflow_error", "error_message"])), Some(base_window))
    } else { (base_window, None) };
    let budget = nola_types::ContextBudget::for_window(window, req.bool_any(&["reasoning_enabled"]).unwrap_or(false))
        .with_explicit_output_limit(req.u64_any(&["max_output_tokens"]).map(|v| v as usize))
        .with_auto_compact_percent(req.u64_any(&["auto_compact_percent"]).and_then(|v| u8::try_from(v).ok()))
        .with_explicit_compact_threshold(req.u64_any(&["compact_threshold_tokens", "explicit_compact_threshold_tokens", "auto_compact_threshold_tokens"]).map(|v| v as usize));
    json!({
        "context_window_tokens": budget.context_window_tokens,
        "default_context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
        "min_dynamic_context_window_tokens": nola_types::MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS,
        "halved_from": halved_from, "reserved_output_tokens": budget.reserved_output_tokens,
        "safety_margin": budget.safety_margin(), "prompt_token_limit": budget.prompt_token_limit(),
        "auto_compact_threshold": budget.auto_compact_threshold(),
        "compact_threshold_tokens": budget.explicit_compact_threshold_tokens,
        "compact_target_tokens": budget.compact_target_tokens(),
        "min_output_tokens": 64, "max_output_tokens": 1_000_000,
        "min_context_tokens": 512, "max_context_tokens": 4_000_000, "min_compact_threshold_tokens": 1_024,
    })
});

ffi_json_fn!(nola_core_classify_error_json, |req| {
    let Some(req) = req else { return crate::model_catalog::classify_provider_error_json(None, "invalid error payload", None); };
    crate::model_catalog::classify_provider_error_with_context_json(
        req.u64_any(&["status_code"]).and_then(|v| u16::try_from(v).ok()),
        req.str_or(&["body"], ""), req.str_any(&["code"]),
        req.u64_any(&["current_context_window", "context_window_tokens"]).map(|v| v as usize),
    )
});

ffi_json_fn!(nola_core_web_tool_execute_json, |req| {
    let Some(req) = req else { return json!({"ok": false, "is_error": true, "error": "invalid input JSON"}); };
    let tool = req.str_or(&["tool"], "");
    if !matches!(tool, "web_fetch" | "web_search") {
        return json!({"ok": false, "is_error": true, "error": format!("unsupported web tool '{tool}'")});
    }
    let reg = nola_tools::ToolRegistry::with_builtin_tools();
    let mut ctx = nola_tools::ToolContext::new(std::env::temp_dir());
    ctx.network_allowed = true;
    let out = reg.execute(tool, &ctx, req.get("arguments").cloned().unwrap_or_else(|| json!({})));
    json!({"ok": !out.is_error, "is_error": out.is_error, "summary": out.payload.ui_summary(), "payload": out.payload.to_model_value()})
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_estimate_json_tokens(json_ptr: *const u8, json_len: usize) -> usize {
    ffi_catch_usize(|| unsafe { parse_json_slice(json_ptr, json_len) }.map_or(0, |v| estimate_continuation_item_tokens(&v)))
}

/// The Markdown a client gives to its parser. `live` is true while the reply is arriving.
/// Null means the text can be used as it is. Free the result with `nola_core_free_c_string`.
/// # Safety
/// `text` must point to `len` readable bytes, or be null.
#[no_mangle]
pub unsafe extern "C" fn nola_core_markdown(text: *const u8, len: usize, live: bool) -> *mut c_char {
    use nola_types::markdown::{live_markdown, readable_emphasis};
    if text.is_null() { return std::ptr::null_mut(); }
    std::panic::catch_unwind(|| {
        let source = std::str::from_utf8(unsafe { std::slice::from_raw_parts(text, len) }).ok()?;
        let shown = if live { live_markdown(source) } else { source.to_owned() };
        let readable = readable_emphasis(&shown);
        if readable == source { return None; }
        CString::new(readable.into_owned()).ok().map(CString::into_raw)
    }).ok().flatten().unwrap_or(std::ptr::null_mut())
}

/// How many bytes of the waiting reply text to show in this frame. See `nola_types::reveal`.
/// # Safety
/// `waiting` must point to `len` readable bytes and `carry` to a double. Both may be null.
#[no_mangle]
pub unsafe extern "C" fn nola_core_reveal_step(waiting: *const u8, len: usize, elapsed: f64, quiet: f64, carry: *mut f64) -> usize {
    if waiting.is_null() || carry.is_null() { return len; }
    ffi_catch_usize(|| {
        let Ok(text) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(waiting, len) }) else { return len };
        nola_types::reveal::reveal_step(text, elapsed, quiet, unsafe { &mut *carry })
    })
}

pub struct NolaCoreAgentTurn { inner: crate::core_agent_turn::CoreAgentTurnPump }

#[no_mangle]
pub unsafe extern "C" fn nola_core_agent_turn_start(
    app: *mut NolaCoreApplication, json_ptr: *const u8, json_len: usize, error_out: *mut *mut c_char,
) -> *mut NolaCoreAgentTurn {
    unsafe {
        ffi_start_handle(error_out, "nola_core_agent_turn_start panicked", || {
            if app.is_null() { return Err("null application handle".into()); }
            let req = parse_json_slice(json_ptr, json_len).ok_or_else(|| "invalid agent turn JSON request".to_string())?;
            let inner_app = &(&*app).inner;
            Ok(NolaCoreAgentTurn {
                inner: crate::core_agent_turn::CoreAgentTurnPump::start_with_mcp(
                    inner_app.store.clone(), Arc::new(inner_app.suite.clone()), inner_app.suite.workspace_root.clone(), &req,
                    Some(Arc::clone(&inner_app.mcp)),
                )?,
            })
        })
    }
}

ffi_stream_handle!(NolaCoreAgentTurn, inner, nola_core_agent_turn_poll, nola_core_agent_turn_cancel, nola_core_agent_turn_free);

#[no_mangle]
pub unsafe extern "C" fn nola_core_agent_turn_respond(turn: *mut NolaCoreAgentTurn, json_ptr: *const u8, json_len: usize) -> *mut c_char {
    ffi_catch_cstr(|| {
        if turn.is_null() { return to_owned_c_string(json!({"ok": false, "error": "null turn handle"}).to_string()); }
        let Some(payload) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
            return to_owned_c_string(json!({"ok": false, "error": "invalid response JSON"}).to_string());
        };
        to_owned_c_string(unsafe { &*turn }.inner.respond(&payload).to_string())
    })
}

pub struct NolaCoreRemoteHostStream { inner: crate::remote_host_client::CoreRemoteHostStream }

ffi_json_fn!(nola_core_remote_host_request_json, |req| {
    let Some(req) = req else { return json!({"ok": false, "status": 0, "error": "invalid request JSON"}); };
    crate::remote_host_client::remote_host_request_json(&req)
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_remote_host_stream_start(
    json_ptr: *const u8, json_len: usize, error_out: *mut *mut c_char,
) -> *mut NolaCoreRemoteHostStream {
    unsafe {
        ffi_start_handle(error_out, "nola_core_remote_host_stream_start panicked", || {
            let req = parse_json_slice(json_ptr, json_len).ok_or_else(|| "invalid SSE stream JSON request".to_string())?;
            crate::remote_host_client::CoreRemoteHostStream::start(&req).map(|inner| NolaCoreRemoteHostStream { inner })
        })
    }
}

ffi_stream_handle!(NolaCoreRemoteHostStream, inner, nola_core_remote_host_stream_poll, nola_core_remote_host_stream_cancel, nola_core_remote_host_stream_free);

ffi_json_fn!(nola_core_lan_discover_json, |req| crate::remote_host_client::lan_discover_json(&req.unwrap_or_else(|| json!({}))));
ffi_json_fn!(nola_core_approval_words_json, |req| crate::approval_words::words_json(&req.unwrap_or_else(|| json!({}))));
ffi_json_fn!(nola_core_automation_plan_json, |req| crate::automation_schedule::automation_plan_json(&req.unwrap_or_else(|| json!({}))));

#[no_mangle]
pub unsafe extern "C" fn nola_v2_estimate_tokens(text: *const c_char) -> usize {
    ffi_catch_usize(|| if text.is_null() { 0 } else { unsafe { CStr::from_ptr(text) }.to_str().map_or(0, estimate_text_tokens) })
}
