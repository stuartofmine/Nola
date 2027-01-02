// SPDX-License-Identifier: AGPL-3.0-only
//! Unified Nola v2 Tool Runtime:
//! - Single `FileMutationPipeline` guaranteeing `VersionTransition` on all file mutations
//! - Single `ShellExecutionPipeline` with capability-probed OS sandbox (`bwrap` / macOS Seatbelt) & `output_artifacts`
//! - Interactive VT100 `PtyManager` (`pty_exec`)
//! - Content-addressed `OutputStore` (`tool_output`) preventing huge outputs from blowing context
//! - Real JSON-RPC 2.0 `LspPool` (`lsp`) + multi-language `repo_map` + `file_outline` + persistent `workspace_checkpoint`
//! - Full binary document readers (DOCX, spreadsheets, PDFs, audio FFT, images) with magic-byte sniffing
//! - DNS-pinned SSRF-safe `web_fetch` + keyless/API `web_search`
//! - Managed Chromium CDP `BrowserManager` (`browser`) + `NativeBrowserBridge`
//! - Native Desktop Automation (`computer` + `computer_helper.py`)
//! - Bounded QuickJS sandbox (`code_exec`) with optional host `tools` proxy dispatch

#![recursion_limit = "256"]

pub mod binary_docs;
pub mod browser;
pub mod code_mode;
pub mod code_tools;
pub mod computer;
pub mod file_pipeline;
pub mod git;
pub mod lsp;
pub mod output_store;
pub mod process_util;
pub mod pty;
pub mod runtime_manager;
pub mod sandbox;
pub mod search;
pub mod shell_pipeline;
pub mod turn_activity;
pub mod web;
pub mod web_search;
pub mod workspace_isolation;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    CapabilityDomain, PermissionProfile, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde_json::{json, Value};

pub use binary_docs::{extract_document_text_from_bytes, parse_document, DocumentExtraction};
pub use browser::{BrowserManager, NativeBrowserBridge};
pub use code_tools::CheckpointManager;
pub use file_pipeline::{
    canonicalize_clean, canonicalize_nearest_ancestor, path_within_workspace, FileAccessState,
    FileLockRegistry, FileMutationPipeline,
};
pub use lsp::LspPool;
pub use output_store::{OutputStore, DEFAULT_SPILL_THRESHOLD_BYTES};
pub use process_util::hide_console_window;
pub use pty::{PtyManager, PtySessionInfo};
pub use runtime_manager::{
    ExecutionEnvironmentPolicy, PreparedEnvironment, RuntimeEnvironmentSpec, RuntimeManager,
};
pub use sandbox::{probe_bwrap_available, probe_seatbelt_available, SandboxMode};
pub use shell_pipeline::ShellExecutionPipeline;
pub use workspace_isolation::{
    acquire_isolated_workspace, create_task_worktree, git_command, git_output,
    release_isolated_workspace, remove_task_worktree, repo_git_lock, task_worktree_changed,
    worktree_diff, IsolatedWorkspace, IsolationBackend, TaskWorktree, WorkspaceIsolationProvider,
};

/// Optional host tool dispatch callback used by `code_exec` (`tools.<name>(args)`).
pub type CodeModeDispatcher = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;

/// A worker builds fresh tools in its own workspace. Only read-only source
/// adapters survive the boundary. Device credentials never enter a queued task.
pub struct ToolDelegation {
    allowed: BTreeSet<String>,
    readers: Vec<Arc<dyn ToolHandler>>,
}

impl ToolDelegation {
    pub fn install(&self, registry: &mut ToolRegistry) {
        registry.narrow_to(|name| self.allowed.contains(name));
        for reader in &self.readers { registry.register(Arc::clone(reader)); }
    }
}

