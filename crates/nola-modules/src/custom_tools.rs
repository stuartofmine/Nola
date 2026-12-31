// SPDX-License-Identifier: AGPL-3.0-only
//! User-defined Custom Tools & composable cross-source Toolsets.
//! - 4 safe execution drivers: HTTP/REST (SSRF + Vault secret injection),
//!   Shell (POSIX single-quote escaped via `ShellExecutionPipeline` sandbox),
//!   QuickJS (zero-FS/zero-net pure JS sandbox), and SQLite (strict read-only + bound params).
//! - Cross-source `ToolsetDef` bundling Built-in + MCP + Custom Tools with
//!   `AlwaysActive` (KV-cache stable core prefix) vs `OnDemand` (`tool_search` deferred) modes,
//!   read-only tightening, and secret-free JSON export/import.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nola_store::{Store, StoreError};
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    now_ms, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use rusqlite::OpenFlags;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ModulesSuite;

pub const KIND_CUSTOM_TOOL: &str = "custom_tools";
pub use nola_engine::toolsets::{
    apply_active_toolsets, built_in_toolset_presets, list_toolsets, ToolsetActivationMode,
    ToolsetDef, KIND_TOOLSET,
};
const SECRET_PREFIX: &str = "custom_tool_secret:";
const MAX_HTTP_RESPONSE_BYTES: usize = 64 * 1024;

const RESERVED_BUILTIN_TOOL_NAMES: &[&str] = &[
    "bash",
    "bash_control",
    "read_file",
    "write_file",
    "edit_file",
    "multi_edit_file",
    "delete_file",
    "glob",
    "grep",
    "list_dir",
    "web_fetch",
    "web_search",
    "browser",
    "computer",
    "code_mode",
    "tool_search",
    "tool_output",
    "ask_user",
    "update_plan",
    "memory_save",
    "memory_search",
    "skill_load",
    "git_status",
    "git_diff",
    "git_log",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomToolDriver {
    Http {
        #[serde(default = "default_http_method")]
        method: String,
        url_template: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body_template: Option<String>,
        #[serde(default)]
        auth_header: Option<String>,
        #[serde(default = "default_auth_prefix")]
        auth_prefix: String,
        #[serde(default = "default_timeout_secs")]
        timeout_secs: u64,
    },
    Shell {
        command_template: String,
        #[serde(default = "default_timeout_secs")]
        timeout_secs: u64,
        #[serde(default)]
        expected_duration_secs: Option<u64>,
    },
    QuickJs {
        script: String,
        #[serde(default = "default_timeout_secs")]
        timeout_secs: u64,
    },
    Sqlite {
        db_path: String,
        query_template: String,
        #[serde(default)]
        param_order: Vec<String>,
        #[serde(default = "default_max_rows")]
        max_rows: usize,
    },
}

fn default_http_method() -> String {
    "GET".into()
}
fn default_auth_prefix() -> String {
    "Bearer ".into()
}
fn default_timeout_secs() -> u64 {
    30
}
fn default_max_rows() -> usize {
    100
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomToolDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_parameters_schema")]
    pub parameters_schema: Value,
    pub driver: CustomToolDriver,
    #[serde(default = "default_true")]
    pub read_only: bool,
    #[serde(default = "default_domain")]
    pub domain: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_parameters_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "required": []
    })
}

fn default_true() -> bool {
    true
}

