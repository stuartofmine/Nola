// SPDX-License-Identifier: Apache-2.0
//! Long-term FTS5 Memory v2 (typed owner/scope/kind/confidence/importance/sensitivity/provenance,
//! LLM-backed atomic extraction & consolidation with offline fallback), Codebase Memory snapshot,
//! and post-compaction `conversation_recall` tool backed by `events_fts` & `read_event_range`.

use std::process::Command;
use std::sync::Arc;

use nola_llm::LlmClient;
use nola_store::{bilingual_jaccard, Store};
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    estimate_text_tokens, new_id, now_ms, CapabilityDomain, FrozenSystemBlock, HistoryMessage,
    MemoryItem, ModelRouteConfig, StructuredModelRequest, ToolExecutionResult, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tool_helpers::{deferred_spec, err_tool, ok_json, ok_val, unsupported_action, Args};
use crate::ModulesSuite;

pub const KIND_MEMORY_META: &str = "memory_meta";

/// Typed owner for a Memory v2 record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOwner {
    #[default]
    User,
    Assistant,
    Workspace,
    System,
}

impl MemoryOwner {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "workspace" => Some(Self::Workspace),
            "system" => Some(Self::System),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Workspace => "workspace",
            Self::System => "system",
        }
    }
}

/// Typed scope for a Memory v2 record (`global` | `workspace:<id>` | `conversation:<id>` | `turn:<id>` | `custom:<name>`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MemoryScope {
    #[default]
    Global,
    Workspace(String),
    Conversation(String),
    Turn(String),
    Custom(String),
}

impl MemoryScope {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("global") {
            return Self::Global;
        }
        if let Some(rest) = trimmed.strip_prefix("workspace:") {
            return Self::Workspace(rest.trim().to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("conversation:") {
            return Self::Conversation(rest.trim().to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("turn:") {
            return Self::Turn(rest.trim().to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("custom:") {
            return Self::Custom(rest.trim().to_string());
        }
        Self::Custom(trimmed.to_string())
    }

    pub fn as_string(&self) -> String {
        match self {
            Self::Global => "global".to_string(),
            Self::Workspace(id) => format!("workspace:{id}"),
            Self::Conversation(id) => format!("conversation:{id}"),
            Self::Turn(id) => format!("turn:{id}"),
            Self::Custom(name) => format!("custom:{name}"),
        }
    }
}

impl Serialize for MemoryScope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_string())
    }
}

impl<'de> Deserialize<'de> for MemoryScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::parse(&s))
    }
}

/// Semantic kind of memory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    #[default]
    Fact,
    Preference,
    Procedure,
    Episode,
    Decision,
}

impl MemoryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fact" => Some(Self::Fact),
            "preference" => Some(Self::Preference),
            "procedure" => Some(Self::Procedure),
            "episode" => Some(Self::Episode),
            "decision" => Some(Self::Decision),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Procedure => "procedure",
            Self::Episode => "episode",
            Self::Decision => "decision",
        }
    }
}

/// Privacy sensitivity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySensitivity {
    #[default]
    Normal,
    Sensitive,
}

impl MemorySensitivity {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "sensitive" => Some(Self::Sensitive),
            _ => None,
        }
    }
}

/// Provenance tracking where a memory originated and what prior entries it superseded.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MemoryProvenance {
    #[serde(default = "default_provenance_source")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
}

fn default_provenance_source() -> String {
    "explicit".to_string()
}

fn default_unit_score() -> f32 {
    0.8
}

/// Sidecar Memory v2/v3 metadata persisted alongside `MemoryItem` in `module_records("memory_meta")`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryMetadata {
    #[serde(default)]
    pub owner: MemoryOwner,
    #[serde(default)]
    pub scope: MemoryScope,
    #[serde(default)]
    pub kind: MemoryKind,
    #[serde(default = "default_unit_score")]
    pub confidence: f32,
    #[serde(default = "default_unit_score")]
    pub importance: f32,
    #[serde(default)]
    pub sensitivity: MemorySensitivity,
    #[serde(default)]
    pub provenance: MemoryProvenance,
    #[serde(default)]
    pub access_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_accessed_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_ms: Option<i64>,
    #[serde(default)]
    pub core_profile: bool,
}

impl Default for MemoryMetadata {
    fn default() -> Self {
        Self {
            owner: MemoryOwner::User,
            scope: MemoryScope::Global,
            kind: MemoryKind::Fact,
            confidence: 0.8,
            importance: 0.5,
            sensitivity: MemorySensitivity::Normal,
            provenance: MemoryProvenance::default(),
            access_count: 0,
            last_accessed_ms: None,
            superseded_by: None,
            pinned: false,
            entity: None,
            valid_from_ms: None,
            valid_until_ms: None,
            core_profile: false,
        }
    }
}

/// Enriched Memory v2/v3 view flattening the canonical `MemoryItem` with typed metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecordV2 {
    #[serde(flatten)]
    pub item: MemoryItem,
    pub owner: MemoryOwner,
    pub scope: MemoryScope,
    pub kind: MemoryKind,
    pub confidence: f32,
    pub importance: f32,
    pub sensitivity: MemorySensitivity,
    pub provenance: MemoryProvenance,
    #[serde(default)]
    pub access_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_accessed_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_ms: Option<i64>,
    #[serde(default)]
    pub core_profile: bool,
}

impl MemoryRecordV2 {
    pub fn from_parts(item: MemoryItem, meta: MemoryMetadata) -> Self {
        Self {
            item,
            owner: meta.owner,
            scope: meta.scope,
            kind: meta.kind,
            confidence: meta.confidence.clamp(0.0, 1.0),
            importance: meta.importance.clamp(0.0, 1.0),
            sensitivity: meta.sensitivity,
            provenance: meta.provenance,
            access_count: meta.access_count,
            last_accessed_ms: meta.last_accessed_ms,
            superseded_by: meta.superseded_by,
            pinned: meta.pinned,
            entity: meta.entity,
            valid_from_ms: meta.valid_from_ms,
            valid_until_ms: meta.valid_until_ms,
            core_profile: meta.core_profile,
        }
    }

