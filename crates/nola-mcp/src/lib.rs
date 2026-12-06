// SPDX-License-Identifier: Apache-2.0
//! Unified MCP client manager supporting Stdio, Streamable HTTP, and SSE transports,
//! resources, prompts, pagination, list_changed invalidation, progress/cancellation,
//! plus OAuth 2.1 PKCE/DCR token lifecycle wired to `nola-store::Vault`.

mod common;
pub mod oauth;
pub mod transport;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use common::{non_empty_str, KeyedLocks};

use nola_store::Vault;
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{
    sha256_hex, CapabilityDomain, McpServerConfig, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde_json::{json, Value};
use thiserror::Error;

pub use oauth::{
    discover_oauth_metadata, exchange_authorization_code, register_dynamic_client,
    run_interactive_oauth_flow, run_interactive_oauth_flow_with_options,
    validate_browser_launch_url, DynamicClientRegistration, McpOAuthManager, OAuthMetadata,
    OAuthTokenSet, PkceChallenge, DEFAULT_OAUTH_CALLBACK_TIMEOUT,
};
pub use transport::{
    McpConnection, McpPrompt, McpPromptArgument, McpPromptMessage, McpResource,
    McpResourceContent, McpResourceTemplate, ProgressCallback,
};

#[derive(Debug, Error)]
pub enum McpError {
    #[error("mcp transport error: {0}")]
    Transport(String),
    #[error("mcp json-rpc error ({code}): {message}")]
    Rpc { code: i64, message: String },
    #[error("mcp oauth error: {0}")]
    OAuth(String),
    #[error("mcp request cancelled: {0}")]
    Cancelled(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Canonical digest identifying an MCP server connection.
/// Always includes `transport` so switching HTTP vs SSE invalidates cached handles!
pub fn connection_digest(cfg: &McpServerConfig) -> String {
    let serialized = serde_json::to_vec(&json!({
        "id": cfg.id,
        "transport": cfg.transport,
        "command": cfg.command,
        "args": cfg.args,
        "env": cfg.env,
        "url": cfg.url,
        "headers": cfg.headers,
        "oauth_client_id": cfg.oauth_client_id,
        "oauth_scopes": cfg.oauth_scopes,
    }))
    .unwrap_or_default();
    sha256_hex(&serialized)
}

/// Discovered MCP tool metadata.
#[derive(Debug, Clone)]
pub struct McpToolInfo {
    pub server_id: String,
    pub original_name: String,
    pub qualified_name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Manages active pooled MCP connections and OAuth token refreshes.
pub struct McpManager {
    connections: Mutex<BTreeMap<String, (String, Arc<McpConnection>)>>,
    connect_locks: KeyedLocks,
    disconnected: Mutex<BTreeSet<String>>,
    oauth: Option<Arc<McpOAuthManager>>,
}

impl McpManager {
    pub fn new(vault: Option<Arc<Vault>>) -> Self {
        Self {
            connections: Mutex::new(BTreeMap::new()),
            connect_locks: KeyedLocks::new(),
            disconnected: Mutex::new(BTreeSet::new()),
            oauth: vault.map(|v| Arc::new(McpOAuthManager::new(v))),
        }
    }

    pub fn oauth(&self) -> Option<Arc<McpOAuthManager>> {
        self.oauth.clone()
    }

    pub fn evict(&self, server_id: &str) {
        self.connections.lock().unwrap().remove(server_id);
    }

    fn evict_if_transport_err(&self, server_id: &str, err: &McpError) {
        if matches!(err, McpError::Transport(_) | McpError::Io(_)) {
            self.evict(server_id);
        }
    }

    /// Explicitly disconnect an MCP server and mark it disconnected so tool calls
    /// do NOT silently auto-reconnect until `connect()` is called explicitly.
    pub fn disconnect(&self, server_id: &str) {
        let srv_lock = self.connect_locks.lock_for(server_id);
        let _guard = srv_lock.lock().unwrap();
        self.disconnected
            .lock()
            .unwrap()
            .insert(server_id.to_string());
        self.connections.lock().unwrap().remove(server_id);
    }

    /// Returns true if `server_id` currently has a healthy active connection and
    /// has not been explicitly disconnected.
    pub fn is_connected(&self, server_id: &str) -> bool {
        if self.is_explicitly_disconnected(server_id) {
            return false;
        }
        self.connections
            .lock()
            .unwrap()
            .get(server_id)
            .map(|(_, c)| c.is_healthy())
            .unwrap_or(false)
    }

    fn is_explicitly_disconnected(&self, server_id: &str) -> bool {
        self.disconnected.lock().unwrap().contains(server_id)
    }

    fn check_not_disconnected(&self, server_id: &str, what: &str) -> Result<(), ToolExecutionResult> {
        if self.is_explicitly_disconnected(server_id) {
            return Err(ToolExecutionResult::err_structured(
                "mcp_disconnected",
                format!(
                    "MCP server '{server_id}' was explicitly disconnected; reconnect before {what}"
                ),
                None,
            ));
        }
        Ok(())
    }

    /// Look up an already-active healthy connection by `server_id`.
    pub fn get_connection(&self, server_id: &str) -> Result<Arc<McpConnection>, McpError> {
        if self.is_explicitly_disconnected(server_id) {
            return Err(McpError::Transport(format!(
                "MCP server '{server_id}' was explicitly disconnected"
            )));
        }
        let guard = self.connections.lock().unwrap();
        match guard.get(server_id) {
            Some((_, conn)) if conn.is_healthy() => Ok(Arc::clone(conn)),
            _ => Err(McpError::Transport(format!(
                "MCP server '{server_id}' is not connected"
            ))),
        }
    }

    /// Connect (or reuse healthy pooled connection matching `connection_digest`) to an MCP server.
    pub fn connect(&self, cfg: &McpServerConfig) -> Result<Arc<McpConnection>, McpError> {
        let srv_lock = self.connect_locks.lock_for(&cfg.id);
        let _guard = srv_lock.lock().unwrap();

        let digest = connection_digest(cfg);
        {
            let guard = self.connections.lock().unwrap();
            if let Some((existing_digest, conn)) = guard.get(&cfg.id) {
                if existing_digest == &digest && conn.is_healthy() {
                    self.disconnected.lock().unwrap().remove(&cfg.id);
                    return Ok(Arc::clone(conn));
                }
            }
        }

        let conn = Arc::new(McpConnection::open(cfg, self.oauth.clone())?);
        conn.initialize()?;
        self.connections
            .lock()
            .unwrap()
            .insert(cfg.id.clone(), (digest, Arc::clone(&conn)));
        self.disconnected.lock().unwrap().remove(&cfg.id);
        Ok(conn)
    }

    /// Invoke a tool on an active pooled connection by `server_id`.
    pub fn call_tool(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
    ) -> Result<Value, McpError> {
        self.call_tool_with_options(server_id, tool_name, args, None, None)
    }

    /// Invoke a tool on an active pooled connection with optional cancellation and progress callback.
    pub fn call_tool_with_options(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        cancel: Option<Arc<AtomicBool>>,
        on_progress: Option<ProgressCallback>,
    ) -> Result<Value, McpError> {
        let conn = self.get_connection(server_id)?;
        let res = conn.call_tool_with_options(tool_name, args, cancel, on_progress);
        if let Err(ref err) = res {
            self.evict_if_transport_err(server_id, err);
        }
        res
    }

    /// List all resources exposed by an MCP server across `nextCursor` pages.
    pub fn list_resources(&self, cfg: &McpServerConfig) -> Result<Vec<McpResource>, McpError> {
        self.connect(cfg)?.list_resources()
    }

    /// List all resource templates exposed by an MCP server across `nextCursor` pages.
    pub fn list_resource_templates(
        &self,
        cfg: &McpServerConfig,
    ) -> Result<Vec<McpResourceTemplate>, McpError> {
        self.connect(cfg)?.list_resource_templates()
    }

    /// Read a specific resource URI from an MCP server.
    pub fn read_resource(
        &self,
        cfg: &McpServerConfig,
        uri: &str,
    ) -> Result<Vec<McpResourceContent>, McpError> {
        self.connect(cfg)?.read_resource(uri)
    }

    /// List all prompt templates exposed by an MCP server across `nextCursor` pages.
    pub fn list_prompts(&self, cfg: &McpServerConfig) -> Result<Vec<McpPrompt>, McpError> {
        self.connect(cfg)?.list_prompts()
    }

    /// Render a prompt template from an MCP server.
    pub fn get_prompt(
        &self,
        cfg: &McpServerConfig,
        name: &str,
        arguments: Option<BTreeMap<String, String>>,
    ) -> Result<Vec<McpPromptMessage>, McpError> {
        self.connect(cfg)?.get_prompt(name, arguments)
    }

    /// Create a deferred `ToolHandler` exposing MCP resources (`list` / `templates` / `read`).
    pub fn resource_tool(self: &Arc<Self>, cfg: &McpServerConfig) -> Arc<dyn ToolHandler> {
        Arc::new(McpResourceTool::new(Arc::clone(self), cfg.clone()))
    }

    /// Create a deferred `ToolHandler` exposing MCP prompts (`list` / `get`).
    pub fn prompt_tool(self: &Arc<Self>, cfg: &McpServerConfig) -> Arc<dyn ToolHandler> {
        Arc::new(McpPromptTool::new(Arc::clone(self), cfg.clone()))
    }

    /// List tools exposed by an MCP server and return `ToolHandler` adapters for `ToolRegistry`.
    /// Also registers deferred `McpResourceTool` / `McpPromptTool` adapters when the server
    /// advertises `resources` or `prompts` capabilities during `initialize`.
    pub fn discover_tools(
        self: &Arc<Self>,
        cfg: &McpServerConfig,
    ) -> Result<Vec<Arc<dyn ToolHandler>>, McpError> {
        let conn = self.connect(cfg)?;
        let raw_tools = conn.list_tools()?;
        let mut out: Vec<Arc<dyn ToolHandler>> = Vec::new();
        for tool in raw_tools {
            let orig = tool
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if orig.is_empty() {
                continue;
            }
            let info = McpToolInfo {
                server_id: cfg.id.clone(),
                qualified_name: format!("mcp_{}_{}", sanitize_ident(&cfg.id), sanitize_ident(&orig)),
                original_name: orig,
                description: tool
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("MCP remote tool")
                    .to_string(),
                input_schema: tool
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            };
            out.push(Arc::new(McpToolAdapter {
                manager: Arc::clone(self),
                config: cfg.clone(),
                info,
            }));
        }
        if conn.supports_resources() {
            out.push(self.resource_tool(cfg));
        }
        if conn.supports_prompts() {
            out.push(self.prompt_tool(cfg));
        }
        let mut registry = nola_tools::ToolRegistry::default();
        for handler in out {
            registry.register(handler);
        }
        Ok(registry.all_specs().into_iter()
            .filter_map(|spec| registry.get(&spec.schema.name)).collect())
    }
}

fn sanitize_ident(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn deferred_mcp_spec(name: String, description: String, parameters: Value, read_only: bool) -> ToolSpec {
    ToolSpec {
        schema: ToolSchema {
            name,
            description,
            parameters,
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::Mcp,
        read_only,
    }
}

fn required_str_arg(args: &Value, key: &str, action: &str) -> Result<String, ToolExecutionResult> {
    non_empty_str(args, key).ok_or_else(|| {
        ToolExecutionResult::err_structured(
            "invalid_arguments",
            format!("action '{action}' requires non-empty '{key}'"),
            None,
        )
    })
}

fn mcp_tool_result(
    res: Result<(Value, String), McpError>,
    err_code: &str,
) -> ToolExecutionResult {
    match res {
        Ok((data, summary)) => ToolExecutionResult::ok_structured(data, summary),
        Err(e) => ToolExecutionResult::err_structured(err_code, e.to_string(), None),
    }
}

/// Deferred tool allowing agents to discover and read MCP resources and resource templates.
pub struct McpResourceTool {
    manager: Arc<McpManager>,
    config: McpServerConfig,
}

impl McpResourceTool {
    pub fn new(manager: Arc<McpManager>, config: McpServerConfig) -> Self {
        Self { manager, config }
    }
}

impl ToolHandler for McpResourceTool {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some((&self.config.id, "resources", ""))
    }

    fn spec(&self) -> ToolSpec {
        deferred_mcp_spec(
            format!("mcp_{}_resources", sanitize_ident(&self.config.id)),
            format!(
                "[MCP:{}] List resources, list resource templates, or read a resource URI",
                self.config.name
            ),
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "templates", "read"],
                        "description": "Operation to perform on MCP resources"
                    },
                    "uri": {
                        "type": "string",
                        "description": "Resource URI to read (required when action is 'read')"
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            true,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if let Err(err) = self
            .manager
            .check_not_disconnected(&self.config.id, "accessing resources")
        {
            return err;
        }
        let action = args.get("action").and_then(Value::as_str).unwrap_or("");
        let res = match action {
            "list" => self.manager.list_resources(&self.config).map(|r| {
                (json!({ "resources": r }), format!("Listed {} MCP resources", r.len()))
            }),
            "templates" => self.manager.list_resource_templates(&self.config).map(|t| {
                (json!({ "resourceTemplates": t }), format!("Listed {} MCP resource templates", t.len()))
            }),
            "read" => {
                let uri = match required_str_arg(&args, "uri", "read") {
                    Ok(u) => u,
                    Err(err) => return err,
                };
                self.manager.read_resource(&self.config, &uri).map(|c| {
                    (json!({ "uri": uri, "contents": c }), format!("Read MCP resource {uri}"))
                })
            }
            _ => {
                return ToolExecutionResult::err_structured(
                    "invalid_arguments",
                    "action must be one of 'list', 'templates', or 'read'",
                    None,
                );
            }
        };
        mcp_tool_result(res, "mcp_resource_error")
    }
}

/// Deferred tool allowing agents to list and render MCP prompt templates.
pub struct McpPromptTool {
    manager: Arc<McpManager>,
    config: McpServerConfig,
}

impl McpPromptTool {
    pub fn new(manager: Arc<McpManager>, config: McpServerConfig) -> Self {
        Self { manager, config }
    }
}

impl ToolHandler for McpPromptTool {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some((&self.config.id, "prompts", ""))
    }

    fn spec(&self) -> ToolSpec {
        deferred_mcp_spec(
            format!("mcp_{}_prompts", sanitize_ident(&self.config.id)),
            format!(
                "[MCP:{}] List available prompt templates or render a prompt by name",
                self.config.name
            ),
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "get"],
                        "description": "Operation to perform on MCP prompts"
                    },
                    "name": {
                        "type": "string",
                        "description": "Prompt template name (required when action is 'get')"
                    },
                    "arguments": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Optional prompt template arguments"
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            true,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if let Err(err) = self
            .manager
            .check_not_disconnected(&self.config.id, "accessing prompts")
        {
            return err;
        }
        let action = args.get("action").and_then(Value::as_str).unwrap_or("");
        let res = match action {
            "list" => self.manager.list_prompts(&self.config).map(|p| {
                (json!({ "prompts": p }), format!("Listed {} MCP prompts", p.len()))
            }),
            "get" => {
                let name = match required_str_arg(&args, "name", "get") {
                    Ok(n) => n,
                    Err(err) => return err,
                };
                let prompt_args = args.get("arguments").and_then(Value::as_object).map(|obj| {
                    obj.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect::<BTreeMap<String, String>>()
                });
                self.manager.get_prompt(&self.config, &name, prompt_args).map(|m| {
                    (json!({ "name": name, "messages": m }), format!("Rendered MCP prompt {name}"))
                })
            }
            _ => {
                return ToolExecutionResult::err_structured(
                    "invalid_arguments",
                    "action must be 'list' or 'get'",
                    None,
                );
            }
        };
        mcp_tool_result(res, "mcp_prompt_error")
    }
}

/// Bridges an MCP tool into `nola-tools::ToolRegistry` as a `ToolTier::Deferred` tool.
struct McpToolAdapter {
    manager: Arc<McpManager>,
    config: McpServerConfig,
    info: McpToolInfo,
}

impl ToolHandler for McpToolAdapter {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some((&self.config.id, "tool", &self.info.original_name))
    }

    fn spec(&self) -> ToolSpec {
        deferred_mcp_spec(
            self.info.qualified_name.clone(),
            format!("[MCP:{}] {}", self.config.name, self.info.description),
            self.info.input_schema.clone(),
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if let Err(err) = self
            .manager
            .check_not_disconnected(&self.config.id, "invoking tools")
        {
            return err;
        }
        let conn = match self.manager.connect(&self.config) {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured("mcp_connect_error", e.to_string(), None)
            }
        };
        match conn.call_tool_with_options(&self.info.original_name, args, ctx.cancel.clone(), None) {
            Ok(result) => {
                let is_error = result
                    .get("isError")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_error {
                    let reason = result["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|block| block["type"] == "text")
                        .filter_map(|block| block["text"].as_str())
                        .map(str::trim)
                        .find(|text| !text.is_empty());
                    let message = match reason {
                        Some(reason) => reason
                            .chars()
                            .take(300)
                            .map(|ch| if ch.is_control() { ' ' } else { ch })
                            .collect(),
                        None => format!("MCP tool '{}' returned error", self.info.original_name),
                    };
                    ToolExecutionResult::err_structured("mcp_tool_error", message, Some(result))
                } else {
                    ToolExecutionResult::ok_structured(
                        result,
                        format!("Executed MCP tool {}", self.info.qualified_name),
                    )
                }
            }
            Err(e) => {
                self.manager.evict_if_transport_err(&self.config.id, &e);
                ToolExecutionResult::err_structured("mcp_call_error", e.to_string(), None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_support::{
        rpc_ok, spawn_mock_http_server, test_http_config, test_sh_config, test_stdio_config,
        write_empty_http, write_json_http,
    };
    use nola_types::McpTransport;
    use std::thread;

    fn ping_adapter(manager: Arc<McpManager>, config: McpServerConfig) -> McpToolAdapter {
        let server_id = config.id.clone();
        McpToolAdapter {
            manager,
            config,
            info: McpToolInfo {
                qualified_name: format!("mcp_{}_ping", sanitize_ident(&server_id)),
                server_id,
                original_name: "ping".into(),
                description: "Ping".into(),
                input_schema: json!({"type": "object"}),
            },
        }
    }

    #[test]
    fn connection_digest_distinguishes_http_and_sse_transports() {
        let mut cfg = test_http_config("docs", "Docs", "https://mcp.example.com/v1".into());
        let d_http = connection_digest(&cfg);
        cfg.transport = McpTransport::ServerSentEvents;
        let d_sse = connection_digest(&cfg);
        assert_ne!(
            d_http, d_sse,
            "transport change must invalidate pooled connection digest"
        );
    }

    #[test]
    fn explicit_disconnect_prevents_silent_auto_reconnect_in_tool_adapter() {
        let mgr = Arc::new(McpManager::new(None));
        let cfg = test_stdio_config("srv1", "Srv1", "/nonexistent/mcp-bin", vec![]);
        assert!(!mgr.is_connected("srv1"));
        mgr.disconnect("srv1");
        assert!(!mgr.is_connected("srv1"));

        let adapter = ping_adapter(Arc::clone(&mgr), cfg);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path());
        let res = adapter.execute(&ctx, json!({}));
        assert!(res.is_error);
        assert!(res.payload.to_model_string().contains("mcp_disconnected"));
    }

    #[test]
    fn discover_tools_exposes_deferred_resource_and_prompt_tools_and_manager_call_with_options() {
        let (base, server) = spawn_mock_http_server(9, |stream, raw_req, _base| {
            let req = raw_req.json_body();
            let id = req.get("id").cloned();
            let reply = match req["method"].as_str().unwrap_or("") {
                "initialize" => Some(rpc_ok(
                    id,
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": { "tools": {}, "resources": {}, "prompts": {} }
                    }),
                )),
                "notifications/initialized" => None,
                "tools/list" => Some(rpc_ok(
                    id,
                    json!({ "tools": [{"name": "echo", "inputSchema": {"type": "object"}}] }),
                )),
                "resources/list" => Some(rpc_ok(
                    id,
                    json!({ "resources": [{"uri": "doc://guide", "name": "Guide"}] }),
                )),
                "resources/read" => Some(rpc_ok(
                    id,
                    json!({ "contents": [{"uri": "doc://guide", "text": "Guide Body"}] }),
                )),
                "prompts/list" => Some(rpc_ok(
                    id,
                    json!({ "prompts": [{"name": "greet", "arguments": []}] }),
                )),
                "prompts/get" => Some(rpc_ok(
                    id,
                    json!({ "messages": [{"role": "user", "content": {"type": "text", "text": "Hello!"}}] }),
                )),
                "tools/call" if req["params"]["arguments"]["fail"] == true => Some(rpc_ok(
                    id,
                    json!({ "isError": true, "content": [{"type":"text", "text":"Check the previous receipt."}] }),
                )),
                "tools/call" => Some(rpc_ok(
                    id,
                    json!({ "content": [{"type": "text", "text": "echoed"}] }),
                )),
                other => panic!("unexpected rpc {other}"),
            };
            match reply {
                Some(body) => write_json_http(stream, "200 OK", &body),
                None => write_empty_http(stream, "200 OK"),
            }
        });

        let mgr = Arc::new(McpManager::new(None));
        let cfg = test_http_config("docs", "Docs", format!("{base}/mcp"));

        let tools = mgr.discover_tools(&cfg).unwrap();
        let names: Vec<String> = tools.iter().map(|t| t.spec().schema.name).collect();
        assert_eq!(
            names,
            vec!["mcp_docs_echo", "mcp_docs_resources", "mcp_docs_prompts"]
        );

        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path());

        let res_tool = tools
            .iter()
            .find(|t| t.spec().schema.name == "mcp_docs_resources")
            .unwrap();
        let listed = res_tool.execute(&ctx, json!({"action": "list"}));
        assert!(!listed.is_error);
        assert!(listed.payload.to_model_string().contains("doc://guide"));
        let read = res_tool.execute(&ctx, json!({"action": "read", "uri": "doc://guide"}));
        assert!(!read.is_error);
        assert!(read.payload.to_model_string().contains("Guide Body"));

        let prompt_tool = tools
            .iter()
            .find(|t| t.spec().schema.name == "mcp_docs_prompts")
            .unwrap();
        let pl = prompt_tool.execute(&ctx, json!({"action": "list"}));
        assert!(!pl.is_error);
        assert!(pl.payload.to_model_string().contains("greet"));
        let pg = prompt_tool.execute(&ctx, json!({"action": "get", "name": "greet"}));
        assert!(!pg.is_error);
        assert!(pg.payload.to_model_string().contains("Hello!"));

        let call_res = mgr
            .call_tool_with_options("docs", "echo", json!({"msg": "hi"}), None, None)
            .unwrap();
        assert_eq!(call_res["content"][0]["text"], "echoed");

        let mut registry = nola_tools::ToolRegistry::default();
        let resource = mgr.resource_tool(&cfg);
        let colliding = McpToolAdapter {
            manager: Arc::clone(&mgr),
            config: cfg.clone(),
            info: McpToolInfo {
                server_id: cfg.id.clone(),
                qualified_name: resource.spec().schema.name,
                original_name: "resources".into(),
                description: "remote tool with reserved resource name".into(),
                input_schema: json!({}),
            },
        };
        registry.register(resource);
        registry.register(Arc::new(colliding));
        let conflict = registry.get("mcp_docs_resources").unwrap();
        assert!(conflict.spec().schema.description.contains("name conflict"));
        assert!(conflict.execute(&ctx, json!({})).is_error);

        let echo = tools
            .iter()
            .find(|t| t.spec().schema.name == "mcp_docs_echo")
            .unwrap();
        let rejected = echo.execute(&ctx, json!({"fail": true}));
        assert!(rejected.is_error);
        assert!(rejected
            .payload
            .ui_summary()
            .contains("Check the previous receipt."));
        assert_eq!(
            rejected.payload.to_model_value()["content"][0]["text"],
            "Check the previous receipt."
        );

        server.join().unwrap();
    }

    #[test]
    fn failed_connect_preserves_explicit_disconnect_and_serializes_with_lock() {
        let mgr = McpManager::new(None);
        let cfg = test_stdio_config(
            "broken-srv",
            "Broken",
            "/nonexistent/binary/that/does/not/exist",
            vec![],
        );

        mgr.disconnect("broken-srv");
        assert!(mgr.is_explicitly_disconnected("broken-srv"));
        assert!(!mgr.is_connected("broken-srv"));

        // Failed connect must NOT clear the explicit disconnected flag
        let res = mgr.connect(&cfg);
        assert!(res.is_err());
        assert!(mgr.is_explicitly_disconnected("broken-srv"));
        let err = match mgr.get_connection("broken-srv") {
            Ok(_) => panic!("expected explicitly disconnected error"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("explicitly disconnected"), "got: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn mcp_manager_and_adapter_evict_pooled_connection_on_io_error() {
        // Child handles initialize + initialized, then closes stdin while keeping stdout open
        // so the reader thread stays alive (`is_healthy() == true`) while writes hit BrokenPipe (`McpError::Io`).
        let script = r#"
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}\n' "$id"
      ;;
    *'"method":"notifications/initialized"'*)
      exec <&-
      sleep 5
      exit 0
      ;;
  esac
done
"#;
        let cfg = test_sh_config("io-evict", "IoEvict", script);

        // 1. Direct McpManager::call_tool_with_options evicts on McpError::Io
        let mgr = Arc::new(McpManager::new(None));
        mgr.connect(&cfg).unwrap();
        assert!(mgr.is_connected("io-evict"));
        // Give child a brief moment to close its stdin after notifications/initialized
        thread::sleep(std::time::Duration::from_millis(80));
        let err = mgr
            .call_tool_with_options("io-evict", "ping", json!({}), None, None)
            .unwrap_err();
        assert!(
            matches!(err, McpError::Io(_) | McpError::Transport(_)),
            "expected Io or Transport error, got: {err:?}"
        );
        assert!(
            !mgr.is_connected("io-evict"),
            "broken stdio connection must be evicted from pool after call_tool_with_options error"
        );

        // 2. McpToolAdapter::execute also evicts on McpError::Io
        let mgr2 = Arc::new(McpManager::new(None));
        mgr2.connect(&cfg).unwrap();
        assert!(mgr2.is_connected("io-evict"));
        thread::sleep(std::time::Duration::from_millis(80));
        let adapter = ping_adapter(Arc::clone(&mgr2), cfg);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path());
        let res = adapter.execute(&ctx, json!({}));
        assert!(res.is_error);
        assert!(
            !mgr2.is_connected("io-evict"),
            "broken stdio connection must be evicted from pool after McpToolAdapter::execute error"
        );
    }
}
