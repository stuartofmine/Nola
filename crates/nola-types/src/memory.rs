// SPDX-License-Identifier: AGPL-3.0-only
use crate::MemoryItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    pub fn permits_recall(&self, session: &str, workspace: &str, root: &std::path::Path) -> bool {
        match self {
            Self::Global => true,
            Self::Conversation(id) => !id.is_empty() && id == session,
            Self::Workspace(id) => !id.is_empty() && (id == workspace || std::path::Path::new(id) == root),
            _ => false,
        }
    }


    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("global") {
            return Self::Global;
        }
        if trimmed.eq_ignore_ascii_case("workspace") {
            return Self::Workspace(String::new());
        }
        if let Some(rest) = trimmed.strip_prefix("workspace:") {
            return Self::Workspace(rest.trim().to_string());
        }
        if trimmed.eq_ignore_ascii_case("conversation") {
            return Self::Conversation(String::new());
        }
        if let Some(rest) = trimmed.strip_prefix("conversation:") {
            return Self::Conversation(rest.trim().to_string());
        }
        if trimmed.eq_ignore_ascii_case("turn") {
            return Self::Turn(String::new());
        }
        if let Some(rest) = trimmed.strip_prefix("turn:") {
            return Self::Turn(rest.trim().to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("custom:") {
            let inner = rest.trim();
            if inner.eq_ignore_ascii_case("workspace") {
                return Self::Workspace(String::new());
            }
            if inner.eq_ignore_ascii_case("conversation") {
                return Self::Conversation(String::new());
            }
            if inner.eq_ignore_ascii_case("turn") {
                return Self::Turn(String::new());
            }
            return Self::Custom(inner.to_string());
        }
        Self::Custom(trimmed.to_string())
    }

    pub fn as_string(&self) -> String {
        match self {
            Self::Global => "global".to_string(),
            Self::Workspace(id) if id.trim().is_empty() => "workspace".to_string(),
            Self::Workspace(id) => format!("workspace:{id}"),
            Self::Conversation(id) if id.trim().is_empty() => "conversation".to_string(),
            Self::Conversation(id) => format!("conversation:{id}"),
            Self::Turn(id) if id.trim().is_empty() => "turn".to_string(),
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
    Other,
    Reference,
    Feedback,
    Project,
    Identity,
}

impl MemoryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fact" | "semantic" => Some(Self::Fact),
            "preference" | "procedural" => Some(Self::Preference),
            "procedure" => Some(Self::Procedure),
            "episode" | "episodic" => Some(Self::Episode),
            "identity" => Some(Self::Identity),
            "project" => Some(Self::Project),
            "feedback" => Some(Self::Feedback),
            "reference" => Some(Self::Reference),
            "other" => Some(Self::Other),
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
            Self::Identity => "identity",
            Self::Project => "project",
            Self::Feedback => "feedback",
            Self::Reference => "reference",
            Self::Other => "other",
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
    /// Native editor details with no role in model ranking or tool responses.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub editor: Value,
}

impl MemoryMetadata {
    /// Revisions stay historical even if their successor is later deleted.
    pub fn is_active_at(&self, now: i64) -> bool {
        self.superseded_by.is_none()
            && self.valid_from_ms.is_none_or(|start| start <= now)
            && self.valid_until_ms.is_none_or(|end| now < end)
    }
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
            editor: Value::Null,
        }
    }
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
