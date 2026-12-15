// SPDX-License-Identifier: Apache-2.0
//! Clean C-ABI bridge for Apple (`NolaCore.framework` / Swift) and Android (JNI) consumers.
//! Canonical header: `crates/nola-app/include/nola_core.h`.

use crate::json_args::JsonValueExt;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use nola_engine::{
    AgentEngine, AgentEvent, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner,
};
use nola_llm::PrivacyRedactor;
use nola_mcp::{McpError, McpManager};
use nola_modules::updater::{
    download_update_package_with_size, evaluate_signed_feed, CURRENT_STORE_EPOCH,
    CURRENT_STORE_SCHEMA,
};
use nola_modules::{
    effective_mcp_servers,
    download_update_package, search_memory_v2, MemorySearchFilter, ModulesSuite,
};
use nola_store::{Store, Vault, PROTOCOL_VERSION};
use nola_tools::{ToolContext, ToolRegistry};
use nola_types::{
    estimate_continuation_item_tokens, estimate_json_tokens, estimate_text_tokens, new_id, now_ms,
    FrozenSystemBlock, HostCapabilities, MemoryItem,
    PermissionProfile, ToolSpec,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::daemon::{clear_active_run, handle_envelope, register_active_run};

const ABI_V1: u32 = 1;
static VERSION_CSTR: &[u8] = b"2.0.0\0";

thread_local! {
    static LAST_OPEN_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct McpCancelRegistry {
    active: BTreeMap<String, Arc<AtomicBool>>,
    pre_cancelled: BTreeSet<String>,
}

static ACTIVE_APP_STORE: OnceLock<Mutex<Option<Store>>> = OnceLock::new();
static MCP_CANCEL_REGISTRY: OnceLock<Mutex<McpCancelRegistry>> = OnceLock::new();

fn active_app_store_slot() -> &'static Mutex<Option<Store>> {
    ACTIVE_APP_STORE.get_or_init(|| Mutex::new(None))
}

fn mcp_cancel_registry() -> &'static Mutex<McpCancelRegistry> {
    MCP_CANCEL_REGISTRY.get_or_init(|| Mutex::new(McpCancelRegistry::default()))
}

fn set_last_open_error(err: Option<String>) {
    LAST_OPEN_ERROR.with(|slot| {
        *slot.borrow_mut() = err.and_then(|msg| CString::new(msg.replace('\0', " ")).ok());
    });
}

struct AppInner {
    store: Store,
    suite: ModulesSuite,
    mcp: Arc<McpManager>,
}

/// Reference-counted opaque handle representing an opened Nola v2 Store + ModulesSuite across C-ABI.
/// `nola_core_mobile_mcp_retain` increments the inner `Arc` count; each `nola_core_application_free`
/// releases one handle safely.
pub struct NolaCoreApplication {
    inner: Arc<AppInner>,
}

struct ChildPumpEvent {
    kind: String,
    request: Option<Value>,
    event: Option<Value>,
    transport_finished: bool,
    error: Option<String>,
}

/// Opaque handle for a real background embedded mobile child execution pump.
pub struct NolaCoreChildPump {
    pump_id: String,
    cancel: Arc<AtomicBool>,
    closed: AtomicBool,
    event_rx: Mutex<mpsc::Receiver<ChildPumpEvent>>,
    event_tx: Mutex<Option<mpsc::Sender<ChildPumpEvent>>>,
    response_tx: Mutex<Option<mpsc::Sender<Value>>>,
    pending_tickets: Arc<Mutex<BTreeMap<u64, mpsc::Sender<Value>>>>,
    finished: Arc<AtomicBool>,
    terminal_error: Arc<Mutex<Option<String>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn ffi_canonical_error(code: &str, msg: impl Into<String>) -> Value {
    serde_json::to_value(nola_types::CanonicalError::from_code(code, msg))
        .unwrap_or_else(|_| json!({}))
}

fn enrich_ffi_error_value(mut val: Value) -> Value {
    let Some(obj) = val.as_object_mut() else {
        return val;
    };
    if obj.contains_key("error_detail") {
        return val;
    }
    let status = obj.str_any(&["status"]);
    let is_error = obj.get("ok") == Some(&Value::Bool(false))
        || status == Some("rejected")
        || status == Some("conflict");
    if !is_error {
        return val;
    }
    if let Some(err_obj) = obj.get("error").and_then(Value::as_object) {
        if err_obj.contains_key("schema_version") {
            obj.insert("error_detail".to_string(), Value::Object(err_obj.clone()));
            return val;
        }
    }
    let (code, msg) = match obj.get("error") {
        Some(Value::Object(err_obj)) => {
            let code = err_obj.str_any(&["code"])
                .filter(|s| !s.is_empty())
                .unwrap_or("internal_error")
                .to_string();
            let msg = err_obj.str_any(&["message"])
                .filter(|s| !s.is_empty())
                .unwrap_or(&code)
                .to_string();
            (code, msg)
        }
        Some(Value::String(err_str)) if !err_str.is_empty() => {
            let code = obj.str_any(&["code"])
                .filter(|s| !s.is_empty())
                .unwrap_or("internal_error")
                .to_string();
            (code, err_str.clone())
        }
        _ if status == Some("conflict") => (
            "revision_conflict".to_string(),
            "revision conflict".to_string(),
        ),
        _ => ("internal_error".to_string(), "operation failed".to_string()),
    };
    obj.insert("error_detail".to_string(), ffi_canonical_error(&code, msg));
    val
}

fn to_owned_c_json(val: Value) -> *mut c_char {
    to_owned_c_string(enrich_ffi_error_value(val).to_string())
}

fn to_owned_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| CString::new("{}").unwrap())
        .into_raw()
}

fn panic_payload_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn ffi_catch_cstr<F: FnOnce() -> *mut c_char>(f: F) -> *mut c_char {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(ptr) => ptr,
        Err(payload) => {
            let msg = panic_payload_message(payload);
            to_owned_c_json(json!({
                "ok": false,
                "code": "internal_panic",
                "error": "internal_panic",
                "message": msg
            }))
        }
    }
}

fn ffi_catch_ptr<T, F: FnOnce() -> *mut T>(f: F) -> *mut T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(ptr) => ptr,
        Err(_) => std::ptr::null_mut(),
    }
}

fn ffi_catch_bool<F: FnOnce() -> bool>(f: F) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(false)
}

fn ffi_catch_usize<F: FnOnce() -> usize>(f: F) -> usize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(0)
}

fn ffi_catch_void<F: FnOnce()>(f: F) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

unsafe fn parse_json_slice(ptr: *const u8, len: usize) -> Option<Value> {
    if ptr.is_null() || len == 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    serde_json::from_slice(slice).ok()
}

/// Free a C string previously returned by any `nola_core_*` function.
///
/// # Safety
/// `ptr` must be null or a pointer previously returned by `nola_core_*`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_free_c_string(ptr: *mut c_char) {
    ffi_catch_void(|| {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
    })
}

/// Alias for `nola_core_free_c_string` used by Apple/Android model privacy bridges.
///
/// # Safety
/// `ptr` must be null or a pointer previously returned by `nola_core_redact_model_request_json`.
#[no_mangle]
pub unsafe extern "C" fn nola_model_privacy_free(ptr: *mut c_char) {
    ffi_catch_void(|| {
    unsafe { nola_core_free_c_string(ptr) };
    })
}

macro_rules! ffi_abi_v1 {
    ($($name:ident),* $(,)?) => {
        $(
            #[no_mangle]
            pub extern "C" fn $name() -> u32 { ABI_V1 }
        )*
    };
}

macro_rules! ffi_stream_handle {
    ($ty:ty, $field:tt, $poll:ident, $cancel:ident, $free:ident) => {
        #[no_mangle]
        pub unsafe extern "C" fn $poll(handle: *mut $ty, wait_ms: u32) -> *mut c_char {
            ffi_catch_cstr(|| {
                if handle.is_null() {
                    return to_owned_c_string(json!({"kind": "eof"}).to_string());
                }
                to_owned_c_string(unsafe { &*handle }.$field.poll(wait_ms).to_string())
            })
        }

        #[no_mangle]
        pub unsafe extern "C" fn $cancel(handle: *mut $ty) {
            ffi_catch_void(|| {
                if !handle.is_null() {
                    unsafe { &*handle }.$field.cancel();
                }
            });
        }

        #[no_mangle]
        pub unsafe extern "C" fn $free(handle: *mut $ty) {
            ffi_catch_void(|| {
                if !handle.is_null() {
                    drop(unsafe { Box::from_raw(handle) });
                }
            });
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

unsafe fn ffi_start_handle<T>(
    error_out: *mut *mut c_char,
    panic_msg: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> *mut T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(val)) => Box::into_raw(Box::new(val)),
        Ok(Err(msg)) => {
            if !error_out.is_null() {
                unsafe { *error_out = to_owned_c_string(msg) };
            }
            std::ptr::null_mut()
        }
        Err(_) => {
            if !error_out.is_null() {
                unsafe { *error_out = to_owned_c_string(panic_msg.into()) };
            }
            std::ptr::null_mut()
        }
    }
}

ffi_abi_v1!(
    nola_core_application_abi_version,
    nola_core_intelligence_abi_version,
    nola_core_context_engine_abi_version,
    nola_core_memory_selection_abi_version,
    nola_core_data_source_abi_version,
    nola_core_resource_access_abi_version,
    nola_core_tool_policy_abi_version,
    nola_core_prompt_composer_abi_version,
    nola_core_llm_stream_abi_version,
    nola_core_agent_turn_abi_version,
    nola_core_remote_host_abi_version,
);

#[no_mangle]
pub extern "C" fn nola_core_application_service_protocol_version() -> u32 {
    PROTOCOL_VERSION
}

#[no_mangle]
pub extern "C" fn nola_v2_version() -> *const c_char {
    VERSION_CSTR.as_ptr().cast()
}

/// Open a Nola v2 application store handle.
///
/// # Safety
/// `path_utf8` must point to `path_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_open(
    path_utf8: *const u8,
    path_len: usize,
) -> *mut NolaCoreApplication {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    set_last_open_error(None);
    if path_utf8.is_null() || path_len == 0 {
        set_last_open_error(Some("empty database path".into()));
        return std::ptr::null_mut();
    }
    let slice = unsafe { std::slice::from_raw_parts(path_utf8, path_len) };
    let path_str = match std::str::from_utf8(slice) {
        Ok(s) => s,
        Err(e) => {
            set_last_open_error(Some(format!("invalid UTF-8 database path: {e}")));
            return std::ptr::null_mut();
        }
    };
    let db_path = PathBuf::from(path_str);
    let store = match Store::open(&db_path) {
        Ok(s) => s,
        Err(e) => {
            set_last_open_error(Some(format!("failed to open store: {e}")));
            return std::ptr::null_mut();
        }
    };
    if let Err(e) =
        crate::config::bind_store_vault_path(&store, &crate::config::default_vault_path(&db_path))
    {
        set_last_open_error(Some(format!("failed to bind store vault path: {e}")));
        return std::ptr::null_mut();
    }
    // Unreadable recovery data must not make other conversations inaccessible.
    if let Err(e) = crate::daemon::recover_embedded_turns(&store) {
        eprintln!("Embedded turn recovery deferred: {e}");
    }
    let ws = db_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let suite = ModulesSuite::new(store.clone(), ws, None);
    let vault = Vault::open(crate::config::default_vault_path(&db_path))
        .ok()
        .map(Arc::new);
    let mcp = Arc::new(McpManager::new(vault));
    if let Ok(mut slot) = active_app_store_slot().lock() {
        *slot = Some(store.clone());
    }
    Box::into_raw(Box::new(NolaCoreApplication {
        inner: Arc::new(AppInner { store, suite, mcp }),
    }))
    })) {
        Ok(ptr) => ptr,
        Err(payload) => {
            let msg = panic_payload_message(payload);
            set_last_open_error(Some(format!("internal panic: {msg}")));
            std::ptr::null_mut()
        }
    }
}

/// Return a borrowed pointer to the last error message from `nola_core_application_open`
/// on the current thread, or NULL. Valid until the next `nola_core_application_open` call
/// on the same thread; callers MUST NOT free this pointer.
#[no_mangle]
pub extern "C" fn nola_core_application_last_open_error() -> *const c_char {
    LAST_OPEN_ERROR.with(|slot| match slot.borrow().as_ref() {
        Some(cstr) => cstr.as_ptr(),
        None => std::ptr::null(),
    })
}

/// Free a handle returned by `nola_core_application_open` or `nola_core_mobile_mcp_retain`.
///
/// # Safety
/// `app` must be null or a valid pointer returned by `nola_core_application_open` / `retain`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_free(app: *mut NolaCoreApplication) {
    ffi_catch_void(|| {
    if !app.is_null() {
        let boxed = unsafe { Box::from_raw(app) };
        let inner = boxed.inner;
        let mut slot = active_app_store_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let matches_slot = slot
            .as_ref()
            .is_some_and(|active| active.ptr_eq(&inner.store));
        match Arc::try_unwrap(inner) {
            Ok(_last_inner) => {
                if matches_slot {
                    *slot = None;
                }
            }
            Err(still_shared) => {
                drop(still_shared);
            }
        }
    }
    })
}

/// Retain an additional handle pointing to the same `NolaCoreApplication` store.
///
/// # Safety
/// `app` must be null or a valid pointer returned by `nola_core_application_open`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_mobile_mcp_retain(
    app: *mut NolaCoreApplication,
) -> *mut NolaCoreApplication {
    ffi_catch_ptr(|| {
    if app.is_null() {
        return std::ptr::null_mut();
    }
    let app_ref = unsafe { &*app };
    Box::into_raw(Box::new(NolaCoreApplication {
        inner: Arc::clone(&app_ref.inner),
    }))
    })
}

/// Execute a JSON envelope against an opened `NolaCoreApplication` and return an owned JSON C string.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_execute(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() || json_ptr.is_null() {
        return to_owned_c_json(json!({
            "status": "rejected",
            "error": {"code": "invalid_argument", "message": "null pointer"},
            "error_detail": ffi_canonical_error("invalid_argument", "null pointer")
        }));
    }
    let app_ref = unsafe { &*app };
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return to_owned_c_json(json!({
            "status": "rejected",
            "error": {"code": "invalid_argument", "message": "invalid json"},
            "error_detail": ffi_canonical_error("invalid_argument", "invalid json")
        }));
    };
    let resp = handle_envelope(&app_ref.inner.store, &app_ref.inner.suite, &req);
    to_owned_c_json(resp)
    })
}

/// Submit an idempotent command envelope wrapped in the mobile outer envelope `{"ok": true, "result": <Receipt>}`.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_submit(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() {
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "null_application", "message": "null application handle"}}),
        );
    }
    let app_ref = unsafe { &*app };
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "invalid_json", "message": "invalid json request"}}),
        );
    };
    let receipt = handle_envelope(&app_ref.inner.store, &app_ref.inner.suite, &req);
    if receipt.str_any(&["status"]) == Some("rejected") {
        if let Some(err) = receipt.get("error") {
            if err.str_any(&["code"]) == Some("invalid_command") {
                return to_owned_c_json(json!({
                    "ok": false,
                    "error": err,
                    "result": receipt
                }));
            }
        }
    }
    to_owned_c_json(json!({"ok": true, "result": receipt}))
    })
}

/// Dispatch trusted expert-host operations against the application store.
/// Handles both `{request_id, operation}` (Android/iOS/macOS) and `{request_id, command}` envelopes,
/// returning `{"ok": true, "request_id": ..., "result": ...}`.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_expert_host_operation(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() || json_ptr.is_null() {
        return to_owned_c_json(json!({
            "ok": false,
            "request_id": "",
            "error": {
                "code": "null_pointer",
                "message": "null application or request pointer",
                "outcome_pending": false
            }
        }));
    }
    let app_ref = unsafe { &*app };
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return to_owned_c_json(json!({
            "ok": false,
            "request_id": "",
            "error": {
                "code": "invalid_json",
                "message": "invalid json request",
                "outcome_pending": false
            }
        }));
    };
    let req_id = req.str_or(&["request_id"], "")
        .to_string();
    let client_id = req.str_or(&["client_id"], "");

    let envelope_resp = if req.get("command").is_some() {
        handle_envelope(&app_ref.inner.store, &app_ref.inner.suite, &req)
    } else if let Some(op_val) = req.get("operation") {
        let wrapped_native = json!({
            "request_id": req_id,
            "client_id": client_id,
            "command": {
                "type": "native_expert_host_operation",
                "operation": op_val
            }
        });
        handle_envelope(&app_ref.inner.store, &app_ref.inner.suite, &wrapped_native)
    } else {
        handle_envelope(&app_ref.inner.store, &app_ref.inner.suite, &req)
    };

    if envelope_resp.str_any(&["status"]) == Some("committed") {
        let res = envelope_resp.get("result").cloned().unwrap_or(Value::Null);
        to_owned_c_string(
            json!({
                "ok": true,
                "request_id": req_id,
                "result": res
            })
            .to_string(),
        )
    } else {
        let mut err = envelope_resp
            .get("error")
            .cloned()
            .unwrap_or_else(|| json!({"code": "rejected", "message": "operation rejected"}));
        if let Some(obj) = err.as_object_mut() {
            obj.entry("outcome_pending".to_string())
                .or_insert_with(|| json!(false));
            obj.insert("request_id".into(), json!(req_id));
        } else {
            err = json!({
                "code": "rejected",
                "message": err.to_string(),
                "outcome_pending": false,
                "request_id": req_id
            });
        }
        to_owned_c_json(json!({
            "ok": false,
            "request_id": req_id,
            "error": err
        }))
    }
    })
}

/// Attest an edited resend host policy against the application store.
/// Validates `core_config` and `submission` structure and verifies target conversation/prepared resend
/// existence and consistency against `app.inner.store`.
///
/// # Safety
/// `app` must be valid; `target_ptr`/`config_ptr` must point to readable bytes when lengths > 0.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_attest_resend_host_policy(
    app: *mut NolaCoreApplication,
    target_ptr: *const u8,
    target_len: usize,
    config_ptr: *const u8,
    config_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let fail = |code: &str, message: &str| {
        to_owned_c_json(json!({"ok": false, "error": {"code": code, "message": message}}))
    };
    if app.is_null() {
        return fail("null_application", "null application handle");
    }
    if target_ptr.is_null() || target_len == 0 || target_len > 512 {
        return fail(
            "invalid_argument",
            "target must be non-empty and <= 512 bytes",
        );
    }
    let target_slice = unsafe { std::slice::from_raw_parts(target_ptr, target_len) };
    let target_str = match std::str::from_utf8(target_slice) {
        Ok(s) if !s.trim().is_empty() => s.trim(),
        _ => return fail("invalid_argument", "target must be non-empty UTF-8"),
    };
    let Some(config) = (unsafe { parse_json_slice(config_ptr, config_len) }) else {
        return fail(
            "resend_host_policy_rejected",
            "host policy configuration must be valid JSON",
        );
    };
    let Some(cfg_obj) = config.as_object() else {
        return fail(
            "resend_host_policy_rejected",
            "host policy configuration must be a JSON object",
        );
    };
    let Some(core_config) = cfg_obj.get("core_config").filter(|v| v.is_object()) else {
        return fail(
            "resend_host_policy_rejected",
            "missing required 'core_config' object",
        );
    };
    let Some(submission) = cfg_obj.get("submission").filter(|v| v.is_object()) else {
        return fail(
            "resend_host_policy_rejected",
            "missing required 'submission' object",
        );
    };

    let app_ref = unsafe { &*app };
    let store = &app_ref.inner.store;
    let session = store.get_session(target_str).ok().flatten();
    let prepared_edited = store
        .get_kv(&format!("prepared_edited_resend:{target_str}"))
        .ok()
        .flatten();
    let prepared_in_place = store
        .get_kv(&format!("prepared_in_place_resend:{target_str}"))
        .ok()
        .flatten();
    if session.is_none() && prepared_edited.is_none() && prepared_in_place.is_none() {
        return fail(
            "resend_host_policy_rejected",
            "target conversation or prepared resend does not exist in store",
        );
    }

    if let Some(cfg_conv) = core_config.str_any(&["conversation_id", "session_id"])
        .filter(|s| !s.trim().is_empty())
    {
        if cfg_conv != target_str {
            return fail(
                "resend_host_policy_rejected",
                "core_config conversation_id does not match target",
            );
        }
    }
    if let Some(sub_conv) = submission.str_any(&["conversation_id"])
        .filter(|s| !s.trim().is_empty())
    {
        if sub_conv != target_str {
            return fail(
                "resend_host_policy_rejected",
                "submission conversation_id does not match target",
            );
        }
    }
    if let Some(prepared) = prepared_edited.as_ref().or(prepared_in_place.as_ref()) {
        if let Some(prep_conv) = prepared.str_any(&["conversation_id"])
            .filter(|s| !s.trim().is_empty())
        {
            if prep_conv != target_str {
                return fail(
                    "resend_host_policy_rejected",
                    "prepared resend record conversation_id mismatch",
                );
            }
        }
        if let (Some(prep_msg), Some(sub_msg)) = (
            prepared.str_any(&["target_message_id", "message_id"]),
            submission.str_any(&["target_message_id", "message_id"]),
        ) {
            if prep_msg != sub_msg {
                return fail(
                    "resend_host_policy_rejected",
                    "submission message_id does not match prepared resend target",
                );
            }
        }
    }

    let canonical_payload = json!({
        "target": target_str,
        "core_config": core_config,
        "submission": submission
    });
    let digest = sha256_hex(canonical_payload.to_string().as_bytes());
    let _ = store.set_kv(
        &format!("resend_attestation:{target_str}"),
        &json!({
            "attested": true,
            "target": target_str,
            "conversation_id": target_str,
            "policy_digest": digest,
            "attested_at_ms": now_ms()
        }),
    );
    to_owned_c_string(
        json!({
            "ok": true,
            "result": {
                "attested": true,
                "target": target_str,
                "conversation_id": target_str,
                "policy_digest": digest
            }
        })
        .to_string(),
    )
    })
}

