// SPDX-License-Identifier: AGPL-3.0-only
//! Lean SQLite WAL + FTS5 persistence, AES-256-GCM secret vault, and
//! single-writer service lock/discovery for Nola v2.

pub mod conversation_access;
pub mod data_tier;
pub mod db;
pub mod service_lock;
pub mod vault;

pub use db::{
    AgentSession,
    bilingual_jaccard, compute_local_semantic_embedding, extract_bilingual_terms, CodeEdgeRow,
    CodeFileRow, CodeIndexStats, CodeSymbolRow, DocChunkHit, DocChunkRecord, EventPage,
    HistoryBoundary, TranscriptIndex, SourceDocument, Store, StoreError, StoreTx, StoredEvent, SyncChangeRecord,
    CONVERSATIONS_PROJECTION_SCOPE, DEFAULT_MAX_EVENTS_PER_SCOPE, NOLA_SQLITE_APPLICATION_ID,
    NOLA_SQLITE_USER_VERSION,
};
pub use service_lock::{
    database_identity_hash, default_socket_path, discovery_path, ExclusiveResourceLease,
    ServiceDiscovery, ServiceLock, SessionTurnLock, PROTOCOL_VERSION,
};
pub use vault::{atomic_write_restricted, protect_private_path, Vault};