/// Shared execution context passed to every `ToolHandler`.
#[derive(Clone)]
pub struct ToolContext {
    pub workspace_root: PathBuf,
    pub session_id: String,
    /// Canonical UI locale for this turn, independent of tool arguments.
    pub locale: &'static str,
    /// Whether results may leave this machine for the active model route.
    route_disclosure: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub delegation: Option<Arc<ToolDelegation>>,
    // Conversation-scoped extracted documents. Never resolve these IDs on disk.
    attachment_text: BTreeMap<String, Arc<str>>,
    pub file_state: Arc<FileAccessState>,
    pub file_locks: Arc<FileLockRegistry>,
    pub shell: Arc<ShellExecutionPipeline>,
    pub pty: Arc<PtyManager>,
    pub output_store: Arc<OutputStore>,
    pub checkpoints: Arc<CheckpointManager>,
    pub browser: Arc<BrowserManager>,
    pub lsp: Arc<LspPool>,
    pub network_allowed: bool,
    pub interactive_user_input: bool,
    #[cfg(target_os = "macos")]
    desktop: Arc<computer::CodexSession>,
    /// Broker permissions are separate from the permission for the tool action.
    #[cfg(target_os = "macos")]
    pub desktop_approval: Option<computer::DesktopApproval>,
    pub permission_profile: PermissionProfile,
    pub sandbox_mode: SandboxMode,
    pub code_mode_dispatcher: Option<CodeModeDispatcher>,
    pub available_tool_names: Vec<String>,
    pub cancel: Option<Arc<AtomicBool>>,
    /// Installed only by a live agent loop. Standalone tools return immediately.
    pub turn_activities: Option<Arc<turn_activity::TurnActivities>>,
}

impl ToolContext {
    /// Give read_file a read-only reference to the extracted text.
    pub fn attach_text(&mut self, text: &str) -> String {
        // Keep the handle short enough to copy exactly in a tool call. The
        // ordinal disambiguates files even if the random prefixes collide.
        let nonce = nola_types::new_id();
        let ordinal = self.attachment_text.len() + 1;
        let path = format!("attachment://{ordinal}-{}", &nonce[..8]);
        self.attachment_text.insert(path.clone(), Arc::from(text));
        path
    }

    pub fn attached_documents(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attachment_text.iter().map(|(path, text)| (path.as_str(), text.as_ref()))
    }

    pub fn restore_document(&mut self, path: &str, text: &str) {
        if path.starts_with("attachment://") {
            self.attachment_text.entry(path.to_owned()).or_insert_with(|| Arc::from(text));
        }
    }

    pub fn clear_documents(&mut self) {
        self.attachment_text.clear();
    }

    pub fn new(workspace_root: impl AsRef<Path>) -> Self {
        let root = canonicalize_clean(workspace_root.as_ref())
            .unwrap_or_else(|_| workspace_root.as_ref().to_path_buf());
        Self {
            workspace_root: root,
            session_id: "default".to_string(),
            locale: "en",
            route_disclosure: None,
            delegation: None,
            attachment_text: BTreeMap::new(),
            file_state: Arc::new(FileAccessState::default()),
            file_locks: Arc::new(FileLockRegistry::default()),
            shell: Arc::new(ShellExecutionPipeline::default()),
            pty: Arc::new(PtyManager::default()),
            output_store: Arc::new(OutputStore::default()),
            checkpoints: Arc::new(CheckpointManager::default()),
            browser: Arc::new(BrowserManager::default()),
            lsp: Arc::new(LspPool::default()),
            network_allowed: true,
            interactive_user_input: false,
            #[cfg(target_os = "macos")]
            desktop: Arc::default(),
            #[cfg(target_os = "macos")]
            desktop_approval: None,
            permission_profile: PermissionProfile::WorkspaceAuto,
            sandbox_mode: SandboxMode::Auto,
            code_mode_dispatcher: None,
            available_tool_names: Vec::new(),
            turn_activities: None,
            cancel: None,
        }
    }

    pub fn with_route_disclosure(mut self, check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        // The child can return what it reads to its parent. Both models and
        // their fallback routes must be allowed to see the result.
        let parent = self.route_disclosure.take();
        self.route_disclosure = Some(Arc::new(move || check() || parent.as_ref().is_some_and(|p| p())));
        self
    }

    pub fn inherit_route_disclosure(&mut self, parent: &Self) {
        self.route_disclosure.clone_from(&parent.route_disclosure);
    }

    pub fn model_discloses_externally(&self) -> bool {
        self.route_disclosure.as_ref().is_none_or(|check| check())
    }

    pub fn disclosure_check(&self) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
        self.route_disclosure.clone()
    }

    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = session_id.into();
        // Even a nested turn in the same conversation owns a separate broker.
        #[cfg(target_os = "macos")]
        {
            self.desktop = Arc::default();
            self.desktop_approval = None;
        }
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn with_code_mode_dispatcher(
        mut self,
        dispatcher: CodeModeDispatcher,
        available_tool_names: Vec<String>,
    ) -> Self {
        self.code_mode_dispatcher = Some(dispatcher);
        self.available_tool_names = available_tool_names;
        self
    }
}