/// Ingest personal intelligence events, memory candidates, and task outcomes into SQLite FTS5.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_ingest(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() {
        return to_owned_c_string(json!({"ok": false, "error": "null application"}).to_string());
    }
    let app_ref = unsafe { &*app };
    let req = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
    let ts = now_ms();
    let mut ingested_events = 0usize;
    let mut ingested_memories = 0usize;
    let mut ingested_outcomes = 0usize;

    if let Some(events) = req.arr_any(&["events"]) {
        for ev in events {
            let id = ev.str_any(&["id"])
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let title = ev.str_or(&["subject", "kind"], "event")
                .to_string();
            let summary = ev.str_or(&["summary"], "")
                .to_string();
            let item = MemoryItem {
                id: id.clone(),
                namespace: "intelligence:event".into(),
                title,
                content: if summary.is_empty() {
                    ev.to_string()
                } else {
                    summary
                },
                tags: vec![ev.to_string()],
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            if app_ref.inner.store.upsert_memory(&item).is_ok() {
                ingested_events += 1;
            }
        }
    }

    if let Some(cands) = req.arr_any(&["memory_candidates"]) {
        for cand in cands {
            let id = cand.str_any(&["semantic_key"])
                .filter(|s| !s.is_empty())
                .map(|k| format!("mem:{k}"))
                .unwrap_or_else(new_id);
            let statement = cand.str_or(&["statement", "content"], "")
                .to_string();
            let kind = cand.str_or(&["kind"], "semantic")
                .to_string();
            let mut cand_val = cand.clone();
            if let Some(obj) = cand_val.as_object_mut() {
                let missing_status = obj.str_any(&["status"])
                    .map(|s| s.trim().is_empty())
                    .unwrap_or(true);
                if missing_status {
                    obj.insert("status".into(), json!("active"));
                }
            }
            let item = MemoryItem {
                id,
                namespace: "intelligence:memory".into(),
                title: kind,
                content: statement,
                tags: vec![cand_val.to_string()],
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            if app_ref.inner.store.upsert_memory(&item).is_ok() {
                ingested_memories += 1;
            }
        }
    }

    if let Some(outcomes) = req.arr_any(&["outcomes"]) {
        for out in outcomes {
            let id = out.str_any(&["id"])
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let task_type = out.str_or(&["task_type"], "task")
                .to_string();
            let item = MemoryItem {
                id,
                namespace: "intelligence:outcome".into(),
                title: task_type,
                content: out.to_string(),
                tags: vec![out.to_string()],
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            if app_ref.inner.store.upsert_memory(&item).is_ok() {
                ingested_outcomes += 1;
            }
        }
    }

    // Also support flat `{title, content}` ingestion for simple callers.
    if ingested_events == 0 && ingested_memories == 0 && ingested_outcomes == 0 {
        let content = req.str_or(&["content", "text"], "")
            .to_string();
        if !content.is_empty() {
            let id = req.str_any(&["id"])
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let title = req.str_or(&["title"], "Intelligence")
                .to_string();
            let item = MemoryItem {
                id: id.clone(),
                namespace: "intelligence:memory".into(),
                title,
                content,
                tags: Vec::new(),
                created_at_ms: ts,
                updated_at_ms: ts,
            };
            if app_ref.inner.store.upsert_memory(&item).is_ok() {
                ingested_memories += 1;
            }
        }
    }

    to_owned_c_string(
        json!({
            "ok": true,
            "ingested_events": ingested_events,
            "ingested_memories": ingested_memories,
            "ingested_outcomes": ingested_outcomes
        })
        .to_string(),
    )
    })
}

/// Recall matching intelligence memory items and build formatted recall context.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_recall(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() {
        return to_owned_c_string(json!({"ok": false, "context": "", "items": []}).to_string());
    }
    let app_ref = unsafe { &*app };
    let req = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
    let query = req.str_or(&["query"], "");
    let limit = req.u64_any(&["limit"]).unwrap_or(20) as usize;
    let scored = app_ref
        .inner
        .store
        .search_memory_scored(
            query,
            Some(&["intelligence:memory", "default", "intelligence:event"]),
            limit.saturating_mul(3).clamp(20, 120),
        )
        .unwrap_or_default();
    let mut items = Vec::new();
    for (item, _) in scored {
        if !item.eligible_for_context_recall() {
            continue;
        }
        if items.len() >= limit {
            break;
        }
        // This legacy API has no session or provider identity. Only public,
        // active global memories may enter its prompt.
        let meta = nola_modules::load_memory_metadata(&app_ref.inner.store, &item.id);
        if meta.scope != nola_modules::MemoryScope::Global
            || meta.sensitivity == nola_modules::MemorySensitivity::Sensitive
            || meta.superseded_by.is_some()
            || meta.valid_until_ms.is_some_and(|end| end <= nola_types::now_ms())
            || meta.valid_from_ms.is_some_and(|start| start > nola_types::now_ms())
        {
            continue;
        }
        items.push(item);
    }
    let context = items
        .iter()
        .map(|i| format!("- {}: {}", i.title, i.content))
        .collect::<Vec<_>>()
        .join("\n");
    to_owned_c_string(json!({"ok": true, "context": context, "items": items}).to_string())
    })
}

/// Snapshot stored intelligence state in schema v1 format (`events`, `memories`, `strategies`, `outcomes`).
///
/// # Safety
/// `app` must be valid.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_snapshot(
    app: *mut NolaCoreApplication,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if app.is_null() {
        return to_owned_c_string(
            json!({"schema_version": 1, "events": [], "memories": [], "strategies": [], "outcomes": []})
                .to_string(),
        );
    }
    let app_ref = unsafe { &*app };
    let parse_items = |ns: &str| -> Vec<Value> {
        app_ref
            .inner
            .store
            .search_memory("", Some(ns), 500)
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                m.tags
                    .first()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or_else(|| {
                        json!({"id": m.id, "title": m.title, "statement": m.content, "content": m.content, "status": "active"})
                    })
            })
            .collect()
    };
    let events = parse_items("intelligence:event");
    let memories = parse_items("intelligence:memory");
    // Additive projection for the two mobile dashboards. Keep the raw
    // intelligence arrays intact for existing callers and activity history.
    let store = &app_ref.inner.store;
    let now = nola_types::now_ms();
    let Ok(snapshot) = store.memory_snapshot() else {
        return std::ptr::null_mut();
    };
    let active: Vec<Value> = snapshot
        .into_iter()
        .filter(|item| item.eligible_for_context_recall())
        .filter_map(|item| {
            let meta = nola_modules::load_memory_metadata(store, &item.id);
            if !meta.is_active_at(now) {
                return None;
            }
            let mut kind = meta.kind;
            let mut confidence = meta.confidence;
            let mut evidence = Vec::<String>::new();
            if item.namespace == "intelligence:memory" {
                if let Some(candidate) = item.tags.first().and_then(|tag| serde_json::from_str::<Value>(tag).ok()) {
                    if candidate.str_or(&["status"], "active") != "active" { return None; }
                    kind = if candidate.arr_any(&["tags"]).is_some_and(|tags| tags.iter().any(|t| t == "response_preference")) {
                        nola_modules::MemoryKind::Preference
                    } else {
                        candidate.str_any(&["kind"]).and_then(nola_modules::MemoryKind::parse).unwrap_or(kind)
                    };
                    confidence = candidate.get("confidence").and_then(Value::as_f64).map_or(confidence, |v| v as f32);
                    evidence.extend(candidate.arr_any(&["source_event_ids"]).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
                }
            } else if let Some(session) = meta.provenance.session_id {
                evidence.push(session);
            }
            Some(json!({"id":item.id, "statement":item.content, "kind":kind.as_str(),
                "confidence":confidence, "status":"active", "source_event_ids":evidence}))
        }).collect();
    let outcomes = parse_items("intelligence:outcome");
    let strategies: Vec<Value> = app_ref
        .inner
        .store
        .list_module_records::<Value>("memory_strategy")
        .unwrap_or_default();
    to_owned_c_string(
        json!({
            "schema_version": 1,
            "events": events,
            "memories": memories,
            "active_memories": active,
            "strategies": strategies,
            "outcomes": outcomes
        })
        .to_string(),
    )
    })
}

/// Clear stored intelligence memory items across all intelligence namespaces.
///
/// # Safety
/// `app` must be valid.
#[no_mangle]
pub unsafe extern "C" fn nola_core_application_intelligence_clear(
    app: *mut NolaCoreApplication,
) -> bool {
    ffi_catch_bool(|| {
    if app.is_null() {
        return false;
    }
    let app_ref = unsafe { &*app };
    app_ref.inner.store.with_write_tx(|tx| {
        for item in tx.memory_snapshot()? {
            if matches!(item.namespace.as_str(), "intelligence" | "intelligence:event"
                | "intelligence:memory" | "intelligence:outcome") {
                tx.delete_memory(&item.id)?;
            }
        }
        Ok(())
    }).is_ok()
    })
}

fn resolve_recall_store(req: &Value) -> Option<Store> {
    if let Some(path) = req.str_any(&["db_path"])
        .filter(|s| !s.trim().is_empty())
    {
        if let Ok(store) = Store::open(Path::new(path)) {
            return Some(store);
        }
    }
    if let Ok(guard) = active_app_store_slot().lock() {
        if let Some(store) = guard.as_ref() {
            return Some(store.clone());
        }
    }
    let default_db = crate::config::default_db_path();
    if default_db.exists() {
        if let Ok(store) = Store::open(&default_db) {
            return Some(store);
        }
    }
    None
}

/// Personal intelligence recall: scores caller-supplied `items`/`memories`/`records` when present,
/// or queries the active/default `Store` (`search_memory_v2` + `list_module_records("memory_strategy")`)
/// when `items` is omitted (matching macOS `MacPersonalIntelligenceCore`).
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_intelligence_recall(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return to_owned_c_string(
            json!({"ok": true, "context": "", "items": [], "strategies": []}).to_string(),
        );
    };
    let query = req.str_or(&["query"], "")
        .trim();
    let limit = req.u64_any(&["limit"])
        .unwrap_or(20)
        .clamp(1, 200) as usize;
    let minimum_score = req
        .get("minimum_score")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let caller_items = req.arr_any(&["items", "memories", "records"])
        .cloned();

    let query_tokens: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.chars().count() >= 2)
        .collect();

    if let Some(raw_items) = caller_items {
        let mut scored: Vec<(usize, i64, Value)> = Vec::new();
        for item in raw_items {
            let title = item.str_or(&["title", "summary", "kind"], "");
            let body = item.str_any(&["content", "statement", "text"])
                .or_else(|| item.as_str())
                .unwrap_or("");
            let tags_text = item.arr_any(&["tags"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| t.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let haystack = format!("{title} {body} {tags_text}").to_ascii_lowercase();
            let score = if query_tokens.is_empty() {
                1usize
            } else {
                query_tokens
                    .iter()
                    .filter(|tok| haystack.contains(tok.as_str()))
                    .count()
            };
            if score == 0 {
                continue;
            }
            let ratio = if query_tokens.is_empty() {
                1.0
            } else {
                score as f64 / query_tokens.len() as f64
            };
            if ratio < minimum_score {
                continue;
            }
            let recency = item.i64_any(&["updated_at_ms", "created_at_ms", "timestamp_ms"])
                .unwrap_or(0);
            scored.push((score, recency, item));
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        scored.truncate(limit);

        let items: Vec<Value> = scored.into_iter().map(|(_, _, v)| v).collect();
        let context = format_recall_context(&items, &[]);
        return to_owned_c_string(
            json!({"ok": true, "context": context, "items": items, "strategies": []}).to_string(),
        );
    }

    // Store-backed recall when `items` is omitted (macOS `MacPersonalIntelligenceCore`).
    let Some(store) = resolve_recall_store(&req) else {
        return to_owned_c_string(
            json!({"ok": true, "context": "", "items": [], "strategies": []}).to_string(),
        );
    };

    let filter = MemorySearchFilter::default();
    let mut recalled_v2 = search_memory_v2(&store, query, &filter, limit).unwrap_or_default();
    if recalled_v2.is_empty() && !query.is_empty() {
        // Fallback: broader token search over all stored memories
        if let Ok(all_mem) = store.search_memory("", None, 200) {
            let now = nola_types::now_ms();
            for m in all_mem.into_iter().filter(|m| m.eligible_for_context_recall()) {
                let hay =
                    format!("{} {} {}", m.title, m.content, m.tags.join(" ")).to_ascii_lowercase();
                let hits = query_tokens
                    .iter()
                    .filter(|tok| hay.contains(tok.as_str()))
                    .count();
                if hits > 0 {
                    let meta = nola_modules::load_memory_metadata(&store, &m.id);
                    if meta.is_active_at(now) {
                        recalled_v2.push(nola_modules::MemoryRecordV2::from_parts(m, meta));
                    }
                }
            }
            recalled_v2.truncate(limit);
        }
    }

    let mut items: Vec<Value> = Vec::new();
    for rec in recalled_v2 {
        let hay = format!(
            "{} {} {}",
            rec.item.title,
            rec.item.content,
            rec.item.tags.join(" ")
        )
        .to_ascii_lowercase();
        let score = if query_tokens.is_empty() {
            1.0
        } else {
            let hits = query_tokens
                .iter()
                .filter(|tok| hay.contains(tok.as_str()))
                .count();
            if hits > 0 {
                (hits as f64 / query_tokens.len() as f64).max(0.5)
            } else {
                // FTS5 BM25 matched stem/CJK substring
                0.5
            }
        };
        if score < minimum_score {
            continue;
        }
        items.push(json!({
            "id": rec.item.id,
            "namespace": rec.item.namespace,
            "title": rec.item.title,
            "content": rec.item.content,
            "tags": rec.item.tags,
            "score": score,
            "confidence": rec.confidence,
            "importance": rec.importance,
            "updated_at_ms": rec.item.updated_at_ms
        }));
    }

    let raw_strategies = store
        .list_module_records::<Value>("memory_strategy")
        .unwrap_or_default();
    let mut scored_strategies: Vec<(usize, Value)> = Vec::new();
    for strat in raw_strategies {
        let text = strat.to_string().to_ascii_lowercase();
        let hits = if query_tokens.is_empty() {
            1
        } else {
            query_tokens
                .iter()
                .filter(|tok| text.contains(tok.as_str()))
                .count()
        };
        if hits > 0 {
            let ratio = if query_tokens.is_empty() {
                1.0
            } else {
                hits as f64 / query_tokens.len() as f64
            };
            if ratio >= minimum_score {
                scored_strategies.push((hits, strat));
            }
        }
    }
    scored_strategies.sort_by_key(|b| std::cmp::Reverse(b.0));
    scored_strategies.truncate(limit);
    let strategies: Vec<Value> = scored_strategies.into_iter().map(|(_, v)| v).collect();

    let context = format_recall_context(&items, &strategies);
    to_owned_c_string(
        json!({
            "ok": true,
            "context": context,
            "items": items,
            "strategies": strategies
        })
        .to_string(),
    )
    })
}

fn format_recall_context(items: &[Value], strategies: &[Value]) -> String {
    let mut lines: Vec<String> = items
        .iter()
        .filter_map(|item| {
            if let Some(s) = item.as_str() {
                return Some(format!("- {s}"));
            }
            let title = item.str_or(&["title", "summary"], "");
            let content = item.str_or(&["content", "statement", "text"], "");
            if title.is_empty() && content.is_empty() {
                None
            } else if title.is_empty() {
                Some(format!("- {content}"))
            } else {
                Some(format!("- {title}: {content}"))
            }
        })
        .collect();
    for strat in strategies {
        let title = strat.str_or(&["title", "name", "id"], "Strategy");
        let summary = strat.str_or(&["summary", "content", "guidance"], "");
        if !summary.is_empty() {
            lines.push(format!("- [Strategy] {title}: {summary}"));
        }
    }
    lines.join("\n")
}

/// Deterministic context compaction planner for mobile/macOS hosts.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_context_plan(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let window = nola_types::resolve_context_window(
        req.u64_any(&["context_window_tokens"])
            .map(|v| v as usize),
    );
    let reserved = req.u64_any(&["reserved_output_tokens"])
        .unwrap_or(16_384) as usize;
    let prompt_limit = req.u64_any(&["prompt_token_limit"])
        .map(|v| v as usize)
        .unwrap_or_else(|| window.saturating_sub(reserved).max(4_096));
    let threshold_pct = req.u64_any(&["threshold_percent"])
        .unwrap_or(60) as usize;
    let trigger_tokens = req.u64_any(&["compact_threshold_tokens", "token_threshold"])
        .map(|v| (v as usize).min((prompt_limit * 92) / 100).max(1_024.min(prompt_limit)))
        .unwrap_or_else(|| (prompt_limit * threshold_pct) / 100);
    let estimated = req.u64_any(&["estimated_tokens"])
        .unwrap_or(0) as usize;
    let msg_count = req.u64_any(&["message_count"])
        .unwrap_or(0) as usize;
    let keep_recent = req.u64_any(&["keep_recent_messages"])
        .unwrap_or(8) as usize;
    let min_msgs = req.u64_any(&["min_messages_before_compaction"])
        .unwrap_or(4) as usize;

    let hard_limit_reached = estimated >= prompt_limit;
    let should_compact = msg_count >= min_msgs && estimated >= trigger_tokens;
    let archive_count = if should_compact {
        msg_count.saturating_sub(keep_recent)
    } else {
        0
    };
    let usage_pct = if prompt_limit > 0 {
        (estimated as f64 / prompt_limit as f64) * 100.0
    } else {
        0.0
    };
    let reason = if hard_limit_reached {
        "hard_limit_reached"
    } else if should_compact {
        "threshold_exceeded"
    } else {
        "within_budget"
    };
    to_owned_c_string(
        json!({
            "should_compact": should_compact,
            "hard_limit_reached": hard_limit_reached,
            "trigger_tokens": trigger_tokens,
            "prompt_token_limit": prompt_limit,
            "target_tokens": (trigger_tokens * 75) / 100,
            "keep_recent_messages": keep_recent,
            "archive_message_count": archive_count,
            "usage_percent": usage_pct,
            "reason": reason
        })
        .to_string(),
    )
    })
}

