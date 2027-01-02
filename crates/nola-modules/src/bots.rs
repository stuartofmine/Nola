// SPDX-License-Identifier: AGPL-3.0-only
//! Long-lived **Bot** management and per-bot isolated workspace documents
//! (`soul.md`, `agents.md`, `memory.md`).
//!
//! Conceptual boundary:
//! - **Bot**: Long-lived autonomous persona with its own persistent workspace directory
//!   containing `soul.md` (identity, voice, values), `agents.md` (operating rules &
//!   collaboration guidelines), and `memory.md` (long-term evolving memory).
//! - **Expert**: Ephemeral on-demand specialist invoked via `@Expert` or subagents.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};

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

mod context;
mod memory;
pub use context::{
    prepare_visible_context,
    try_read_bot_workspace_docs, BotContext,
};

pub const KIND_BOT: &str = "bot";
pub const BOT_DOC_SOUL: &str = "soul.md";
pub const BOT_DOC_AGENTS: &str = "agents.md";
pub const BOT_DOC_MEMORY: &str = "memory.md";

const MAX_BOT_DOC_BYTES: usize = 256 * 1024;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Whether the list beside the message field offers this Bot next to the models.
    #[serde(default = "default_true")]
    pub show_in_composer: bool,
    /// User-defined organizational tags for filtering and categorizing Bots.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub capabilities: nola_types::conversation_access::BotCapabilities,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl BotRecord {
    /// What a person can pick beside the message field.
    pub fn in_composer(&self) -> bool { self.enabled && self.show_in_composer }

    /// A Bot without a chosen colour gets the one that belongs to its id.
    /// Every Bot has a color, and its Skills go by the names that they have now.
    fn up_to_date(mut self) -> Self {
        self.avatar_color = Some(nola_types::identity_color::identity_color(self.avatar_color.as_deref(), &self.id).into());
        if let Some(names) = &mut self.capabilities.skills {
            let mut seen = std::collections::HashSet::new();
            *names = std::mem::take(names).into_iter().map(|name| crate::shipped_skills::current_name(&name).map_or(name, str::to_owned)).filter(|name| seen.insert(name.clone())).collect();
        }
        self
    }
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
    let id_suffix = workspace_id_suffix(bot_id);
    let prefix = if slug.is_empty() { "bot" } else { &slug };
    let folder = format!("{prefix}-{id_suffix}");
    bots_root.join(folder)
}

fn workspace_id_suffix(bot_id: &str) -> String {
    // Long, non-ASCII and case-sensitive IDs must not collide on a
    // case-insensitive volume. Existing records keep their stored v2 paths.
    if !bot_id.is_empty() && bot_id.len() <= 16 &&
        bot_id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_')) {
        bot_id.to_owned()
    } else {
        use sha2::{Digest, Sha256};
        hex::encode(&Sha256::digest(bot_id.as_bytes())[..10])
    }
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

fn regular_document_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing symlink bot document: {}", path.display()));
            }
            if !meta.file_type().is_file() {
                return Err(format!("refusing non-regular bot document: {}", path.display()));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("failed to inspect {}: {e}", path.display())),
    }
}

// A renamed Bot keeps its original directory, including existing v2 folder names.
fn owns_workspace_leaf(bot_id: &str, leaf: &std::ffi::OsStr) -> bool {
    let Some(name) = leaf.to_str() else { return false };
    let old_suffix = bot_id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(16).collect::<String>();
    (!old_suffix.is_empty() && name.ends_with(&format!("-{old_suffix}")))
        || name.ends_with(&format!("-{}", workspace_id_suffix(bot_id)))
}