/// A source can be revoked after a read and before the next physical model
/// request. Check the actual result as well as the tool's initial visibility.
pub trait SourceReader {
    fn permits(&self, session: &str, cloud: bool, result: Option<(&Value, &Value)>) -> bool;
    /// A reader that supplies named system blocks revalidates their IDs in
    /// one snapshot immediately before each physical model request.
    fn permitted_context(&self, _owner: &str, _cloud: bool, _ids: &[&str]) -> BTreeSet<String> {
        BTreeSet::new()
    }
    fn delegable(&self) -> bool { true }
    fn context(&self, _session: &str, _cloud: bool) -> Vec<nola_types::FrozenSystemBlock> {
        Vec::new()
    }
}

/// Trait implemented by every built-in, module, or MCP tool.
pub trait ToolHandler: Send + Sync {
    fn source_reader(&self) -> Option<&dyn SourceReader> { None }
    /// Original server, capability kind and name, before provider name normalization.
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> { None }
    fn custom_tool_id(&self) -> Option<&str> { None }
    /// Optional discovery hint for a configured capability, evaluated once per
    /// turn without access to user text. Normal access checks still apply.
    fn expose_for_session(&self, _session: &str) -> bool { false }
    /// What a model has to know from the start to use this tool well, such as the Skills it can load.
    fn briefing(&self, _ctx: &ToolContext) -> Option<nola_types::FrozenSystemBlock> { None }
    fn spec(&self) -> ToolSpec;
    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult;
}

struct AmbiguousMcpTool(ToolSpec);

impl ToolHandler for AmbiguousMcpTool {
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> {
        Some(("", "conflict", &self.0.schema.description))
    }

    fn spec(&self) -> ToolSpec { self.0.clone() }

    fn execute(&self, _: &ToolContext, _: Value) -> ToolExecutionResult {
        ToolExecutionResult::err_structured("ambiguous_mcp_tool", &self.0.schema.description, None)
    }
}

pub const MAX_TOOL_ACTIVATIONS: usize = 8;

/// Authoritative tool registry maintaining deterministic registration order
/// (foundation for KV-cache prefix stability).
#[derive(Default)]
pub struct ToolRegistry {
    order: Vec<String>,
    handlers: BTreeMap<String, Arc<dyn ToolHandler>>,
    ambiguous_mcp: BTreeSet<String>,
    /// Why no tool is offered, so the model can say it instead of guessing.
    pub withheld: Option<&'static str>,
}

impl ToolRegistry {
    pub fn with_builtin_tools() -> Self {
        let mut reg = Self::default();
        // --- Turn-0 Core orthogonal primitives ---
        reg.register(Arc::new(file_pipeline::ReadFileTool));
        reg.register(Arc::new(file_pipeline::WriteFileTool));
        reg.register(Arc::new(file_pipeline::EditFileTool));
        reg.register(Arc::new(file_pipeline::ApplyPatchTool));
        reg.register(Arc::new(file_pipeline::DeleteFileTool));
        reg.register(Arc::new(search::ListDirTool));
        reg.register(Arc::new(search::GlobTool));
        reg.register(Arc::new(search::GrepTool));
        reg.register(Arc::new(shell_pipeline::BashTool));
        reg.register(Arc::new(shell_pipeline::BashControlTool));
        reg.register(Arc::new(git::GitTool));
        reg.register(Arc::new(ToolSearchTool));
        reg.register(Arc::new(CurrentTimeTool));
        reg.register(Arc::new(SetWorkspaceTool));

        // --- Additional built-ins (tier is defined by each ToolSpec) ---
        reg.register(Arc::new(pty::PtyExecTool));
        reg.register(Arc::new(output_store::ToolOutputTool));
        reg.register(Arc::new(code_tools::MultiEditFileTool));
        reg.register(Arc::new(code_tools::MoveFileTool));
        reg.register(Arc::new(code_tools::AppendFileTool));
        reg.register(Arc::new(code_tools::FileOutlineTool));
        reg.register(Arc::new(code_tools::ReadManyFilesTool));
        reg.register(Arc::new(code_tools::NotebookTool));
        reg.register(Arc::new(code_tools::RepoMapTool));
        reg.register(Arc::new(code_tools::WorkspaceCheckpointTool));
        reg.register(Arc::new(search::WorkspaceStatusTool));
        reg.register(Arc::new(lsp::LspDiagnosticsTool));
        reg.register(Arc::new(web::WebFetchTool));
        reg.register(Arc::new(web_search::WebSearchTool));
        reg.register(Arc::new(browser::BrowserTool));
        reg.register(Arc::new(computer::ComputerTool));
        reg.register(Arc::new(code_mode::CodeExecTool));
        reg
    }