    pub fn metadata(&self) -> MemoryMetadata {
        MemoryMetadata {
            owner: self.owner,
            scope: self.scope.clone(),
            kind: self.kind,
            confidence: self.confidence,
            importance: self.importance,
            sensitivity: self.sensitivity,
            provenance: self.provenance.clone(),
            access_count: self.access_count,
            last_accessed_ms: self.last_accessed_ms,
            superseded_by: self.superseded_by.clone(),
            pinned: self.pinned,
            entity: self.entity.clone(),
            valid_from_ms: self.valid_from_ms,
            valid_until_ms: self.valid_until_ms,
            core_profile: self.core_profile,
        }
    }
}

/// Optional filter criteria for Memory v2/v3 searches.
#[derive(Debug, Clone, Default)]
pub struct MemorySearchFilter {
    pub namespace: Option<String>,
    pub owner: Option<MemoryOwner>,
    pub scope: Option<MemoryScope>,
    pub kind: Option<MemoryKind>,
    pub sensitivity: Option<MemorySensitivity>,
    pub min_confidence: Option<f32>,
    pub min_importance: Option<f32>,
    pub exclude_sensitive: bool,
    pub include_superseded: bool,
    pub min_relevance: Option<f64>,
}

/// Persist a Memory v2/v3 record (`MemoryItem` in FTS5 + `MemoryMetadata` sidecar).
/// Automatically marks any older IDs listed in `meta.provenance.supersedes` with
/// `superseded_by = Some(item.id)` so outdated/contradicted facts never pollute recall.
pub fn save_memory_v2(
    store: &Store,
    item: MemoryItem,
    mut meta: MemoryMetadata,
) -> Result<MemoryRecordV2, nola_store::StoreError> {
    meta.confidence = meta.confidence.clamp(0.0, 1.0);
    meta.importance = meta.importance.clamp(0.0, 1.0);
    // A freshly written/revised record is active, never superseded by itself.
    meta.superseded_by = None;
    if meta.valid_from_ms.is_none() {
        meta.valid_from_ms = Some(item.created_at_ms);
    }
    let now_ts = item.updated_at_ms.max(now_ms());
    let superseded_targets: Vec<String> = meta
        .provenance
        .supersedes
        .iter()
        .filter(|old_id| old_id.as_str() != item.id.as_str())
        .cloned()
        .collect();
    store.upsert_memory(&item)?;
    store.put_module_record(KIND_MEMORY_META, &item.id, &meta)?;
    for old_id in superseded_targets {
        let mut old_meta = load_memory_metadata(store, &old_id);
        old_meta.superseded_by = Some(item.id.clone());
        if old_meta.valid_until_ms.is_none() {
            old_meta.valid_until_ms = Some(now_ts);
        }
        let _ = store.put_module_record(KIND_MEMORY_META, &old_id, &old_meta);
    }
    Ok(MemoryRecordV2::from_parts(item, meta))
}

/// Load typed `MemoryMetadata` for a stored memory ID (defaulting cleanly for legacy rows).
pub fn load_memory_metadata(store: &Store, id: &str) -> MemoryMetadata {
    store
        .get_module_record::<MemoryMetadata>(KIND_MEMORY_META, id)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Composite Memory v3 ranking score combining bilingual lexical relevance, recency half-life
/// decay (45 days, bypassed when `pinned`), importance, confidence, and access frequency boost.
pub fn score_memory_record(
    item: &MemoryItem,
    meta: &MemoryMetadata,
    lexical_relevance: f64,
    now_epoch_ms: i64,
) -> f64 {
    let age_days = ((now_epoch_ms.saturating_sub(item.updated_at_ms)).max(0) as f64)
        / 86_400_000.0;
    let recency = if meta.pinned {
        1.0
    } else {
        0.45 + 0.55 * 0.5_f64.powf(age_days / 45.0)
    };
    let importance = 0.65 + 0.55 * (meta.importance.clamp(0.0, 1.0) as f64);
    let confidence = 0.55 + 0.45 * (meta.confidence.clamp(0.0, 1.0) as f64);
    let access_boost = (1.0 + ((meta.access_count as f64) + 1.0).ln() * 0.08).min(1.25);
    let pin_boost = if meta.pinned { 1.20 } else { 1.0 };
    lexical_relevance * recency * importance * confidence * access_boost * pin_boost
}

/// Search Memory v2/v3 entries using bilingual hybrid search (FTS5 BM25 + CJK 2-grams),
/// multi-factor ranking (relevance × recency × importance × confidence × access_boost),
/// superseded filtering, and optional privacy/metadata filters.
pub fn search_memory_v2(
    store: &Store,
    query: &str,
    filter: &MemorySearchFilter,
    limit: usize,
) -> Result<Vec<MemoryRecordV2>, nola_store::StoreError> {
    let fetch_limit = limit.saturating_mul(5).clamp(25, 250);
    let ns_arr = filter.namespace.as_deref().map(|n| [n]);
    let raw = store.search_memory_scored(
        query,
        ns_arr.as_ref().map(|a| a.as_slice()),
        fetch_limit,
    )?;
    let now = now_ms();
    let min_rel = filter.min_relevance.unwrap_or(0.0);
    let mut ranked: Vec<(MemoryRecordV2, f64)> = Vec::new();
    for (item, rel) in raw {
        if rel < min_rel {
            continue;
        }
        let meta = load_memory_metadata(store, &item.id);
        if !filter.include_superseded && meta.superseded_by.is_some() {
            continue;
        }
        if filter.exclude_sensitive && meta.sensitivity == MemorySensitivity::Sensitive {
            continue;
        }
        if let Some(owner) = filter.owner {
            if meta.owner != owner {
                continue;
            }
        }
        if let Some(ref scope) = filter.scope {
            if &meta.scope != scope {
                continue;
            }
        }
        if let Some(kind) = filter.kind {
            if meta.kind != kind {
                continue;
            }
        }
        if let Some(sens) = filter.sensitivity {
            if meta.sensitivity != sens {
                continue;
            }
        }
        if let Some(min_conf) = filter.min_confidence {
            if meta.confidence < min_conf {
                continue;
            }
        }
        if let Some(min_imp) = filter.min_importance {
            if meta.importance < min_imp {
                continue;
            }
        }
        let score = score_memory_record(&item, &meta, rel, now);
        ranked.push((MemoryRecordV2::from_parts(item, meta), score));
    }
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.item.updated_at_ms.cmp(&a.0.item.updated_at_ms))
    });
    ranked.truncate(limit.max(1));
    Ok(ranked.into_iter().map(|(rec, _)| rec).collect())
}

