// SPDX-License-Identifier: AGPL-3.0-only
//! Unified MCP client manager supporting Stdio, Streamable HTTP, and SSE transports,
//! resources, prompts, pagination, list_changed invalidation, progress/cancellation,
//! plus OAuth 2.1 PKCE/DCR token lifecycle wired to `nola-store::Vault`.

mod common;
pub mod loopback;
pub mod oauth;
pub mod transport;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};

use common::{non_empty_str, KeyedLocks};

use nola_store::{Store, Vault};
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{
    sha256_hex, CapabilityDomain, McpServerConfig, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde_json::{json, Value};
use thiserror::Error;

pub use oauth::{sign_in, McpOAuthManager, SignIn};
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
    /// Nothing works until a person signs in to this server.
    #[error("mcp sign-in needed: {0}")]
    SignInNeeded(String),
    #[error("mcp request cancelled: {0}")]
    Cancelled(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl McpError {
    /// What went wrong, without the words for a log.
    pub fn reason(&self) -> String {
        match self {
            Self::Transport(text) | Self::OAuth(text) | Self::SignInNeeded(text) | Self::Cancelled(text) => text.clone(),
            other => other.to_string(),
        }
    }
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
    pub read_only: bool,
}

pub type McpTools = Vec<Arc<dyn ToolHandler>>;

/// Manages active pooled MCP connections and OAuth token refreshes.
pub struct McpManager {
    connections: Mutex<BTreeMap<String, (String, Arc<McpConnection>)>>,
    connect_locks: KeyedLocks,
    /// Everyone who waits for the tools of one server configuration. One thread asks for all of them.
    discovering: Mutex<BTreeMap<String, Vec<mpsc::Sender<McpTools>>>>,
    disconnected: Mutex<BTreeSet<String>>,
    oauth: Option<Arc<McpOAuthManager>>,
    store: Option<Store>,
}

impl McpManager {
    /// With a `store`, the state of every server is written there for all pages and programs.
    pub fn new(vault: Option<Arc<Vault>>, store: Option<Store>) -> Self {
        Self {
            store,
            connections: Mutex::new(BTreeMap::new()),
            connect_locks: KeyedLocks::new(),
            discovering: Mutex::default(),
            disconnected: Mutex::new(BTreeSet::new()),
            oauth: vault.map(|v| Arc::new(McpOAuthManager::new(v))),
        }
    }

    pub fn oauth(&self) -> Option<Arc<McpOAuthManager>> {
        self.oauth.clone()
    }

    pub fn evict(&self, server_id: &str) {
        let removed = self
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(server_id);
        drop(removed);
    }

    /// Closes the connections of servers that were removed, switched off or changed. A running call keeps its own.
    pub fn keep_only(&self, servers: &[McpServerConfig]) {
        let known: BTreeMap<&str, String> = servers.iter().filter(|s| s.enabled).map(|s| (s.id.as_str(), connection_digest(s))).collect();
        let mut map = self.connections.lock().unwrap_or_else(|e| e.into_inner());
        let gone: Vec<_> = map.iter().filter(|(id, (digest, _))| known.get(id.as_str()) != Some(digest)).map(|(id, _)| id.clone()).collect();
        let closed: Vec<_> = gone.iter().filter_map(|id| map.remove(id)).collect();
        drop(map);
        drop(closed);
    }

    fn evict_if_transport_err(&self, server_id: &str, err: &McpError) {
        if matches!(err, McpError::Transport(_) | McpError::Io(_)) {
            self.evict(server_id);
        }
    }

    /// Explicitly disconnect an MCP server and mark it disconnected so tool calls
    /// do NOT silently auto-reconnect until `connect()` is called explicitly.
    pub fn disconnect(&self, server_id: &str) {
        self.disconnected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(server_id.to_string());
        let removed = self
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(server_id);
        drop(removed);
    }

    /// Returns true if `server_id` currently has a healthy active connection and
    /// has not been explicitly disconnected.
    pub fn is_connected(&self, server_id: &str) -> bool {
        if self.is_explicitly_disconnected(server_id) {
            return false;
        }
        let mut stale = None;
        let healthy = {
            let mut guard = self.connections.lock().unwrap();
            match guard.get(server_id) {
                Some((_, c)) if c.is_healthy() => true,
                Some(_) => {
                    stale = guard.remove(server_id);
                    false
                }
                None => false,
            }
        };
        drop(stale);
        healthy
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
        let mut stale = None;
        let res = {
            let mut guard = self.connections.lock().unwrap();
            match guard.get(server_id) {
                Some((_, conn)) if conn.is_healthy() => Ok(Arc::clone(conn)),
                Some(_) => {
                    stale = guard.remove(server_id);
                    Err(McpError::Transport(format!(
                        "MCP server '{server_id}' is not connected"
                    )))
                }
                None => Err(McpError::Transport(format!(
                    "MCP server '{server_id}' is not connected"
                ))),
            }
        };
        drop(stale);
        res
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

        self.disconnected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&cfg.id);
        let conn = Arc::new(McpConnection::open(cfg, self.oauth.clone())?);
        conn.initialize()?;
        if self.is_explicitly_disconnected(&cfg.id) {
            return Err(McpError::Transport(format!(
                "MCP server '{}' was disconnected during connect",
                cfg.id
            )));
        }
        let old = self
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cfg.id.clone(), (digest, Arc::clone(&conn)));
        drop(old);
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
        let res = self.connect(cfg)?.list_resources();
        if let Err(ref err) = res { self.evict_if_transport_err(&cfg.id, err); }
        res
    }

    /// List all resource templates exposed by an MCP server across `nextCursor` pages.
    pub fn list_resource_templates(
        &self,
        cfg: &McpServerConfig,
    ) -> Result<Vec<McpResourceTemplate>, McpError> {
        let res = self.connect(cfg)?.list_resource_templates();
        if let Err(ref err) = res { self.evict_if_transport_err(&cfg.id, err); }
        res
    }

    /// Read a specific resource URI from an MCP server.
    pub fn read_resource(
        &self,
        cfg: &McpServerConfig,
        uri: &str,
    ) -> Result<Vec<McpResourceContent>, McpError> {
        let res = self.connect(cfg)?.read_resource(uri);
        if let Err(ref err) = res { self.evict_if_transport_err(&cfg.id, err); }
        res
    }

    /// List all prompt templates exposed by an MCP server across `nextCursor` pages.
    pub fn list_prompts(&self, cfg: &McpServerConfig) -> Result<Vec<McpPrompt>, McpError> {
        let res = self.connect(cfg)?.list_prompts();
        if let Err(ref err) = res { self.evict_if_transport_err(&cfg.id, err); }
        res
    }

    /// Render a prompt template from an MCP server.
    pub fn get_prompt(
        &self,
        cfg: &McpServerConfig,
        name: &str,
        arguments: Option<BTreeMap<String, String>>,
    ) -> Result<Vec<McpPromptMessage>, McpError> {
        let res = self.connect(cfg)?.get_prompt(name, arguments);
        if let Err(ref err) = res { self.evict_if_transport_err(&cfg.id, err); }
        res
    }

    /// Asks a server for its tools. Nobody has to wait for the answer: it is pooled and its state is recorded.
    /// Callers that ask at the same time share one request, so none of them goes without tools.
    /// The channel closes when the state is written.
    pub fn discover(self: &Arc<Self>, server: McpServerConfig) -> mpsc::Receiver<McpTools> {
        struct Waiting(Arc<McpManager>, String);
        impl Waiting {
            fn take(&self) -> Vec<mpsc::Sender<McpTools>> {
                self.0.discovering.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1).unwrap_or_default()
            }
        }
        // Also after a panic nobody waits for a thread that is gone.
        impl Drop for Waiting { fn drop(&mut self) { self.take(); } }
        let (tx, rx) = mpsc::channel();
        let key = connection_digest(&server);
        {
            let mut all = self.discovering.lock().unwrap_or_else(|e| e.into_inner());
            let others = all.entry(key.clone()).or_default();
            others.push(tx);
            if others.len() > 1 { return rx; }
        }
        let waiting = Waiting(Arc::clone(self), key);
        let _ = std::thread::Builder::new().name("nola-mcp-discover".into()).spawn(move || {
            let result = waiting.0.discover_tools(&server);
            let waiters = waiting.take();
            for waiter in &waiters { let _ = waiter.send(result.as_ref().map(Clone::clone).unwrap_or_default()); }
            waiting.0.record(&server, result.err().as_ref());
            drop(waiters);
        });
        rx
    }

    /// Writes what this contact showed. A server that changed meanwhile gets its own answer.
    pub fn record(&self, server: &McpServerConfig, error: Option<&McpError>) {
        let Some(store) = self.store.as_ref().filter(|_| !matches!(error, Some(McpError::Cancelled(_)))) else { return };
        let mut state = match error {
            Some(error) => json!({
                "availability": if matches!(error, McpError::SignInNeeded(_)) { "authorization_required" } else { "unavailable" },
                "error": error.reason().chars().take(600).collect::<String>(),
            }),
            None => {
                let Ok(conn) = self.get_connection(&server.id) else { return };
                let named = |items: Vec<(String, Option<String>)>| items.into_iter()
                    .map(|(name, about)| (name, json!({"description": about.unwrap_or_default().chars().take(200).collect::<String>()})))
                    .collect::<serde_json::Map<_, _>>();
                let (resources, templates) = if conn.supports_resources() {
                    (conn.list_resources().unwrap_or_default(), conn.list_resource_templates().unwrap_or_default())
                } else { Default::default() };
                let prompts = if conn.supports_prompts() { conn.list_prompts().unwrap_or_default() } else { Vec::new() };
                json!({
                    "availability": "available",
                    "protocol_version": conn.protocol_version(),
                    "tools": named(conn.list_tools().unwrap_or_default().iter()
                        .filter_map(|tool| Some((non_empty_str(tool, "name")?, non_empty_str(tool, "description")))).collect()),
                    "resources": named(resources.into_iter().map(|r| (r.name, r.description)).collect()),
                    "resource_templates": named(templates.into_iter().map(|r| (r.name, r.description)).collect()),
                    "prompts": named(prompts.into_iter().map(|p| (p.name, p.description)).collect()),
                })
            }
        };
        state["signed_in"] = json!(self.oauth.as_ref().is_some_and(|oauth| oauth.signed_in(&server.id)));
        let key = nola_store::db::mcp_status_key(&server.id);
        let _ = store.with_write_tx(|tx| {
            let current = server.id.starts_with("plugin:")
                || tx.mcp_record(&server.id)?.is_some_and(|row| connection_digest(&row.config) == connection_digest(server));
            let known = tx.get_kv(&key)?;
            if let Some(at) = known.as_ref().map(|known| &known["checked_at_ms"]).filter(|at| !at.is_null()) { state["checked_at_ms"] = at.clone(); }
            if current && known.as_ref() != Some(&state) { tx.set_kv(&key, &state)?; }
            Ok(())
        });
    }

    /// List tools exposed by an MCP server and return `ToolHandler` adapters for `ToolRegistry`.
    /// Also registers deferred `McpResourceTool` / `McpPromptTool` adapters when the server
    /// advertises `resources` or `prompts` capabilities during `initialize`.
    pub fn discover_tools(
        self: &Arc<Self>,
        cfg: &McpServerConfig,
    ) -> Result<Vec<Arc<dyn ToolHandler>>, McpError> {
        let conn = self.connect(cfg)?;
        let raw_tools = conn.list_tools().inspect_err(|error| self.evict_if_transport_err(&cfg.id, error))?;
        let mut out: Vec<Arc<dyn ToolHandler>> = Vec::new();
        let mut used_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        let server_prefix = sanitize_ident(&cfg.id);
        for tool in raw_tools {
            let orig = tool
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if orig.is_empty() {
                continue;
            }
            let base = format!("mcp_{server_prefix}_{}", sanitize_ident(&orig));
            let qualified_name = allocate_unique_tool_name(base, &mut used_names);
            let info = McpToolInfo {
                server_id: cfg.id.clone(),
                qualified_name,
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
                read_only: tool
                    .get("annotations")
                    .and_then(|a| a.get("readOnlyHint").or_else(|| a.get("read_only_hint")))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            out.push(Arc::new(McpToolAdapter {
                manager: Arc::clone(self),
                config: cfg.clone(),
                info,
            }));
        }
        if conn.supports_resources() {
            let res_name = allocate_unique_tool_name(
                format!("mcp_{server_prefix}_resources"),
                &mut used_names,
            );
            out.push(Arc::new(McpResourceTool::with_qualified_name(
                Arc::clone(self),
                cfg.clone(),
                res_name,
            )));
        }
        if conn.supports_prompts() {
            let prompt_name = allocate_unique_tool_name(
                format!("mcp_{server_prefix}_prompts"),
                &mut used_names,
            );
            out.push(Arc::new(McpPromptTool::with_qualified_name(
                Arc::clone(self),
                cfg.clone(),
                prompt_name,
            )));
        }
        let mut registry = nola_tools::ToolRegistry::default();
        for handler in out {
            registry.register(handler);
        }
        Ok(registry.all_specs().into_iter()
            .filter_map(|spec| registry.get(&spec.schema.name)).collect())
    }
}