/// Resolve a moved app container only when its managed counterpart actually
/// exists. Never create a replacement for unavailable Bot documents.
pub fn existing_bot_workspace(bots_root: &Path, bot: &BotRecord) -> Result<PathBuf, String> {
    let current = Path::new(&bot.workspace_path);
    #[cfg(target_os = "ios")]
    if let (Some(saved), Some(app)) = (crate::ios_workspace::bot_app_root(current), bots_root.parent()) {
        // iOS can deny even stat() outside the current container. Do not probe
        // the previous sandbox or search for directories by the Bot's display name.
        if saved != app && bots_root.ends_with("bots") && crate::ios_workspace::is_app_root(app) {
            if let Some(leaf) = current.file_name().filter(|name| owns_workspace_leaf(&bot.id, name)) {
                let moved = bots_root.join(leaf);
                if workspace_exists(bots_root)? && workspace_exists(&moved)? {
                    return Ok(moved);
                }
            }
            return Err("workspace_unavailable".into());
        }
    }
    if !current.as_os_str().is_empty() && workspace_exists(current)? {
        return Ok(current.to_owned());
    }
    if current.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new("bots")) {
        let target = default_bot_workspace_path(bots_root, &bot.id, &bot.name);
        if let Some(leaf) = current.file_name() {
            let moved = bots_root.join(leaf);
            if owns_workspace_leaf(&bot.id, leaf) && moved != current && workspace_exists(&moved)? {
                return Ok(moved);
            }
        }
        if target != current && workspace_exists(&target)? {
            return Ok(target);
        }
    }
    Err(format!("bot workspace is unavailable: {}", current.display()))
}

fn workspace_exists(workspace: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(workspace) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(format!("refusing invalid bot workspace: {}", workspace.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("failed to inspect bot workspace {}: {e}", workspace.display())),
    }
}

pub fn ensure_writable_bot_workspace(
    store: &Store,
    bots_root: &Path,
    bot: &mut BotRecord,
) -> Result<PathBuf, String> {
    let resolved = existing_bot_workspace(bots_root, bot)?;
    // Opening an existing workspace must not re-seed documents removed by
    // the user. In particular, absence is the empty base for an editor CAS.
    validate_workspace_documents(&resolved)?;
    if resolved != Path::new(&bot.workspace_path) {
        let moved = resolved.to_string_lossy().into_owned();
        *bot = store.with_write_tx(|tx| {
            let mut current = tx.get_module_record::<BotRecord>(KIND_BOT, &bot.id)?
                .filter(|row| row == bot)
                .ok_or_else(|| nola_store::StoreError::Conflict("Bot workspace changed".into()))?;
            // Relocation changes the container, not the logical settings the
            // user loaded. Do not invalidate a companion settings save.
            current.workspace_path = moved;
            tx.put_module_record(KIND_BOT, &current.id, &current)?;
            Ok(current)
        }).map_err(|e| e.to_string())?;
    }
    Ok(resolved)
}

fn validate_workspace_documents(workspace: &Path) -> Result<Vec<BotDocKind>, String> {
    let mut missing = Vec::new();
    for kind in [BotDocKind::Soul, BotDocKind::Agents, BotDocKind::Memory] {
        if !regular_document_exists(&workspace.join(kind.filename()))? {
            missing.push(kind);
        }
    }
    Ok(missing)
}

/// Never overwrite an existing document, including empty user edits. Validate
/// all three paths before seeding so a rejected workspace is left untouched.
pub fn ensure_bot_workspace_files(
    workspace: &Path,
    name: &str,
    description: &str,
) -> Result<(), String> {
    if !workspace_exists(workspace)? {
        fs::create_dir_all(workspace)
            .map_err(|e| format!("failed to create bot workspace {}: {e}", workspace.display()))?;
    }
    let missing = validate_workspace_documents(workspace)?;
    if missing.is_empty() {
        return Ok(());
    }
    let _lock = lock_bot_docs(workspace)?;
    for kind in missing {
        let path = workspace.join(kind.filename());
        if regular_document_exists(&path)? {
            continue;
        }
        let content = match kind {
            BotDocKind::Soul => initial_soul_md(name, description),
            BotDocKind::Agents => initial_agents_md(name),
            BotDocKind::Memory => initial_memory_md(name),
        };
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)
            .map_err(|e| format!("failed to create {}: {e}", path.display()))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("failed to initialize {}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn read_bot_doc(workspace: &Path, kind: BotDocKind) -> Result<String, String> {
    if !workspace_exists(workspace)? {
        return Err(format!("bot workspace is unavailable: {}", workspace.display()));
    }
    let path = workspace.join(kind.filename());
    regular_document_exists(&path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match options.open(&path) {
        Ok(file) => {
            if !file.metadata().map_err(|e| e.to_string())?.is_file() {
                return Err(format!("refusing non-regular bot document: {}", path.display()));
            }
            let mut bytes = Vec::new();
            file.take(MAX_BOT_DOC_BYTES as u64 + 1)
                .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_BOT_DOC_BYTES {
                return Err(format!("{} exceeds maximum size", kind.filename()));
            }
            String::from_utf8(bytes).map_err(|e| e.to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("failed to read {}: {e}", path.display())),
    }
}

/// Lock a stable object, not the document inode replaced by an atomic save.
/// Other Nola processes may append memory while an editor has the file open.
fn lock_bot_docs(workspace: &Path) -> Result<fs::File, String> {
    if !workspace_exists(workspace)? {
        return Err(format!("bot workspace is unavailable: {}", workspace.display()));
    }
    #[cfg(unix)]
    let lock = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(workspace)
    };
    #[cfg(windows)]
    let lock = {
        let path = workspace.join(".nola-bot-docs.lock");
        regular_document_exists(&path)?;
        OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
    };
    let lock = lock.map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => return Err(format!("failed to lock bot workspace: {e}")),
        }
    }
}