fn message_tool_call_ids(msg: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    for key in ["tool_calls", "toolCalls"] {
        if let Some(arr) = msg.get(key).and_then(|v| v.as_array()) {
            for tc in arr {
                if let Some(id) = tc.str_any(&["id"]) {
                    if !id.is_empty() {
                        ids.push(id.to_string());
                    }
                }
            }
        }
    }
    if let Some(arr) = msg.arr_any(&["content"]) {
        for blk in arr {
            if blk.str_any(&["type"]) == Some("tool_use") {
                if let Some(id) = blk.str_any(&["id"]) {
                    if !id.is_empty() {
                        ids.push(id.to_string());
                    }
                }
            }
        }
    }
    ids
}

fn message_tool_result_ids(msg: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(id) = msg.str_any(&["tool_call_id", "toolCallId", "tool_use_id"])
    {
        if !id.is_empty() {
            ids.push(id.to_string());
        }
    }
    if let Some(arr) = msg.arr_any(&["content"]) {
        for blk in arr {
            if blk.str_any(&["type"]) == Some("tool_result") {
                if let Some(id) = blk.str_any(&["tool_use_id", "tool_call_id"])
                {
                    if !id.is_empty() {
                        ids.push(id.to_string());
                    }
                }
            }
        }
    }
    ids
}

fn is_tool_result_message(msg: &Value) -> bool {
    msg.str_any(&["role"]) == Some("tool")
        || !message_tool_result_ids(msg).is_empty()
}

/// Find the indices belonging to the oldest removable non-system atomic group
/// (never splitting a `tool_call` assistant message from its matching `tool_result` messages).
fn oldest_removable_group_indices(messages: &[Value]) -> Option<Vec<usize>> {
    let start = messages
        .iter()
        .position(|m| m.str_any(&["role"]) != Some("system"))?;
    let mut group = vec![start];
    let call_ids: BTreeSet<String> = message_tool_call_ids(&messages[start])
        .into_iter()
        .collect();
    if !call_ids.is_empty() {
        for (idx, msg) in messages.iter().enumerate().skip(start + 1) {
            if msg.str_any(&["role"]) == Some("tool") {
                let res_ids = message_tool_result_ids(msg);
                if res_ids.is_empty() || res_ids.iter().any(|id| call_ids.contains(id)) {
                    group.push(idx);
                    continue;
                }
            }
            let res_ids = message_tool_result_ids(msg);
            if !res_ids.is_empty() && res_ids.iter().any(|id| call_ids.contains(id)) {
                group.push(idx);
                continue;
            }
            if !is_tool_result_message(msg) {
                break;
            }
        }
    }
    Some(group)
}

/// Deterministic context preparation using Nola v2 token estimation, tool-pair atomic pruning,
/// and real component token metrics.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_context_prepare(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let mut messages = req.arr_any(&["messages"])
        .cloned()
        .unwrap_or_default();
    let tools = req.arr_any(&["tools"])
        .cloned()
        .unwrap_or_default();
    let budget = req.get("budget").cloned().unwrap_or_else(|| json!({}));
    let reserved = budget.u64_any(&["reserved_output_tokens"])
        .unwrap_or(16_384) as usize;
    let window = nola_types::resolve_context_window(
        budget.u64_any(&["context_window_tokens"])
            .map(|v| v as usize),
    );
    let prompt_limit = budget.u64_any(&["prompt_token_limit"])
        .map(|v| v as usize)
        .unwrap_or_else(|| window.saturating_sub(reserved).max(4_096));
    let keep_recent = budget.u64_any(&["keep_recent_messages"])
        .unwrap_or(4) as usize;

    let msg_tokens_before: usize = messages
        .iter()
        .map(estimate_continuation_item_tokens)
        .sum();
    let tool_tokens: usize = tools.iter().map(estimate_json_tokens).sum();
    let before_tokens = msg_tokens_before + tool_tokens;

    // Tier-1 Micro-Compaction first: before dropping any older turns, shrink oversized older
    // `role == "tool"` payloads (> 1,200 chars, beyond the last 4 tool messages) while preserving
    // `output_id`, `path`, `exit_code`, `error`, and a 240-char preview.
    let mut micro_compacted = 0usize;
    let mut current_msg_tokens = msg_tokens_before;
    if current_msg_tokens + tool_tokens > prompt_limit {
        let tool_indices: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                (m.str_any(&["role"]) == Some("tool")).then_some(i)
            })
            .collect();
        let eligible = tool_indices.len().saturating_sub(4);
        for &idx in tool_indices.iter().take(eligible) {
            if let Some(content_str) = messages[idx].get("content").and_then(|v| v.as_str()) {
                if content_str.len() > 1_200 {
                    let before_tok = estimate_continuation_item_tokens(&messages[idx]);
                    let preview: String = content_str.chars().take(240).collect();
                    let mut compact = serde_json::Map::new();
                    compact.insert("compacted".into(), Value::Bool(true));
                    compact.insert("original_bytes".into(), json!(content_str.len()));
                    if let Ok(parsed) = serde_json::from_str::<Value>(content_str) {
                        if let Some(obj) = parsed.as_object() {
                            for key in ["output_id", "path", "exit_code", "error", "count", "status"] {
                                if let Some(v) = obj.get(key) {
                                    if !v.is_object() && !v.is_array() {
                                        compact.insert(key.to_string(), v.clone());
                                    }
                                }
                            }
                        }
                    }
                    compact.insert("preview".into(), Value::String(preview));
                    if let Some(msg_obj) = messages[idx].as_object_mut() {
                        msg_obj.insert("content".into(), Value::String(Value::Object(compact).to_string()));
                    }
                    let after_tok = estimate_continuation_item_tokens(&messages[idx]);
                    current_msg_tokens =
                        current_msg_tokens.saturating_sub(before_tok.saturating_sub(after_tok));
                    micro_compacted += 1;
                }
            }
        }
    }

    // Tier-2 Atomic Group Compaction when STILL exceeding prompt_limit,
    // strictly preserving tool_call / tool_result pair integrity.
    let mut archived = 0usize;
    let mut transactions = 0usize;
    let mut dropped_by_role: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut record_dropped = |removed: &Value, seq_idx: usize| -> usize {
        let role = removed.str_or(&["role"], "unknown")
            .to_string();
        let mid = removed.str_any(&["id"])
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{role}:dropped:{seq_idx}"));
        let tok = estimate_continuation_item_tokens(removed);
        let entry = dropped_by_role
            .entry(role)
            .or_insert_with(|| (0, Vec::new()));
        entry.0 += tok;
        entry.1.push(mid);
        tok
    };
    while current_msg_tokens + tool_tokens > prompt_limit && messages.len() > keep_recent.max(1) {
        let Some(group_indices) = oldest_removable_group_indices(&messages) else {
            break;
        };
        if messages.len().saturating_sub(group_indices.len()) < keep_recent.max(1) {
            break;
        }
        for &idx in group_indices.iter().rev() {
            let removed = messages.remove(idx);
            let tok = record_dropped(&removed, archived);
            current_msg_tokens = current_msg_tokens.saturating_sub(tok);
            archived += 1;
        }
        transactions += 1;
    }

    // Defensive orphan sweep: ensure no surviving tool_result references a pruned tool_call_id.
    let surviving_call_ids: BTreeSet<String> =
        messages.iter().flat_map(message_tool_call_ids).collect();
    if archived > 0 {
        let mut idx = 0;
        while idx < messages.len() {
            let res_ids = message_tool_result_ids(&messages[idx]);
            if !res_ids.is_empty() && res_ids.iter().all(|id| !surviving_call_ids.contains(id)) {
                let removed = messages.remove(idx);
                let tok = record_dropped(&removed, archived);
                current_msg_tokens = current_msg_tokens.saturating_sub(tok);
                archived += 1;
            } else {
                idx += 1;
            }
        }
    }

    let (mut component_metrics, injected_comp_tokens) =
        insert_context_components(&mut messages, req.get("components"));
    if req.get("components").is_none() && !messages.is_empty() {
        let used_ids: Vec<String> = messages
            .iter()
            .enumerate()
            .map(|(i, m)| {
                m.str_any(&["id"])
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("msg:{i}"))
            })
            .collect();
        component_metrics.push(json!({
            "id": "system:messages",
            "component": "system",
            "kind": "system",
            "tokens": current_msg_tokens,
            "used_tokens": current_msg_tokens,
            "dropped_tokens": dropped_by_role.values().map(|(t, _)| *t).sum::<usize>(),
            "truncated_tokens": 0,
            "used_ids": used_ids,
            "dropped_ids": dropped_by_role.values().flat_map(|(_, ids)| ids.clone()).collect::<Vec<_>>(),
            "truncated_ids": [],
            "chars": messages.iter().map(|m| m.to_string().chars().count()).sum::<usize>(),
            "included": true
        }));
    }

    current_msg_tokens += injected_comp_tokens;
    let after_tokens = current_msg_tokens + tool_tokens;
    let changed = archived > 0 || micro_compacted > 0;
    let action = if changed { "compacted" } else { "ready" };
    let reason = if archived > 0 {
        "compacted_to_budget"
    } else if micro_compacted > 0 {
        "micro_compacted_to_budget"
    } else {
        "within_budget"
    };
    let usage_pct = if prompt_limit > 0 {
        (after_tokens as f64 / prompt_limit as f64) * 100.0
    } else {
        0.0
    };
    let payload_digest = sha256_hex(
        json!({"messages": &messages, "tools": &tools})
            .to_string()
            .as_bytes(),
    );

    to_owned_c_string(
        json!({
            "schema_version": 1,
            "action": action,
            "messages": messages,
            "tools": tools,
            "payload_digest": payload_digest,
            "changed": changed,
            "reason": reason,
            "metrics": {
                "message_tokens": current_msg_tokens,
                "tool_schema_tokens": tool_tokens,
                "total_prompt_tokens": after_tokens,
                "prompt_token_limit": prompt_limit,
                "reserved_output_tokens": reserved,
                "usage_percent": usage_pct,
                "before_tokens": before_tokens,
                "after_tokens": after_tokens,
                "trigger_tokens": prompt_limit,
                "target_tokens": prompt_limit,
                "archive_message_count": archived,
                "micro_compacted_tools": micro_compacted,
                "transaction_count": transactions
            },
            "component_metrics": component_metrics
        })
        .to_string(),
    )
    })
}

/// Apply the same per-component bounds to both native preparation entry points.
pub(crate) fn insert_context_components(
    messages: &mut Vec<Value>,
    components: Option<&Value>,
) -> (Vec<Value>, usize) {
    // Compute real component metrics AND inject context components as bounded system messages,
    // emitting all 7 canonical MacCoreComponentMetric keys alongside legacy fields.
    let mut component_metrics: Vec<Value> = Vec::new();
    let mut injected_system_messages: Vec<Value> = Vec::new();
    if let Some(components) = components.and_then(|v| v.as_array()) {
        for comp in components {
            // Never turn an invalid source reference into unscoped system text.
            if ["context_source_id", "context_system_source"].iter().any(|key| {
                comp.get(*key).is_some_and(|origin| !origin.is_null()
                    && origin.as_str().is_none_or(|id| id.trim().is_empty()))
            }) {
                continue;
            }
            let id = comp.str_or(&["id", "kind"], "component");
            let kind = comp.str_or(&["kind"], "context");
            let raw_text = comp.str_any(&["content"])
                .map(ToString::to_string)
                .unwrap_or_else(|| comp.to_string());
            let raw_chars = raw_text.chars().count();
            let raw_tokens = estimate_text_tokens(&raw_text);
            let max_comp_chars = if kind == "platform_data" {
                3_500
            } else {
                16_000
            };
            let (bounded_text, was_truncated) = if raw_chars > max_comp_chars {
                let prefix: String = raw_text.chars().take(max_comp_chars).collect();
                (format!("{prefix}\n...[truncated]"), true)
            } else {
                (raw_text, false)
            };
            let used_tok = estimate_text_tokens(&bounded_text);
            let truncated_tok = if was_truncated {
                raw_tokens.saturating_sub(used_tok)
            } else {
                0
            };
            if !bounded_text.trim().is_empty() {
                let mut message = json!({
                    "id": id, "role": "system", "content": bounded_text, "context_kind": kind
                });
                for key in ["context_source_id", "context_system_source"] {
                    if let Some(origin) = comp.get(key).and_then(Value::as_str) {
                        message[key] = json!(origin);
                    }
                }
                injected_system_messages.push(message);
            }
            component_metrics.push(json!({
                "id": id,
                "component": id,
                "kind": kind,
                "tokens": used_tok,
                "used_tokens": used_tok,
                "dropped_tokens": 0,
                "truncated_tokens": truncated_tok,
                "used_ids": if was_truncated { json!([]) } else { json!([id]) },
                "dropped_ids": [],
                "truncated_ids": if was_truncated { json!([id]) } else { json!([]) },
                "chars": bounded_text.chars().count(),
                "included": true
            }));
        }
    }
    let mut injected_comp_tokens = 0usize;
    if !injected_system_messages.is_empty() {
        for msg in &injected_system_messages {
            injected_comp_tokens += estimate_text_tokens(&msg.to_string());
        }
        let insert_pos = messages
            .iter()
            .position(|m| m.str_any(&["role"]) != Some("system"))
            .unwrap_or(messages.len());
        for (offset, msg) in injected_system_messages.into_iter().enumerate() {
            messages.insert(insert_pos + offset, msg);
        }
    }
    (component_metrics, injected_comp_tokens)
}

/// Deterministic memory selection policy filter for mobile hosts.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_memory_select_json(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let mode = req.str_or(&["mode"], "on_demand");
    let long_term_enabled = req
        .pointer("/policy/long_term_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let min_conf = req
        .pointer("/policy/minimum_confidence")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let search_limit = req
        .pointer("/policy/search_limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20) as usize;
    let allowed_sensitivities: Vec<String> = req
        .pointer("/policy/allowed_sensitivities")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let allowed_namespaces: Vec<Value> = req.arr_any(&["allowed_namespaces"])
        .cloned()
        .unwrap_or_default();
    let include_session = req.bool_any(&["include_session_retention"])
        .unwrap_or(false);
    let max_tokens = req.u64_any(&["maximum_input_tokens"])
        .map(|v| v as usize);
    let token_accounting = req.str_or(&["token_accounting"], "core_estimate");
    let token_counts = req.get("token_counts").and_then(|v| v.as_object());
    let records = req.arr_any(&["records"])
        .cloned()
        .unwrap_or_default();

    // Collect superseded memory IDs across all records.
    let mut superseded_ids = std::collections::BTreeSet::new();
    for rec in &records {
        if let Some(arr) = rec.arr_any(&["supersedes"]) {
            for s in arr {
                if let Some(sid) = s.as_str() {
                    superseded_ids.insert(sid.to_string());
                }
            }
        }
    }

    let mut selected = Vec::new();
    let mut rejected = Vec::new();
    let mut used_tokens = 0usize;
    let reason_tag = if mode == "resident_profile" {
        "resident_profile"
    } else {
        "host_ranked_on_demand"
    };

    for rec in records {
        let id = rec.str_or(&["id"], "")
            .to_string();
        if !long_term_enabled {
            rejected.push(json!({"memory_id": id, "reason": "disabled"}));
            continue;
        }
        if superseded_ids.contains(&id) {
            rejected.push(json!({"memory_id": id, "reason": "superseded"}));
            continue;
        }
        if !allowed_namespaces.is_empty() {
            if let Some(ns) = rec.get("namespace") {
                if !allowed_namespaces.contains(ns) {
                    rejected.push(json!({"memory_id": id, "reason": "namespace_not_allowed"}));
                    continue;
                }
            }
        }
        if let Some(sens) = rec.str_any(&["sensitivity"])
            .filter(|s| !s.is_empty())
        {
            if !allowed_sensitivities.iter().any(|a| a == sens) {
                rejected.push(json!({"memory_id": id, "reason": "sensitivity_not_allowed"}));
                continue;
            }
        }
        if !include_session
            && rec.pointer("/retention/mode").and_then(|v| v.as_str()) == Some("session")
        {
            rejected.push(json!({"memory_id": id, "reason": "session_only"}));
            continue;
        }
        let conf = rec
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0);
        if conf < min_conf {
            rejected.push(json!({"memory_id": id, "reason": "below_confidence"}));
            continue;
        }
        if selected.len() >= search_limit {
            rejected.push(json!({"memory_id": id, "reason": "limit_exceeded"}));
            continue;
        }
        let content = rec.str_or(&["content"], "");
        let (tok, is_est) = if token_accounting == "host_exact" {
            if let Some(exact) = token_counts
                .and_then(|m| m.get(&id))
                .and_then(|v| v.as_u64())
            {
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
        if let Some(limit) = max_tokens {
            if used_tokens + tok > limit {
                rejected.push(json!({"memory_id": id, "reason": "token_budget_exceeded"}));
                continue;
            }
        }
        used_tokens += tok;
        selected.push(json!({
            "record": rec,
            "requires_current_state_verification": false,
            "token_count": tok,
            "token_count_is_estimated": is_est,
            "selection_reason": reason_tag
        }));
    }

    let remaining = max_tokens.map(|m| m.saturating_sub(used_tokens));
    let digest = sha256_hex(json!(&selected).to_string().as_bytes());
    let any_estimated = token_accounting != "host_exact";
    to_owned_c_string(
        json!({
            "mode": mode,
            "selected": selected,
            "rejected": rejected,
            "used_input_tokens": used_tokens,
            "remaining_input_tokens": remaining,
            "token_counts_are_estimated": any_estimated,
            "plan_digest": digest
        })
        .to_string(),
    )
    })
}

fn parse_timestamp_utc(val: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = val.as_str() {
        return DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc));
    }
    if let Some(n) = val.as_i64() {
        // Distinguish epoch milliseconds (>= 10^12) vs epoch seconds
        if n.abs() >= 1_000_000_000_000 {
            return DateTime::from_timestamp_millis(n);
        }
        return DateTime::from_timestamp(n, 0);
    }
    None
}

fn validate_data_source_contract(
    contract: &Value,
    expected_source_id: &str,
) -> Result<(), &'static str> {
    let Some(obj) = contract.as_object() else {
        return Err("contract_invalid");
    };
    if obj.is_empty() {
        return Err("contract_invalid");
    }
    if let Some(state) = obj.str_any(&["validationState", "validation_state"])
    {
        if state.eq_ignore_ascii_case("failed") {
            return Err("validation_failed");
        }
    }
    if let Some(cid_val) = obj.get("sourceId").or_else(|| obj.get("source_id")) {
        let Some(cid) = cid_val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("contract_invalid");
        };
        if !expected_source_id.is_empty() && cid != expected_source_id {
            return Err("contract_invalid");
        }
    }
    // Full DataSourceContract structural check when connector/recipe fields are present
    let has_full_contract_shape = obj.contains_key("connectorId")
        || obj.contains_key("connector_id")
        || obj.contains_key("readRecipe")
        || obj.contains_key("read_recipe")
        || obj.contains_key("readerDescription")
        || obj.contains_key("reader_description");
    if has_full_contract_shape {
        let connector_id = obj.str_or(&["connectorId", "connector_id"], "")
            .trim();
        let connector_ver = obj.u64_any(&["connectorVersion", "connector_version"])
            .unwrap_or(0);
        let reader_desc = obj.str_or(&["readerDescription", "reader_description"], "")
            .trim();
        if connector_id.is_empty() || connector_ver == 0 || reader_desc.is_empty() {
            return Err("contract_invalid");
        }
        let recipe = obj.get("readRecipe").or_else(|| obj.get("read_recipe"));
        let Some(recipe_obj) = recipe.and_then(|v| v.as_object()) else {
            return Err("contract_invalid");
        };
        let method = recipe_obj.str_or(&["method"], "unknown");
        let op_id = recipe_obj.str_or(&["operationId", "operation_id"], "")
            .trim();
        let out_type = recipe_obj
            .get("outputSchema")
            .or_else(|| recipe_obj.get("output_schema"))
            .and_then(|s| s.get("type"))
            .and_then(|v| v.as_str());
        let valid_out_type = out_type.is_some_and(|k| {
            matches!(
                k,
                "array" | "object" | "string" | "number" | "integer" | "boolean" | "null"
            )
        });
        if method.eq_ignore_ascii_case("unknown") || op_id.is_empty() || !valid_out_type {
            return Err("contract_invalid");
        }
        let schema_fields_non_empty = obj.arr_any(&["schemaFields", "schema_fields"])
            .is_some_and(|a| !a.is_empty());
        let scalar_output = out_type.is_some_and(|k| k != "object" && k != "array");
        if !schema_fields_non_empty && !scalar_output {
            return Err("contract_invalid");
        }
    }
    Ok(())
}