fn allocate_unique_tool_name(
    base: String,
    used: &mut std::collections::HashSet<String>,
) -> String {
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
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
    qualified_name: String,
}

impl McpResourceTool {
    pub fn new(manager: Arc<McpManager>, config: McpServerConfig) -> Self {
        let qualified_name = format!("mcp_{}_resources", sanitize_ident(&config.id));
        Self {
            manager,
            config,
            qualified_name,
        }
    }

    pub fn with_qualified_name(
        manager: Arc<McpManager>,
        config: McpServerConfig,
        qualified_name: String,
    ) -> Self {
        Self {
            manager,
            config,
            qualified_name,
        }
    }
}

impl ToolHandler for McpResourceTool {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some((&self.config.id, "resources", ""))
    }

    fn spec(&self) -> ToolSpec {
        deferred_mcp_spec(
            self.qualified_name.clone(),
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
    qualified_name: String,
}

impl McpPromptTool {
    pub fn new(manager: Arc<McpManager>, config: McpServerConfig) -> Self {
        let qualified_name = format!("mcp_{}_prompts", sanitize_ident(&config.id));
        Self {
            manager,
            config,
            qualified_name,
        }
    }

    pub fn with_qualified_name(
        manager: Arc<McpManager>,
        config: McpServerConfig,
        qualified_name: String,
    ) -> Self {
        Self {
            manager,
            config,
            qualified_name,
        }
    }
}

impl ToolHandler for McpPromptTool {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some((&self.config.id, "prompts", ""))
    }

    fn spec(&self) -> ToolSpec {
        deferred_mcp_spec(
            self.qualified_name.clone(),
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

impl McpToolAdapter {
    fn failed(&self, code: &str, error: &McpError) -> ToolExecutionResult {
        if !matches!(error, McpError::SignInNeeded(_)) { return ToolExecutionResult::err_structured(code, error.to_string(), None); }
        self.manager.record(&self.config, Some(error));
        ToolExecutionResult::err_structured("mcp_sign_in_needed",
            format!("The person must sign in to '{}' again, on the MCP page of Nola. Do not retry before that.", self.config.name), None)
    }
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
            self.info.read_only,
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
            Err(e) => return self.failed("mcp_connect_error", &e),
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
                self.failed("mcp_call_error", &e)
            }
        }
    }
}