fn replace_doc_locked(workspace: &Path, kind: BotDocKind, content: &str) -> Result<(), String> {
    if content.len() > MAX_BOT_DOC_BYTES {
        return Err(format!(
            "{} exceeds maximum size ({} bytes)",
            kind.filename(),
            MAX_BOT_DOC_BYTES
        ));
    }
    let path = workspace.join(kind.filename());
    regular_document_exists(&path)?;
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.permissions().readonly()) {
        return Err(format!("refusing read-only bot document: {}", path.display()));
    }
    nola_store::atomic_write_restricted(&path, content.as_bytes())
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// An exact content precondition preserves edits made since a client loaded a
/// document. Retrying an already committed save is safe after a lost reply.
pub fn compare_and_write_bot_doc(
    workspace: &Path,
    kind: BotDocKind,
    content: &str,
    expected: Option<&str>,
) -> Result<bool, String> {
    let _lock = lock_bot_docs(workspace)?;
    if let Some(expected) = expected {
        let current = read_bot_doc(workspace, kind)?;
        if current == content {
            return Ok(true);
        }
        if current != expected {
            return Ok(false);
        }
    }
    replace_doc_locked(workspace, kind, content)?;
    Ok(true)
}

pub fn write_bot_doc(workspace: &Path, kind: BotDocKind, content: &str) -> Result<(), String> {
    compare_and_write_bot_doc(workspace, kind, content, None).map(|_| ())
}

pub fn append_bot_memory(workspace: &Path, entry: &str) -> Result<String, String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Err("memory entry must not be empty".into());
    }
    let _lock = lock_bot_docs(workspace)?;
    let existing = read_bot_doc(workspace, BotDocKind::Memory)?;
    let timestamp = Utc::now().format("%Y-%m-%d %H:%M UTC");
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("\n- [{timestamp}] {trimmed}\n"));
    replace_doc_locked(workspace, BotDocKind::Memory, &updated)?;
    Ok(updated)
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
    try_list_bots_filtered(store, mobile_only, tag).unwrap_or_default()
}

pub fn try_list_bots_filtered(
    store: &Store, mobile_only: bool, tag: Option<&str>,
) -> Result<Vec<BotRecord>, nola_store::StoreError> {
    let tag_filter = tag.map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase);
    Ok(store
        .list_module_records::<BotRecord>(KIND_BOT)?
        .into_iter()
        .map(BotRecord::up_to_date)
        .filter(|b| !mobile_only || (b.enabled && b.mobile_accessible))
        .filter(|b| {
            tag_filter
                .as_ref()
                .is_none_or(|needle| b.tags.iter().any(|t| t.to_ascii_lowercase() == *needle))
        })
        .collect())
}

/// The durable binding lives in conversation metadata. Settings alone must
/// never grant the workspace tool access to a different Bot.
pub fn metadata_bot_id(meta: &Value) -> Option<&str> {
    ["botId", "bot_id"].into_iter().find_map(|key| {
        meta.get(key)?.as_str().map(str::trim).filter(|id| !id.is_empty())
    })
}