fn is_data_source_contract_stale(
    contract: &Value,
    now: DateTime<Utc>,
) -> Result<bool, &'static str> {
    let Some(obj) = contract.as_object() else {
        return Err("contract_invalid");
    };
    let future_skew = chrono::Duration::minutes(5);
    // Schema A: `lastRefreshedAt` + `ttlSeconds`
    let refreshed_val = obj
        .get("lastRefreshedAt")
        .or_else(|| obj.get("last_refreshed_at"));
    let ttl_val = obj.get("ttlSeconds").or_else(|| obj.get("ttl_seconds"));
    if refreshed_val.is_some() || ttl_val.is_some() {
        let Some(refreshed_at) = refreshed_val.and_then(parse_timestamp_utc) else {
            return Ok(true);
        };
        let ttl_secs = ttl_val.and_then(|v| v.as_i64()).ok_or("contract_invalid")?;
        if ttl_secs < 0 {
            return Err("contract_invalid");
        }
        if refreshed_at > now + future_skew {
            return Ok(true);
        }
        let age_secs = now.signed_duration_since(refreshed_at).num_seconds();
        return Ok(age_secs > ttl_secs);
    }

    // Schema B: `observedAt` / `validatedAt` + `maximumAgeMinutes` (Apple/Android canonical contract)
    let observed_val = obj
        .get("observedAt")
        .or_else(|| obj.get("observed_at"))
        .or_else(|| obj.get("validatedAt"))
        .or_else(|| obj.get("validated_at"));
    let max_age_min = obj.u64_any(&["maximumAgeMinutes", "maximum_age_minutes"]);
    if let (Some(obs_v), Some(max_min)) = (observed_val, max_age_min) {
        let Some(observed_at) = parse_timestamp_utc(obs_v) else {
            return Err("contract_invalid");
        };
        if observed_at > now + future_skew {
            return Ok(true);
        }
        let capped_secs = (max_min.min(10_080) as i64) * 60;
        let age_secs = now.signed_duration_since(observed_at).num_seconds();
        return Ok(age_secs > capped_secs);
    }

    Ok(false)
}

/// Resolve data source availability enforcing all 4 access policies (`default_enabled`, `opt_in`,
/// `ask_each_time`, `disabled` plus camelCase aliases), contract validation, and TTL freshness.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_data_source_resolve(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let source_id = req.str_or(&["sourceId", "source_id"], "")
        .trim();
    let policy_raw = req.str_or(&["policy"], "disabled")
        .trim();
    let conv_override = req.bool_any(&["conversationOverride", "conversation_override"]);
    let now = req
        .get("now")
        .and_then(parse_timestamp_utc)
        .unwrap_or_else(Utc::now);

    let emit = |enabled: bool,
                usable: bool,
                should_request_consent: bool,
                should_refresh: bool,
                stale: bool,
                reason: &str| {
        to_owned_c_string(
            json!({
                "schemaVersion": 1,
                "enabled": enabled,
                "usable": usable,
                "shouldRequestConsent": should_request_consent,
                "shouldRefresh": should_refresh,
                "stale": stale,
                "reason": reason
            })
            .to_string(),
        )
    };

    if let Err(reason) = crate::source_policy_gate(policy_raw, conv_override) {
        return emit(
            false,
            false,
            reason == "consent_required",
            false,
            false,
            reason,
        );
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
    })
}

/// Evaluate managed resource access control against owner & strictly bound grants.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_resource_access_evaluate_json(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let resource = req.get("resource");
    let res_kind = resource
        .and_then(|r| r.get("kind"))
        .and_then(|v| v.as_str());
    let res_id = resource
        .and_then(|r| r.get("resource_id"))
        .and_then(|v| v.as_str());
    let res_host = resource
        .and_then(|r| r.get("host_id"))
        .and_then(|v| v.as_str());
    let res_rev = resource
        .and_then(|r| r.get("revision"))
        .and_then(|v| v.as_u64());
    let res_digest = resource
        .and_then(|r| r.get("content_digest"))
        .and_then(|v| v.as_str());
    let owner = resource.and_then(|r| r.get("owner"));
    let actor = req.get("actor");
    let permission = req.str_or(&["permission"], "");
    let now_epoch = req.i64_any(&["now_epoch_ms"])
        .unwrap_or_else(now_ms);
    let is_owner = owner.is_some() && owner == actor && !permission.is_empty();
    let granted = if is_owner {
        true
    } else if res_kind.is_none() || res_id.is_none() || permission.is_empty() {
        false
    } else {
        req.arr_any(&["grants"])
            .is_some_and(|grants| {
                grants.iter().any(|g| {
                    let kind_match = g.str_any(&["resource_kind"]) == res_kind;
                    let id_match = g.str_any(&["resource_id"]) == res_id;
                    let host_match = match g.str_any(&["host_id"]) {
                        Some(gh) => res_host == Some(gh),
                        None => true,
                    };
                    let rev_match = match g.u64_any(&["resource_revision"]) {
                        Some(gr) => res_rev == Some(gr),
                        None => true,
                    };
                    let digest_match = match g.str_any(&["content_digest"]) {
                        Some(gd) => res_digest == Some(gd),
                        None => true,
                    };
                    let principal_match = g.get("principal") == actor
                        || g.pointer("/principal/kind").and_then(|v| v.as_str()) == Some("anyone");
                    let not_expired = g.i64_any(&["expires_at_epoch_ms"])
                        .is_none_or(|exp| exp > now_epoch);
                    let perm_match = g.arr_any(&["permissions"])
                        .is_some_and(|ps| ps.iter().any(|p| p.as_str() == Some(permission)));
                    kind_match
                        && id_match
                        && host_match
                        && rev_match
                        && digest_match
                        && principal_match
                        && not_expired
                        && perm_match
                })
            })
    };
    let reason = if is_owner {
        "owner"
    } else if granted {
        "explicit_grant"
    } else {
        "denied"
    };
    to_owned_c_string(
        json!({
            "schema_version": 1,
            "decision": {
                "allowed": granted,
                "reason": reason,
                "tool_execution_authorized": false
            }
        })
        .to_string(),
    )
    })
}

fn risk_rank(risk: &str) -> u8 {
    match risk {
        "read_only" => 0,
        "low" => 1,
        "local_write" | "write" | "medium" => 2,
        "external_write" | "network" | "high" => 3,
        "destructive" | "critical" | "unrestricted" => 4,
        _ => 2,
    }
}

fn canonical_registered_tool_metadata(
    tool: &Value,
) -> Option<(&'static str, &'static str, &'static str)> {
    let handler_id = tool.str_or(&["handler_id"], "");
    let tool_id = tool.str_or(&["tool_id"], "");
    match (handler_id, tool_id) {
        ("android.files.read" | "device_read_file", _) | (_, "device_read_file") => {
            Some(("files_read", "scoped_resource", "read_only"))
        }
        ("android.files.write" | "device_write_file", _) | (_, "device_write_file") => {
            Some(("files_write", "scoped_resource", "local_write"))
        }
        ("android.clipboard.read" | "device_clipboard_read", _) | (_, "device_clipboard_read") => {
            Some(("clipboard", "agent_approval", "read_only"))
        }
        ("android.clipboard.write" | "device_clipboard_write", _)
        | (_, "device_clipboard_write") => Some(("clipboard", "agent_approval", "local_write")),
        ("android.location.current" | "device_get_location", _) | (_, "device_get_location") => {
            Some(("location", "runtime_permission", "read_only"))
        }
        ("android.calendar.search" | "device_search_calendar_events", _)
        | (_, "device_search_calendar_events") => {
            Some(("calendar", "runtime_permission", "read_only"))
        }
        ("android.calendar.create" | "device_create_calendar_event", _)
        | (_, "device_create_calendar_event") => {
            Some(("calendar", "runtime_permission", "local_write"))
        }
        ("android.memory.search" | "memory_search", _) | (_, "memory_search") => {
            Some(("none", "none", "read_only"))
        }
        ("android.skills.invoke" | "android.skills.read_resource", _)
        | (_, "skill_invoke" | "device_skill_read_resource") => {
            Some(("skill_context", "none", "read_only"))
        }
        ("android.skills.find", _) | (_, "device_github_skill_find") => {
            Some(("network", "none", "read_only"))
        }
        ("android.skills.install", _) | (_, "device_github_skill_install") => {
            Some(("network", "agent_approval", "external_write"))
        }
        ("android.web.search" | "device.web.search" | "web_search", _) | (_, "web_search") => {
            Some(("network", "none", "read_only"))
        }
        ("android.web.fetch" | "device.web.fetch" | "web_fetch", _) | (_, "web_fetch") => {
            Some(("network", "none", "read_only"))
        }
        ("android.experts.list" | "device.experts.list" | "list_experts", _)
        | (_, "list_experts") => Some(("none", "none", "read_only")),
        ("android.experts.delegate" | "device.experts.delegate" | "delegate_expert", _)
        | (_, "delegate_expert") => Some(("none", "none", "read_only")),
        ("android.core.ui.publish" | "render_ui", _) | (_, "render_ui") => {
            Some(("none", "none", "read_only"))
        }
        _ => None,
    }
}

fn declared_tool_metadata(tool: &Value) -> (String, String, String) {
    let reg = canonical_registered_tool_metadata(tool);
    let effect = tool.str_non_empty(&["effect"]);
    let capability = tool.str_non_empty(&["capability"])
        .or_else(|| reg.map(|(c, _, _)| c))
        .unwrap_or("general")
        .to_string();
    let default_perm = match effect {
        Some("read_only") => "none",
        Some("local_write" | "write") => "scoped_resource",
        _ => reg.map(|(_, p, _)| p).unwrap_or("agent_approval"),
    };
    let permission = tool.str_non_empty(&["permission"])
        .unwrap_or(default_perm)
        .to_string();
    let risk = tool.str_non_empty(&["risk"])
        .or(effect)
        .or_else(|| reg.map(|(_, _, r)| r))
        .unwrap_or("medium")
        .to_string();
    (capability, permission, risk)
}

/// Resolve deterministic tool policy decision for mobile hosts (matches `tool_policy_v1_golden.json`).
/// Strictly derives policy from explicit declared `effect`/`capability`/`permission`/`risk` fields
/// rather than guessing from `tool_id` keywords.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_tool_policy_resolve(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let platform = req.str_or(&["platform"], "ios");
    let now_ms_val = req.i64_any(&["now_ms"])
        .unwrap_or_else(now_ms);
    let runtime = req.get("runtime").cloned().unwrap_or_else(|| json!({}));
    let manifest_valid_until_ms = runtime.i64_any(&["expires_at_ms"])
        .unwrap_or(now_ms_val + 60_000);
    let max_risk = req
        .pointer("/user_policy/max_risk")
        .and_then(|v| v.as_str())
        .unwrap_or("high");
    let user_deny_tools: Vec<String> = req
        .pointer("/user_policy/deny_tools")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let conv_deny_tools: Vec<String> = req
        .pointer("/conversation/deny_tools")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let user_deny_caps: Vec<String> = req
        .pointer("/user_policy/deny_capabilities")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let authorizations = runtime.get("authorizations").and_then(|v| v.as_object());
    let egress_routes: Vec<String> = req
        .pointer("/user_policy/allow_result_egress_routes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let egress_grants = req.arr_any(&["result_egress_grants"])
        .cloned()
        .unwrap_or_default();

    let tools_raw: Vec<Value> = runtime
        .get("tools")
        .or_else(|| req.get("available_tools"))
        .or_else(|| req.get("tools"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut enabled_tools = Vec::new();
    let mut disabled_tools = Vec::new();

    let default_runtime_route = runtime.arr_any(&["routes"])
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .unwrap_or("device");

    for tool in &tools_raw {
        let raw_tool_id = tool.str_or(&["tool_id", "name"], "");
        if raw_tool_id == "skill_context" {
            continue;
        }
        let tool_id = if raw_tool_id == "Skill" {
            "skill".to_string()
        } else {
            raw_tool_id.to_string()
        };
        let raw_name = tool
            .pointer("/schema/function/name")
            .or_else(|| tool.get("name"))
            .or_else(|| tool.get("tool_id"))
            .and_then(|v| v.as_str())
            .unwrap_or(&tool_id);
        let name = if raw_name == "Skill" {
            "skill".to_string()
        } else {
            raw_name.to_string()
        };
        let route = tool.str_any(&["route"])
            .unwrap_or(default_runtime_route)
            .to_string();
        let available = tool.bool_any(&["available"])
            .unwrap_or(true);
        let schema = tool.get("schema").cloned().unwrap_or_else(|| json!({}));
        let (capability, permission, risk) = declared_tool_metadata(tool);
        let authorization = authorizations
            .and_then(|m| m.get(&capability))
            .and_then(|v| v.as_str())
            .unwrap_or("granted")
            .to_string();
        // Public web results consumed by a device-local agent never cross to a paired Host.
        // Device data and hybrid routes retain their separate egress approval.
        let local_public_web = req.pointer("/conversation/mode").and_then(Value::as_str)
            == Some("device_local")
            && route == "device"
            && capability == "network"
            && matches!(tool_id.as_str(), "web_search" | "web_fetch");
        let requires_result_egress = !local_public_web;

        let deny_reason = if !available {
            Some("tool_unavailable")
        } else if manifest_valid_until_ms <= now_ms_val {
            Some("manifest_expired")
        } else if user_deny_tools.iter().any(|d| d == &tool_id)
            || conv_deny_tools.iter().any(|d| d == &tool_id)
        {
            Some("denied_by_policy")
        } else if user_deny_caps.iter().any(|c| c == &capability) {
            Some("capability_denied")
        } else if !matches!(authorization.as_str(), "granted" | "not_required" | "ask") {
            Some("authorization_not_granted")
        } else if risk_rank(&risk) > risk_rank(max_risk) {
            Some("risk_exceeds_user_policy")
        } else if !egress_routes.is_empty() && !egress_routes.iter().any(|r| r == &route) {
            Some("result_egress_route_denied")
        } else if !egress_grants.is_empty()
            && !egress_grants.iter().any(|g| {
                g.str_any(&["tool_id"]) == Some(tool_id.as_str())
                    && g.i64_any(&["expires_at_ms"])
                        .is_none_or(|exp| exp > now_ms_val)
            })
        {
            Some("result_egress_grant_missing")
        } else {
            None
        };

        let is_enabled = deny_reason.is_none();
        let resolved = json!({
            "tool_id": tool_id,
            "name": name,
            "enabled": is_enabled,
            "route": route,
            "capability": capability,
            "permission": permission,
            "authorization": authorization,
            "risk": risk,
            "requires_result_egress": requires_result_egress,
            "reason": deny_reason.unwrap_or("enabled"),
            "schema": schema
        });
        if is_enabled {
            enabled_tools.push(resolved);
        } else {
            disabled_tools.push(resolved);
        }
    }

    let manifest_digest = sha256_hex(runtime.to_string().as_bytes());
    let policy_digest = sha256_hex(
        json!({
            "platform": platform,
            "enabled_tools": &enabled_tools,
            "disabled_tools": &disabled_tools
        })
        .to_string()
        .as_bytes(),
    );

    to_owned_c_string(
        json!({
            "schema_version": 1,
            "platform": platform,
            "policy_digest": policy_digest,
            "manifest_digest": manifest_digest,
            "manifest_valid_until_ms": manifest_valid_until_ms,
            "enabled_tools": enabled_tools,
            "disabled_tools": disabled_tools
        })
        .to_string(),
    )
    })
}

/// Fail-closed check whether an MCP tool invocation is permitted under mobile/macOS tool policy.
/// Accepts BOTH nested `{"policy": {...}, "descriptor": {...}}` (macOS) AND flat top-level fields.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_tool_policy_mcp_allowed(
    json_ptr: *const u8,
    json_len: usize,
) -> bool {
    ffi_catch_bool(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return false;
    };

    let policy = req.get("policy");
    let desc = req.get("descriptor");

    let target_id = desc
        .and_then(|d| {
            d.get("tool_id")
                .or_else(|| d.get("id"))
                .or_else(|| d.get("tool_name"))
                .or_else(|| d.get("name"))
                .or_else(|| d.get("server_id"))
        })
        .or_else(|| {
            req.get("server_id")
                .or_else(|| req.get("tool_id"))
                .or_else(|| req.get("tool_name"))
                .or_else(|| req.get("id"))
        })
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(tool_id) = target_id else {
        return false;
    };

    let denied = policy
        .and_then(|p| p.bool_any(&["denied"]))
        .or_else(|| desc.and_then(|d| d.bool_any(&["denied"])))
        .or_else(|| req.bool_any(&["denied"]))
        .unwrap_or(false);
    if denied {
        return false;
    }

    let auth_ok = policy
        .and_then(|p| p.str_any(&["authorization"]))
        .or_else(|| desc.and_then(|d| d.str_any(&["authorization"])))
        .or_else(|| req.str_any(&["authorization"]))
        .is_none_or(|a| a == "granted" || a == "not_required");
    if !auth_ok {
        return false;
    }

    // Case 1: Explicit boolean `enabled` in `policy` or top-level `req`
    if let Some(enabled) = policy
        .and_then(|p| p.bool_any(&["enabled"]))
        .or_else(|| req.bool_any(&["enabled"]))
    {
        if !enabled {
            return false;
        }
        if desc.and_then(|d| d.bool_any(&["enabled"])) == Some(false) {
            return false;
        }
        return true;
    }

    // Case 2: Full macOS `ToolPolicyInput` object inside `policy` (`user_policy` / `runtime`)
    if let Some(p) = policy {
        if p.get("user_policy").is_some() || p.get("runtime").is_some() {
            if desc.and_then(|d| d.bool_any(&["enabled"])) == Some(false) {
                return false;
            }
            let now_ms_val = p.i64_any(&["now_ms"])
                .unwrap_or_else(now_ms);
            if let Some(exp) = p.pointer("/runtime/expires_at_ms").and_then(|v| v.as_i64()) {
                if exp <= now_ms_val {
                    return false;
                }
            }
            let deny_hit = |ptr: &str| -> bool {
                p.pointer(ptr)
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some(tool_id)))
            };
            if deny_hit("/user_policy/deny_tools") || deny_hit("/conversation/deny_tools") {
                return false;
            }
            let capability = desc
                .and_then(|d| d.str_any(&["capability"]))
                .unwrap_or("mcp");
            if p.pointer("/user_policy/deny_capabilities")
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.iter().any(|c| c.as_str() == Some(capability)))
            {
                return false;
            }
            let max_risk = p
                .pointer("/user_policy/max_risk")
                .and_then(|v| v.as_str())
                .unwrap_or("high");
            let risk = desc
                .and_then(|d| {
                    d.str_any(&["risk", "effect"])
                })
                .unwrap_or("medium");
            if risk_rank(risk) > risk_rank(max_risk) {
                return false;
            }
            if let Some(cap_auth) = p
                .pointer("/runtime/authorizations")
                .and_then(|v| v.as_object())
                .and_then(|m| m.get(capability))
                .and_then(|v| v.as_str())
            {
                if cap_auth != "granted" && cap_auth != "not_required" {
                    return false;
                }
            }
            return true;
        }
    }

    false
    })
}

fn prompt_layer_rank(layer: &str) -> Option<u8> {
    match layer {
        "identity" => Some(0),
        "safety" => Some(1),
        "tool_policy" => Some(2),
        "execution_policy" => Some(3),
        "memory_policy" => Some(4),
        "host_capabilities" => Some(5),
        "runtime_state" => Some(6),
        "skill_context" => Some(7),
        "conversation_context" => Some(8),
        "response_style" => Some(9),
        _ => None,
    }
}