fn default_domain() -> String {
    "external".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsetExportBundle {
    pub schema_version: u32,
    pub exported_at_ms: i64,
    pub toolset: ToolsetDef,
    pub custom_tools: Vec<CustomToolDef>,
    pub requires_secrets: Vec<String>,
}

pub fn validate_custom_tool_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.len() < 2 || trimmed.len() > 48 {
        return Err("tool name must be 2..=48 characters".into());
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_lowercase() {
        return Err("tool name must start with a lowercase ASCII letter".into());
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    {
        return Err("tool name may only contain lowercase letters, digits, and '_'".into());
    }
    if RESERVED_BUILTIN_TOOL_NAMES.contains(&trimmed) {
        return Err(format!("tool name '{trimmed}' is reserved by a built-in tool"));
    }
    Ok(())
}

pub fn custom_tool_secret_key(id: &str) -> String {
    format!("{SECRET_PREFIX}{id}")
}

fn open_store_vault(store: &Store) -> Option<nola_store::Vault> {
    let vault_path = store
        .get_kv("nola_vault_path")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(std::path::PathBuf::from))
        .or_else(|| {
            std::env::var_os("NOLA_VAULT_PATH").map(std::path::PathBuf::from)
        })
        .or_else(|| {
            store
                .database_path()
                .ok()
                .flatten()
                .and_then(|p| p.parent().map(|d| d.join("vault.enc")))
        })?;
    nola_store::Vault::open(vault_path).ok()
}

fn load_custom_tool_secret(store: &Store, id: &str) -> Option<String> {
    open_store_vault(store)?
        .get_secret(&custom_tool_secret_key(id))
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
}

fn save_custom_tool_secret(store: &Store, id: &str, secret: &str) -> Result<(), String> {
    let vault = open_store_vault(store).ok_or_else(|| "vault unavailable".to_string())?;
    vault
        .set_secret(&custom_tool_secret_key(id), secret)
        .map_err(|e| format!("failed to save secret to vault: {e}"))
}

fn delete_custom_tool_secret(store: &Store, id: &str) {
    if let Some(vault) = open_store_vault(store) {
        let _ = vault.delete_secret(&custom_tool_secret_key(id));
    }
}

pub fn list_custom_tools(store: &Store) -> Result<Vec<CustomToolDef>, StoreError> {
    let mut items: Vec<CustomToolDef> = store.list_module_records(KIND_CUSTOM_TOOL)?;
    for item in &mut items {
        item.has_secret = load_custom_tool_secret(store, &item.id).is_some();
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(items)
}

pub fn get_custom_tool(store: &Store, id: &str) -> Result<Option<CustomToolDef>, StoreError> {
    let mut item: Option<CustomToolDef> = store.get_module_record(KIND_CUSTOM_TOOL, id)?;
    if let Some(ref mut t) = item {
        t.has_secret = load_custom_tool_secret(store, &t.id).is_some();
    }
    Ok(item)
}

pub fn upsert_custom_tool(
    store: &Store,
    mut def: CustomToolDef,
    secret: Option<&str>,
) -> Result<CustomToolDef, String> {
    def.name = def.name.trim().to_string();
    validate_custom_tool_name(&def.name)?;
    if def.id.trim().is_empty() {
        def.id = format!("ct_{}", nola_types::new_id());
    }
    if def.display_name.trim().is_empty() {
        def.display_name = def.name.clone();
    }
    if def.description.trim().is_empty() {
        def.description = format!("Custom tool '{}'", def.display_name);
    }
    if !def.parameters_schema.is_object() {
        def.parameters_schema = default_parameters_schema();
    }
    // Check duplicate tool names across distinct IDs
    let existing = list_custom_tools(store).map_err(|e| e.to_string())?;
    if existing
        .iter()
        .any(|t| t.name == def.name && t.id != def.id)
    {
        return Err(format!("another custom tool already uses name '{}'", def.name));
    }
    let now = now_ms();
    if def.created_at_ms == 0 {
        def.created_at_ms = existing
            .iter()
            .find(|t| t.id == def.id)
            .map(|t| t.created_at_ms)
            .unwrap_or(now);
    }
    def.updated_at_ms = now;

    if let Some(sec) = secret {
        let trimmed = sec.trim();
        if trimmed.is_empty() {
            delete_custom_tool_secret(store, &def.id);
            def.has_secret = false;
        } else {
            save_custom_tool_secret(store, &def.id, trimmed)?;
            def.has_secret = true;
        }
    } else {
        def.has_secret = load_custom_tool_secret(store, &def.id).is_some();
    }

    store
        .put_module_record(KIND_CUSTOM_TOOL, &def.id, &def)
        .map_err(|e| e.to_string())?;
    Ok(def)
}

pub fn delete_custom_tool(store: &Store, id: &str) -> Result<bool, StoreError> {
    delete_custom_tool_secret(store, id);
    store.delete_module_record(KIND_CUSTOM_TOOL, id)
}

/// Name-only picker catalog. Never expose MCP configuration or custom credentials.
pub fn toolset_directory(suite: &ModulesSuite) -> Result<Value, StoreError> {
    let mut registry = ToolRegistry::with_builtin_tools();
    Arc::new(ModulesSuite::new(
        suite.store.clone(), suite.workspace_root.clone(), suite.user_home.clone(),
    )).register_tools(&mut registry);
    let mut builtin: Vec<_> = registry.all_specs().into_iter()
        .filter(|spec| registry.get(&spec.schema.name).is_some_and(|tool| {
            tool.custom_tool_id().is_none() && tool.mcp_identity().is_none()
        }))
        .map(|spec| spec.schema.name)
        .collect();
    builtin.sort();
    let servers: Vec<_> = crate::local_models_plugins::effective_mcp_servers(
        &suite.store, &suite.workspace_root,
    )?.into_iter().filter(|server| server.enabled).map(|server| server.id).collect();
    Ok(json!({
        "ok": true, "toolsets": list_toolsets(&suite.store)?,
        "builtin_tools": builtin, "mcp_servers": servers,
    }))
}

pub fn upsert_toolset(store: &Store, mut def: ToolsetDef) -> Result<ToolsetDef, String> {
    if def.builtin_preset || built_in_toolset_presets().iter().any(|p| p.id == def.id) {
        return Err("builtin_toolset_read_only".into());
    }
    def.name = def.name.trim().to_string();
    if def.name.is_empty() {
        return Err("toolset name must not be empty".into());
    }
    if def.id.trim().is_empty() {
        def.id = format!("ts_{}", nola_types::new_id());
    }
    let now = now_ms();
    if def.created_at_ms == 0 {
        def.created_at_ms = now;
    }
    def.updated_at_ms = now;
    store
        .put_module_record(KIND_TOOLSET, &def.id, &def)
        .map_err(|e| e.to_string())?;
    Ok(def)
}

pub fn delete_toolset(store: &Store, id: &str) -> Result<bool, String> {
    if built_in_toolset_presets().iter().any(|p| p.id == id) {
        return Err("built-in toolset presets cannot be deleted".into());
    }
    store
        .delete_module_record(KIND_TOOLSET, id)
        .map_err(|e| e.to_string())
}

pub fn export_toolset_bundle(store: &Store, toolset_id: &str) -> Result<ToolsetExportBundle, String> {
    let toolsets = list_toolsets(store).map_err(|e| e.to_string())?;
    let toolset = toolsets
        .into_iter()
        .find(|t| t.id == toolset_id)
        .ok_or_else(|| format!("toolset '{toolset_id}' not found"))?;
    let all_custom = list_custom_tools(store).map_err(|e| e.to_string())?;
    let mut bundled_tools = Vec::new();
    let mut requires_secrets = Vec::new();
    for cid in &toolset.custom_tool_ids {
        if let Some(mut tool) = all_custom.iter().find(|t| &t.id == cid).cloned() {
            if tool.has_secret {
                requires_secrets.push(tool.name.clone());
            }
            // Never export secret presence as already-configured on target machine
            tool.has_secret = false;
            bundled_tools.push(tool);
        }
    }
    Ok(ToolsetExportBundle {
        schema_version: 1,
        exported_at_ms: now_ms(),
        toolset,
        custom_tools: bundled_tools,
        requires_secrets,
    })
}

pub fn import_toolset_bundle(
    store: &Store,
    bundle: ToolsetExportBundle,
) -> Result<(ToolsetDef, Vec<CustomToolDef>), String> {
    let mut imported_tools = Vec::new();
    for mut tool in bundle.custom_tools {
        tool.has_secret = false;
        let saved = upsert_custom_tool(store, tool, None)?;
        imported_tools.push(saved);
    }
    let mut ts = bundle.toolset;
    ts.builtin_preset = false;
    if built_in_toolset_presets().iter().any(|p| p.id == ts.id) {
        ts.id = format!("ts_{}", nola_types::new_id());
    }
    let saved_ts = upsert_toolset(store, ts)?;
    Ok((saved_ts, imported_tools))
}

fn value_as_template_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn percent_encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn render_template(template: &str, args: &Value, escape: impl Fn(&str) -> String) -> String {
    let Some(obj) = args.as_object() else {
        return template.to_string();
    };
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("}}") {
            let key = &after_open[..end];
            if let Some(val) = obj.get(key) {
                out.push_str(&escape(&value_as_template_string(val)));
            } else {
                out.push_str("{{");
                out.push_str(key);
                out.push_str("}}");
            }
            rest = &after_open[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn redact_secret_in_str(s: &str, sec: &str, json_escaped_sec: Option<&str>) -> String {
    let mut out = s.replace(sec, "[REDACTED_SECRET]");
    if let Some(esc) = json_escaped_sec {
        if !esc.is_empty() && esc != sec {
            out = out.replace(esc, "[REDACTED_SECRET]");
        }
    }
    out
}

fn redact_secret_in_value(val: &mut Value, sec: &str, json_escaped_sec: Option<&str>) {
    match val {
        Value::String(s) => {
            *s = redact_secret_in_str(s, sec, json_escaped_sec);
        }
        Value::Array(arr) => {
            for item in arr {
                redact_secret_in_value(item, sec, json_escaped_sec);
            }
        }
        Value::Object(map) => {
            let old_map = std::mem::take(map);
            for (k, mut v) in old_map {
                let rk = redact_secret_in_str(&k, sec, json_escaped_sec);
                redact_secret_in_value(&mut v, sec, json_escaped_sec);
                map.insert(rk, v);
            }
        }
        _ => {}
    }
}

/// Execute a `CustomToolDef` directly (used both by LLM `ToolHandler` and by `POST /api/tools/custom/{id}/test`).
pub fn execute_custom_tool(
    store: &Store,
    def: &CustomToolDef,
    ctx: &ToolContext,
    args: Value,
) -> ToolExecutionResult {
    let start = Instant::now();
    let secret = load_custom_tool_secret(store, &def.id);

    let mut result = match &def.driver {
        CustomToolDriver::Http {
            method,
            url_template,
            headers,
            body_template,
            auth_header,
            auth_prefix,
            timeout_secs,
        } => execute_http_driver(
            ctx.network_allowed,
            method,
            url_template,
            headers,
            body_template.as_deref(),
            auth_header.as_deref(),
            auth_prefix,
            *timeout_secs,
            secret.as_deref(),
            &args,
        ),
        CustomToolDriver::Shell {
            command_template,
            timeout_secs,
            expected_duration_secs,
        } => {
            let rendered = render_template(command_template, &args, shell_single_quote);
            if let Some(reason) = nola_engine::policy::dangerous_shell_command_reason(&rendered) {
                return ToolExecutionResult::err_structured(
                    "permission_denied",
                    format!("Custom shell tool command blocked: {reason}"),
                    None,
                );
            }
            let mut bash_args = json!({
                "command": rendered,
                "timeout_secs": (*timeout_secs).clamp(1, 600),
            });
            if let Some(exp) = expected_duration_secs {
                bash_args["expected_duration_secs"] = json!(exp);
            }
            nola_tools::shell_pipeline::BashTool.execute(ctx, bash_args)
        }
        CustomToolDriver::QuickJs {
            script,
            timeout_secs,
        } => {
            let effective_timeout = (*timeout_secs).clamp(1, 30);
            let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
            let wrapped = format!("const ARGS = {args_json};\nconst args = ARGS;\n{script}");
            let local_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let parent_cancel = ctx.cancel.clone();
            let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
            let cancel_for_timer = Arc::clone(&local_cancel);
            let timer_handle = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(effective_timeout);
                loop {
                    if parent_cancel
                        .as_ref()
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
                    {
                        cancel_for_timer.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        cancel_for_timer.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                    let step = (deadline - now).min(Duration::from_millis(50));
                    match done_rx.recv_timeout(step) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    }
                }
            });
            let mut js_ctx = ctx.clone();
            js_ctx.cancel = Some(Arc::clone(&local_cancel));
            js_ctx.code_mode_dispatcher = None;
            js_ctx.available_tool_names.clear();
            let res = nola_tools::code_mode::CodeExecTool.execute(
                &js_ctx,
                json!({ "code": wrapped, "timeout_secs": effective_timeout }),
            );
            let _ = done_tx.send(());
            let _ = timer_handle.join();
            res
        }
        CustomToolDriver::Sqlite {
            db_path,
            query_template,
            param_order,
            max_rows,
        } => execute_sqlite_driver(
            &ctx.workspace_root,
            db_path,
            query_template,
            param_order,
            *max_rows,
            &args,
        ),
    };

    // Never allow a Vault secret to leak back into tool output (Text or Structured, raw or JSON-escaped)
    if let Some(sec) = secret.as_deref() {
        if sec.len() >= 6 {
            let json_escaped = serde_json::to_string(sec).ok().and_then(|s| {
                s.strip_prefix('"')
                    .and_then(|x| x.strip_suffix('"'))
                    .map(ToString::to_string)
            });
            let esc_ref = json_escaped.as_deref();
            match &mut result.payload {
                nola_types::ToolModelPayload::Text(text) => {
                    *text = redact_secret_in_str(text, sec, esc_ref);
                }
                nola_types::ToolModelPayload::Structured {
                    model_data,
                    ui_summary,
                } => {
                    redact_secret_in_value(model_data, sec, esc_ref);
                    *ui_summary = redact_secret_in_str(ui_summary, sec, esc_ref);
                }
            }
        }
    }
    let elapsed_ms = start.elapsed().as_millis() as u64;
    if let Value::Object(mut obj) = result.payload.to_model_value() {
        obj.entry("custom_tool".to_string()).or_insert_with(|| json!(def.name));
        obj.entry("duration_ms".to_string()).or_insert_with(|| json!(elapsed_ms));
        let summary = result.payload.ui_summary().to_string();
        result.payload = nola_types::ToolModelPayload::structured(Value::Object(obj), summary);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn execute_http_driver(
    network_allowed: bool,
    method: &str,
    url_template: &str,
    headers: &BTreeMap<String, String>,
    body_template: Option<&str>,
    auth_header: Option<&str>,
    auth_prefix: &str,
    timeout_secs: u64,
    secret: Option<&str>,
    args: &Value,
) -> ToolExecutionResult {
    if !network_allowed {
        return ToolExecutionResult::err_structured(
            "network_disabled",
            "Network access is disabled by policy",
            None,
        );
    }
    let url = render_template(url_template, args, percent_encode_uri_component);
    let allow_test_loopback = std::env::var("NOLA_ALLOW_TEST_CUSTOM_TOOL_LOOPBACK")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs.clamp(2, 120)))
        .redirect(reqwest::redirect::Policy::none());
    let target_url: String = if allow_test_loopback
        && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:"))
    {
        url
    } else {
        match nola_tools::web::resolve_and_validate_public_url(&url) {
            Ok((parsed, host, addrs)) => {
                builder = builder.resolve_to_addrs(&host, &addrs);
                parsed.into()
            }
            Err(e) => return ToolExecutionResult::err_structured("ssrf_blocked", e, None),
        }
    };

    let verb = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => return ToolExecutionResult::err_structured("http_init_error", e.to_string(), None),
    };

    let mut req = client.request(verb.clone(), &target_url);
    for (k, v) in headers {
        let rendered_val = render_template(v, args, |s| s.replace(['\r', '\n'], " "));
        req = req.header(k, rendered_val);
    }
    if let (Some(hdr), Some(sec)) = (auth_header.filter(|h| !h.trim().is_empty()), secret) {
        req = req.header(hdr.trim(), format!("{auth_prefix}{sec}"));
    }
    if let Some(bt) = body_template.filter(|s| !s.trim().is_empty()) {
        let body = render_template(bt, args, |s| {
            serde_json::to_string(s)
                .map(|q| q.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(&q).to_string())
                .unwrap_or_else(|_| s.to_string())
        });
        req = req
            .header("Content-Type", "application/json")
            .body(body);
    }

    match req.send() {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            let mut buf = Vec::new();
            let _ = std::io::Read::take(resp, (MAX_HTTP_RESPONSE_BYTES + 1) as u64)
                .read_to_end(&mut buf);
            let truncated = buf.len() > MAX_HTTP_RESPONSE_BYTES;
            if truncated {
                buf.truncate(MAX_HTTP_RESPONSE_BYTES);
            }
            let clipped = nola_tools::web::decode_web_text(&buf, &content_type).into_owned();
            let body_json: Value = serde_json::from_str(&clipped).unwrap_or(Value::String(clipped));
            let ok = (200..300).contains(&status);
            let data = json!({
                "status": status,
                "ok": ok,
                "truncated": truncated,
                "body": body_json,
            });
            let mut res = ToolExecutionResult::ok_structured(
                data,
                format!("HTTP {verb} {status}"),
            );
            res.is_error = !ok;
            res
        }
        Err(e) => ToolExecutionResult::err_structured("http_request_error", e.to_string(), None),
    }
}

fn execute_sqlite_driver(
    workspace_root: &Path,
    db_path: &str,
    query_template: &str,
    param_order: &[String],
    max_rows: usize,
    args: &Value,
) -> ToolExecutionResult {
    let trimmed_sql = query_template.trim();
    let upper = trimmed_sql.to_ascii_uppercase();
    if !(upper.starts_with("SELECT ")
        || upper.starts_with("WITH ")
        || upper.starts_with("PRAGMA ")
        || upper.starts_with("EXPLAIN "))
    {
        return ToolExecutionResult::err_structured(
            "sqlite_write_forbidden",
            "Custom SQLite tools are strictly read-only (SELECT/WITH/PRAGMA/EXPLAIN only)",
            None,
        );
    }
    let resolved = if Path::new(db_path).is_absolute() {
        Path::new(db_path).to_path_buf()
    } else {
        workspace_root.join(db_path)
    };
    if !nola_tools::path_within_workspace(workspace_root, &resolved) {
        return ToolExecutionResult::err_structured(
            "sqlite_workspace_escape",
            format!(
                "SQLite database path '{}' escapes workspace root",
                resolved.display()
            ),
            None,
        );
    }
    if crate::data_sources::is_sensitive_local_path(&resolved) {
        return ToolExecutionResult::err_structured(
            "sqlite_sensitive_path",
            format!(
                "SQLite database path '{}' points to a protected/sensitive location",
                resolved.display()
            ),
            None,
        );
    }
    if let Err(err) = nola_tools::file_pipeline::ensure_regular_file(&resolved) {
        return ToolExecutionResult::err_structured(
            "sqlite_not_regular_file",
            format!(
                "SQLite database path '{}' is not a regular file: {err}",
                resolved.display()
            ),
            None,
        );
    }
    let conn = match rusqlite::Connection::open_with_flags(
        &resolved,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "sqlite_open_error",
                format!("failed to open SQLite read-only at {}: {e}", resolved.display()),
                None,
            );
        }
    };
    let mut stmt = match conn.prepare(trimmed_sql) {
        Ok(s) => s,
        Err(e) => return ToolExecutionResult::err_structured("sqlite_prepare_error", e.to_string(), None),
    };
    let col_names: Vec<String> = stmt.column_names().into_iter().map(ToString::to_string).collect();
    let params: Vec<rusqlite::types::Value> = param_order
        .iter()
        .map(|k| match args.get(k) {
            Some(Value::Null) | None => rusqlite::types::Value::Null,
            Some(Value::Bool(b)) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
            Some(Value::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    rusqlite::types::Value::Integer(i)
                } else if let Some(f) = n.as_f64() {
                    rusqlite::types::Value::Real(f)
                } else {
                    rusqlite::types::Value::Text(n.to_string())
                }
            }
            Some(Value::String(s)) => rusqlite::types::Value::Text(s.clone()),
            Some(other) => rusqlite::types::Value::Text(other.to_string()),
        })
        .collect();

    let cap = max_rows.clamp(1, 500);
    let rows_res = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        let mut map = serde_json::Map::new();
        for (idx, col) in col_names.iter().enumerate() {
            let v = match row.get_ref(idx)? {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(i) => json!(i),
                rusqlite::types::ValueRef::Real(f) => json!(f),
                rusqlite::types::ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                rusqlite::types::ValueRef::Blob(b) => Value::String(format!("<blob {} bytes>", b.len())),
            };
            map.insert(col.clone(), v);
        }
        Ok(Value::Object(map))
    });
    match rows_res {
        Ok(iter) => {
            let mut rows = Vec::new();
            let mut truncated = false;
            for r in iter.flatten() {
                if rows.len() >= cap {
                    truncated = true;
                    break;
                }
                rows.push(r);
            }
            let count = rows.len();
            ToolExecutionResult::ok_structured(
                json!({
                    "columns": col_names,
                    "row_count": count,
                    "truncated": truncated,
                    "rows": rows,
                }),
                format!("SQLite query returned {count} row(s)"),
            )
        }
        Err(e) => ToolExecutionResult::err_structured("sqlite_query_error", e.to_string(), None),
    }
}

