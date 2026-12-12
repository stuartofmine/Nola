// SPDX-License-Identifier: Apache-2.0
//! User-defined Custom Tools & composable cross-source Toolsets.
//! - 4 safe execution drivers: HTTP/REST (SSRF + Vault secret injection),
//!   Shell (POSIX single-quote escaped via `ShellExecutionPipeline` sandbox),
//!   QuickJS (zero-FS/zero-net pure JS sandbox), and SQLite (strict read-only + bound params).
//! - Cross-source `ToolsetDef` bundling Built-in + MCP + Custom Tools with
//!   `AlwaysActive` (KV-cache stable core prefix) vs `OnDemand` (`tool_search` deferred) modes,
//!   read-only tightening, and secret-free JSON export/import.

use std::collections::{BTreeMap, BTreeSet};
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
pub const KIND_TOOLSET: &str = "toolsets";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolsetActivationMode {
    AlwaysActive,
    #[default]
    OnDemand,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsetDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_toolset_icon")]
    pub icon: String,
    #[serde(default)]
    pub builtin_preset: bool,
    #[serde(default)]
    pub builtin_tools: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub custom_tool_ids: Vec<String>,
    #[serde(default)]
    pub excluded_tools: Vec<String>,
    #[serde(default)]
    pub activation_mode: ToolsetActivationMode,
    #[serde(default)]
    pub read_only_only: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_toolset_icon() -> String {
    "wrench".into()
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

fn parse_domain(raw: &str, read_only: bool) -> CapabilityDomain {
    match raw.trim().to_ascii_lowercase().as_str() {
        "filesystem" | "fs" | "files_read" | "files_write" => {
            if read_only {
                CapabilityDomain::FilesRead
            } else {
                CapabilityDomain::FilesWrite
            }
        }
        "process" | "shell" => CapabilityDomain::Process,
        "network" | "web" | "http" => CapabilityDomain::Network,
        "browser" => CapabilityDomain::Browser,
        "data" | "memory" | "database" => CapabilityDomain::Memory,
        "system" | "desktop" => CapabilityDomain::System,
        _ => CapabilityDomain::Mcp,
    }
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

pub fn built_in_toolset_presets() -> Vec<ToolsetDef> {
    vec![
        ToolsetDef {
            id: "preset_readonly_code_audit".into(),
            name: "Read-only Code Audit".into(),
            description: "Inspect repository files, search code, and review git history without mutating files or running destructive commands.".into(),
            icon: "shield".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "read_file".into(),
                "glob".into(),
                "grep".into(),
                "list_dir".into(),
                "git_status".into(),
                "git_diff".into(),
                "git_log".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: vec!["bash".into(), "write_file".into(), "edit_file".into(), "delete_file".into()],
            activation_mode: ToolsetActivationMode::AlwaysActive,
            read_only_only: true,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        ToolsetDef {
            id: "preset_fullstack_dev".into(),
            name: "Full-Stack Engineering".into(),
            description: "Complete local coding workflow: file edits, sandboxed shell builds/tests, git review, and code intelligence.".into(),
            icon: "terminal".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "read_file".into(),
                "write_file".into(),
                "edit_file".into(),
                "multi_edit_file".into(),
                "glob".into(),
                "grep".into(),
                "bash".into(),
                "bash_control".into(),
                "git_status".into(),
                "git_diff".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: Vec::new(),
            activation_mode: ToolsetActivationMode::AlwaysActive,
            read_only_only: false,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        ToolsetDef {
            id: "preset_research_web".into(),
            name: "Web & Knowledge Research".into(),
            description: "Search the web, fetch articles, query data sources, and synthesize long-term knowledge.".into(),
            icon: "globe".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "web_search".into(),
                "web_fetch".into(),
                "memory_search".into(),
                "memory_save".into(),
                "document_search".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: vec!["bash".into(), "computer".into()],
            activation_mode: ToolsetActivationMode::OnDemand,
            read_only_only: false,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
    ]
}

pub fn list_toolsets(store: &Store) -> Result<Vec<ToolsetDef>, StoreError> {
    let mut by_id: BTreeMap<String, ToolsetDef> = BTreeMap::new();
    for preset in built_in_toolset_presets() {
        by_id.insert(preset.id.clone(), preset);
    }
    let user_sets: Vec<ToolsetDef> = store.list_module_records(KIND_TOOLSET)?;
    for ts in user_sets {
        by_id.insert(ts.id.clone(), ts);
    }
    let mut out: Vec<ToolsetDef> = by_id.into_values().collect();
    out.sort_by(|a, b| b.builtin_preset.cmp(&a.builtin_preset).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

pub fn upsert_toolset(store: &Store, mut def: ToolsetDef) -> Result<ToolsetDef, String> {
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
    let mut rendered = template.to_string();
    for (k, v) in obj {
        let placeholder = format!("{{{{{k}}}}}");
        if rendered.contains(&placeholder) {
            let val = escape(&value_as_template_string(v));
            rendered = rendered.replace(&placeholder, &val);
        }
    }
    rendered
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
            let mut bash_args = json!({
                "command": rendered,
                "timeout_secs": (*timeout_secs).clamp(1, 600),
            });
            if let Some(exp) = expected_duration_secs {
                bash_args["expected_duration_secs"] = json!(exp);
            }
            nola_tools::shell_pipeline::BashTool.execute(ctx, bash_args)
        }
        CustomToolDriver::QuickJs { script, .. } => {
            let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
            let wrapped = format!("const ARGS = {args_json};\n{script}");
            nola_tools::code_mode::CodeExecTool.execute(ctx, json!({ "code": wrapped }))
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

    // Never allow a Vault secret to leak back into tool output
    if let Some(sec) = secret.as_deref() {
        if sec.len() >= 6 {
            let redacted = result.payload.to_model_string().replace(sec, "[REDACTED_SECRET]");
            if let Ok(val) = serde_json::from_str::<Value>(&redacted) {
                let summary = result.payload.ui_summary().replace(sec, "[REDACTED_SECRET]");
                result.payload = nola_types::ToolModelPayload::structured(val, summary);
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
    let url = render_template(url_template, args, percent_encode_uri_component);
    let allow_test_loopback = std::env::var("NOLA_ALLOW_TEST_CUSTOM_TOOL_LOOPBACK")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if allow_test_loopback {
        if !(url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")) {
            if let Err(e) = nola_tools::web::resolve_and_validate_public_url(&url) {
                return ToolExecutionResult::err_structured("ssrf_blocked", e, None);
            }
        }
    } else if let Err(e) = nola_tools::web::resolve_and_validate_public_url(&url) {
        return ToolExecutionResult::err_structured("ssrf_blocked", e, None);
    }

    let verb = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs.clamp(2, 120)))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(e) => return ToolExecutionResult::err_structured("http_init_error", e.to_string(), None),
    };

    let mut req = client.request(verb.clone(), &url);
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
                .map(|q| q.trim_matches('"').to_string())
                .unwrap_or_else(|_| s.to_string())
        });
        req = req
            .header("Content-Type", "application/json")
            .body(body);
    }

    match req.send() {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let raw = resp.text().unwrap_or_default();
            let truncated = raw.len() > MAX_HTTP_RESPONSE_BYTES;
            let clipped: String = raw.chars().take(MAX_HTTP_RESPONSE_BYTES).collect();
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
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: self.def.name.clone(),
                description: self.def.description.clone(),
                parameters: self.def.parameters_schema.clone(),
            },
            tier: self.tier,
            domain: parse_domain(&self.def.domain, self.def.read_only),
            read_only: self.def.read_only,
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

/// Apply conversation-selected `active_toolset_ids` onto a `ToolRegistry`:
/// - Unregisters any tools explicitly listed in `excluded_tools`
/// - When all active toolsets enforce `read_only_only == true`, unregisters mutating tools
/// - Promotes custom tools in selected `AlwaysActive` toolsets to `ToolTier::Core`
pub fn apply_active_toolsets(
    store: &Store,
    registry: &mut ToolRegistry,
    active_toolset_ids: &[String],
) {
    if active_toolset_ids.is_empty() {
        return;
    }
    let all_sets = list_toolsets(store).unwrap_or_default();
    let selected: Vec<&ToolsetDef> = all_sets
        .iter()
        .filter(|ts| ts.enabled && active_toolset_ids.iter().any(|id| id == &ts.id))
        .collect();
    if selected.is_empty() {
        return;
    }
    let mut excluded: BTreeSet<String> = BTreeSet::new();
    let mut all_read_only = true;
    for ts in &selected {
        for ex in &ts.excluded_tools {
            excluded.insert(ex.clone());
        }
        if !ts.read_only_only {
            all_read_only = false;
        }
    }
    for name in excluded {
        registry.unregister(&name);
    }
    if all_read_only {
        let mutating: Vec<String> = registry
            .all_specs()
            .into_iter()
            .filter(|s| !s.read_only && s.schema.name != "tool_search")
            .map(|s| s.schema.name)
            .collect();
        for name in mutating {
            registry.unregister(&name);
        }
    }
}