/// Unified, token-budgeted, privacy-aware memory recall across multiple namespaces
/// (including `default`, workspace, session, and `intelligence:memory`).
/// Automatically records `access_count` / `last_accessed_ms` for recalled hits.
pub fn recall_memories_budgeted(
    store: &Store,
    query: &str,
    namespaces: &[&str],
    max_items: usize,
    max_tokens: usize,
    min_relevance: f64,
    exclude_sensitive: bool,
) -> Result<Vec<MemoryRecordV2>, nola_store::StoreError> {
    if query.trim().is_empty() || max_items == 0 || max_tokens == 0 {
        return Ok(Vec::new());
    }
    let fetch_limit = max_items.saturating_mul(6).clamp(24, 150);
    let raw = store.search_memory_scored(query, Some(namespaces), fetch_limit)?;
    let now = now_ms();
    let mut ranked: Vec<(MemoryRecordV2, f64)> = Vec::new();
    for (item, rel) in raw {
        if rel < min_relevance {
            continue;
        }
        if item.namespace == "code_memory" || item.tags.iter().any(|t| t == "code_memory") {
            continue;
        }
        let meta = load_memory_metadata(store, &item.id);
        if meta.superseded_by.is_some() {
            continue;
        }
        if exclude_sensitive && meta.sensitivity == MemorySensitivity::Sensitive {
            continue;
        }
        if meta.confidence < 0.35 {
            continue;
        }
        let score = score_memory_record(&item, &meta, rel, now);
        ranked.push((MemoryRecordV2::from_parts(item, meta), score));
    }
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.item.updated_at_ms.cmp(&a.0.item.updated_at_ms))
    });

    let mut out = Vec::new();
    let mut used_tokens = 0usize;
    for (mut rec, _) in ranked {
        if out.len() >= max_items {
            break;
        }
        let line_tokens =
            estimate_text_tokens(&rec.item.title) + estimate_text_tokens(&rec.item.content) + 12;
        if !out.is_empty() && used_tokens.saturating_add(line_tokens) > max_tokens {
            continue;
        }
        used_tokens = used_tokens.saturating_add(line_tokens);
        rec.access_count = rec.access_count.saturating_add(1);
        rec.last_accessed_ms = Some(now);
        let _ = store.put_module_record(KIND_MEMORY_META, &rec.item.id, &rec.metadata());
        out.push(rec);
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct ExtractedFactDraft {
    title: String,
    content: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    confidence: Option<f32>,
    #[serde(default)]
    importance: Option<f32>,
    #[serde(default)]
    sensitivity: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

fn token_jaccard(a: &str, b: &str) -> f32 {
    bilingual_jaccard(a, b)
}

fn parse_extracted_facts_json(raw: &str) -> Option<Vec<ExtractedFactDraft>> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim().trim_end_matches("```").trim())
        .unwrap_or(trimmed);

    if let Ok(arr) = serde_json::from_str::<Vec<ExtractedFactDraft>>(stripped) {
        return Some(arr);
    }
    if let Ok(val) = serde_json::from_str::<Value>(stripped) {
        if let Some(items) = val.get("facts").or_else(|| val.get("memories")) {
            if let Ok(arr) = serde_json::from_value::<Vec<ExtractedFactDraft>>(items.clone()) {
                return Some(arr);
            }
        }
    }
    if let (Some(start), Some(end)) = (stripped.find('['), stripped.rfind(']')) {
        if end > start {
            if let Ok(arr) = serde_json::from_str::<Vec<ExtractedFactDraft>>(&stripped[start..=end])
            {
                return Some(arr);
            }
        }
    }
    None
}

/// Hard security filter preventing API keys, private keys, OTP codes, and password-reset
/// tokens from ever being persisted into long-term memory.
pub fn is_sensitive_credential_memory(title: &str, content: &str) -> bool {
    let combined = format!("{title}\n{content}");
    let lower = combined.to_ascii_lowercase();
    if combined.contains("BEGIN PRIVATE KEY")
        || combined.contains("BEGIN RSA PRIVATE KEY")
        || combined.contains("BEGIN OPENSSH PRIVATE KEY")
    {
        return true;
    }
    for prefix in ["sk-proj-", "sk-ant-", "ghp_", "gho_", "github_pat_", "aiza", "akia"] {
        if lower.contains(prefix) {
            return true;
        }
    }
    if regex::Regex::new(r"\bsk-[A-Za-z0-9_-]{20,}\b")
        .map(|re| re.is_match(&combined))
        .unwrap_or(false)
    {
        return true;
    }
    const BLOCKED_AUTH_PHRASES: &[&str] = &[
        "one-time passcode",
        "one-time password",
        "verification code is",
        "reset-password?token=",
        "password_reset?token=",
        "magic-link?token=",
        "验证码是",
        "验证码为",
        "动态码是",
        "一次性密码",
    ];
    BLOCKED_AUTH_PHRASES.iter().any(|p| lower.contains(p))
}