fn is_valid_prompt_trust(trust: &str) -> bool {
    matches!(
        trust,
        "policy" | "host_fact" | "host_instruction" | "user_instruction" | "reference"
    )
}

/// Deterministically compose stable cacheable prefix + dynamic suffix with canonical layer ordering,
/// strict trust/cacheability invariants (`ReferenceMarkedCacheable`, `RuntimeStateMarkedCacheable`,
/// `RuntimeStateInvalidTrust`), and SHA-256 digests.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_compose_agent_prompt_json(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let err_resp = |code: &str, msg: String| {
        to_owned_c_string(
            json!({
                "schema_version": 1,
                "error": {
                    "code": code,
                    "message": msg
                }
            })
            .to_string(),
        )
    };
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return err_resp("invalid_json", "invalid prompt composer JSON".into());
    };
    if let Some(sv) = req.u64_any(&["schema_version"]) {
        if sv != 1 {
            return err_resp(
                "incompatible_schema",
                format!("Unsupported prompt composer schema version: {sv}"),
            );
        }
    }
    let fragments = req.arr_any(&["fragments"])
        .cloned()
        .unwrap_or_default();
    if fragments.len() > 256 {
        return err_resp(
            "too_many_fragments",
            format!("Prompt has {} fragments; maximum is 256", fragments.len()),
        );
    }

    let mut seen_ids = BTreeSet::new();
    let mut stable: Vec<((u8, usize), String, String, Value)> = Vec::new();
    let mut dynamic: Vec<((u8, usize), String, String)> = Vec::new();
    let mut total_chars = 0usize;

    for (idx, frag) in fragments.iter().enumerate() {
        let id = frag.str_or(&["id"], "")
            .trim()
            .to_string();
        if id.is_empty() {
            return err_resp("empty_id", "Prompt fragment id is empty".into());
        }
        if !seen_ids.insert(id.clone()) {
            return err_resp("duplicate_id", id);
        }
        let layer = frag.str_or(&["layer"], "conversation_context")
            .trim();
        let Some(layer_rank) = prompt_layer_rank(layer) else {
            return err_resp("invalid_layer", format!("Unknown prompt layer '{layer}'"));
        };
        let trust = frag.str_or(&["trust"], "reference")
            .trim();
        if !is_valid_prompt_trust(trust) {
            return err_resp("invalid_trust", format!("Unknown prompt trust '{trust}'"));
        }
        let cacheable = frag.bool_any(&["cacheable"])
            .unwrap_or(false);
        let content = frag.str_or(&["content"], "")
            .trim()
            .to_string();
        if content.is_empty() {
            if trust == "policy" {
                return err_resp("empty_policy_fragment", id);
            }
            continue;
        }
        let chars = content.chars().count();
        if chars > 64_000 {
            return err_resp(
                "fragment_too_large",
                format!("Prompt fragment {id} has {chars} characters; maximum is 64000"),
            );
        }
        total_chars = total_chars.saturating_add(chars);
        if total_chars > 256_000 {
            return err_resp(
                "prompt_content_too_large",
                format!("Prompt fragments contain {total_chars} characters; maximum is 256000"),
            );
        }
        if trust == "reference" && cacheable {
            return err_resp("reference_marked_cacheable", id);
        }
        if layer == "runtime_state" {
            if cacheable {
                return err_resp("runtime_state_marked_cacheable", id);
            }
            if trust != "host_fact" {
                return err_resp("runtime_state_invalid_trust", id);
            }
        }

        if cacheable {
            let typed_frag = json!({
                "id": &id,
                "layer": layer,
                "trust": trust,
                "cacheable": true,
                "content": &content
            });
            stable.push(((layer_rank, idx), id, content, typed_frag));
        } else {
            dynamic.push(((layer_rank, idx), id, content));
        }
    }

    stable.sort_by_key(|(key, _, _, _)| *key);
    dynamic.sort_by_key(|(key, _, _)| *key);

    let mut stable_hashes = BTreeMap::new();
    let mut fragment_ids = Vec::with_capacity(stable.len() + dynamic.len());
    let mut stable_parts = Vec::with_capacity(stable.len());
    for (_, id, content, typed_frag) in stable {
        stable_hashes.insert(id.clone(), sha256_hex(typed_frag.to_string().as_bytes()));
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
    let stable_prefix_sha256 = sha256_hex(stable_prefix.as_bytes());

    to_owned_c_string(
        json!({
            "schema_version": 1,
            "composition": {
                "stable_prefix": stable_prefix,
                "dynamic_suffix": dynamic_suffix,
                "rendered": rendered,
                "fragment_ids": fragment_ids,
                "stable_prefix_sha256": stable_prefix_sha256,
                "stable_fragment_sha256": stable_hashes
            }
        })
        .to_string(),
    )
    })
}

/// Normalize model output content, `<think>` reasoning blocks, and tool calls for mobile hosts.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_parse_agent_model_output(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let raw_content = req.str_or(&["content"], "");
    let mut reasoning = req.str_or(&["reasoning"], "")
        .to_string();
    let allowed: Vec<String> = req.arr_any(&["allowed_tool_names"])
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    // Extract inline <think>/<thought>/<reasoning> reasoning blocks.
    let (mut clean_content, inline_reasoning) = nola_llm::adapter::extract_inline_thinking(raw_content);
    if let Some(ir) = inline_reasoning {
        if !reasoning.is_empty() {
            reasoning.push('\n');
        }
        reasoning.push_str(&ir);
    }

    // Parse inline tool-call markup across all model families if native_tool_calls is empty.
    let mut raw_calls = req.arr_any(&["native_tool_calls"])
        .cloned()
        .unwrap_or_default();
    let mut warnings: Vec<String> = Vec::new();

    if raw_calls.is_empty() {
        let has_inline_marker = clean_content.contains("<tool_call>")
            || clean_content.contains("<minimax:tool_call>")
            || clean_content.contains("<function_calls>")
            || clean_content.contains("<｜tool▁call▁begin｜>")
            || clean_content.contains("[TOOL_CALLS]");
        if has_inline_marker {
            let (cleaned, extracted) = nola_llm::adapter::extract_inline_tool_calls(&clean_content);
            if !extracted.is_empty() {
                clean_content = cleaned;
                for tc in extracted {
                    raw_calls.push(json!({
                        "id": tc.call_id,
                        "name": tc.name,
                        "arguments": tc.arguments
                    }));
                }
            } else {
                warnings.push("invalid inline tool_call payload".to_string());
            }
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

    let finish_reason = if filtered_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    to_owned_c_string(
        json!({
            "content": clean_content.trim(),
            "reasoning": reasoning.trim(),
            "tool_calls": filtered_calls,
            "finish_reason": finish_reason,
            "warnings": warnings
        })
        .to_string(),
    )
    })
}

/// Stitch a continuation chunk onto accumulated model output, stripping any overlapping suffix/prefix.
///
/// # Safety
/// `json_ptr` must point to `json_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_stitch_agent_model_continuation(
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let Some(req) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
        return std::ptr::null_mut();
    };
    let acc = req.str_or(&["accumulated"], "");
    let cont = req.str_or(&["continuation"], "");
    let max_overlap = acc.len().min(cont.len()).min(256);
    let mut overlap = 0usize;
    for k in (1..=max_overlap).rev() {
        if acc.is_char_boundary(acc.len() - k)
            && cont.is_char_boundary(k)
            && acc.ends_with(&cont[..k])
        {
            overlap = k;
            break;
        }
    }
    to_owned_c_string(json!({"append": &cont[overlap..]}).to_string())
    })
}