pub fn get_bot(store: &Store, bot_id: &str) -> Option<BotRecord> {
    try_get_bot(store, bot_id).ok().flatten()
}

pub fn try_get_bot(store: &Store, bot_id: &str) -> Result<Option<BotRecord>, nola_store::StoreError> {
    Ok(store.get_module_record(KIND_BOT, bot_id)?.map(BotRecord::up_to_date))
}

/// Merge and write against the same record. No transaction is held while a
/// network drive or a mobile document directory may block on filesystem IO.
pub fn upsert_bot_from_snapshot(
    store: &Store,
    bots_root: &Path,
    mut record: BotRecord,
    previous: Option<&BotRecord>,
) -> Result<Option<(BotRecord, BotWorkspaceDocs)>, String> {
    let trimmed_name = record.name.trim().to_string();
    if trimmed_name.is_empty() {
        return Err("bot name must not be empty".into());
    }
    record.name = trimmed_name;
    record = record.up_to_date();
    if let Some(profile) = &record.permission_profile {
        record.permission_profile = Some(nola_types::PermissionProfile::parse_strict(profile)?.as_str().into());
    }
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
    let mut initialize = true;
    if let Some(existing) = previous {
        if record.created_at_ms == 0 {
            record.created_at_ms = existing.created_at_ms;
        }
        if record.workspace_path.trim().is_empty() || record.workspace_path == existing.workspace_path {
            record.workspace_path = existing_bot_workspace(bots_root, existing)?.to_string_lossy().into_owned();
            initialize = false;
        } else if let Ok(resolved) = existing_bot_workspace(bots_root, existing) {
            initialize = resolved != Path::new(&record.workspace_path);
        }
    }
    if record.created_at_ms == 0 {
        record.created_at_ms = now;
    }
    // Use the existing v2 edit timestamp as an optional optimistic revision.
    // Two commits in the same millisecond must receive distinct values.
    record.updated_at_ms = match previous {
        Some(bot) => now.max(bot.updated_at_ms.checked_add(1).ok_or("invalid bot timestamp")?),
        None => now,
    };
    if record.workspace_path.trim().is_empty() {
        let ws = default_bot_workspace_path(bots_root, &record.id, &record.name);
        record.workspace_path = ws.to_string_lossy().into_owned();
    }
    let ws_path = PathBuf::from(&record.workspace_path);
    if initialize {
        ensure_bot_workspace_files(&ws_path, &record.name, &record.description)?;
    }
    let docs = try_read_bot_workspace_docs(&ws_path)?;
    let written = store.with_write_tx(|tx| {
        let current = tx.get_module_record(KIND_BOT, &record.id)?.map(BotRecord::up_to_date);
        if current.as_ref() != previous { return Ok(false); }
        tx.put_module_record(KIND_BOT, &record.id, &record)?;
        Ok(true)
    }).map_err(|e| e.to_string())?;
    if !written { return Ok(None); }
    Ok(Some((record, docs)))
}

pub fn delete_bot(store: &Store, bot_id: &str) -> Result<bool, String> {
    store.with_write_tx(|tx| {
        tx.clear_bot_contexts(bot_id)?;
        tx.delete_module_record(KIND_BOT, bot_id)
    }).map_err(|e| e.to_string())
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

        let session_bound_bot_id = self.suite.store.get_kv(&format!("conv_meta:{}", ctx.session_id))
            .ok().flatten().and_then(|v| metadata_bot_id(&v).map(str::to_owned));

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
        } else if list_bots(&self.suite.store).iter().any(|bot| Path::new(&bot.workspace_path) == ctx.workspace_root) {
            ctx.workspace_root.clone()
        } else {
            // An ordinary project is not a Bot: never leave a memory.md in it.
            return err_tool("bot_required", "This conversation has no Bot. Use memory_save for long-term memory.");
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
                let Some(content) = args.get("content").and_then(Value::as_str) else {
                    return err_tool("invalid_argument", "Provide the complete replacement text for memory.md.");
                };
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