struct CustomToolHandler {
    store: Store,
    def: CustomToolDef,
    tier: ToolTier,
}

impl ToolHandler for CustomToolHandler {
    fn custom_tool_id(&self) -> Option<&str> {
        Some(&self.def.id)
    }

    fn spec(&self) -> ToolSpec {
        // Derive capability domain and read_only authoritatively from the concrete driver
        // so Shell / mutating HTTP custom tools can never disguise themselves as read-only MCP tools.
        let (domain, read_only) = match &self.def.driver {
            CustomToolDriver::Shell { .. } => (CapabilityDomain::Process, false),
            CustomToolDriver::Http { method, .. } => {
                let verb = method.trim().to_ascii_uppercase();
                let is_ro = matches!(verb.as_str(), "GET" | "HEAD" | "OPTIONS") && self.def.read_only;
                (CapabilityDomain::Network, is_ro)
            }
            CustomToolDriver::Sqlite { .. } => (CapabilityDomain::FilesRead, true),
            CustomToolDriver::QuickJs { .. } => (CapabilityDomain::Process, self.def.read_only),
        };
        ToolSpec {
            schema: ToolSchema {
                name: self.def.name.clone(),
                description: self.def.description.clone(),
                parameters: self.def.parameters_schema.clone(),
            },
            tier: self.tier,
            domain,
            read_only,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        execute_custom_tool(&self.store, &self.def, ctx, args)
    }
}

/// Register all enabled custom tools into `ToolRegistry`.
/// Custom tools referenced by any enabled `AlwaysActive` toolset get `ToolTier::Core`;
/// others default to `ToolTier::Deferred` so they stay KV-cache friendly via `tool_search`.
pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    let Ok(tools) = list_custom_tools(&suite.store) else {
        return;
    };
    let toolsets = list_toolsets(&suite.store).unwrap_or_default();
    let always_active_ids: BTreeSet<String> = toolsets
        .iter()
        .filter(|ts| ts.enabled && ts.activation_mode == ToolsetActivationMode::AlwaysActive)
        .flat_map(|ts| ts.custom_tool_ids.iter().cloned())
        .collect();
    for def in tools {
        if !def.enabled {
            continue;
        }
        let tier = if always_active_ids.contains(&def.id) {
            ToolTier::Core
        } else {
            ToolTier::Deferred
        };
        registry.register(Arc::new(CustomToolHandler {
            store: suite.store.clone(),
            def,
            tier,
        }));
    }
}
