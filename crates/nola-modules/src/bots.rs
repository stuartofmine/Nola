// SPDX-License-Identifier: Apache-2.0
//! Long-lived **Bot** management and per-bot isolated workspace documents
//! (`soul.md`, `agents.md`, `memory.md`).
//!
//! Conceptual boundary:
//! - **Bot**: Long-lived autonomous persona with its own persistent workspace directory
//!   containing `soul.md` (identity, voice, values), `agents.md` (operating rules &
//!   collaboration guidelines), and `memory.md` (long-term evolving memory).
//! - **Expert**: Ephemeral on-demand specialist invoked via `@Expert` or subagents.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{now_ms, CapabilityDomain, ToolExecutionResult, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tool_helpers::{deferred_spec, err_tool, ok_json};
use crate::ModulesSuite;

pub const KIND_BOT: &str = "bot";
pub const BOT_DOC_SOUL: &str = "soul.md";
pub const BOT_DOC_AGENTS: &str = "agents.md";
pub const BOT_DOC_MEMORY: &str = "memory.md";

const MAX_BOT_DOC_BYTES: usize = 256 * 1024;
const MAX_BOT_CONTEXT_DOC_CHARS: usize = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotDocKind {
    Soul,
    Agents,
    Memory,
}

impl BotDocKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "soul" | "soul.md" => Some(Self::Soul),
            "agents" | "agents.md" => Some(Self::Agents),
            "memory" | "memory.md" => Some(Self::Memory),
            _ => None,
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Soul => BOT_DOC_SOUL,
            Self::Agents => BOT_DOC_AGENTS,
            Self::Memory => BOT_DOC_MEMORY,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    /// Optional user-uploaded avatar stored as a compact `data:image/...;base64,...` URI (<= 512 KiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_image: Option<String>,
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_profile: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Host-side access control: whether paired mobile clients (iOS/Android) may see and use this Bot.
    #[serde(default)]
    pub mobile_accessible: bool,
    /// User-defined organizational tags for filtering and categorizing Bots.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BotWorkspaceDocs {
    pub soul_md: String,
    pub agents_md: String,
    pub memory_md: String,
}

/// Resolve the default root directory for per-bot isolated workspaces.
pub fn default_bots_root(user_home: Option<&Path>, fallback_workspace: &Path) -> PathBuf {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = user_home;
        return fallback_workspace.join("bots");
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        if let Some(home) = user_home {
            return home.join(".nola").join("bots");
        }
        fallback_workspace.join(".nola").join("bots")
    }
}

/// Produce a filesystem-safe unique workspace directory path for a Bot.
pub fn default_bot_workspace_path(bots_root: &Path, bot_id: &str, name: &str) -> PathBuf {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(32)
        .collect();
    let id_suffix: String = bot_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(16)
        .collect();
    let folder = if slug.is_empty() {
        format!("bot-{}", if id_suffix.is_empty() { "default" } else { &id_suffix })
    } else if id_suffix.is_empty() {
        slug
    } else {
        format!("{slug}-{id_suffix}")
    };
    bots_root.join(folder)
}

fn initial_soul_md(name: &str, description: &str) -> String {
    let desc_line = if description.trim().is_empty() {
        "A dedicated long-lived AI companion and collaborator."
    } else {
        description.trim()
    };
    format!(
        "# Soul · {name}\n\n\
         ## Identity\n\
         - Name: {name}\n\
         - Role: {desc_line}\n\n\
         ## Personality & Voice\n\
         - Communicate clearly, thoughtfully, and consistently across sessions.\n\
         - Maintain continuity with prior decisions recorded in `memory.md`.\n\n\
         ## Core Values\n\
         - Be honest about uncertainty and verify facts before asserting them.\n\
         - Prioritize the user's long-term goals over short-term shortcuts.\n"
    )
}

fn initial_agents_md(name: &str) -> String {
    format!(
        "# Agents Guidelines · {name}\n\n\
         ## Workspace Contract\n\
         - This directory is the dedicated long-lived workspace of **{name}**.\n\
         - `soul.md` defines identity, tone, and principles.\n\
         - `agents.md` defines operating procedures, boundaries, and collaboration rules.\n\
         - `memory.md` stores durable cross-session facts, preferences, and lessons learned.\n\n\
         ## Collaboration Rules\n\
         - When a task requires specialized one-off help, invoke temporary `@Experts` or subagents while keeping long-term memory grounded here.\n\
         - Record durable conclusions, user preferences, and recurring context into `memory.md`.\n"
    )
}

fn initial_memory_md(name: &str) -> String {
    format!(
        "# Memory · {name}\n\n\
         <!-- Durable cross-session notes, preferences, decisions, and context for {name}. -->\n"
    )
}

