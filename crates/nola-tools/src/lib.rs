// SPDX-License-Identifier: Apache-2.0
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
mod process_util;
pub mod pty;
pub mod sandbox;
pub mod search;
pub mod shell_pipeline;
pub mod web;
pub mod web_search;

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
    canonicalize_nearest_ancestor, path_within_workspace, FileAccessState, FileLockRegistry,
    FileMutationPipeline,
};
pub use lsp::{collect_post_edit_diagnostics, LspPool};
pub use output_store::{OutputStore, DEFAULT_SPILL_THRESHOLD_BYTES};
pub use pty::{PtyManager, PtySessionInfo};
pub use sandbox::{probe_bwrap_available, probe_seatbelt_available, SandboxMode};
pub use shell_pipeline::{validation_snapshot, ShellExecutionPipeline};

/// Optional host tool dispatch callback used by `code_exec` (`tools.<name>(args)`).
pub type CodeModeDispatcher = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;

/// Shared execution context passed to every `ToolHandler`.
#[derive(Clone)]
pub struct ToolContext {
    pub workspace_root: PathBuf,
    pub session_id: String,
    /// Canonical UI locale for this turn, independent of tool arguments.
    pub locale: &'static str,
    /// Whether results may leave this machine for the active model route.
    route_disclosure: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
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
    pub permission_profile: PermissionProfile,
    pub sandbox_mode: SandboxMode,
    pub code_mode_dispatcher: Option<CodeModeDispatcher>,
    pub available_tool_names: Vec<String>,
    pub cancel: Option<Arc<AtomicBool>>,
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
        let root = std::fs::canonicalize(workspace_root.as_ref())
            .unwrap_or_else(|_| workspace_root.as_ref().to_path_buf());
        Self {
            workspace_root: root,
            session_id: "default".to_string(),
            locale: "en",
            route_disclosure: None,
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
            permission_profile: PermissionProfile::WorkspaceAuto,
            sandbox_mode: SandboxMode::Auto,
            code_mode_dispatcher: None,
            available_tool_names: Vec::new(),
            cancel: None,
        }
    }

    pub fn with_route_disclosure(mut self, check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.route_disclosure = Some(Arc::new(check));
        self
    }

    pub fn model_discloses_externally(&self) -> bool {
        self.route_disclosure.as_ref().is_none_or(|check| check())
    }

    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = session_id.into();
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

/// Trait implemented by every built-in, module, or MCP tool.
pub trait ToolHandler: Send + Sync {
    /// Original server, capability kind and name, before provider name normalization.
    fn mcp_identity(&self) -> Option<(&str, &str, &str)> { None }
    fn custom_tool_id(&self) -> Option<&str> { None }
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

/// Authoritative tool registry maintaining deterministic registration order
/// (foundation for KV-cache prefix stability).
#[derive(Default)]
pub struct ToolRegistry {
    order: Vec<String>,
    handlers: BTreeMap<String, Arc<dyn ToolHandler>>,
    ambiguous_mcp: BTreeSet<String>,
}

impl ToolRegistry {
    pub fn with_builtin_tools() -> Self {
        let mut reg = Self::default();
        // --- Turn-0 Core orthogonal primitives (13 tools) ---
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
        reg.register(Arc::new(SetWorkspaceTool));

        // --- Deferred full-capability tools (tail-activated on demand via `tool_search`) ---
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
        let q_raw = query.trim().to_ascii_lowercase();
        if q_raw.is_empty() {
            return self.all_specs();
        }
        const GENERIC_META_TERMS: &[&str] = &[
            "file", "files", "tool", "tools", "inspect", "view", "show", "check", "get", "run",
            "make", "use", "data", "text", "info", "content", "item", "help", "find",
        ];
        let q_norm = q_raw.replace(['_', '-'], " ");
        let mut all_terms: Vec<&str> = Vec::new();
        for tok in q_norm.split_whitespace() {
            if tok.len() >= 2 && !all_terms.contains(&tok) {
                all_terms.push(tok);
            }
        }
        if all_terms.is_empty() {
            all_terms = q_norm.split_whitespace().collect();
        }
        if all_terms.is_empty() {
            return self.all_specs();
        }
        // Prefer substantive domain terms over generic meta words ("file", "tool", "inspect")
        // so queries like "inspect image visual file" never activate unrelated file tools.
        let substantive: Vec<&str> = all_terms
            .iter()
            .copied()
            .filter(|t| !GENERIC_META_TERMS.contains(t))
            .collect();
        let terms = if !substantive.is_empty() {
            substantive
        } else {
            all_terms
        };
        let q_underscored = terms.join("_");
        let mut scored: Vec<(i32, usize, ToolSpec)> = Vec::new();
        for (idx, spec) in self.all_specs().into_iter().enumerate() {
            let name_lower = spec.schema.name.to_ascii_lowercase();
            let name_spaced = name_lower.replace(['_', '-'], " ");
            let desc_lower = spec.schema.description.to_ascii_lowercase();
            let desc_words: Vec<&str> = desc_lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();

            let mut name_hits = 0i32;
            let mut desc_hits = 0i32;
            let mut matched_terms = 0usize;
            for t in &terms {
                let in_name = name_lower.contains(t) || name_spaced.contains(t);
                // Match whole-word prefixes in descriptions so unrelated substrings
                // never trigger spurious tool activations and KV-cache invalidation.
                let in_desc = desc_words
                    .iter()
                    .any(|w| *w == *t || (t.len() >= 4 && w.starts_with(t)));
                if in_name {
                    name_hits += 1;
                } else if in_desc {
                    desc_hits += 1;
                }
                if in_name || in_desc {
                    matched_terms += 1;
                }
            }
            if matched_terms == 0 {
                continue;
            }
            // For multi-term queries (3+ unique terms), require either a name hit or
            // at least 2 matched description terms so one incidental word never floods
            // `prefix_stable_tools` with unrelated schemas.
            if terms.len() >= 3 && name_hits == 0 && matched_terms < 2 {
                continue;
            }
            let mut score = 0i32;
            if name_lower == q_raw || name_lower == q_underscored || name_spaced == q_norm {
                score += 1000;
            }
            if matched_terms == terms.len() {
                score += 400;
            }
            if name_lower.contains(&q_underscored) || name_spaced.contains(&q_norm) {
                score += 200;
            }
            score += name_hits * 50;
            score += desc_hits * 15;
            score += (matched_terms as i32) * 10;
            scored.push((score, idx, spec));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, spec)| spec).collect()
    }