/// Build the compact L0 `<user_core_profile>` frozen block (`<= max_tokens`, default ~400 tokens)
/// from pinned, `core_profile`, and highest-importance active User/Workspace memories.
/// Strictly excludes `Sensitive` memories when `exclude_sensitive` is true (external cloud routes).
pub fn build_core_profile_block(
    store: &Store,
    workspace_id: Option<&str>,
    exclude_sensitive: bool,
    max_tokens: usize,
) -> Option<(String, Vec<MemoryRecordV2>)> {
    let budget = max_tokens.clamp(120, 800);
    let items = store.search_memory("", None, 200).ok()?;
    let mut candidates: Vec<(MemoryRecordV2, f64)> = Vec::new();
    for item in items {
        let meta = load_memory_metadata(store, &item.id);
        if meta.superseded_by.is_some() || meta.valid_until_ms.is_some() {
            continue;
        }
        if exclude_sensitive && meta.sensitivity == MemorySensitivity::Sensitive {
            continue;
        }
        let in_scope = match &meta.scope {
            MemoryScope::Global => true,
            MemoryScope::Workspace(ws) => workspace_id.is_some_and(|w| w == ws),
            _ => meta.pinned || meta.core_profile,
        };
        if !in_scope {
            continue;
        }
        let qualifies = meta.pinned
            || meta.core_profile
            || (matches!(meta.kind, MemoryKind::Preference | MemoryKind::Procedure | MemoryKind::Fact)
                && meta.importance >= 0.75
                && meta.confidence >= 0.75);
        if !qualifies {
            continue;
        }
        let priority = (if meta.pinned { 3.0 } else { 0.0 })
            + (if meta.core_profile { 2.0 } else { 0.0 })
            + (meta.importance as f64) * 1.5
            + (meta.confidence as f64)
            + ((meta.access_count as f64) + 1.0).ln() * 0.25;
        candidates.push((MemoryRecordV2::from_parts(item, meta), priority));
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.item.updated_at_ms.cmp(&a.0.item.updated_at_ms))
    });

    let mut lines = Vec::new();
    let mut included = Vec::new();
    let mut used_tokens = 20usize;
    for (rec, _) in candidates.into_iter().take(16) {
        let kind_tag = rec.kind.as_str();
        let line = format!("- [{kind_tag}] {}: {}", rec.item.title, rec.item.content);
        let cost = estimate_text_tokens(&line) + 2;
        if used_tokens + cost > budget {
            continue;
        }
        used_tokens += cost;
        lines.push(line);
        included.push(rec);
    }
    if lines.is_empty() {
        return None;
    }
    let block = format!(
        "<user_core_profile>\nStable user profile & preferences (frozen for this session):\n{}\n</user_core_profile>",
        lines.join("\n")
    );
    Some((block, included))
}

/// Return the full bi-temporal history chain (`supersedes` ancestors + target + `superseded_by` descendants).
pub fn get_memory_history_chain(store: &Store, id: &str) -> Vec<MemoryRecordV2> {
    let by_id: std::collections::HashMap<String, MemoryItem> = store
        .search_memory("", None, 2000)
        .unwrap_or_default()
        .into_iter()
        .map(|it| (it.id.clone(), it))
        .collect();
    let mut visited = std::collections::HashSet::new();
    let mut chain = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(id.to_string());

    while let Some(cur_id) = queue.pop_front() {
        if !visited.insert(cur_id.clone()) || chain.len() >= 32 {
            continue;
        }
        let Some(item) = by_id.get(&cur_id).cloned() else {
            continue;
        };
        let meta = load_memory_metadata(store, &cur_id);
        for older in &meta.provenance.supersedes {
            if !visited.contains(older) {
                queue.push_back(older.clone());
            }
        }
        if let Some(newer) = &meta.superseded_by {
            if !visited.contains(newer) {
                queue.push_back(newer.clone());
            }
        }
        chain.push(MemoryRecordV2::from_parts(item, meta));
    }
    chain.sort_by_key(|r| r.item.created_at_ms);
    chain
}

/// Result summary from `MemoryConsolidator::run_sleep_consolidation`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SleepConsolidationReport {
    pub backfilled_embeddings: usize,
    pub merged_duplicates: usize,
    pub promoted_core_profile: usize,
}