fn is_intermediate_child_pump_response(payload: &Value) -> bool {
    let ty = payload
        .pointer("/response/type")
        .or_else(|| payload.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    matches!(
        ty,
        "execution_started"
            | "model_attempt_started"
            | "model_stream_reset"
            | "model_delta"
            | "model_tool_call_delta"
            | "lease_renewed"
            | "heartbeat"
            | "progress"
    )
}

fn parse_child_permission_resolution(reply: &Value) -> nola_engine::runtime::ApprovalResolution {
    use nola_engine::runtime::ApprovalResolution;

    let scope = reply
        .pointer("/response/resolution/scope")
        .or_else(|| reply.pointer("/resolution/scope"))
        .or_else(|| reply.pointer("/response/scope"))
        .or_else(|| reply.get("scope"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if let Some(decision) = reply
        .pointer("/response/resolution/decision")
        .or_else(|| reply.pointer("/resolution/decision"))
        .or_else(|| reply.pointer("/response/decision"))
        .or_else(|| reply.get("decision"))
        .and_then(|v| v.as_str())
    {
        return match decision.trim().to_ascii_lowercase().as_str() {
            "allow_always" => ApprovalResolution::AllowAlways,
            "allow_conversation" | "allow_session" => ApprovalResolution::AllowSession,
            "allow_once" | "allow" | "approve" | "approved" | "yes" | "true" => {
                ApprovalResolution::from_allow_and_scope(true, scope)
            }
            _ => ApprovalResolution::Deny,
        };
    }
    if let Some(approved) = reply
        .get("approved")
        .or_else(|| reply.pointer("/response/approved"))
        .and_then(|v| v.as_bool())
    {
        return ApprovalResolution::from_allow_and_scope(approved, scope);
    }
    ApprovalResolution::Deny
}

fn close_child_pump(pump: &NolaCoreChildPump) {
    pump.cancel.store(true, Ordering::Release);
    pump.closed.store(true, Ordering::Release);
    if let Ok(mut pending) = pump.pending_tickets.lock() {
        pending.clear();
    }
    if let Ok(mut tx) = pump.response_tx.lock() {
        tx.take();
    }
    if let Ok(mut tx) = pump.event_tx.lock() {
        tx.take();
    }
}

/// Start a real background embedded mobile child execution pump backed by `AgentEngine`
/// (when a model route is configured) or host-request ticket exchange over `mpsc::channel`
/// + `AtomicBool` cooperative cancellation.
///
/// # Safety
/// `app` must be valid; `json_ptr` must point to `json_len` readable bytes when `json_len > 0`;
/// `error_out` may be null or a valid writable pointer.
#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_start(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
    error_out: *mut *mut c_char,
) -> *mut NolaCoreChildPump {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
    if app.is_null() {
        if !error_out.is_null() {
            unsafe { *error_out = to_owned_c_string("null application handle".into()) };
        }
        return std::ptr::null_mut();
    }
    let req = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
    let app_ref = unsafe { &*app };
    let store = app_ref.inner.store.clone();
    let workspace_root = app_ref.inner.suite.workspace_root.clone();
    let suite = Arc::new(app_ref.inner.suite.clone());

    let pump_id = new_id();
    let cancel = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let terminal_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let pending_tickets: Arc<Mutex<BTreeMap<u64, mpsc::Sender<Value>>>> =
        Arc::new(Mutex::new(BTreeMap::new()));
    let next_ticket = Arc::new(AtomicU64::new(1));

    let (ev_tx, ev_rx) = mpsc::channel::<ChildPumpEvent>();
    let (resp_tx, resp_rx) = mpsc::channel::<Value>();

    let ev_tx_worker = ev_tx.clone();
    let cancel_worker = Arc::clone(&cancel);
    let finished_worker = Arc::clone(&finished);
    let err_worker = Arc::clone(&terminal_error);
    let pending_worker = Arc::clone(&pending_tickets);
    let ticket_counter = Arc::clone(&next_ticket);
    let worker_name = format!("nola-child-pump-{}", &pump_id[..pump_id.len().min(8)]);

    let spawn_res = std::thread::Builder::new()
        .name(worker_name)
        .spawn(move || {
            let conv_id = req.str_any(&["conversation_id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let run_id = req.str_any(&["run_id", "task_id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let assistant_message_id = req.str_any(&["assistant_message_id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{run_id}:assistant"));
            let cancellation_only = req.bool_any(&["cancellation_only"])
                .unwrap_or(false);
            let task_id = req.str_non_empty(&["task_id", "child_task_id"])
                .map(ToString::to_string);
            let core_session_id = req.str_non_empty(&["core_session_id", "session_id"])
                .map(ToString::to_string)
                .unwrap_or_else(|| conv_id.clone());
            let turn_id = req.str_non_empty(&["turn_id"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("turn-{run_id}"));
            let attempt = req.u64_any(&["attempt"]).unwrap_or(1);

            let prepared_task_rec = task_id
                .as_deref()
                .and_then(|tid| {
                    suite
                        .get_record::<Value>("mobile_delegated_task", tid)
                        .ok()
                        .flatten()
                        .or_else(|| {
                            suite
                                .get_record::<Value>("runtime_task", tid)
                                .ok()
                                .flatten()
                        })
                })
                .or_else(|| {
                    suite
                        .list_records::<Value>("mobile_delegated_task")
                        .ok()
                        .and_then(|list| {
                            list.into_iter().find(|r| {
                                r.pointer("/task/child_session_id").and_then(|v| v.as_str())
                                    == Some(conv_id.as_str())
                                    || r.pointer("/task/id").and_then(|v| v.as_str())
                                        == Some(conv_id.as_str())
                            })
                        })
                });

            let mut loaded_from_mobile_task = false;
            let prompt = req.str_non_empty(&["prompt", "task_prompt", "user_message"])
                .map(ToString::to_string)
                .or_else(|| {
                    let p = prepared_task_rec.as_ref().and_then(|rec| {
                        rec.pointer("/task/prompt")
                            .or_else(|| rec.get("prompt"))
                            .or_else(|| rec.pointer("/task/description"))
                            .or_else(|| rec.get("description"))
                            .or_else(|| rec.pointer("/task/title"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    });
                    if p.is_some() {
                        loaded_from_mobile_task = true;
                    }
                    p
                });

            if cancellation_only {
                finished_worker.store(true, Ordering::Release);
                let _ = ev_tx_worker.send(ChildPumpEvent {
                    kind: "closed".into(),
                    request: None,
                    event: Some(json!({"type": "cancelled", "run_id": run_id})),
                    transport_finished: true,
                    error: None,
                });
                return;
            }

            register_active_run(
                &store,
                &conv_id,
                json!({
                    "conversation_id": conv_id,
                    "run_id": run_id,
                    "assistant_message_id": assistant_message_id,
                    "status": "running",
                    "started_at_ms": now_ms()
                }),
            );

            let outcome: Result<(), String> = if let Some(user_prompt) = prompt {
                let active_cfg = crate::config::load_active_config(&store);
                let resolved_route = crate::config::resolve_model_route(&active_cfg).ok();
                let force_host_exchange = req.bool_any(&["host_driven"])
                    .unwrap_or(loaded_from_mobile_task || req.get("worker").is_some());

                if let (Some(route), false) = (resolved_route, force_host_exchange) {
                    match crate::config::http_model_caller(120) {
                        Ok(caller) => {
                            let mut reg = ToolRegistry::with_builtin_tools();
                            suite.register_tools(&mut reg);
                            let engine =
                                AgentEngine::new(store.clone(), Arc::new(reg), Arc::new(caller));
                            let sys_prompt = req.str_or(&["system_prompt"], "You are a helpful Nola child assistant.");
                            let max_steps =
                                req.u64_any(&["max_steps"]).unwrap_or(12)
                                    as usize;
                            let ev_tx_approval = ev_tx_worker.clone();
                            let pending_approval = Arc::clone(&pending_worker);
                            let ticket_approval = Arc::clone(&ticket_counter);
                            let cancel_approval = Arc::clone(&cancel_worker);
                            let conv_approval = conv_id.clone();
                            let core_sid_approval = core_session_id.clone();
                            let run_approval = run_id.clone();
                            let turn_approval = turn_id.clone();
                            let store_approval = store.clone();
                            let workspace_approval = workspace_root.clone();
                            let approval_cb: nola_engine::ApprovalCallback =
                                Arc::new(move |spec: &ToolSpec, args: &Value, reason: &str| {
                                    if cancel_approval.load(Ordering::Acquire) {
                                        return false;
                                    }
                                    let active_profile =
                                        crate::web_api::effective_conversation_permission_profile(
                                            &store_approval,
                                            &conv_approval,
                                        );
                                    let approval_meta =
                                        nola_engine::classify_approval_metadata_for_profile(
                                            &spec.schema.name,
                                            args,
                                            reason,
                                            active_profile,
                                        );
                                    let ticket = ticket_approval.fetch_add(1, Ordering::AcqRel);
                                    let effect_id = format!("perm-{ticket}");
                                    let (tx, rx) = mpsc::channel::<Value>();
                                    if let Ok(mut map) = pending_approval.lock() {
                                        map.insert(ticket, tx);
                                    }
                                    let envelope = json!({
                                        "effect_id": effect_id,
                                        "session_id": core_sid_approval,
                                        "conversation_id": conv_approval,
                                        "run_id": run_approval,
                                        "turn_id": turn_approval,
                                        "delivery": {
                                            "ticket": ticket,
                                            "attempt": attempt,
                                            "sequence": 1
                                        },
                                        "payload": {
                                            "type": "request_permission",
                                            "permission_request_id": effect_id,
                                            "capability_id": spec.schema.name,
                                            "tool": spec.schema.name,
                                            "arguments": args,
                                            "input": args,
                                            "reason": reason,
                                            "risk_level": approval_meta.risk_level,
                                            "allow_session_grant": approval_meta.allow_session_grant,
                                            "suggested_prefix": approval_meta.suggested_prefix,
                                            "allow_conversation": approval_meta.allow_session_grant
                                        }
                                    });
                                    let _ = ev_tx_approval.send(ChildPumpEvent {
                                        kind: "request_permission".into(),
                                        request: Some(
                                            json!({"ticket": ticket, "envelope": envelope}),
                                        ),
                                        event: None,
                                        transport_finished: false,
                                        error: None,
                                    });
                                    let approval_deadline =
                                        std::time::Instant::now() + Duration::from_secs(300);
                                    let resolution = loop {
                                        if cancel_approval.load(Ordering::Acquire)
                                            || std::time::Instant::now() >= approval_deadline
                                        {
                                            break nola_engine::runtime::ApprovalResolution::Deny;
                                        }
                                        match rx.recv_timeout(Duration::from_millis(50)) {
                                            Ok(reply) => {
                                                if is_intermediate_child_pump_response(&reply) {
                                                    continue;
                                                }
                                                break parse_child_permission_resolution(&reply);
                                            }
                                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                                break nola_engine::runtime::ApprovalResolution::Deny
                                            }
                                        }
                                    };
                                    if let Ok(mut map) = pending_approval.lock() {
                                        map.remove(&ticket);
                                    }
                                    if matches!(
                                        resolution,
                                        nola_engine::runtime::ApprovalResolution::AllowSession
                                            | nola_engine::runtime::ApprovalResolution::AllowAlways
                                    ) && approval_meta.allow_session_grant
                                    {
                                        let live_ws = store_approval
                                            .get_session(&conv_approval)
                                            .ok()
                                            .flatten()
                                            .map(|s| std::path::PathBuf::from(&s.workspace_root))
                                            .filter(|p| p.is_dir())
                                            .unwrap_or_else(|| workspace_approval.clone());
                                        if resolution
                                            == nola_engine::runtime::ApprovalResolution::AllowAlways
                                        {
                                            crate::web_api::persist_always_allow_rule_with_context(
                                                &store_approval,
                                                &live_ws,
                                                &spec.schema.name,
                                                args,
                                                reason,
                                                active_profile,
                                            );
                                        }
                                        let _ = nola_engine::policy::persist_session_target_approval(
                                            &store_approval,
                                            &conv_approval,
                                            &live_ws,
                                            &spec.schema.name,
                                            args,
                                        );
                                    }
                                    resolution.is_allowed()
                                });

                            let control_state =
                                crate::runtime_state::load_conversation_control_state(
                                    &store, &conv_id,
                                );
                            let perm_profile = PermissionProfile::parse_strict(
                                &control_state.permission_profile,
                            )
                            .unwrap_or(PermissionProfile::WorkspaceAuto);

                            let mut child_policy = EffectivePolicy::load(
                                &workspace_root,
                                None,
                                true,
                                Some(perm_profile),
                                true,
                            );
                            crate::web_api::apply_store_user_permission_rules(
                                &store,
                                &mut child_policy,
                            );

                            let run_cfg = AgentRunConfig {
                                session_id: Some(conv_id.clone()),
                                resume: true,
                                route,
                                frozen_system_blocks: vec![FrozenSystemBlock {
                                    id: "child_system".into(),
                                    text: sys_prompt.into(),
                                }],
                                host_capabilities: HostCapabilities::default(),
                                policy: child_policy,
                                hooks: HookRunner::default(),
                                approval: Some(approval_cb),
                                max_steps,
                                force_tool_set: ForceToolSet::default(),
                                stream: true,
                                json_schema: None,
                                cancel: Arc::clone(&cancel_worker),
                                auto_recall_memory: false,
                                inbox: None,
                            };
                            let mut ctx =
                                ToolContext::new(&workspace_root).with_session_id(conv_id.clone());
                            ctx.permission_profile = perm_profile;
                            let runtime = crate::shared_conversation_runtime();
                            if !runtime.try_reserve_turn(&conv_id, Arc::clone(&cancel_worker)) {
                                Err(
                                    "conversation_busy: Conversation already has an active turn"
                                        .into(),
                                )
                            } else {
                                struct FfiTurnSlotGuard {
                                    runtime: Arc<nola_engine::ConversationRuntime>,
                                    conversation_id: String,
                                    cancel_flag: Arc<AtomicBool>,
                                }
                                impl Drop for FfiTurnSlotGuard {
                                    fn drop(&mut self) {
                                        self.runtime.release_turn_slot(
                                            &self.conversation_id,
                                            &self.cancel_flag,
                                        );
                                    }
                                }
                                let _turn_guard = FfiTurnSlotGuard {
                                    runtime: Arc::clone(&runtime),
                                    conversation_id: conv_id.clone(),
                                    cancel_flag: Arc::clone(&cancel_worker),
                                };
                                runtime.set_control_state(&conv_id, control_state);
                                runtime.begin_turn(
                                    &conv_id,
                                    run_id.clone(),
                                    run_cfg.route.model.clone(),
                                    Arc::clone(&cancel_worker),
                                );
                                let ev_tx_stream = ev_tx_worker.clone();
                                match engine.run(&ctx, &user_prompt, run_cfg, |agent_ev| {
                                    runtime.apply_event(&conv_id, &agent_ev);
                                    let kind = match &agent_ev {
                                        AgentEvent::SessionStarted { .. } => "session_started",
                                        AgentEvent::TextDelta { .. } => "text_delta",
                                        AgentEvent::ReasoningDelta { .. } => "reasoning_delta",
                                        AgentEvent::StreamReset => "stream_reset",
                                        AgentEvent::ToolStarted { .. } => "tool_started",
                                        AgentEvent::ToolFinished { .. } => "tool_finished",
                                        AgentEvent::Compacted { .. } => "compacted",
                                        AgentEvent::TurnCompleted { .. } => "turn_completed",
                                    };
                                    let _ = ev_tx_stream.send(ChildPumpEvent {
                                        kind: kind.into(),
                                        request: None,
                                        event: serde_json::to_value(&agent_ev).ok(),
                                        transport_finished: false,
                                        error: None,
                                    });
                                }) {
                                    Ok(res) => {
                                        runtime.finish_turn_ok(
                                            &conv_id,
                                            &res.final_text,
                                            res.usage.clone(),
                                            cancel_worker.load(Ordering::Relaxed),
                                        );
                                        Ok(())
                                    }
                                    Err(e) => {
                                        let msg = e.user_friendly_message();
                                        runtime.finish_turn_error(&conv_id, msg.clone());
                                        Err(msg)
                                    }
                                }
                            }
                        }
                        Err(e) => Err(format!("failed initializing model caller: {e}")),
                    }
                } else {
                    // Host-driven child run exchange (mobile host executes model_stream/tool tickets).
                    let ticket = ticket_counter.fetch_add(1, Ordering::AcqRel);
                    let effect_id = format!("effect-{ticket}");
                    let text_part_id = format!("{assistant_message_id}:text");
                    let reasoning_part_id = format!("{assistant_message_id}:reasoning");
                    let (t_tx, t_rx) = mpsc::channel::<Value>();
                    if let Ok(mut map) = pending_worker.lock() {
                        map.insert(ticket, t_tx);
                    }
                    let envelope = json!({
                        "effect_id": effect_id,
                        "session_id": core_session_id,
                        "conversation_id": conv_id,
                        "run_id": run_id,
                        "turn_id": turn_id,
                        "assistant_message_id": assistant_message_id,
                        "delivery": {
                            "ticket": ticket,
                            "attempt": attempt,
                            "sequence": 1
                        },
                        "payload": {
                            "type": "model_stream",
                            "prompt": user_prompt,
                            "text_part_id": text_part_id,
                            "reasoning_part_id": reasoning_part_id,
                            "messages": [{"role": "user", "content": user_prompt}],
                            "settings": {
                                "context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
                                "prompt_token_limit": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS - 4_096,
                                "model_invocation_plan": {
                                    "effective_max_output_tokens": 4_096,
                                    "native_tool_calls": true,
                                    "parallel_tool_calls": false,
                                    "reasoning": true,
                                    "prompt_cache": true,
                                    "stream_text": true,
                                    "stream_reasoning": true,
                                    "stream_tool_calls": true
                                }
                            }
                        }
                    });
                    let _ = ev_tx_worker.send(ChildPumpEvent {
                        kind: "host_request".into(),
                        request: Some(json!({"ticket": ticket, "envelope": envelope})),
                        event: None,
                        transport_finished: false,
                        error: None,
                    });
                    let mut streamed_text = String::new();
                    let mut streamed_reasoning = String::new();
                    let run_result = loop {
                        if cancel_worker.load(Ordering::Acquire) {
                            break Err("child pump cancelled".into());
                        }
                        match t_rx.recv_timeout(Duration::from_millis(50)) {
                            Ok(reply) => {
                                let resp_type = reply
                                    .pointer("/response/type")
                                    .or_else(|| reply.get("type"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if is_intermediate_child_pump_response(&reply) {
                                    if resp_type == "model_stream_reset" {
                                        streamed_text.clear();
                                        streamed_reasoning.clear();
                                        let _ = ev_tx_worker.send(ChildPumpEvent {
                                            kind: "stream_reset".into(),
                                            request: None,
                                            event: Some(json!({"type":"stream_reset"})),
                                            transport_finished: false,
                                            error: None,
                                        });
                                    } else if resp_type == "model_delta" {
                                        let channel = reply
                                            .pointer("/response/channel")
                                            .or_else(|| reply.get("channel"))
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("text");
                                        let delta = reply
                                            .pointer("/response/delta")
                                            .or_else(|| reply.get("delta"))
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("");
                                        if channel == "reasoning" {
                                            streamed_reasoning.push_str(delta);
                                            let _ = ev_tx_worker.send(ChildPumpEvent {
                                                kind: "reasoning_delta".into(),
                                                request: None,
                                                event: Some(json!({
                                                    "type": "reasoning_delta",
                                                    "delta": delta
                                                })),
                                                transport_finished: false,
                                                error: None,
                                            });
                                        } else {
                                            streamed_text.push_str(delta);
                                            let _ = ev_tx_worker.send(ChildPumpEvent {
                                                kind: "text_delta".into(),
                                                request: None,
                                                event: Some(json!({
                                                    "type": "text_delta",
                                                    "delta": delta
                                                })),
                                                transport_finished: false,
                                                error: None,
                                            });
                                        }
                                    }
                                    continue;
                                }
                                if matches!(resp_type, "failed" | "cancelled") {
                                    let err_msg = reply
                                        .pointer("/response/error/message")
                                        .or_else(|| reply.pointer("/response/error"))
                                        .or_else(|| reply.get("error"))
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(if resp_type == "cancelled" {
                                            "child execution cancelled"
                                        } else {
                                            "child execution failed"
                                        })
                                        .to_string();
                                    if let Some(ref tid) = task_id {
                                        if let Ok(Some(mut rec)) =
                                            suite.get_record::<Value>("mobile_delegated_task", tid)
                                        {
                                            if let Some(t) =
                                                rec.get_mut("task").and_then(|v| v.as_object_mut())
                                            {
                                                t.insert("status".into(), json!(resp_type));
                                                t.insert("error".into(), json!(err_msg));
                                                t.insert("updated_at_ms".into(), json!(now_ms()));
                                            }
                                            let _ = suite.upsert_record(
                                                "mobile_delegated_task",
                                                tid,
                                                &rec,
                                            );
                                            if let Some(tv) = rec.get("task") {
                                                let _ =
                                                    suite.upsert_record("runtime_task", tid, tv);
                                            }
                                        }
                                    }
                                    break Err(err_msg);
                                }
                                let explicit_text = reply
                                    .pointer("/response/content")
                                    .or_else(|| reply.pointer("/response/text"))
                                    .or_else(|| reply.pointer("/response/output/text"))
                                    .or_else(|| reply.get("content"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let final_text = if !explicit_text.is_empty() {
                                    explicit_text.to_string()
                                } else {
                                    streamed_text.clone()
                                };
                                let mut msg_event = json!({
                                    "id": assistant_message_id,
                                    "run_id": run_id,
                                    "role": "assistant",
                                    "content": final_text
                                });
                                if !streamed_reasoning.is_empty() {
                                    msg_event["reasoning"] = json!(streamed_reasoning);
                                }
                                let _ = store.append_event(
                                    &conv_id,
                                    "assistant_message",
                                    msg_event,
                                    50_000,
                                );
                                if let Some(ref tid) = task_id {
                                    if let Ok(Some(mut rec)) =
                                        suite.get_record::<Value>("mobile_delegated_task", tid)
                                    {
                                        if let Some(t) =
                                            rec.get_mut("task").and_then(|v| v.as_object_mut())
                                        {
                                            t.insert("status".into(), json!("completed"));
                                            t.insert("result".into(), json!(final_text));
                                            t.insert("updated_at_ms".into(), json!(now_ms()));
                                        }
                                        let _ =
                                            suite.upsert_record("mobile_delegated_task", tid, &rec);
                                        if let Some(tv) = rec.get("task") {
                                            let _ = suite.upsert_record("runtime_task", tid, tv);
                                        }
                                    }
                                }
                                let _ = ev_tx_worker.send(ChildPumpEvent {
                                    kind: "turn_completed".into(),
                                    request: None,
                                    event: Some(json!({
                                        "type": "turn_completed",
                                        "session_id": conv_id,
                                        "run_id": run_id,
                                        "final_text": final_text
                                    })),
                                    transport_finished: false,
                                    error: None,
                                });
                                break Ok(());
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                break Err("child pump closed before response".into());
                            }
                        }
                    };
                    if let Ok(mut map) = pending_worker.lock() {
                        map.remove(&ticket);
                    }
                    run_result
                }
            } else {
                // Idle/standby child pump waiting for host-delivered control messages until closed.
                while !cancel_worker.load(Ordering::Acquire) {
                    match resp_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(msg) => {
                            if msg.bool_any(&["finish"]) == Some(true) {
                                break;
                            }
                            let _ = ev_tx_worker.send(ChildPumpEvent {
                                kind: "response_ack".into(),
                                request: None,
                                event: Some(msg),
                                transport_finished: false,
                                error: None,
                            });
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                Ok(())
            };

            clear_active_run(&store, &conv_id);
            let err_msg = outcome.err();
            if let Ok(mut slot) = err_worker.lock() {
                *slot = err_msg.clone();
            }
            finished_worker.store(true, Ordering::Release);
            let _ = ev_tx_worker.send(ChildPumpEvent {
                kind: if err_msg.is_some() { "error" } else { "closed" }.into(),
                request: None,
                event: None,
                transport_finished: true,
                error: err_msg,
            });
        });

    match spawn_res {
        Ok(handle) => Box::into_raw(Box::new(NolaCoreChildPump {
            pump_id,
            cancel,
            closed: AtomicBool::new(false),
            event_rx: Mutex::new(ev_rx),
            event_tx: Mutex::new(Some(ev_tx)),
            response_tx: Mutex::new(Some(resp_tx)),
            pending_tickets,
            finished,
            terminal_error,
            worker: Mutex::new(Some(handle)),
        })),
        Err(e) => {
            if !error_out.is_null() {
                unsafe {
                    *error_out = to_owned_c_string(format!("failed spawning child pump: {e}"));
                }
            }
            std::ptr::null_mut()
        }
    }
    })) {
        Ok(ptr) => ptr,
        Err(payload) => {
            let msg = panic_payload_message(payload);
            if !error_out.is_null() {
                unsafe {
                    *error_out = to_owned_c_json(json!({
                        "ok": false,
                        "code": "internal_panic",
                        "error": "internal_panic",
                        "message": msg
                    }));
                }
            }
            std::ptr::null_mut()
        }
    }
}

/// Poll an embedded child pump for the next event, blocking up to `wait_ms` on `recv_timeout`.
/// Emits the exact iOS/Android envelope (`pump_id`, `transport_finished`, `kind`, `request`, `event`, `error`).
///
/// # Safety
/// `pump` must be null or a valid pointer from `nola_core_child_pump_start`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_poll(
    pump: *mut NolaCoreChildPump,
    wait_ms: u32,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if pump.is_null() {
        return to_owned_c_string(
            json!({
                "ok": true,
                "result": {
                    "pump_id": "",
                    "transport_finished": true,
                    "kind": "closed",
                    "request": Value::Null,
                    "error": Value::Null
                }
            })
            .to_string(),
        );
    }
    let pump = unsafe { &*pump };
    let timeout = Duration::from_millis(u64::from(wait_ms.min(60_000)));
    let rx_guard = match pump.event_rx.lock() {
        Ok(g) => g,
        Err(_) => {
            return to_owned_c_string(
                json!({
                    "ok": false,
                    "error": {"code": "poisoned", "message": "child pump lock poisoned"}
                })
                .to_string(),
            );
        }
    };
    match rx_guard.recv_timeout(timeout) {
        Ok(ev) => to_owned_c_string(
            json!({
                "ok": true,
                "result": {
                    "pump_id": pump.pump_id,
                    "transport_finished": ev.transport_finished,
                    "kind": ev.kind,
                    "request": ev.request,
                    "event": ev.event,
                    "error": ev.error
                }
            })
            .to_string(),
        ),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let done = pump.closed.load(Ordering::Acquire) || pump.finished.load(Ordering::Acquire);
            let err = if done {
                pump.terminal_error.lock().ok().and_then(|g| g.clone())
            } else {
                None
            };
            to_owned_c_string(
                json!({
                    "ok": true,
                    "result": {
                        "pump_id": pump.pump_id,
                        "transport_finished": done,
                        "kind": if done { "closed" } else { "idle" },
                        "request": Value::Null,
                        "event": Value::Null,
                        "error": err
                    }
                })
                .to_string(),
            )
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let err = pump.terminal_error.lock().ok().and_then(|g| g.clone());
            to_owned_c_string(
                json!({
                    "ok": true,
                    "result": {
                        "pump_id": pump.pump_id,
                        "transport_finished": true,
                        "kind": "closed",
                        "request": Value::Null,
                        "event": Value::Null,
                        "error": err
                    }
                })
                .to_string(),
            )
        }
    }
    })
}

/// Deliver a host response (approval, user input, or tool/model result) back to a running child pump.
///
/// # Safety
/// `pump` must be null or a valid pointer from `nola_core_child_pump_start`;
/// `json_ptr` must point to `json_len` readable bytes when `json_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_respond(
    pump: *mut NolaCoreChildPump,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if pump.is_null() {
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "closed", "message": "child pump is unavailable"}}),
        );
    }
    let pump = unsafe { &*pump };
    if pump.closed.load(Ordering::Acquire) {
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "closed", "message": "child pump is closed"}}),
        );
    }
    let payload = unsafe { parse_json_slice(json_ptr, json_len) }.unwrap_or_else(|| json!({}));
    if let Some(pid) = payload.str_any(&["pump_id"]) {
        if !pid.is_empty() && pid != pump.pump_id {
            return to_owned_c_json(json!({
                "ok": false,
                "error": {"code": "foreign_pump_id", "message": "foreign child pump ticket"}
            }));
        }
    }

    if let Some(ticket) = payload.u64_any(&["ticket"]) {
        let is_intermediate = is_intermediate_child_pump_response(&payload);
        let sender = pump.pending_tickets.lock().ok().and_then(|mut map| {
            if is_intermediate {
                map.get(&ticket).cloned()
            } else {
                map.remove(&ticket)
            }
        });
        if let Some(tx) = sender {
            if tx.send(payload).is_ok() {
                return to_owned_c_string(
                    json!({"ok": true, "result": {"committed": true, "pump_id": pump.pump_id, "ticket": ticket}})
                        .to_string(),
                );
            }
            if is_intermediate {
                if let Ok(mut map) = pump.pending_tickets.lock() {
                    map.remove(&ticket);
                }
            }
            return to_owned_c_json(
                json!({"ok": false, "error": {"code": "ticket_closed", "message": "child ticket waiter closed"}}),
            );
        }
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "unknown_ticket", "message": format!("unknown child pump ticket {ticket}")}}),
        );
    }

    if let Ok(guard) = pump.response_tx.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(payload);
        }
    }
    to_owned_c_string(
        json!({"ok": true, "result": {"committed": true, "pump_id": pump.pump_id}}).to_string(),
    )
    })
}

/// Signal an embedded child pump to cancel and close its channels.
///
/// # Safety
/// `pump` must be null or a valid pointer from `nola_core_child_pump_start`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_close(pump: *mut NolaCoreChildPump) {
    ffi_catch_void(|| {
    if !pump.is_null() {
        close_child_pump(unsafe { &*pump });
    }
    })
}