fn ensure_regular_or_missing(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing symlink bot document: {}", path.display()));
            }
            if !meta.file_type().is_file() {
                return Err(format!("refusing non-regular bot document: {}", path.display()));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("failed to inspect {}: {e}", path.display())),
    }
}

/// Ensure a Bot has a writable workspace directory and seeded docs.
/// If the stored `workspace_path` is stale or unwritable (for example after an iOS app
/// container UUID changes across installs/rebuilds), automatically relocate into `bots_root`
/// and persist the healed path back to the store.
pub fn ensure_writable_bot_workspace(
    store: &Store,
    bots_root: &Path,
    bot: &mut BotRecord,
) -> Result<PathBuf, String> {
    let trimmed = bot.workspace_path.trim();
    if !trimmed.is_empty() {
        let current = PathBuf::from(trimmed);
        if ensure_bot_workspace_files(&current, &bot.name, &bot.description).is_ok() {
            return Ok(current);
        }
    }
    let relocated = default_bot_workspace_path(bots_root, &bot.id, &bot.name);
    ensure_bot_workspace_files(&relocated, &bot.name, &bot.description)?;
    let relocated_str = relocated.to_string_lossy().into_owned();
    if bot.workspace_path != relocated_str {
        bot.workspace_path = relocated_str;
        bot.updated_at_ms = now_ms();
        let _ = store.put_module_record(KIND_BOT, &bot.id, bot);
    }
    Ok(relocated)
}

/// Create the Bot's dedicated workspace directory and seed missing `soul.md`, `agents.md`,
/// and `memory.md` files without overwriting any existing user/bot content.
pub fn ensure_bot_workspace_files(
    workspace: &Path,
    name: &str,
    description: &str,
) -> Result<(), String> {
    fs::create_dir_all(workspace)
        .map_err(|e| format!("failed to create bot workspace {}: {e}", workspace.display()))?;

    let seeds: [(&str, String); 3] = [
        (BOT_DOC_SOUL, initial_soul_md(name, description)),
        (BOT_DOC_AGENTS, initial_agents_md(name)),
        (BOT_DOC_MEMORY, initial_memory_md(name)),
    ];
    for (filename, content) in seeds {
        let path = workspace.join(filename);
        ensure_regular_or_missing(&path)?;
        if !path.exists() {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| format!("failed to create {}: {e}", path.display()))?;
            file.write_all(content.as_bytes())
                .map_err(|e| format!("failed to initialize {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

pub fn read_bot_doc(workspace: &Path, kind: BotDocKind) -> Result<String, String> {
    let path = workspace.join(kind.filename());
    ensure_regular_or_missing(&path)?;
    match fs::read(&path) {
        Ok(bytes) => {
            let capped = if bytes.len() > MAX_BOT_DOC_BYTES {
                &bytes[..MAX_BOT_DOC_BYTES]
            } else {
                &bytes[..]
            };
            Ok(String::from_utf8_lossy(capped).into_owned())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("failed to read {}: {e}", path.display())),
    }
}

pub fn write_bot_doc(workspace: &Path, kind: BotDocKind, content: &str) -> Result<(), String> {
    if content.len() > MAX_BOT_DOC_BYTES {
        return Err(format!(
            "{} exceeds maximum size ({} bytes)",
            kind.filename(),
            MAX_BOT_DOC_BYTES
        ));
    }
    fs::create_dir_all(workspace)
        .map_err(|e| format!("failed to create bot workspace {}: {e}", workspace.display()))?;
    let path = workspace.join(kind.filename());
    ensure_regular_or_missing(&path)?;
    fs::write(&path, content.as_bytes())
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

pub fn append_bot_memory(workspace: &Path, entry: &str) -> Result<String, String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Err("memory entry must not be empty".into());
    }
    let existing = read_bot_doc(workspace, BotDocKind::Memory)?;
    let timestamp = Utc::now().format("%Y-%m-%d %H:%M UTC");
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("\n- [{timestamp}] {trimmed}\n"));
    write_bot_doc(workspace, BotDocKind::Memory, &updated)?;
    Ok(updated)
}

pub fn read_bot_workspace_docs(workspace: &Path) -> BotWorkspaceDocs {
    BotWorkspaceDocs {
        soul_md: read_bot_doc(workspace, BotDocKind::Soul).unwrap_or_default(),
        agents_md: read_bot_doc(workspace, BotDocKind::Agents).unwrap_or_default(),
        memory_md: read_bot_doc(workspace, BotDocKind::Memory).unwrap_or_default(),
    }
}

fn truncate_doc(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_BOT_CONTEXT_DOC_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(MAX_BOT_CONTEXT_DOC_CHARS).collect();
    out.push_str("\n...[truncated]");
    out
}

/// Render the authoritative system-context block injected into every turn of a Bot conversation.
pub fn render_bot_context_block(bot: &BotRecord, docs: &BotWorkspaceDocs) -> String {
    let mut sections = Vec::new();
    sections.push(format!(
        "You are operating as long-lived Bot **{}** (id: `{}`).\nDedicated Bot workspace: `{}`.\nYour identity (`soul.md`), operating rules (`agents.md`), and durable memory (`memory.md`) live in this workspace. When you learn durable facts, preferences, or decisions worth remembering across sessions, update `memory.md` (via `bot_memory_write` or workspace file tools).",
        bot.name, bot.id, bot.workspace_path
    ));
    let soul = truncate_doc(&docs.soul_md);
    if !soul.is_empty() {
        sections.push(format!("<bot_soul file=\"soul.md\">\n{soul}\n</bot_soul>"));
    }
    let agents = truncate_doc(&docs.agents_md);
    if !agents.is_empty() {
        sections.push(format!("<bot_agents file=\"agents.md\">\n{agents}\n</bot_agents>"));
    }
    let memory = truncate_doc(&docs.memory_md);
    if !memory.is_empty() {
        sections.push(format!("<bot_memory file=\"memory.md\">\n{memory}\n</bot_memory>"));
    }
    format!("<bot_context>\n{}\n</bot_context>", sections.join("\n\n"))
}

pub fn normalize_bot_tags(raw: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let clipped: String = trimmed.chars().take(32).collect();
        let key = clipped.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clipped);
        }
    }
    out
}

