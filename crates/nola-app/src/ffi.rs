// SPDX-License-Identifier: AGPL-3.0-only
//! Clean C-ABI bridge for Apple (`NolaCore.framework` / Swift) and Android (JNI) consumers.
//! Canonical header: `crates/nola-app/include/nola_core.h`.

use crate::json_args::{JsonValueExt, KvExt};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};


use chrono::{DateTime, Utc};

use nola_llm::PrivacyRedactor;
use nola_mcp::{McpError, McpManager};
use nola_modules::{effective_mcp_servers, ModulesSuite};
use nola_store::{Store, PROTOCOL_VERSION};

use nola_types::{
    sha256_hex, estimate_text_tokens, new_id, now_ms,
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

fn ffi_ok(result: Value) -> *mut c_char { to_owned_c_string(json!({"ok": true, "result": result}).to_string()) }
fn ffi_err(code: &str, message: impl Into<String>) -> *mut c_char {
    to_owned_c_json(json!({"ok": false, "error": {"code": code, "message": message.into()}}))
}

unsafe fn parse_utf8_slice<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 { "" } else { std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).unwrap_or("") }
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
fn to_owned_c_string(s: String) -> *mut c_char {
    let sanitized = if s.as_bytes().contains(&0) { s.replace('\0', "") } else { s };
    CString::new(sanitized).unwrap_or_else(|_| CString::new("").unwrap()).into_raw()
}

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
    nola_core_prompt_composer_abi_version, nola_core_llm_stream_abi_version,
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
        if let Some(directory) = db_path.parent() { crate::model_catalog::bind_embedded_cache(directory); }
        let vault_path = crate::config::default_vault_path(&db_path);
        crate::config::bind_store_vault_path(&store, &vault_path)
            .map_err(|e| format!("failed to bind store vault path: {e}"))?;
        if let Err(e) = crate::conversation_model::settle(&store) { eprintln!("[Nola] chats were not converted yet: {e}"); }
        if let Err((code, e)) = crate::model_control::profiles::move_parameters_to_catalog(&store).and_then(|()| crate::model_control::profiles::share_declarations(&store)) { eprintln!("[Nola] model settings were not moved yet: {code}: {e}"); }
        crate::orchestrator::recover_interrupted_runs(&store);
        if let Err(e) = crate::daemon::recover_embedded_turns(&store) { eprintln!("Embedded turn recovery deferred: {e}"); }
        crate::continuity::finish_interrupted_turns(&store);
        let ws = db_path.parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let runtime_home = db_path.parent().map(|p| p.join("Runtime/Home")).filter(|p| p.is_dir())
            .or_else(|| std::env::var_os("NOLA_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()));
        let suite = ModulesSuite::new(store.clone(), ws, runtime_home);
        crate::execution_backends::ensure_external_expert_runner_registered();
        let mcp = crate::mcp_control::manager(&store);
        // A phone looks at a server when somebody uses or checks it. It does not stay awake for it.
        if !cfg!(any(target_os = "android", target_os = "ios")) { crate::mcp_control::follow_store(&store, &suite); }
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
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        LAST_OPEN_ERROR
            .try_with(|slot| slot.borrow().as_ref().map_or(std::ptr::null(), |c| c.as_ptr()))
            .unwrap_or(std::ptr::null())
    }))
    .unwrap_or(std::ptr::null())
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

        let execution_servers = || crate::mcp_control::servers_to_run(store, &app_ref.inner.suite.workspace_root)
            .into_iter().filter(|s| limits.allows_mcp(&s.id));

        match op {
            "list" | "list_servers" => ffi_ok(json!({"servers": load_servers()})),
            "list_tools" => {
                let target_id = req.str_non_empty(&["server_id", "id"]);
                let candidates: Vec<_> = match target_id {
                    Some(sid) => execution_servers().filter(|s| s.id == sid).collect(),
                    None => execution_servers().collect(),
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
                    .filter(|s| allowed_server_ids.as_ref().is_none_or(|ids| ids.contains(&s.id)))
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
            crate::core_llm_bridge::CoreLlmStream::start(&req, &application.inner.store).map(NolaCoreLlmStream)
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
                inner: crate::core_agent_turn::CoreAgentTurnPump::start(
                    inner_app.store.clone(), Arc::new(inner_app.suite.clone()), inner_app.suite.workspace_root.clone(), &req,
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