    pub fn execute(&self, name: &str, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        self.execute_scoped(name, ctx, args, &BTreeSet::new())
    }

    pub fn execute_scoped(
        &self,
        name: &str,
        ctx: &ToolContext,
        args: Value,
        groups: &BTreeSet<String>,
    ) -> ToolExecutionResult {
        if !groups.is_empty()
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
            let activate = args
                .get("activate")
                .and_then(|v| v.as_bool())
                .unwrap_or(!query.is_empty());
            let specs: Vec<ToolSpec> = self
                .search_specs(query)
                .into_iter()
                .filter(|s| !nola_types::conversation_access::spec_blocked(groups,s))
                .filter(|s| {
                    s.tier != ToolTier::InteractiveOnly || ctx.interactive_user_input
                })
                .take(limit)
                .collect();
            let activate_names: Vec<String> = if activate {
                specs
                    .iter()
                    .filter(|s| s.tier == ToolTier::Deferred)
                    .take(8)
                    .map(|s| s.schema.name.clone())
                    .collect()
            } else {
                Vec::new()
            };
            // Return compact tool summaries (avoid duplicating full JSON parameter schemas
            // in BOTH tool output history AND prefix_stable_tools!).
            let matches: Vec<Value> = specs
                .iter()
                .map(|s| {
                    let is_activated = activate_names.contains(&s.schema.name);
                    json!({
                        "name": s.schema.name,
                        "tier": s.tier,
                        "read_only": s.read_only,
                        "activated": is_activated,
                        "description": s.schema.description,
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
        if name == "code_exec" && !groups.is_empty() {
            let mut scoped = ctx.clone();
            scoped.available_tool_names.retain(|n| {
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

/// Core tool allowing models to discover deferred / MCP / module tools on demand.
struct ToolSearchTool;

impl ToolHandler for ToolSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "tool_search".into(),
                description: "Search deferred, module, and MCP tools by keyword and activate matching tools into your active schema list (empty query lists all without activating).".into(),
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
    let canonical = std::fs::canonicalize(&expanded)
        .map_err(|e| format!("failed to canonicalize '{}': {e}", expanded.display()))?;
    if !canonical.is_dir() {
        return Err(format!("workspace target is not a directory: {}", canonical.display()));
    }
    let norm = canonical.to_string_lossy().replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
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
                description: "Switch the active conversation workspace root to an existing local project directory (expands '~'). Use this when the user asks to work on a repository or folder outside the current workspace, or asks you to set/switch the workspace. Requires user approval in cautious mode and takes effect immediately for subsequent tools in this turn.".into(),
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
                let new_ws = canonical.display().to_string();
                let prev_ws = ctx.workspace_root.display().to_string();
                ToolExecutionResult::ok_structured(
                    json!({
                        "workspace_root": new_ws,
                        "previous_workspace_root": prev_ws,
                        "switched": true
                    }),
                    format!("Switched active workspace to {new_ws}"),
                )
            }
            Err(err) => ToolExecutionResult::err_structured("invalid_workspace", err, None),
        }
    }
}