pub fn list_bots(store: &Store) -> Vec<BotRecord> {
    list_bots_filtered(store, false, None)
}

pub fn list_bots_filtered(store: &Store, mobile_only: bool, tag: Option<&str>) -> Vec<BotRecord> {
    let tag_filter = tag.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
    let mut bots: Vec<BotRecord> = store
        .list_module_records::<BotRecord>(KIND_BOT)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| !mobile_only || (b.enabled && b.mobile_accessible))
        .filter(|b| {
            tag_filter
                .as_ref()
                .is_none_or(|needle| b.tags.iter().any(|t| t.to_ascii_lowercase() == *needle))
        })
        .collect();
    bots.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then_with(|| a.name.cmp(&b.name)));
    bots
}

pub fn get_bot(store: &Store, bot_id: &str) -> Option<BotRecord> {
    store.get_module_record(KIND_BOT, bot_id).ok().flatten()
}

pub fn upsert_bot(
    store: &Store,
    bots_root: &Path,
    mut record: BotRecord,
) -> Result<BotRecord, String> {
    let trimmed_name = record.name.trim().to_string();
    if trimmed_name.is_empty() {
        return Err("bot name must not be empty".into());
    }
    record.name = trimmed_name;
    record.tags = normalize_bot_tags(record.tags);
    if let Some(raw_img) = record.avatar_image.take() {
        let trimmed = raw_img.trim();
        if !trimmed.is_empty() {
            const MAX_AVATAR_BYTES: usize = 512 * 1024;
            let valid_prefix = trimmed.starts_with("data:image/png;base64,")
                || trimmed.starts_with("data:image/jpeg;base64,")
                || trimmed.starts_with("data:image/jpg;base64,")
                || trimmed.starts_with("data:image/webp;base64,")
                || trimmed.starts_with("data:image/gif;base64,");
            if !valid_prefix {
                return Err("avatar_image must be a base64 PNG/JPEG/WebP/GIF data URL".into());
            }
            if trimmed.len() > MAX_AVATAR_BYTES {
                return Err("avatar_image exceeds 512 KiB limit".into());
            }
            record.avatar_image = Some(trimmed.to_string());
        }
    }
    let now = now_ms();
    if let Some(existing) = get_bot(store, &record.id) {
        if record.created_at_ms == 0 {
            record.created_at_ms = existing.created_at_ms;
        }
        if record.workspace_path.trim().is_empty() {
            record.workspace_path = existing.workspace_path;
        }
    }
    if record.created_at_ms == 0 {
        record.created_at_ms = now;
    }
    record.updated_at_ms = now;
    if record.workspace_path.trim().is_empty() {
        let ws = default_bot_workspace_path(bots_root, &record.id, &record.name);
        record.workspace_path = ws.to_string_lossy().into_owned();
    }
    let ws_path = PathBuf::from(&record.workspace_path);
    if ensure_bot_workspace_files(&ws_path, &record.name, &record.description).is_err() {
        let fallback = default_bot_workspace_path(bots_root, &record.id, &record.name);
        ensure_bot_workspace_files(&fallback, &record.name, &record.description)?;
        record.workspace_path = fallback.to_string_lossy().into_owned();
    }
    store
        .put_module_record(KIND_BOT, &record.id, &record)
        .map_err(|e| e.to_string())?;
    Ok(record)
}