/// Cancel, join the background worker thread, and free an embedded child pump.
///
/// # Safety
/// `pump` must be null or a valid pointer from `nola_core_child_pump_start`.
#[no_mangle]
pub unsafe extern "C" fn nola_core_child_pump_free(pump: *mut NolaCoreChildPump) {
    ffi_catch_void(|| {
    if !pump.is_null() {
        let pump = unsafe { Box::from_raw(pump) };
        close_child_pump(&pump);
        let handle = pump.worker.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
    })
}

struct McpCancelGuard {
    keys: Vec<String>,
}

impl Drop for McpCancelGuard {
    fn drop(&mut self) {
        let mut reg = mcp_cancel_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for k in &self.keys {
            reg.active.remove(k);
        }
    }
}

fn split_qualified_mcp_tool(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix("mcp__")?;
    let (srv, tool) = rest.split_once("__")?;
    if srv.is_empty() || tool.is_empty() {
        None
    } else {
        Some((srv, tool))
    }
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
        let cancel_id = req
            .get("request_id")
            .or_else(|| req.get("call_id"))
            .or_else(|| req.get("effect_id"))
            .or_else(|| req.pointer("/request/request_id"))
            .or_else(|| req.pointer("/request/call_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut matched = false;
        let mut reg = mcp_cancel_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(id) = cancel_id {
            if let Some(flag) = reg.active.get(id) {
                flag.store(true, Ordering::SeqCst);
                matched = true;
            } else {
                if reg.pre_cancelled.len() > 256 {
                    reg.pre_cancelled.clear();
                }
                reg.pre_cancelled.insert(id.to_string());
            }
        } else {
            for flag in reg.active.values() {
                flag.store(true, Ordering::SeqCst);
                matched = true;
            }
        }
        drop(reg);
        return to_owned_c_string(
            json!({
                "ok": true,
                "result": {
                    "cancelled": true,
                    "matched": matched,
                    "request_id": cancel_id
                }
            })
            .to_string(),
        );
    }

    if app.is_null() {
        return to_owned_c_json(
            json!({"ok": false, "error": {"code": "null_application", "message": "null application handle"}}),
        );
    }
    let app_ref = unsafe { &*app };

    match op {
        "list" | "list_servers" => {
            let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                .unwrap_or_default();
            to_owned_c_string(json!({"ok": true, "result": {"servers": servers}}).to_string())
        }
        "list_tools" => {
            let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                .unwrap_or_default();
            let target_id = req.str_any(&["server_id", "id"])
                .filter(|s| !s.trim().is_empty());
            let mut tools = Vec::new();
            let candidates: Vec<_> = match target_id {
                Some(sid) => servers.into_iter().filter(|s| s.id == sid).collect(),
                None => servers.into_iter().filter(|s| s.enabled).collect(),
            };
            if let Some(sid) = target_id {
                if candidates.is_empty() {
                    return to_owned_c_json(
                        json!({"ok": false, "error": {"code": "not_found", "message": format!("MCP server '{sid}' not found")}}),
                    );
                }
            }
            for srv in candidates {
                match app_ref.inner.mcp.connect(&srv).and_then(|c| c.list_tools()) {
                    Ok(raw_tools) => {
                        for mut t in raw_tools {
                            if let Some(obj) = t.as_object_mut() {
                                obj.insert("server_id".into(), json!(srv.id));
                            }
                            tools.push(t);
                        }
                    }
                    Err(e) if target_id.is_some() => {
                        return to_owned_c_json(
                            json!({"ok": false, "error": {"code": "mcp_error", "message": e.to_string()}}),
                        );
                    }
                    Err(_) => {}
                }
            }
            to_owned_c_string(json!({"ok": true, "result": {"tools": tools}}).to_string())
        }
        "prepare" => {
            let explicit_server_id = req.str_non_empty(&["server_id", "id"]);
            let explicit_tool_name = req.str_non_empty(&["tool_name", "name"]);

            // Single-tool prepare (direct caller)
            if let (Some(server_id), Some(tool_name)) = (explicit_server_id, explicit_tool_name) {
                let arguments = req
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                    .unwrap_or_default();
                let Some(srv) = servers.into_iter().find(|s| s.id == server_id) else {
                    return to_owned_c_string(
                        json!({"ok": false, "error": {"code": "not_found", "message": format!("MCP server '{server_id}' not found")}})
                            .to_string(),
                    );
                };
                let tool_schema = app_ref
                    .inner
                    .mcp
                    .connect(&srv)
                    .and_then(|c| c.list_tools())
                    .ok()
                    .and_then(|tools| {
                        tools.into_iter().find(|t| {
                            t.str_any(&["name"]) == Some(tool_name)
                        })
                    });
                let plan_id = new_id();
                return to_owned_c_string(
                    json!({
                        "ok": true,
                        "result": {
                            "prepared": true,
                            "plan_id": plan_id,
                            "server_id": srv.id,
                            "server_name": srv.name,
                            "transport": srv.transport,
                            "enabled": srv.enabled,
                            "tool_name": tool_name,
                            "arguments": arguments,
                            "tool_schema": tool_schema
                        }
                    })
                    .to_string(),
                );
            }

            // Multi-server catalog prepare (iOS/Android `DeviceAgentCoordinator` contract)
            let host_id = req.str_or(&["host_id"], "mobile-host");
            let session_id = req.str_or(&["session_id"], "");
            let policy = req.get("policy");
            let deny_tools: BTreeSet<String> = policy
                .and_then(|p| p.pointer("/user_policy/deny_tools").or_else(|| p.get("deny_tools")))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let allowed_server_ids: Option<BTreeSet<String>> = req.arr_any(&["allowed_server_ids"])
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                });

            let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                .unwrap_or_default();
            let enabled_servers: Vec<_> = servers
                .into_iter()
                .filter(|s| {
                    s.enabled
                        && allowed_server_ids
                            .as_ref()
                            .is_none_or(|ids| ids.contains(&s.id))
                })
                .collect();

            let mut tools = Vec::new();
            let mut capabilities = serde_json::Map::new();
            let mut permission_rules = Vec::new();
            let mut server_summaries = Vec::new();

            for srv in &enabled_servers {
                let raw_tools = match app_ref.inner.mcp.connect(srv).and_then(|c| c.list_tools()) {
                    Ok(list) => {
                        let _ = app_ref
                            .inner
                            .store
                            .set_kv(&format!("mcp_tools_cache:{}", srv.id), &Value::Array(list.clone()));
                        list
                    }
                    Err(_) => app_ref
                        .inner
                        .store
                        .get_kv(&format!("mcp_tools_cache:{}", srv.id))
                        .ok()
                        .flatten()
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default(),
                };
                server_summaries.push(json!({
                    "id": srv.id,
                    "name": srv.name,
                    "transport": srv.transport,
                    "enabled": srv.enabled,
                    "tool_count": raw_tools.len()
                }));
                for t in raw_tools {
                    let raw_name = t.str_or(&["name"], "")
                        .trim();
                    if raw_name.is_empty() {
                        continue;
                    }
                    let qualified = format!("mcp__{}__{}", srv.id, raw_name);
                    if deny_tools.contains(&qualified) || deny_tools.contains(raw_name) {
                        continue;
                    }
                    let desc = t.str_or(&["description"], "")
                        .to_string();
                    let params = t
                        .get("inputSchema")
                        .or_else(|| t.get("input_schema"))
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                    tools.push(json!({
                        "type": "function",
                        "function": {
                            "name": qualified,
                            "description": desc,
                            "parameters": params
                        },
                        "server_id": srv.id,
                        "tool_name": raw_name
                    }));
                    capabilities.insert(
                        qualified.clone(),
                        json!({
                            "capability_id": qualified,
                            "server_id": srv.id,
                            "server_name": srv.name,
                            "tool_name": raw_name,
                            "route": "device",
                            "host_id": host_id,
                            "permission": "agent_approval",
                            "risk": "external_write"
                        }),
                    );
                    permission_rules.push(json!({
                        "tool_id": qualified,
                        "server_id": srv.id,
                        "effect": "ask"
                    }));
                }
            }

            to_owned_c_string(
                json!({
                    "ok": true,
                    "result": {
                        "prepared": true,
                        "host_id": host_id,
                        "session_id": session_id,
                        "servers": server_summaries,
                        "tools": tools,
                        "capabilities": Value::Object(capabilities),
                        "permission_rules": permission_rules
                    }
                })
                .to_string(),
            )
        }
        "call_tool" | "execute" => {
            let nested_req = req.get("request").filter(|v| v.is_object());
            let nested_payload = nested_req.and_then(|r| r.get("payload")).filter(|v| v.is_object());

            let cap_id = nested_payload
                .and_then(|p| p.get("capability_id"))
                .or_else(|| nested_req.and_then(|r| r.get("capability_id")))
                .or_else(|| req.get("capability_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let parsed_cap = cap_id.and_then(split_qualified_mcp_tool);

            let server_id = nested_req
                .and_then(|r| r.get("server_id").or_else(|| r.get("id")))
                .or_else(|| nested_payload.and_then(|p| p.get("server_id")))
                .or_else(|| req.get("server_id").or_else(|| req.get("id")))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| parsed_cap.map(|(s, _)| s));

            let tool_name = nested_req
                .and_then(|r| r.get("tool_name").or_else(|| r.get("name")))
                .or_else(|| nested_payload.and_then(|p| p.get("tool_name").or_else(|| p.get("name"))))
                .or_else(|| req.get("tool_name").or_else(|| req.get("name")))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| parsed_cap.map(|(_, t)| t));

            let Some(server_id) = server_id else {
                return to_owned_c_string(
                    json!({"ok": false, "error": {"code": "invalid_argument", "message": "missing 'server_id'"}})
                        .to_string(),
                );
            };
            let Some(tool_name) = tool_name else {
                return to_owned_c_string(
                    json!({"ok": false, "error": {"code": "invalid_argument", "message": "missing 'tool_name'"}})
                        .to_string(),
                );
            };
            let arguments = nested_req
                .and_then(|r| r.get("arguments").or_else(|| r.get("input")))
                .or_else(|| {
                    nested_payload.and_then(|p| p.get("arguments").or_else(|| p.get("input")))
                })
                .or_else(|| req.get("arguments").or_else(|| req.get("input")))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let call_id = nested_payload
                .and_then(|p| p.get("call_id"))
                .or_else(|| nested_req.and_then(|r| r.get("call_id")))
                .or_else(|| req.get("call_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let mut cancel_keys: Vec<String> = Vec::new();
            for candidate in [
                nested_req.and_then(|r| r.get("request_id")).and_then(|v| v.as_str()),
                nested_req.and_then(|r| r.get("call_id")).and_then(|v| v.as_str()),
                nested_req.and_then(|r| r.get("effect_id")).and_then(|v| v.as_str()),
                nested_payload.and_then(|p| p.get("call_id")).and_then(|v| v.as_str()),
                req.str_any(&["request_id"]),
                req.str_any(&["call_id"]),
            ]
            .into_iter()
            .flatten()
            {
                let trimmed = candidate.trim();
                if !trimmed.is_empty() && !cancel_keys.iter().any(|k| k == trimmed) {
                    cancel_keys.push(trimmed.to_string());
                }
            }
            if cancel_keys.is_empty() {
                cancel_keys.push(new_id());
            }

            let cancel_flag = Arc::new(AtomicBool::new(false));
            {
                let mut reg = mcp_cancel_registry()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for key in &cancel_keys {
                    if reg.pre_cancelled.remove(key) {
                        cancel_flag.store(true, Ordering::SeqCst);
                    }
                    reg.active.insert(key.clone(), Arc::clone(&cancel_flag));
                }
            }
            let _cancel_guard = McpCancelGuard { keys: cancel_keys };

            let make_nested_err = |code: &str, msg: &str, exec_state: &str| {
                if nested_req.is_some() {
                    to_owned_c_json(json!({
                        "ok": false,
                        "error": {"code": code, "message": msg},
                        "result": {
                            "type": "tool_completed",
                            "call_id": call_id,
                            "outcome": "failed",
                            "output": {
                                "execution": {"state": exec_state},
                                "error": msg
                            },
                            "full_output_ref": Value::Null,
                            "artifacts": [],
                            "server_id": server_id,
                            "tool_name": tool_name
                        }
                    }))
                } else {
                    to_owned_c_json(json!({"ok": false, "error": {"code": code, "message": msg}}))
                }
            };

            if cancel_flag.load(Ordering::SeqCst) {
                return make_nested_err(
                    "cancelled",
                    "MCP tool call was cancelled before execution",
                    "not_started",
                );
            }

            let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                .unwrap_or_default();
            let Some(srv) = servers.into_iter().find(|s| s.id == server_id) else {
                return make_nested_err(
                    "not_found",
                    &format!("MCP server '{server_id}' not found"),
                    "not_started",
                );
            };
            if let Err(e) = app_ref.inner.mcp.connect(&srv) {
                return make_nested_err("mcp_connect_error", &e.to_string(), "not_started");
            }
            match app_ref.inner.mcp.call_tool_with_options(
                &srv.id,
                tool_name,
                arguments,
                Some(cancel_flag),
                None,
            ) {
                Ok(res) => {
                    if nested_req.is_some() {
                        to_owned_c_string(
                            json!({
                                "ok": true,
                                "result": {
                                    "type": "tool_completed",
                                    "call_id": call_id,
                                    "outcome": if res["isError"].as_bool() == Some(true) { "failed" } else { "succeeded" },
                                    "output": {
                                        "execution": {"state": "completed"},
                                        "result": res
                                    },
                                    "full_output_ref": Value::Null,
                                    "artifacts": [],
                                    "server_id": srv.id,
                                    "tool_name": tool_name
                                }
                            })
                            .to_string(),
                        )
                    } else {
                        to_owned_c_string(json!({"ok": true, "result": res}).to_string())
                    }
                }
                Err(McpError::Cancelled(msg)) => make_nested_err("cancelled", &msg, "unknown"),
                Err(e) => make_nested_err("mcp_call_error", &e.to_string(), "unknown"),
            }
        }
        "disconnect" => {
            if let Some(sid) = req.str_any(&["server_id", "id"])
                .filter(|s| !s.trim().is_empty())
            {
                app_ref.inner.mcp.disconnect(sid);
                return to_owned_c_string(
                    json!({"ok": true, "result": {"disconnected": true, "server_id": sid}})
                        .to_string(),
                );
            }
            let servers = effective_mcp_servers(&app_ref.inner.store, &app_ref.inner.suite.workspace_root)
                .unwrap_or_default();
            for srv in &servers {
                app_ref.inner.mcp.disconnect(&srv.id);
            }
            to_owned_c_string(
                json!({"ok": true, "result": {"disconnected": true, "count": servers.len()}})
                    .to_string(),
            )
        }
        other => to_owned_c_string(
            json!({"ok": false, "error": {"code": "unsupported_operation", "message": format!("unsupported mobile MCP operation '{other}'")}})
                .to_string(),
        ),
    }
    })
}

fn mobile_github_skill_package(root: &Path, req: &Value) -> Result<Value, String> {
    use nola_modules::skills::{
        download_github_skill_files, resolve_github_skill_install_spec, search_github_skills,
        validate_skill_relative_file_path,
    };

    let operation = req["operation"].as_str().unwrap_or("prepare");
    let reference = [
        "url",
        "query",
        "repo",
        "spec",
        "id",
        "name",
        "instructions_ref",
    ]
    .iter()
    .find_map(|key| req[key].as_str())
    .unwrap_or("")
    .trim();
    if reference.is_empty() {
        return Err("Missing GitHub Skill reference".into());
    }
    if operation == "find" && !reference.contains('/') {
        let results = search_github_skills(reference, req["limit"].as_u64().map(|v| v as usize))
            .map_err(|(_, err)| err)?;
        return Ok(json!({"items":results,"packages":results,"results":results}));
    }
    // Early 2.0 device registrations stored owner/owner/repository and kept the
    // instruction text in the database. Their source directory is unknowable.
    if let Some(old) = reference.strip_prefix("nola://github-skills/") {
        let parts: Vec<_> = old.split('/').collect();
        if let [owner, repeated_owner, repo] = parts.as_slice() {
            if owner == repeated_owner && matches!(operation, "resolve" | "read") {
                let public_repo = format!("{owner}/{repo}");
                nola_modules::skills::prepare_github_skill_package(&public_repo, root)?;
                if operation == "read" {
                    return Err(
                        "Reinstall the Skill from its original GitHub URL to read package files"
                            .into(),
                    );
                }
                return Ok(
                    json!({"status":"registered","id":old,"instructions_ref":reference,
                    "source_url":format!("https://github.com/{public_repo}"),"package_files_available":false}),
                );
            }
        }
    }
    let url = reference
        .strip_prefix("nola://github-skills/")
        .map(|id| format!("https://github.com/{id}"));
    let spec = resolve_github_skill_install_spec(
        url.as_deref().unwrap_or(reference),
        req["skill_path"].as_str(),
        req["git_ref"].as_str(),
        None,
        root,
    )
    .map_err(|(_, err)| err)?;
    let name = spec["name"].as_str().ok_or("Missing Skill name")?;
    let repo = spec["repo"].as_str().ok_or("Missing GitHub repository")?;
    let branch = spec["branch"].as_str().ok_or("Missing Git reference")?;
    let path = spec["skill_path"].as_str().ok_or("Missing Skill path")?;
    let source = format!("{repo}/blob/{branch}/{path}");
    let identity = format!("nola://github-skills/{source}");
    let package_dir = root.join(&source).with_extension("package");
    let directory = package_dir.parent().ok_or("Missing Skill package parent")?;
    // Validate each existing ancestor before reads and writes to a device package.
    for entry in package_dir
        .ancestors()
        .take_while(|entry| entry.starts_with(root))
    {
        if std::fs::symlink_metadata(entry).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err("GitHub Skill package path contains a symlink".into());
        }
    }
    let mut descriptor = spec.clone();
    let fields = descriptor
        .as_object_mut()
        .ok_or("Malformed Skill descriptor")?;
    fields.insert("id".into(), json!(source));
    fields.insert("version".into(), json!("1.0.0"));
    fields.insert("description".into(), json!(name));
    fields.insert(
        "source_url".into(),
        json!(format!("https://github.com/{source}")),
    );
    fields.insert("url".into(), json!(format!("https://github.com/{source}")));
    fields.insert("instructions_ref".into(), json!(identity));
    fields.insert("base_directory".into(), json!(package_dir));
    fields.insert("dest_file".into(), json!(package_dir.join("SKILL.md")));
    if operation == "find" {
        return Ok(json!({"items":[descriptor], "packages":[descriptor], "results":[descriptor]}));
    }
    if operation == "prepare" {
        // Registration may be retried or concurrent. Publish a complete snapshot
        // once so registered instructions and their resources stay consistent.
        if !package_dir.exists() {
            std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
            let stage = tempfile::tempdir_in(directory).map_err(|e| e.to_string())?;
            let raw = spec["raw_url"]
                .as_str()
                .ok_or("Missing GitHub download URL")?;
            let (file, staged, _, _) =
                download_github_skill_files(stage.path(), name, raw).map_err(|(_, err)| err)?;
            let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
            if text.trim().is_empty() {
                return Err("GitHub Skill has no instructions".into());
            }
            if let Err(error) = std::fs::rename(staged, &package_dir) {
                if !package_dir.is_dir() {
                    return Err(error.to_string());
                }
            }
        }
    } else if !matches!(operation, "resolve" | "read") {
        return Err(format!("Unsupported GitHub Skill operation '{operation}'"));
    }
    let rel = if operation == "read" {
        validate_skill_relative_file_path(
            req["path"].as_str().ok_or("Missing Skill resource path")?,
        )?
    } else {
        PathBuf::from("SKILL.md")
    };
    let target = package_dir.join(&rel);
    for entry in target
        .ancestors()
        .take_while(|entry| entry.starts_with(&package_dir))
    {
        if std::fs::symlink_metadata(entry)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err("GitHub Skill resource contains a symlink".into());
        }
    }
    let metadata = target.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return Err("Invalid GitHub Skill resource".into());
    }
    let content = std::fs::read_to_string(target).map_err(|e| e.to_string())?;
    if operation != "read" && content.trim().is_empty() {
        return Err("GitHub Skill has no instructions".into());
    }
    fields.insert("path".into(), json!(rel));
    fields.insert("content".into(), json!(content));
    fields.insert("status".into(), json!("prepared"));
    Ok(descriptor)
}

/// Prepare a GitHub skill package descriptor under a mobile skills root directory.
/// Matches `IOSGitHubSkillPackages.swift` (`{"ok": true, "value": ...}`).
///
/// # Safety
/// `root_path` and `request_json` must be valid NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn nola_mobile_github_skill_package_json(
    root_path: *const c_char,
    request_json: *const c_char,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    if root_path.is_null() || request_json.is_null() {
        return to_owned_c_json(json!({"ok": false, "error": "null argument"}));
    }
    let Ok(root_str) = unsafe { CStr::from_ptr(root_path) }.to_str() else {
        return to_owned_c_json(json!({"ok": false, "error": "invalid root path"}));
    };
    let Ok(req_str) = unsafe { CStr::from_ptr(request_json) }.to_str() else {
        return to_owned_c_json(json!({"ok": false, "error": "invalid request UTF-8"}));
    };
    let req: Value = match serde_json::from_str(req_str) {
        Ok(v) => v,
        Err(e) => {
            return to_owned_c_json(
                json!({"ok": false, "error": format!("invalid request JSON: {e}")}),
            );
        }
    };
    match mobile_github_skill_package(Path::new(root_str), &req) {
        Ok(package) => to_owned_c_json(json!({"ok": true, "value": package})),
        Err(error) => to_owned_c_json(json!({"ok": false, "error": error})),
    }
    })
}

/// Redact high-confidence secrets/tokens (and an optional active credential) in a JSON payload
/// before cloud egress without breaking JSON structure.
///
/// # Safety
/// `input` must point to `size` readable UTF-8 bytes; if `credential_len > 0`, `credential` must
/// point to `credential_len` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_redact_model_request_json(
    input: *const u8,
    size: usize,
    credential: *const u8,
    credential_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    unsafe {
        nola_core_redact_model_request_for_endpoint(
            input,
            size,
            credential,
            credential_len,
            std::ptr::null(),
        )
    }
    })
}