    pub fn register(&mut self, handler: Arc<dyn ToolHandler>) {
        let mut spec = handler.spec();
        let name = spec.schema.name.clone();
        if self.ambiguous_mcp.contains(&name) { return; }
        if let Some(existing) = self.handlers.get(&name) {
            let old = existing.mcp_identity();
            let new = handler.mcp_identity();
            if old != new {
                spec.schema.description = format!("MCP tool name conflict for {name} between {old:?} and {new:?}. Rename a server or tool before calling.");
                self.ambiguous_mcp.insert(name.clone());
                self.handlers.insert(name, Arc::new(AmbiguousMcpTool(spec)));
                return;
            }
        }
        if !self.handlers.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.handlers.insert(name, handler);
    }

    pub fn unregister(&mut self, name: &str) {
        self.ambiguous_mcp.remove(name);
        self.handlers.remove(name);
        self.order.retain(|n| n != name);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        self.handlers.get(name).cloned()
    }

    pub fn narrow_to(&mut self, mut allowed: impl FnMut(&str) -> bool) {
        self.handlers.retain(|name, _| allowed(name));
        self.order.retain(|name| self.handlers.contains_key(name));
        self.ambiguous_mcp.retain(|name| self.handlers.contains_key(name));
    }

    pub fn delegation(&self) -> ToolDelegation {
        ToolDelegation {
            allowed: self.order.iter().filter(|name|
                self.handlers.get(*name).is_some_and(|tool| tool.source_reader().is_none())
            ).cloned().collect(),
            readers: self.delegable_source_readers().cloned().collect(),
        }
    }

    pub fn delegable_source_readers(&self) -> impl Iterator<Item = &Arc<dyn ToolHandler>> {
        self.source_readers().filter(|tool| tool.spec().read_only
            && tool.source_reader().is_some_and(|source| source.delegable()))
    }

    pub fn source_readers(&self) -> impl Iterator<Item = &Arc<dyn ToolHandler>> {
        self.order.iter().filter_map(|name| self.handlers.get(name))
            .filter(|h| h.source_reader().is_some())
    }

    pub fn session_tools(&self, session: &str) -> Vec<String> {
        self.order.iter()
            .filter(|name| self.handlers.get(*name).is_some_and(|h| h.expose_for_session(session)))
            .cloned()
            .collect()
    }

    pub fn all_specs(&self) -> Vec<ToolSpec> {
        self.order
            .iter()
            .filter_map(|name| self.handlers.get(name).map(|h| h.spec()))
            .collect()
    }

    /// Search registered tool specs by keyword, ranking exact and strong token
    /// matches first while filtering weak single-substring description noise on
    /// multi-term queries so `tool_search` never activates unrelated schemas.
    pub fn search_specs(&self, query: &str) -> Vec<ToolSpec> {
        let query = query.trim();
        if query.is_empty() {
            return self.all_specs();
        }
        // Exact names are unambiguous, including names with generic words like
        // "file" or "tool". Never activate neighboring schemas for these calls.
        if let Some(handler) = self.handlers.get(query) {
            return vec![handler.spec()];
        }
        let normalized = query.to_ascii_lowercase().replace(['_', '-'], " ");
        let mut terms: Vec<_> = normalized.split_whitespace().collect();
        if terms.is_empty() {
            return self.all_specs();
        }
        let mut seen = BTreeSet::new();
        terms.retain(|t| seen.insert(*t));
        if terms.iter().any(|t| t.len() >= 2) {
            terms.retain(|t| t.len() >= 2);
        }
        let phrase = terms.join("_");
        let mut scored = Vec::new();
        for spec in self.all_specs() {
            let name = spec.schema.name.to_ascii_lowercase().replace('-', "_");
            let description = spec.schema.description.to_ascii_lowercase();
            let words: Vec<_> = description.split(|c: char| !c.is_alphanumeric()).collect();
            let (mut direct, mut indirect) = (0, 0);
            for term in &terms {
                if name.contains(term) {
                    direct += 1;
                } else if words.iter().any(|w| w == term || (term.len() >= 4 && w.starts_with(term))) {
                    indirect += 1;
                }
            }
            if direct == 0 && indirect < if terms.len() >= 3 { 2 } else { 1 } {
                continue;
            }
            let score = (name == phrase, direct + indirect == terms.len(),
                         name.contains(&phrase), direct * 4 + indirect);
            scored.push((std::cmp::Reverse(score), spec));
        }
        scored.sort_by_key(|(rank, _)| *rank);
        scored.into_iter().map(|(_, spec)| spec).collect()
    }