fn consolidate_fact(
    store: &Store,
    namespace: &str,
    session_id: &str,
    source: &str,
    draft: ExtractedFactDraft,
) -> Result<Option<MemoryRecordV2>, String> {
    if is_sensitive_credential_memory(&draft.title, &draft.content) {
        return Ok(None);
    }
    let title = nola_llm::PrivacyRedactor::redact_text(draft.title.trim());
    let content = nola_llm::PrivacyRedactor::redact_text(draft.content.trim());
    if title.is_empty() || content.is_empty() {
        return Ok(None);
    }
    let ts = now_ms();
    let ns_slice = [namespace];
    let existing = store
        .hybrid_search_memories_rrf(Some(&ns_slice), &format!("{title} {content}"), None, 8)
        .unwrap_or_default();
    let mut update_same_id: Option<String> = None;
    let mut created_at_ms = ts;
    let mut supersedes = Vec::new();
    for (cand, _rrf_score) in existing {
        let cand_meta = load_memory_metadata(store, &cand.id);
        if cand_meta.superseded_by.is_some() || cand_meta.valid_until_ms.is_some() {
            continue;
        }
        let title_match = cand.title.trim().eq_ignore_ascii_case(title.trim());
        let sim = token_jaccard(
            &format!("{} {}", cand.title, cand.content),
            &format!("{title} {content}"),
        );
        let title_sim = token_jaccard(&cand.title, &title);
        if sim >= 0.85 && cand.content.trim().eq_ignore_ascii_case(content.trim()) {
            // Exact/near-exact NOOP duplicate — keep existing untouched
            return Ok(Some(MemoryRecordV2::from_parts(cand, cand_meta)));
        }
        if title_match || title_sim >= 0.72 {
            // Same slot/title with new/contradicting content -> true bi-temporal SUPERSEDE
            // (new ID, old record preserved with `superseded_by` + `valid_until_ms`!)
            supersedes.push(cand.id);
            break;
        }
        if sim >= 0.55 {
            // Enrichment / refinement of the same fact -> UPDATE in place
            update_same_id = Some(cand.id.clone());
            created_at_ms = cand.created_at_ms;
            break;
        }
    }

    let mut tags = draft.tags;
    if !tags.iter().any(|t| t == "consolidated") {
        tags.push("consolidated".into());
    }
    let item = MemoryItem {
        id: update_same_id.unwrap_or_else(new_id),
        namespace: namespace.to_string(),
        title: title.chars().take(120).collect(),
        content: content.chars().take(1_200).collect(),
        tags,
        created_at_ms,
        updated_at_ms: ts,
    };
    let meta = MemoryMetadata {
        owner: draft
            .owner
            .as_deref()
            .and_then(MemoryOwner::parse)
            .unwrap_or(MemoryOwner::User),
        scope: if session_id.trim().is_empty() {
            MemoryScope::Global
        } else {
            MemoryScope::Conversation(session_id.to_string())
        },
        kind: draft
            .kind
            .as_deref()
            .and_then(MemoryKind::parse)
            .unwrap_or(MemoryKind::Fact),
        confidence: draft.confidence.unwrap_or(0.8).clamp(0.0, 1.0),
        importance: draft.importance.unwrap_or(0.6).clamp(0.0, 1.0),
        sensitivity: draft
            .sensitivity
            .as_deref()
            .and_then(MemorySensitivity::parse)
            .unwrap_or(MemorySensitivity::Normal),
        provenance: MemoryProvenance {
            source: source.to_string(),
            session_id: (!session_id.trim().is_empty()).then(|| session_id.to_string()),
            turn_id: None,
            supersedes,
        },
        access_count: 0,
        last_accessed_ms: None,
        superseded_by: None,
        pinned: false,
        entity: None,
        valid_from_ms: Some(created_at_ms),
        valid_until_ms: None,
        core_profile: false,
    };
    save_memory_v2(store, item, meta)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn classify_bilingual_durable_signal(text: &str) -> Option<(&'static str, f32)> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("prefer")
        || lower.contains("always use")
        || lower.contains("never use")
        || lower.contains("remember that")
        || lower.contains("from now on")
        || text.contains("记住")
        || text.contains("偏好")
        || text.contains("以后都")
        || text.contains("统一使用")
        || text.contains("不要用")
        || text.contains("优先使用")
    {
        return Some(("preference", 0.85));
    }
    if lower.contains("decid")
        || lower.contains("we chose")
        || lower.contains("choose ")
        || lower.contains("architecture")
        || text.contains("决定")
        || text.contains("方案确定")
        || text.contains("采用")
    {
        return Some(("decision", 0.8));
    }
    if lower.contains("how to")
        || lower.contains("how should we")
        || lower.contains("steps")
        || lower.contains("workflow")
        || text.contains("步骤")
        || text.contains("流程")
        || text.contains("发布")
    {
        return Some(("procedure", 0.72));
    }
    None
}

fn deterministic_fallback_extract(
    user_prompt: &str,
    assistant_answer: &str,
) -> Vec<ExtractedFactDraft> {
    let clean_prompt = nola_llm::PrivacyRedactor::redact_text(user_prompt);
    let clean_answer = nola_llm::PrivacyRedactor::redact_text(assistant_answer.trim());
    if clean_answer.chars().count() < 40 {
        return Vec::new();
    }
    let title: String = clean_prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Session insight")
        .trim()
        .chars()
        .take(80)
        .collect();
    let (kind, importance) =
        classify_bilingual_durable_signal(&clean_prompt).unwrap_or(("fact", 0.6));
    vec![ExtractedFactDraft {
        title,
        content: clean_answer.chars().take(600).collect(),
        kind: Some(kind.into()),
        owner: Some("user".into()),
        confidence: Some(0.75),
        importance: Some(importance),
        sensitivity: Some("normal".into()),
        tags: vec!["auto_distilled".into()],
    }]
}

/// Background memory distillation & consolidation worker.
pub struct MemoryWorker;

impl MemoryWorker {
    /// Distill a completed turn into deduplicated Memory v2/v3 when it contains durable value.
    pub fn distill_turn(
        suite: &ModulesSuite,
        namespace: &str,
        user_prompt: &str,
        assistant_answer: &str,
    ) -> Result<Option<MemoryItem>, nola_store::StoreError> {
        let answer = assistant_answer.trim();
        if answer.chars().count() < 80 {
            return Ok(None);
        }
        let target_ns = if namespace.trim().is_empty() || namespace == "tui" {
            "default"
        } else {
            namespace
        };
        let drafts = deterministic_fallback_extract(user_prompt, answer);
        for draft in drafts.into_iter().take(1) {
            if let Ok(Some(rec)) =
                consolidate_fact(&suite.store, target_ns, "", "turn_distill", draft)
            {
                return Ok(Some(rec.item));
            }
        }
        Ok(None)
    }

    /// Pre-Compaction Memory Flush: deterministically harvest explicit durable preferences,
    /// constraints, and decisions from history messages right before Tier-2 compaction folds them,
    /// consolidating into long-term memory so key user directives survive lossy summarization.
    pub fn flush_before_compaction(
        store: &Store,
        namespace: &str,
        session_id: &str,
        messages: &[HistoryMessage],
    ) -> Result<Vec<MemoryRecordV2>, String> {
        let mut drafts = Vec::new();
        for msg in messages {
            let HistoryMessage::User { content, .. } = msg else {
                continue;
            };
            let trimmed = content.trim();
            if trimmed.starts_with("<compacted_history_summary>")
                || trimmed.chars().count() < 12
            {
                continue;
            }
            if let Some((kind, importance)) = classify_bilingual_durable_signal(trimmed) {
                let redacted = nola_llm::PrivacyRedactor::redact_text(trimmed);
                let title: String = redacted
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("User directive")
                    .trim()
                    .chars()
                    .take(80)
                    .collect();
                drafts.push(ExtractedFactDraft {
                    title,
                    content: redacted.chars().take(600).collect(),
                    kind: Some(kind.into()),
                    owner: Some("user".into()),
                    confidence: Some(0.85),
                    importance: Some(importance),
                    sensitivity: Some("normal".into()),
                    tags: vec!["pre_compaction_flush".into()],
                });
            }
        }
        let mut saved = Vec::new();
        for draft in drafts.into_iter().take(6) {
            if let Some(rec) =
                consolidate_fact(store, namespace, session_id, "pre_compaction_flush", draft)?
            {
                saved.push(rec);
            }
        }
        Ok(saved)
    }

    /// Extract atomic Memory v2 facts using an LLM route when available, deduplicating and
    /// superseding overlapping stored memories; falls back cleanly to deterministic redacted
    /// extraction when offline or if the LLM route is unavailable.
    pub fn extract_and_consolidate_with_llm(
        store: &Store,
        llm_route: Option<&ModelRouteConfig>,
        session_id: &str,
        user_prompt: &str,
        assistant_answer: &str,
    ) -> Result<Vec<MemoryRecordV2>, String> {
        let clean_prompt = nola_llm::PrivacyRedactor::redact_text(user_prompt);
        let clean_answer = nola_llm::PrivacyRedactor::redact_text(assistant_answer);
        let namespace = "default";

        let llm_drafts: Option<Vec<ExtractedFactDraft>> = llm_route.and_then(|route| {
            let client = LlmClient::new(30).ok()?;
            let req = StructuredModelRequest {
                frozen_system_prefix: vec![FrozenSystemBlock {
                    id: "memory_extractor".into(),
                    text: "Extract durable atomic facts, user preferences, decisions, or procedures from the exchange. Respond ONLY with a JSON array of objects containing keys: title, content, kind (fact|preference|procedure|episode|decision), owner (user|assistant|workspace|system), confidence (0..1), importance (0..1), sensitivity (normal|sensitive), tags (string array). Omit secrets or transient chatter."
                        .into(),
                }],
                prefix_stable_tools: Vec::new(),
                history: vec![HistoryMessage::User {
                    content: format!("USER:\n{clean_prompt}\n\nASSISTANT:\n{clean_answer}"),
                    media: Vec::new(),
                }],
                ephemeral_tail_reminders: Vec::new(),
                max_output_tokens: 1024,
                json_schema: None,
            };
            let resp = client.complete(route, &req, false, &mut |_| {}).ok()?;
            parse_extracted_facts_json(&resp.content)
        });

        let (source, drafts) = match llm_drafts {
            Some(list) => ("llm_consolidated", list),
            None => (
                "deterministic_fallback",
                deterministic_fallback_extract(&clean_prompt, &clean_answer),
            ),
        };

        let mut saved = Vec::new();
        for draft in drafts.into_iter().take(8) {
            if let Some(rec) = consolidate_fact(store, namespace, session_id, source, draft)? {
                saved.push(rec);
            }
        }
        Ok(saved)
    }

    /// Sleep-time background consolidation pass:
    /// 1. Backfills missing `memory_embeddings` vectors.
    /// 2. Merges near-duplicate active memories (keeping the newer/higher-importance record and
    ///    marking older duplicates `superseded_by` + `valid_until_ms`).
    /// 3. Promotes high-confidence, frequently-accessed preferences/procedures into L0 `core_profile`.
    pub fn run_sleep_consolidation(store: &Store) -> Result<SleepConsolidationReport, String> {
        let mut report = SleepConsolidationReport::default();
        report.backfilled_embeddings = store
            .backfill_missing_memory_embeddings()
            .map_err(|e| e.to_string())?;

        let items = store.search_memory("", None, 500).map_err(|e| e.to_string())?;
        let mut active: Vec<(MemoryItem, MemoryMetadata)> = items
            .into_iter()
            .map(|it| {
                let meta = load_memory_metadata(store, &it.id);
                (it, meta)
            })
            .filter(|(_, m)| m.superseded_by.is_none() && m.valid_until_ms.is_none())
            .collect();

        // Newest first so older duplicates get superseded by newer entries
        active.sort_by(|a, b| b.0.updated_at_ms.cmp(&a.0.updated_at_ms));
        let now_ts = now_ms();
        let mut superseded_ids = std::collections::HashSet::new();

        for i in 0..active.len() {
            if superseded_ids.contains(&active[i].0.id) {
                continue;
            }
            for j in (i + 1)..active.len() {
                if superseded_ids.contains(&active[j].0.id) {
                    continue;
                }
                if active[i].0.namespace != active[j].0.namespace || active[i].1.kind != active[j].1.kind {
                    continue;
                }
                let sim = token_jaccard(
                    &format!("{} {}", active[i].0.title, active[i].0.content),
                    &format!("{} {}", active[j].0.title, active[j].0.content),
                );
                if sim >= 0.72 {
                    let winner_id = active[i].0.id.clone();
                    let loser_id = active[j].0.id.clone();
                    let mut loser_meta = active[j].1.clone();
                    loser_meta.superseded_by = Some(winner_id.clone());
                    loser_meta.valid_until_ms = Some(now_ts);
                    let _ = store.put_module_record(KIND_MEMORY_META, &loser_id, &loser_meta);
                    let mut winner_meta = active[i].1.clone();
                    if !winner_meta.provenance.supersedes.contains(&loser_id) {
                        winner_meta.provenance.supersedes.push(loser_id.clone());
                        let _ = store.put_module_record(KIND_MEMORY_META, &winner_id, &winner_meta);
                    }
                    superseded_ids.insert(loser_id);
                    report.merged_duplicates += 1;
                }
            }
        }

        let mut core_count = active
            .iter()
            .filter(|(it, m)| !superseded_ids.contains(&it.id) && (m.core_profile || m.pinned))
            .count();
        for (it, meta) in &active {
            if core_count >= 12 {
                break;
            }
            if superseded_ids.contains(&it.id) || meta.core_profile || meta.pinned {
                continue;
            }
            if matches!(meta.kind, MemoryKind::Preference | MemoryKind::Procedure | MemoryKind::Fact)
                && meta.confidence >= 0.85
                && meta.importance >= 0.75
                && meta.access_count >= 3
            {
                let mut updated = meta.clone();
                updated.core_profile = true;
                if store
                    .put_module_record(KIND_MEMORY_META, &it.id, &updated)
                    .is_ok()
                {
                    core_count += 1;
                    report.promoted_core_profile += 1;
                }
            }
        }

        Ok(report)
    }
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(MemorySaveTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(MemorySearchTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(ConversationRecallTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(CodeMemorySummaryTool {
        suite: Arc::clone(suite),
    }));
}

struct MemorySaveTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for MemorySaveTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "memory_save",
            "Persist a durable fact, preference, procedure, episode, or decision into FTS5-indexed Memory v2.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "namespace": { "type": "string", "description": "Default 'default'" },
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "owner": { "type": "string", "enum": ["user", "assistant", "workspace", "system"] },
                    "scope": { "type": "string", "description": "global | workspace:<id> | conversation:<id> | turn:<id> | custom:<name>" },
                    "kind": { "type": "string", "enum": ["fact", "preference", "procedure", "episode", "decision"] },
                    "confidence": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "importance": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "sensitivity": { "type": "string", "enum": ["normal", "sensitive"] },
                    "provenance": { "description": "Source string or structured provenance object" },
                    "supersedes": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["title", "content"]
            }),
            CapabilityDomain::Memory,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let Some(content) = a.str_any_trimmed(&["content", "text", "value", "memory", "fact"]) else {
            return err_tool("missing_param", "missing 'content'");
        };
        let title = a
            .str_any_trimmed(&["title", "key", "name"])
            .map(str::to_string)
            .unwrap_or_else(|| {
                let first_line = content.lines().find(|l| !l.trim().is_empty()).unwrap_or(content).trim();
                let mut derived: String = first_line.chars().take(60).collect();
                if first_line.chars().count() > 60 {
                    derived.push('…');
                }
                derived
            });
        let tags: Vec<String> = match args.get("tags") {
            Some(Value::Array(_)) => a.str_list_trimmed("tags"),
            Some(Value::String(s)) => s
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        let ts = now_ms();
        let item = MemoryItem {
            id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
            namespace: a.str_or("namespace", "default").to_string(),
            title,
            content: content.to_string(),
            tags,
            created_at_ms: ts,
            updated_at_ms: ts,
        };
        let session_opt = (!ctx.session_id.is_empty()).then(|| ctx.session_id.clone());
        let mut provenance = match args.get("provenance") {
            Some(Value::String(s)) => MemoryProvenance {
                source: s.clone(),
                session_id: session_opt,
                turn_id: None,
                supersedes: Vec::new(),
            },
            Some(v @ Value::Object(_)) => serde_json::from_value::<MemoryProvenance>(v.clone()).unwrap_or_default(),
            _ => MemoryProvenance {
                source: "tool:memory_save".into(),
                session_id: session_opt,
                turn_id: None,
                supersedes: Vec::new(),
            },
        };
        for s in a.str_list("supersedes") {
            if !provenance.supersedes.contains(&s) {
                provenance.supersedes.push(s);
            }
        }
        let meta = MemoryMetadata {
            owner: a.str("owner").and_then(MemoryOwner::parse).unwrap_or(MemoryOwner::User),
            scope: a.str("scope").map(MemoryScope::parse).unwrap_or(MemoryScope::Global),
            kind: a.str("kind").and_then(MemoryKind::parse).unwrap_or(MemoryKind::Fact),
            confidence: args.get("confidence").and_then(Value::as_f64).map_or(0.9, |v| (v as f32).clamp(0.0, 1.0)),
            importance: args.get("importance").and_then(Value::as_f64).map_or(0.6, |v| (v as f32).clamp(0.0, 1.0)),
            sensitivity: a.str("sensitivity").and_then(MemorySensitivity::parse).unwrap_or(MemorySensitivity::Normal),
            provenance,
            access_count: 0,
            last_accessed_ms: None,
            superseded_by: None,
            pinned: a.bool("pinned", false),
            entity: a.str("entity").map(str::to_string),
            valid_from_ms: Some(item.created_at_ms),
            valid_until_ms: None,
            core_profile: a.bool("core_profile", false),
        };
        match save_memory_v2(&self.suite.store, item, meta) {
            Ok(rec) => ok_val(&rec, format!("Saved memory '{}' ({})", rec.item.title, rec.item.id)),
            Err(e) => err_tool("memory_error", e.to_string()),
        }
    }
}