/// Endpoint-aware variant. A missing endpoint uses the public-provider policy.
///
/// # Safety
/// Input and credential follow the original ABI. A non-null endpoint must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn nola_core_redact_model_request_for_endpoint(
    input: *const u8,
    size: usize,
    credential: *const u8,
    credential_len: usize,
    endpoint: *const c_char,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let endpoint = if endpoint.is_null() {
        ""
    } else {
        unsafe { CStr::from_ptr(endpoint) }.to_str().unwrap_or("")
    };
    if input.is_null() || size == 0 {
        return to_owned_c_string(String::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(input, size) };
    let cred_str = if !credential.is_null() && credential_len > 0 {
        let cred_slice = unsafe { std::slice::from_raw_parts(credential, credential_len) };
        let trimmed = String::from_utf8_lossy(cred_slice).trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    } else {
        None
    };

    let extra_secrets: Vec<&str> = cred_str.as_deref().into_iter().collect();

    if let Ok(mut json_val) = serde_json::from_slice::<Value>(slice) {
        PrivacyRedactor.redact_json_value_for_endpoint(&mut json_val, endpoint, &extra_secrets);
        return to_owned_c_string(json_val.to_string());
    }

    let text = String::from_utf8_lossy(slice);
    let (out, _) = PrivacyRedactor.redact_text_for_endpoint(&text, endpoint, &extra_secrets);
    to_owned_c_string(out)
    })
}

/// Check a signed software update feed manifest for Apple/Android/Desktop hosts.
/// Always emits `{ok, value, error: {code, message}}` matching `AppleSoftwareUpdateClient`.
///
/// # Safety
/// `input` must point to `size` readable UTF-8 bytes.
#[no_mangle]
pub unsafe extern "C" fn nola_core_software_update_json(
    input: *const u8,
    size: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
    let err_json = |code: &str, msg: String| {
        to_owned_c_json(json!({
            "ok": false,
            "value": Value::Null,
            "error": {"code": code, "message": msg}
        }))
    };
    if input.is_null() || size == 0 {
        return err_json("invalid_request", "empty request".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(input, size) };
    let req: Value = match serde_json::from_slice(slice) {
        Ok(v) => v,
        Err(e) => return err_json("invalid_json", format!("invalid json: {e}")),
    };
    let req_target = req.str_any(&["target"])
        .filter(|s| !s.trim().is_empty());
    let source = match nola_modules::updater::UpdateSource::bundled() {
        Ok(source) => source,
        Err(message) => return err_json("update_check_failed", message),
    };
    let channel = req.str_any(&["channel"])
        .unwrap_or(&source.channel);
    let current_version = req.str_any(&["current_version"])
        .unwrap_or(&source.version);
    let current_build = req.u64_any(&["current_build"])
        .unwrap_or(source.build);
    let manifest_url = req.str_or(&["manifest_url", "feed_url"], "");
    let operation = req.str_or(&["operation"], "status");

    if !matches!(operation, "check" | "download" | "status") {
        return err_json(
            "request_invalid",
            format!("unsupported software update operation '{operation}'"),
        );
    }

    if operation == "download" {
        let Some(url) = req.str_any(&["url", "download_url"])
            .filter(|s| !s.trim().is_empty())
        else {
            return err_json("invalid_request", "missing download 'url'".into());
        };
        let dest_dir = req.str_any(&["dest_dir", "destination_dir", "directory"])
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let expected_sha256 = req.str_any(&["sha256", "expected_sha256"])
            .filter(|s| !s.trim().is_empty());
        let expected_size = req.u64_any(&["size", "expected_size"]);
        let dl_res = if let Some(sz) = expected_size {
            match expected_sha256 {
                Some(sha) => {
                    download_update_package_with_size(url, sha, Some(sz), Path::new(&dest_dir))
                }
                None => Err("expected_sha256 is required".into()),
            }
        } else {
            download_update_package(url, expected_sha256, Path::new(&dest_dir))
        };
        return match dl_res {
            Ok(info) => to_owned_c_string(
                json!({
                    "ok": true,
                    "value": {
                        "status": "downloaded",
                        "path": info["path"],
                        "sha256": info["sha256"],
                        "bytes": info["bytes"],
                        "target": info["target"]
                    },
                    "error": Value::Null
                })
                .to_string(),
            ),
            Err(err) => err_json("update_download_failed", err),
        };
    }

    let effective_target_pref = std::env::var("NOLA_UPDATE_TARGET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| req_target.map(ToString::to_string))
        .unwrap_or_else(nola_modules::current_update_target);

    // Inline Ed25519-verified signed feed evaluation (for offline/bundled checks & testing).
    if let (Some(feed_bytes), Some(pub_key)) = (
        req.get("signed_feed_json")
            .or_else(|| req.get("feed_json"))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.as_bytes().to_vec())
                    .or_else(|| serde_json::to_vec(v).ok())
            }),
        req.str_any(&["public_key"])
            .filter(|s| !s.trim().is_empty()),
    ) {
        let now_secs = req.u64_any(&["now_secs"])
            .unwrap_or_else(|| (now_ms().max(0) as u64) / 1000);
        let store_schema = req.i64_any(&["store_schema"])
            .unwrap_or(CURRENT_STORE_SCHEMA);
        let store_epoch = req.i64_any(&["store_epoch"])
            .unwrap_or(CURRENT_STORE_EPOCH);
        return match evaluate_signed_feed(
            &feed_bytes,
            pub_key,
            Some(channel),
            current_version,
            current_build,
            store_schema,
            store_epoch,
            &effective_target_pref,
            now_secs,
        ) {
            Ok(update) => format_update_check_response(
                update,
                current_version,
                current_build,
                channel,
                &effective_target_pref,
            ),
            Err(err) => err_json("update_verification_failed", err),
        };
    }

    if operation != "check" && manifest_url.is_empty() {
        return to_owned_c_string(
            json!({
                "ok": true,
                "value": {
                    "status": "idle",
                    "current_version": current_version,
                    "current_build": current_build,
                    "channel": channel,
                    "target": effective_target_pref,
                    "release": Value::Null
                },
                "error": Value::Null
            })
            .to_string(),
        );
    }

    match nola_modules::updater::check_for_target(manifest_url, current_version, &effective_target_pref) {
        Ok(update) => {
            let channel = update.channel.clone();
            let build = update.current_build;
            format_update_check_response(update, current_version, build, &channel, &effective_target_pref)
        }
        Err(err) => err_json("update_check_failed", err),
    }
    })
}

fn format_update_check_response(
    update: nola_modules::UpdateCheckResult,
    current_version: &str,
    current_build: u64,
    channel: &str,
    effective_target: &str,
) -> *mut c_char {
    let release = match (update.update_available, update.latest) {
        (true, Some(rel)) => json!({
            "release_id": rel.release_id.unwrap_or_else(|| rel.version.clone()),
            "version": rel.version,
            "build": rel.build,
            "notes": rel.notes,
            "signature": rel.signature,
            "artifact": {
                "kind": rel.kind,
                "url": rel.download_url,
                "filename": rel.filename,
                "size": rel.size,
                "sha256": rel.sha256
            }
        }),
        _ => Value::Null,
    };
    to_owned_c_string(
        json!({
            "ok": true,
            "value": {
                "status": update.status,
                "current_version": current_version,
                "current_build": current_build,
                "channel": channel,
                "target": effective_target,
                "release": release
            },
            "error": Value::Null
        })
        .to_string(),
    )
}

/// Opaque FFI handle wrapping a Core-owned remote LLM streaming turn.
pub struct NolaCoreLlmStream(crate::core_llm_bridge::CoreLlmStream);

#[no_mangle]
pub unsafe extern "C" fn nola_core_llm_stream_start(
    json_ptr: *const u8,
    json_len: usize,
    error_out: *mut *mut c_char,
) -> *mut NolaCoreLlmStream {
    unsafe {
        ffi_start_handle(error_out, "panic in nola_core_llm_stream_start", || {
            let req = parse_json_slice(json_ptr, json_len)
                .ok_or_else(|| "invalid UTF-8 or JSON request for Core LLM stream".to_string())?;
            crate::core_llm_bridge::CoreLlmStream::start(&req).map(NolaCoreLlmStream)
        })
    }
}

ffi_stream_handle!(
    NolaCoreLlmStream,
    0,
    nola_core_llm_stream_poll,
    nola_core_llm_stream_cancel,
    nola_core_llm_stream_free
);

/// Parse an in-memory document without opening a database or starting a runtime.
///
/// # Safety
/// The caller keeps both buffers valid for the duration of this call.
#[no_mangle]
pub unsafe extern "C" fn nola_core_extract_document_json(
    metadata: *const u8,
    metadata_len: usize,
    bytes: *const u8,
    bytes_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        if metadata.is_null() || metadata_len > 65536 || bytes.is_null() {
            return std::ptr::null_mut();
        }
        let metadata = unsafe { std::slice::from_raw_parts(metadata, metadata_len) };
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(metadata) else {
            return std::ptr::null_mut();
        };
        let name = meta["name"].as_str().unwrap_or_default();
        let mime = meta["mime"].as_str().unwrap_or_default();
        let data = unsafe { std::slice::from_raw_parts(bytes, bytes_len) };
        to_owned_c_string(
            nola_tools::binary_docs::parse_document_input(name, mime, data, meta["operation"].as_str())
                .into_json()
                .to_string(),
        )
    })
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_tool_metadata_json(
    name_ptr: *const u8,
    name_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let name = if name_ptr.is_null() || name_len == 0 {
            ""
        } else {
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(name_ptr, name_len) })
                .unwrap_or("")
        };
        let meta = nola_types::tool_presentation_meta(name);
        to_owned_c_string(
            json!({ "display_category": meta.display_category, "is_plumbing": meta.is_plumbing })
                .to_string(),
        )
    })
}

#[no_mangle]
pub extern "C" fn nola_core_default_capabilities_json() -> *mut c_char {
    ffi_catch_cstr(|| {
        to_owned_c_string(crate::model_catalog::default_execution_capabilities_json().to_string())
    })
}

ffi_json_fn!(nola_core_model_catalog_parse_json, |req| {
    let Some(req) = req else {
        return json!({"ok": false, "error": "invalid input JSON"});
    };
    let wire_protocol = req.str_or(&["wire_protocol"], "chat_completions");
    let raw_bytes: Vec<u8> = match req.get("raw_json") {
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        Some(other) => other.to_string().into_bytes(),
        None => return json!({"ok": false, "error": "missing raw_json"}),
    };
    match crate::model_catalog::parse_provider_models_catalog(&raw_bytes, wire_protocol) {
        Ok(models) => json!({"ok": true, "models": models}),
        Err(err) => json!({"ok": false, "error": err}),
    }
});

ffi_json_fn!(nola_core_model_catalog_enrich_props_json, |req| {
    let Some(req) = req else {
        return json!({"ok": false, "error": "invalid input JSON"});
    };
    let mut models = req.arr_any(&["models"]).cloned().unwrap_or_default();
    let props_bytes: Vec<u8> = match req.get("props_json") {
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        Some(other) => other.to_string().into_bytes(),
        None => Vec::new(),
    };
    if !props_bytes.is_empty() {
        crate::model_catalog::enrich_catalog_with_props(&mut models, &props_bytes);
    }
    json!({"ok": true, "models": models})
});

ffi_json_fn!(nola_core_model_catalog_discover_json, |req| {
    let Some(req) = req else {
        return json!({"ok": false, "error": "invalid input JSON"});
    };
    let endpoint = req.str_or(&["endpoint"], "");
    let wire_protocol = req.str_or(&["wire_protocol"], "chat_completions");
    let api_key = req.str_or(&["api_key"], "");
    match crate::model_catalog::discover_provider_models_catalog(endpoint, wire_protocol, api_key) {
        Ok(models) => json!({"ok": true, "models": models}),
        Err(err) => json!({"ok": false, "error": err}),
    }
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_validate_remote_endpoint_url_json(
    url_ptr: *const u8,
    url_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        let raw = if url_ptr.is_null() || url_len == 0 {
            ""
        } else {
            std::str::from_utf8(unsafe { std::slice::from_raw_parts(url_ptr, url_len) })
                .unwrap_or("")
        };
        to_owned_c_string(crate::model_catalog::validate_remote_endpoint_url(raw).to_string())
    })
}

ffi_json_fn!(nola_core_context_budget_json, |req| {
    let req = req.unwrap_or_else(|| json!({}));
    let configured = req.u64_any(&["context_window_tokens"]).map(|v| v as usize);
    let model_id = req.str_or(&["model", "model_id"], "");
    let endpoint = req.str_or(&["endpoint", "base_url"], "");
    let allow_network_refresh = req.bool_any(&["allow_network_refresh"]).unwrap_or(false);
    let base_window = if model_id.trim().is_empty() {
        nola_types::resolve_context_window(configured)
    } else {
        crate::model_catalog::resolve_model_context_window(configured, endpoint, model_id, allow_network_refresh)
    };
    let overflow_occurred = req.bool_any(&["overflow_occurred"]).unwrap_or(false);
    let overflow_error = req.str_any(&["overflow_error", "error_message"]);
    let (window, halved_from) = if overflow_occurred {
        (nola_types::next_context_window_on_overflow(base_window, overflow_error), Some(base_window))
    } else {
        (base_window, None)
    };
    let reasoning = req.bool_any(&["reasoning_enabled"]).unwrap_or(false);
    let explicit_out = req.u64_any(&["max_output_tokens"]).map(|v| v as usize);
    let explicit_compact = req.u64_any(&["compact_threshold_tokens", "explicit_compact_threshold_tokens", "auto_compact_threshold_tokens"])
        .map(|v| v as usize);
    let auto_compact_pct = req.u64_any(&["auto_compact_percent"]).and_then(|v| u8::try_from(v).ok());
    let budget = nola_types::ContextBudget::for_window(window, reasoning)
        .with_explicit_output_limit(explicit_out)
        .with_auto_compact_percent(auto_compact_pct)
        .with_explicit_compact_threshold(explicit_compact);
    json!({
        "context_window_tokens": budget.context_window_tokens,
        "default_context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
        "min_dynamic_context_window_tokens": nola_types::MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS,
        "halved_from": halved_from,
        "reserved_output_tokens": budget.reserved_output_tokens,
        "safety_margin": budget.safety_margin(),
        "prompt_token_limit": budget.prompt_token_limit(),
        "auto_compact_threshold": budget.auto_compact_threshold(),
        "compact_threshold_tokens": budget.explicit_compact_threshold_tokens,
        "compact_target_tokens": budget.compact_target_tokens(),
        "min_output_tokens": 64,
        "max_output_tokens": 1_000_000,
        "min_context_tokens": 512,
        "max_context_tokens": 4_000_000,
        "min_compact_threshold_tokens": 1_024,
    })
});

ffi_json_fn!(nola_core_classify_error_json, |req| {
    let Some(req) = req else {
        return crate::model_catalog::classify_provider_error_json(None, "invalid error payload", None);
    };
    let status = req.u64_any(&["status_code"]).and_then(|v| u16::try_from(v).ok());
    let body = req.str_or(&["body"], "");
    let code = req.str_any(&["code"]);
    let current_window = req.u64_any(&["current_context_window", "context_window_tokens"])
        .map(|v| v as usize);
    crate::model_catalog::classify_provider_error_with_context_json(status, body, code, current_window)
});

ffi_json_fn!(nola_core_web_tool_execute_json, |req| {
    let Some(req) = req else {
        return json!({"ok": false, "is_error": true, "error": "invalid input JSON"});
    };
    let tool = req.str_or(&["tool"], "");
    if !matches!(tool, "web_fetch" | "web_search") {
        return json!({"ok": false, "is_error": true, "error": format!("unsupported web tool '{tool}'")});
    }
    let args = req.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let reg = nola_tools::ToolRegistry::with_builtin_tools();
    let mut ctx = nola_tools::ToolContext::new(std::env::temp_dir());
    ctx.network_allowed = true;
    let out = reg.execute(tool, &ctx, args);
    json!({
        "ok": !out.is_error,
        "is_error": out.is_error,
        "summary": out.payload.ui_summary(),
        "payload": out.payload.to_model_value(),
    })
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_estimate_json_tokens(
    json_ptr: *const u8,
    json_len: usize,
) -> usize {
    ffi_catch_usize(|| {
        unsafe { parse_json_slice(json_ptr, json_len) }
            .map_or(0, |val| estimate_continuation_item_tokens(&val))
    })
}

pub struct NolaCoreAgentTurn {
    inner: crate::core_agent_turn::CoreAgentTurnPump,
}

#[no_mangle]
pub unsafe extern "C" fn nola_core_agent_turn_start(
    app: *mut NolaCoreApplication,
    json_ptr: *const u8,
    json_len: usize,
    error_out: *mut *mut c_char,
) -> *mut NolaCoreAgentTurn {
    unsafe {
        ffi_start_handle(error_out, "nola_core_agent_turn_start panicked", || {
            if app.is_null() {
                return Err("null application handle".into());
            }
            let req = parse_json_slice(json_ptr, json_len)
                .ok_or_else(|| "invalid agent turn JSON request".to_string())?;
            let app_ref = &*app;
            let inner = crate::core_agent_turn::CoreAgentTurnPump::start(
                app_ref.inner.store.clone(),
                Arc::new(app_ref.inner.suite.clone()),
                app_ref.inner.suite.workspace_root.clone(),
                &req,
            )?;
            Ok(NolaCoreAgentTurn { inner })
        })
    }
}

ffi_stream_handle!(
    NolaCoreAgentTurn,
    inner,
    nola_core_agent_turn_poll,
    nola_core_agent_turn_cancel,
    nola_core_agent_turn_free
);

#[no_mangle]
pub unsafe extern "C" fn nola_core_agent_turn_respond(
    turn: *mut NolaCoreAgentTurn,
    json_ptr: *const u8,
    json_len: usize,
) -> *mut c_char {
    ffi_catch_cstr(|| {
        if turn.is_null() {
            return to_owned_c_string(json!({"ok": false, "error": "null turn handle"}).to_string());
        }
        let Some(payload) = (unsafe { parse_json_slice(json_ptr, json_len) }) else {
            return to_owned_c_string(json!({"ok": false, "error": "invalid response JSON"}).to_string());
        };
        to_owned_c_string(unsafe { &*turn }.inner.respond(&payload).to_string())
    })
}

pub struct NolaCoreRemoteHostStream {
    inner: crate::remote_host_client::CoreRemoteHostStream,
}

ffi_json_fn!(nola_core_remote_host_request_json, |req| {
    let Some(req) = req else {
        return json!({"ok": false, "status": 0, "error": "invalid request JSON"});
    };
    crate::remote_host_client::remote_host_request_json(&req)
});

#[no_mangle]
pub unsafe extern "C" fn nola_core_remote_host_stream_start(
    json_ptr: *const u8,
    json_len: usize,
    error_out: *mut *mut c_char,
) -> *mut NolaCoreRemoteHostStream {
    unsafe {
        ffi_start_handle(error_out, "nola_core_remote_host_stream_start panicked", || {
            let req = parse_json_slice(json_ptr, json_len)
                .ok_or_else(|| "invalid SSE stream JSON request".to_string())?;
            crate::remote_host_client::CoreRemoteHostStream::start(&req)
                .map(|inner| NolaCoreRemoteHostStream { inner })
        })
    }
}

ffi_stream_handle!(
    NolaCoreRemoteHostStream,
    inner,
    nola_core_remote_host_stream_poll,
    nola_core_remote_host_stream_cancel,
    nola_core_remote_host_stream_free
);

ffi_json_fn!(nola_core_lan_discover_json, |req| {
    crate::remote_host_client::lan_discover_json(&req.unwrap_or_else(|| json!({})))
});

ffi_json_fn!(nola_core_automation_plan_json, |req| {
    crate::remote_host_client::automation_plan_json(&req.unwrap_or_else(|| json!({})))
});

/// Safe UTF-8 token estimator exported across the C-ABI boundary.
///
/// # Safety
/// `text` must be either null or a valid NUL-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn nola_v2_estimate_tokens(text: *const c_char) -> usize {
    ffi_catch_usize(|| {
    if text.is_null() {
        return 0;
    }
    match unsafe { CStr::from_ptr(text) }.to_str() {
        Ok(s) => estimate_text_tokens(s),
        Err(_) => 0,
    }
    })
}