    pub fn execute(&self, name: &str, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_scoped(name, ctx, args, &BTreeSet::new())
    }

    pub fn briefings(&self, ctx: &ToolContext) -> Vec<nola_types::FrozenSystemBlock> {
        self.order.iter().filter_map(|name| self.handlers.get(name)?.briefing(ctx)).collect()
    }

    pub fn bot_allows(&self, name: &str, limits: &nola_types::conversation_access::BotCapabilities) -> bool {
        if limits.inherits_all() { return true; }
        if let Some(ids) = &limits.data_sources {
            if ids.is_empty() && matches!(name, "document_search" | "data_source_manage") {
                return false;
            }
            if let Some(source) = nola_types::conversation_access::DeviceRead::eventkit_reader(name) {
                return source.mac_source().is_some_and(|id| ids.contains(id));
            }
            if let Some(tool) = nola_types::conversation_access::DeviceRead::named(name) {
                return match tool.source(false) {
                    None => !ids.is_empty(),
                    Some(id) => ids.contains(id) || tool.source(true).is_some_and(|id| ids.contains(id))
                        || tool.mac_source().is_some_and(|id| ids.contains(id)),
                };
            }
        }
        if name == "github_skill" && limits.skills.is_some() {
            return false;
        }
        if matches!(name, "skill_load" | "skill_skip") && limits.skills.as_ref().is_some_and(BTreeSet::is_empty) {
            return false;
        }
        let server = self.handlers.get(name).and_then(|h| h.mcp_identity()).map(|(id, ..)| id)
            .or_else(|| name.strip_prefix("mcp__")?.split_once("__").map(|(id, _)| id));
        server.is_none_or(|id| limits.allows_mcp(id))
    }

    pub fn execute_scoped(
        &self,
        name: &str,
        ctx: &ToolContext,
        args: Value,
        groups: &BTreeSet<String>,
    ) -> ToolExecutionResult {
        self.execute_with_capabilities(name, ctx, args, groups, &Default::default())
    }

    pub fn execute_with_capabilities(
        &self, name: &str, ctx: &ToolContext, args: Value, groups: &BTreeSet<String>,
        limits: &nola_types::conversation_access::BotCapabilities,
    ) -> ToolExecutionResult {
        if !self.bot_allows(name, limits) || !groups.is_empty()
            && self.handlers.get(name).is_some_and(|handler| {
                nola_types::conversation_access::spec_blocked(groups, &handler.spec())
            })
        {
            return ToolExecutionResult::err_structured(
                "conversation_access_denied",
                "This tool is disabled for this conversation.",
                None,
            );
        }
        if name == "tool_search" {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(if query.is_empty() { 40 } else { 10 })
                .clamp(1, 50) as usize;
            // Empty browse query lists available tools WITHOUT blindly activating 40 schemas!
            let activate = !query.is_empty() && args.get("activate").and_then(Value::as_bool).unwrap_or(true);
            let mut activate_names = Vec::new();
            let matches: Vec<Value> = self.search_specs(query).into_iter()
                .filter(|spec| self.bot_allows(&spec.schema.name, limits) && !nola_types::conversation_access::spec_blocked(groups, spec))
                .filter(|spec| spec.tier != ToolTier::InteractiveOnly || ctx.interactive_user_input)
                .filter(|spec| self.handlers.get(&spec.schema.name).and_then(|h| h.source_reader())
                    .is_none_or(|r| r.permits(&ctx.session_id, ctx.model_discloses_externally(), None)))
                .take(limit)
                .map(|spec| {
                    let activated = activate && spec.tier == ToolTier::Deferred
                        && activate_names.len() < MAX_TOOL_ACTIVATIONS;
                    if activated {
                        activate_names.push(spec.schema.name.clone());
                    }
                    json!({
                        "name": spec.schema.name,
                        "tier": spec.tier,
                        "read_only": spec.read_only,
                        "activated": activated,
                        "description": spec.schema.description,
                    })
                })
                .collect();
            let count = matches.len();
            return ToolExecutionResult::ok_structured(
                json!({
                    "query": query,
                    "count": count,
                    "activate_names": activate_names,
                    "tools": matches
                }),
                format!(
                    "Found {count} tools matching '{query}' (activated {})",
                    activate_names.len()
                ),
            );
        }
        if name == "code_exec" && (!groups.is_empty() || !limits.inherits_all()) {
            let mut scoped = ctx.clone();
            scoped.available_tool_names.retain(|n| self.bot_allows(n, limits) && {
                self.handlers.get(n).is_some_and(|h| {
                    !nola_types::conversation_access::spec_blocked(groups, &h.spec())
                })
            });
            if let Some(handler) = self.handlers.get(name) {
                return handler.execute(&scoped, args);
            }
        }
        match self.handlers.get(name) {
            Some(handler) => handler.execute(ctx, args),
            None => ToolExecutionResult::err_structured(
                "unknown_tool",
                format!("tool '{name}' is not registered"),
                None,
            ),
        }
    }
}