pub fn delete_bot(store: &Store, bot_id: &str) -> Result<bool, String> {
    store
        .delete_module_record(KIND_BOT, bot_id)
        .map_err(|e| e.to_string())
}

/// Deferred tool allowing a Bot to persist durable notes into its own `memory.md`.
pub struct BotMemoryWriteTool {
    suite: Arc<ModulesSuite>,
}

impl BotMemoryWriteTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self {
        Self { suite }
    }
}

impl ToolHandler for BotMemoryWriteTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "bot_memory_write",
            "Append or update durable notes in the current Bot's dedicated workspace `memory.md` (or read `soul.md`/`agents.md`/`memory.md`).",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["append", "replace", "read"],
                        "description": "Action to perform on the bot's memory.md (default: append)."
                    },
                    "bot_id": {
                        "type": "string",
                        "description": "Optional bot ID; when omitted, uses the bot bound to the current conversation or current workspace."
                    },
                    "content": {
                        "type": "string",
                        "description": "Note to append or full markdown content for replace."
                    },
                    "doc": {
                        "type": "string",
                        "enum": ["memory.md", "soul.md", "agents.md"],
                        "description": "Target document when action is 'read' (default: memory.md)."
                    }
                }
            }),
            CapabilityDomain::Memory,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("append")
            .trim()
            .to_ascii_lowercase();

        let explicit_bot_id = args
            .get("bot_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let session_bound_bot_id = {
            let meta_key = format!("conv_meta:{}", ctx.session_id);
            self.suite
                .store
                .get_kv(&meta_key)
                .ok()
                .flatten()
                .and_then(|v| {
                    v.get("botId")
                        .or_else(|| v.get("bot_id"))
                        .and_then(|s| s.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
        };

        if let Some(ref requested) = explicit_bot_id {
            match session_bound_bot_id.as_deref() {
                Some(bound) if bound.eq_ignore_ascii_case(requested) => {}
                _ => {
                    return err_tool(
                        "bot_scope_violation",
                        format!(
                            "Cannot access Bot '{requested}' from a session not bound to that Bot."
                        ),
                    );
                }
            }
        }
        let bound_bot_id = session_bound_bot_id;

        let workspace = if let Some(bot_id) = bound_bot_id.as_deref() {
            match get_bot(&self.suite.store, bot_id) {
                Some(bot) => PathBuf::from(bot.workspace_path),
                None => return err_tool("bot_not_found", format!("Bot '{bot_id}' not found.")),
            }
        } else {
            ctx.workspace_root.clone()
        };

        match action.as_str() {
            "read" => {
                let doc_raw = args
                    .get("doc")
                    .and_then(|v| v.as_str())
                    .unwrap_or(BOT_DOC_MEMORY);
                let Some(kind) = BotDocKind::parse(doc_raw) else {
                    return err_tool(
                        "invalid_doc",
                        format!("Unknown bot document '{doc_raw}'. Use soul.md, agents.md, or memory.md."),
                    );
                };
                match read_bot_doc(&workspace, kind) {
                    Ok(text) => ok_json(
                        json!({
                            "ok": true,
                            "doc": kind.filename(),
                            "workspace": workspace.to_string_lossy(),
                            "content": text,
                        }),
                        format!("Read {}", kind.filename()),
                    ),
                    Err(e) => err_tool("read_failed", e),
                }
            }
            "append" => {
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                match append_bot_memory(&workspace, content) {
                    Ok(_) => ok_json(
                        json!({
                            "ok": true,
                            "doc": BOT_DOC_MEMORY,
                            "workspace": workspace.to_string_lossy(),
                            "action": "append",
                        }),
                        "Appended note to bot memory.md",
                    ),
                    Err(e) => err_tool("write_failed", e),
                }
            }
            "replace" => {
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                match write_bot_doc(&workspace, BotDocKind::Memory, content) {
                    Ok(()) => ok_json(
                        json!({
                            "ok": true,
                            "doc": BOT_DOC_MEMORY,
                            "workspace": workspace.to_string_lossy(),
                            "action": "replace",
                        }),
                        "Updated bot memory.md",
                    ),
                    Err(e) => err_tool("write_failed", e),
                }
            }
            _ => err_tool(
                "invalid_action",
                format!("Unsupported action '{action}'. Use read, append, or replace."),
            ),
        }
    }
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(BotMemoryWriteTool::new(Arc::clone(suite))));
}