struct MemorySearchTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for MemorySearchTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "memory_search",
            "Search persisted long-term Memory v2 entries using SQLite FTS5 BM25 ranking with optional owner/scope/kind/sensitivity filters.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "namespace": { "type": "string" },
                    "owner": { "type": "string", "enum": ["user", "assistant", "workspace", "system"] },
                    "scope": { "type": "string" },
                    "kind": { "type": "string", "enum": ["fact", "preference", "procedure", "episode", "decision"] },
                    "sensitivity": { "type": "string", "enum": ["normal", "sensitive"] },
                    "min_confidence": { "type": "number" },
                    "min_importance": { "type": "number" },
                    "limit": { "type": "integer", "description": "Default 10" }
                },
                "required": ["query"]
            }),
            CapabilityDomain::Memory,
            true,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let query = a.str_any_trimmed(&["query", "q", "keyword", "keywords", "search", "text"]).unwrap_or("");
        let limit = a.usize("limit", 10).clamp(1, 100);
        let filter = MemorySearchFilter {
            namespace: a.str("namespace").map(str::to_string),
            owner: a.str("owner").and_then(MemoryOwner::parse),
            scope: a.str("scope").map(MemoryScope::parse),
            kind: a.str("kind").and_then(MemoryKind::parse),
            sensitivity: a.str("sensitivity").and_then(MemorySensitivity::parse),
            min_confidence: args.get("min_confidence").and_then(Value::as_f64).map(|v| v as f32),
            min_importance: args.get("min_importance").and_then(Value::as_f64).map(|v| v as f32),
            ..Default::default()
        };
        match search_memory_v2(&self.suite.store, query, &filter, limit) {
            Ok(items) => {
                let count = items.len();
                ok_json(json!({"query": query, "count": count, "items": items}), format!("Found {count} memory item(s)"))
            }
            Err(e) => err_tool("memory_error", e.to_string()),
        }
    }
}