struct CurrentTimeTool;

impl ToolHandler for CurrentTimeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "current_time".into(),
                description: "Read the execution device's current local date and time with UTC offset, without network access.".into(),
                parameters: json!({"type": "object", "properties": {}, "additionalProperties": false}),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let now = chrono::Local::now();
        let local = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        ToolExecutionResult::ok_structured(
            json!({"local_time": local, "unix_time_ms": now.timestamp_millis()}),
            local,
        )
    }
}

/// Core tool allowing models to discover deferred / MCP / module tools on demand.
struct ToolSearchTool;

impl ToolHandler for ToolSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "tool_search".into(),
                description: "Discover missing tools. An exact tool name selects only that tool. Wait for the next turn before calling activated tools. Empty query lists without activating. Use the skill loader for named skills.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Keyword(s) to match tool names or descriptions (empty lists all)" },
                        "activate": { "type": "boolean", "description": "Activate matched deferred tools for calling on next turn (default true when query non-empty)" },
                        "limit": { "type": "integer", "description": "Maximum results to return (default 10)" }
                    },
                    "required": ["query"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
        ToolExecutionResult::ok_structured(
            json!({ "query": query, "count": 0, "tools": [] }),
            format!("Tool search query '{query}'"),
        )
    }
}

/// Resolve and validate a target workspace directory for `set_workspace`.
/// Expands leading `~`, canonicalizes symlinks, ensures the target is an existing
/// directory, and blocks sensitive system/credential/Nola-internal directories.
pub fn is_safe_temp_worktree_path(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    let sys_tmp = std::env::temp_dir();
    if let Ok(c) = canonicalize_clean(&sys_tmp) {
        roots.push(c);
    }
    roots.push(sys_tmp);
    #[cfg(unix)]
    {
        let unix_tmp = PathBuf::from("/tmp");
        if let Ok(c) = canonicalize_clean(&unix_tmp) {
            roots.push(c);
        }
        roots.push(unix_tmp);
    }
    let normalized = canonicalize_clean(path).unwrap_or_else(|_| {
        // Canonicalize the deepest existing ancestor so `/tmp/foo` matches `/private/tmp/foo` on macOS.
        let mut cur = path.to_path_buf();
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        while !cur.exists() {
            let Some(name) = cur.file_name() else { break };
            tail.push(name.to_os_string());
            if !cur.pop() {
                break;
            }
        }
        let mut base = canonicalize_clean(&cur).unwrap_or(cur);
        for seg in tail.into_iter().rev() {
            base.push(seg);
        }
        base
    });
    roots
        .iter()
        .any(|root| normalized.starts_with(root) && normalized != *root)
}