/// Post-compaction conversation transcript recall backed by SQLite `events_fts` and `read_event_range`.
pub struct ConversationRecallTool {
    suite: Arc<ModulesSuite>,
}

impl ConversationRecallTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self {
        Self { suite }
    }
}

impl ToolHandler for ConversationRecallTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "conversation_recall",
            "Search historical conversation transcripts using FTS5 ('search') or read an ordered event sequence window ('read_range'), even after context compaction.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["search", "read_range"] },
                    "query": { "type": "string", "description": "Search query (for action=search)" },
                    "scope_id": { "type": "string", "description": "Session/conversation ID (optional for search; defaults to current session for read_range)" },
                    "session_id": { "type": "string", "description": "Alias for scope_id" },
                    "from_seq": { "type": "integer", "description": "Starting event sequence number inclusive (for action=read_range, default 1)" },
                    "limit": { "type": "integer", "description": "Maximum events to return (default 20, max 100)" }
                },
                "required": ["action"]
            }),
            CapabilityDomain::Memory,
            true,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let action_raw = a.str_trimmed("action").map(str::to_ascii_lowercase);
        let action = match action_raw.as_deref() {
            Some("read") => "read_range",
            Some(other) => other,
            None if a.str_trimmed("query").is_some() => "search",
            None if args.get("from_seq").is_some() => "read_range",
            None => "",
        };
        let scope_arg = a.str_any_trimmed(&["scope_id", "session_id"]);
        let limit = a.usize("limit", 20).clamp(1, 100);

        match action {
            "search" => {
                let Some(query) = a.str_trimmed("query") else {
                    return err_tool("missing_param", "missing non-empty 'query' for conversation_recall search");
                };
                match self.suite.store.search_events_fts(scope_arg, query, limit) {
                    Ok(events) => {
                        let count = events.len();
                        ok_json(
                            json!({"action": "search", "query": query, "scope_id": scope_arg, "count": count, "events": events}),
                            format!("Recalled {count} conversation event(s) matching '{query}'"),
                        )
                    }
                    Err(e) => err_tool("recall_error", e.to_string()),
                }
            }
            "read_range" => {
                let scope_id = scope_arg.unwrap_or(ctx.session_id.as_str());
                if scope_id.trim().is_empty() {
                    return err_tool("missing_param", "missing 'scope_id' for conversation_recall read_range");
                }
                let from_seq = args.get("from_seq").and_then(Value::as_i64).unwrap_or(1).max(1);
                match self.suite.store.read_event_range(scope_id, from_seq, limit) {
                    Ok(events) => {
                        let count = events.len();
                        ok_json(
                            json!({"action": "read_range", "scope_id": scope_id, "from_seq": from_seq, "count": count, "events": events}),
                            format!("Read {count} event(s) from '{scope_id}' starting at seq {from_seq}"),
                        )
                    }
                    Err(e) => err_tool("recall_error", e.to_string()),
                }
            }
            other => unsupported_action("conversation_recall", other),
        }
    }
}

struct CodeMemorySummaryTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for CodeMemorySummaryTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "code_memory_snapshot",
            "Capture and index current repository HEAD, changed files, and recent commits into Code-Memory.",
            json!({ "type": "object", "properties": {} }),
            CapabilityDomain::Memory,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let root = if ctx.workspace_root.exists() { &ctx.workspace_root } else { &self.suite.workspace_root };
        let index_stats = crate::code_memory::index_workspace(&self.suite.store, root, false).ok();
        let run_git = |git_args: &[&str]| {
            let git_bin = crate::local_models_plugins::find_binary_on_path("git")
                .unwrap_or_else(|| std::path::PathBuf::from("git"));
            Command::new(&git_bin)
                .args(git_args)
                .current_dir(root)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let head = run_git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "none".into());
        let log = run_git(&["log", "--oneline", "-n", "10"]).unwrap_or_default();
        let (total_files, total_symbols, duration_ms) = index_stats
            .as_ref()
            .map_or((0, 0, 0), |s| (s.total_files, s.total_symbols, s.duration_ms));
        let summary_content = if log.is_empty() {
            format!("Indexed {total_files} source file(s) with {total_symbols} symbol(s) in {duration_ms}ms.")
        } else {
            format!("Indexed {total_files} source file(s) with {total_symbols} symbol(s) in {duration_ms}ms.\nRecent commits:\n{log}")
        };
        let ts = now_ms();
        let item = MemoryItem {
            id: format!("code_memory:{head}"),
            namespace: "code_memory".into(),
            title: format!("Repository snapshot @ {head}"),
            content: summary_content,
            tags: vec!["git".into(), "code_memory".into(), "symbols".into()],
            created_at_ms: ts,
            updated_at_ms: ts,
        };
        if let Err(e) = self.suite.store.upsert_memory(&item) {
            return err_tool("memory_error", e.to_string());
        }
        ok_json(
            json!({"head": head, "recent_commits": log, "total_files": total_files, "total_symbols": total_symbols, "duration_ms": duration_ms}),
            format!("Indexed Code-Memory snapshot @ {head} ({total_files} files, {total_symbols} symbols)"),
        )
    }
}