pub fn resolve_and_validate_workspace_path(
    raw: &str,
    current_root: &Path,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("missing non-empty 'path' for set_workspace".into());
    }
    let expanded = if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .ok_or_else(|| "cannot expand '~': HOME environment variable is not set".to_string())?;
        if trimmed == "~" {
            home
        } else {
            home.join(&trimmed[2..])
        }
    } else {
        let p = PathBuf::from(trimmed);
        if p.is_absolute() {
            p
        } else {
            current_root.join(p)
        }
    };
    if !expanded.exists() {
        return Err(format!("workspace directory does not exist: {}", expanded.display()));
    }
    let canonical = canonicalize_clean(&expanded)
        .map_err(|e| format!("failed to canonicalize '{}': {e}", expanded.display()))?;
    if !canonical.is_dir() {
        return Err(format!("workspace target is not a directory: {}", canonical.display()));
    }
    let norm = canonical.to_string_lossy().replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    #[cfg(windows)]
    {
        let win_lower = lower.strip_prefix("//?/").unwrap_or(&lower);
        let win_trimmed = win_lower.trim_end_matches('/');
        if win_lower == "c:/" || win_trimmed == "c:" {
            return Err(format!(
                "refusing to set system root directory '{}' as workspace",
                canonical.display()
            ));
        }
        let win_blocked_prefixes = [
            "c:/windows",
            "c:/program files",
            "c:/program files (x86)",
            "c:/programdata",
            "c:/system volume information",
        ];
        if win_blocked_prefixes
            .iter()
            .any(|p| win_trimmed == *p || win_lower.starts_with(&format!("{p}/")))
        {
            return Err(format!(
                "refusing to set system directory '{}' as workspace",
                canonical.display()
            ));
        }
    }
    let blocked_exact = ["/", "/var", "/private/var", "/library"];
    if blocked_exact.iter().any(|b| lower == *b) {
        return Err(format!(
            "refusing to set system root directory '{}' as workspace",
            canonical.display()
        ));
    }
    let blocked_prefixes = [
        "/etc",
        "/private/etc",
        "/system",
        "/dev",
        "/proc",
        "/sys",
        "/usr",
        "/bin",
        "/sbin",
    ];
    if blocked_prefixes
        .iter()
        .any(|p| lower == *p || lower.starts_with(&format!("{p}/")))
    {
        return Err(format!(
            "refusing to set system directory '{}' as workspace",
            canonical.display()
        ));
    }
    let blocked_segments = [
        "/.ssh", "/.gnupg", "/.aws", "/.kube", "/.nola", "/library/keychains",
        "/application support/nola",
    ];
    if blocked_segments
        .iter()
        .any(|seg| lower == *seg || lower.ends_with(seg) || lower.contains(&format!("{seg}/")))
    {
        return Err(format!(
            "refusing to set sensitive/internal directory '{}' as workspace",
            canonical.display()
        ));
    }
    Ok(canonical)
}

/// Core tool allowing the assistant to request switching the active conversation
/// workspace root (with user confirmation in cautious mode) instead of asking the
/// user to manually reconfigure the app.
pub struct SetWorkspaceTool;

impl ToolHandler for SetWorkspaceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "set_workspace".into(),
                description: "Switch the active conversation workspace root to a DIFFERENT existing local project directory outside the current workspace (expands '~'). Do NOT call this if the target directory is already the current workspace root or a subdirectory inside it — use relative paths directly instead. Requires user approval in cautious mode and takes effect immediately for subsequent tools in this turn.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the target project directory (e.g. '~/Desktop/Nola' or '/Users/me/project')"
                        }
                    },
                    "required": ["path"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let raw = args
            .get("path")
            .or_else(|| args.get("workspace_root"))
            .or_else(|| args.get("directory"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match resolve_and_validate_workspace_path(raw, &ctx.workspace_root) {
            Ok(canonical) => {
                let current_canonical = canonicalize_clean(&ctx.workspace_root)
                    .unwrap_or_else(|_| ctx.workspace_root.clone());
                let new_ws = canonical.display().to_string();
                let prev_ws = current_canonical.display().to_string();
                if canonical == current_canonical {
                    return ToolExecutionResult::ok_structured(
                        json!({
                            "workspace_root": new_ws,
                            "previous_workspace_root": prev_ws,
                            "switched": false,
                            "already_active": true,
                            "note": "Active workspace is already this directory. Do not call set_workspace again unless switching to a different directory."
                        }),
                        format!("Workspace already active at {new_ws} (no switch needed)"),
                    );
                }
                ToolExecutionResult::ok_structured(
                    json!({
                        "workspace_root": new_ws,
                        "previous_workspace_root": prev_ws,
                        "switched": true,
                        "already_active": false
                    }),
                    format!("Switched active workspace to {new_ws}"),
                )
            }
            Err(err) => ToolExecutionResult::err_structured("invalid_workspace", err, None),
        }
    }
}
