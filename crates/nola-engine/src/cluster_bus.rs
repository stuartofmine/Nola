// SPDX-License-Identifier: Apache-2.0
//! Durable P2P Agent Message Bus (`ClusterBus`) & Transactional Shared Blackboard
//! (`ClusterBlackboard`) for 20+ agent clusters.
//!
//! - Persisted in SQLite `module_records` (`cluster_message` / `cluster_blackboard`).
//! - Per-agent `(Mutex<u64>, Condvar)` wakeup table eliminates global thundering herds.
//! - Atomic per-cluster CAS updates and cooperative file-claim locking on the shared blackboard.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const KIND_CLUSTER_MESSAGE: &str = "cluster_message";
pub const KIND_CLUSTER_BLACKBOARD: &str = "cluster_blackboard";
pub const BROADCAST_TARGET: &str = "*";

const CLAIM_KEY_PREFIX: &str = "claim:";
const DEFAULT_CLAIM_TTL_MS: i64 = 10 * 60 * 1000;
const MAX_WAIT_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 15_000;
const MAX_CLUSTER_MESSAGES: usize = 500;
const MAX_CLUSTER_MESSAGES_HARD_CAP: usize = MAX_CLUSTER_MESSAGES * 2;

/// Durable P2P or cluster-broadcast message exchanged between agents.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentMessage {
    pub id: String,
    pub cluster_id: String,
    pub from_agent: String,
    pub to_agent: String,
    pub kind: String,
    pub body: String,
    #[serde(default)]
    pub artifact_refs: Vec<String>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub read_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_by: Vec<String>,
}

/// Durable versioned entry in a cluster's shared blackboard.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BlackboardEntry {
    pub cluster_id: String,
    pub key: String,
    pub value: Value,
    pub version: u64,
    pub author: String,
    pub updated_at_ms: i64,
}

/// Outcome of an atomic cooperative file-claim request on the shared blackboard.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathClaimResult {
    pub claimed: Vec<String>,
    pub conflicts: Vec<PathClaimConflict>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathClaimConflict {
    pub path: String,
    pub holder: String,
    pub expires_at_ms: i64,
}

type AgentSignal = Arc<(Mutex<u64>, Condvar)>;

/// Durable P2P Agent Message Bus backed by `nola_store::Store` with per-agent Condvar wakeups.
pub struct ClusterBus {
    store: Store,
    waiters: Mutex<HashMap<(String, String), AgentSignal>>,
    cluster_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl ClusterBus {
    pub fn new(store: Store) -> Self {
        Self {
            store,
            waiters: Mutex::new(HashMap::new()),
            cluster_locks: Mutex::new(HashMap::new()),
        }
    }

    fn cluster_lock(&self, cluster_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.cluster_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(cluster_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn maybe_evict_waiter(&self, cluster_id: &str, agent_id: &str) {
        let key = (cluster_id.to_string(), agent_id.to_string());
        let mut map = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(&key).is_some_and(|sig| Arc::strong_count(sig) == 1) {
            map.remove(&key);
        }
    }

    fn prune_excess_messages_locked(&self, cluster_id: &str) {
        let prefix = format!("{cluster_id}:");
        let Ok(mut records) = self
            .store
            .list_module_records_with_prefix::<AgentMessage>(KIND_CLUSTER_MESSAGE, &prefix)
        else {
            return;
        };
        records.retain(|m| m.cluster_id == cluster_id);
        let total = records.len();
        if total <= MAX_CLUSTER_MESSAGES {
            return;
        }
        let excess = total - MAX_CLUSTER_MESSAGES;
        let (mut read_direct, mut remaining): (Vec<AgentMessage>, Vec<AgentMessage>) = records
            .into_iter()
            .partition(|m| m.to_agent != BROADCAST_TARGET && m.read_at_ms.is_some());
        read_direct.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut pruned = 0usize;
        for old in read_direct.into_iter().take(excess) {
            let rec_id = Self::message_record_id(&old);
            if self
                .store
                .delete_module_record(KIND_CLUSTER_MESSAGE, &rec_id)
                .unwrap_or(false)
            {
                pruned += 1;
            }
        }
        let after_read_prune = total.saturating_sub(pruned);
        if after_read_prune > MAX_CLUSTER_MESSAGES_HARD_CAP {
            let hard_excess = after_read_prune - MAX_CLUSTER_MESSAGES_HARD_CAP;
            remaining.sort_by(|a, b| {
                a.created_at_ms
                    .cmp(&b.created_at_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            for old in remaining.into_iter().take(hard_excess) {
                let rec_id = Self::message_record_id(&old);
                let _ = self.store.delete_module_record(KIND_CLUSTER_MESSAGE, &rec_id);
            }
        }
    }

    /// Evict all SQLite messages, active waiter entries, and lock entries for `cluster_id`.
    pub fn cleanup_cluster(&self, cluster_id: &str) -> usize {
        let mut removed = 0usize;
        {
            let lock = self.cluster_lock(cluster_id);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let prefix = format!("{cluster_id}:");
            if let Ok(records) = self
                .store
                .list_module_records_with_prefix::<AgentMessage>(KIND_CLUSTER_MESSAGE, &prefix)
            {
                for msg in records {
                    if msg.cluster_id == cluster_id {
                        let rec_id = Self::message_record_id(&msg);
                        if self
                            .store
                            .delete_module_record(KIND_CLUSTER_MESSAGE, &rec_id)
                            .unwrap_or(false)
                        {
                            removed += 1;
                        }
                    }
                }
            }
        }
        let woken: Vec<AgentSignal> = {
            let mut map = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<(String, String)> = map
                .keys()
                .filter(|(cid, _)| cid == cluster_id)
                .cloned()
                .collect();
            let mut sigs = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(sig) = map.remove(&k) {
                    sigs.push(sig);
                }
            }
            sigs
        };
        for sig in woken {
            Self::wake_signal(&sig);
        }
        self.cluster_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(cluster_id);
        removed
    }

    fn message_record_id(msg: &AgentMessage) -> String {
        let ts = msg.created_at_ms.max(0) as u64;
        format!("{}:{ts:016}:{}", msg.cluster_id, msg.id)
    }

    fn signal_for(&self, cluster_id: &str, agent_id: &str) -> AgentSignal {
        let key = (cluster_id.to_string(), agent_id.to_string());
        let mut map = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new((Mutex::new(0), Condvar::new()))),
        )
    }

    fn wake_signal(signal: &AgentSignal) {
        let (lock, cvar) = &**signal;
        let mut epoch = lock.lock().unwrap_or_else(|e| e.into_inner());
        *epoch = epoch.wrapping_add(1);
        cvar.notify_all();
    }

    fn notify_target(&self, cluster_id: &str, to_agent: &str, from_agent: &str) {
        let targets: Vec<AgentSignal> = {
            let map = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
            if to_agent == BROADCAST_TARGET {
                map.iter()
                    .filter(|((cid, aid), _)| cid == cluster_id && aid != from_agent)
                    .map(|(_, sig)| Arc::clone(sig))
                    .collect()
            } else {
                map.get(&(cluster_id.to_string(), to_agent.to_string()))
                    .map(|sig| vec![Arc::clone(sig)])
                    .unwrap_or_default()
            }
        };
        for sig in targets {
            Self::wake_signal(&sig);
        }
    }

    /// Persist `msg` durably in SQLite and wake only the target agent (or cluster peers on `"*"`).
    pub fn send(&self, mut msg: AgentMessage) -> Result<AgentMessage, String> {
        if msg.cluster_id.trim().is_empty() {
            return Err("cluster_id must not be empty".into());
        }
        if msg.to_agent.trim().is_empty() {
            return Err("to_agent must not be empty".into());
        }
        if msg.id.trim().is_empty() {
            msg.id = format!("cmsg_{}", new_id());
        }
        if msg.created_at_ms <= 0 {
            msg.created_at_ms = now_ms();
        }
        if msg.kind.trim().is_empty() {
            msg.kind = if msg.to_agent == BROADCAST_TARGET {
                "broadcast".into()
            } else {
                "message".into()
            };
        }
        let rec_id = Self::message_record_id(&msg);
        {
            let lock = self.cluster_lock(&msg.cluster_id);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            self.store
                .put_module_record(KIND_CLUSTER_MESSAGE, &rec_id, &msg)
                .map_err(|e| format!("failed to persist cluster message: {e}"))?;
            self.prune_excess_messages_locked(&msg.cluster_id);
        }
        self.notify_target(&msg.cluster_id, &msg.to_agent, &msg.from_agent);
        Ok(msg)
    }

    /// Poll all unread messages addressed to `agent_id` (or `"*"` broadcast) within `cluster_id`.
    /// When `mark_read` is true, updates each delivered message durably in SQLite under a
    /// per-cluster mutex (re-reading each record inside the lock) so concurrent broadcast
    /// readers never lose `read_by` updates.
    pub fn poll_unread(
        &self,
        cluster_id: &str,
        agent_id: &str,
        mark_read: bool,
    ) -> Vec<AgentMessage> {
        let cluster_lock = if mark_read {
            Some(self.cluster_lock(cluster_id))
        } else {
            None
        };
        let _lock_guard = cluster_lock
            .as_ref()
            .map(|l| l.lock().unwrap_or_else(|e| e.into_inner()));

        let prefix = format!("{cluster_id}:");
        let records: Vec<AgentMessage> = match self
            .store
            .list_module_records_with_prefix(KIND_CLUSTER_MESSAGE, &prefix)
        {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };

        let ts = now_ms();
        let mut unread = Vec::new();
        for mut msg in records {
            if msg.cluster_id != cluster_id {
                continue;
            }
            let is_direct = msg.to_agent == agent_id;
            let is_broadcast = msg.to_agent == BROADCAST_TARGET && msg.from_agent != agent_id;
            if !is_direct && !is_broadcast {
                continue;
            }
            let already_read = if is_direct {
                msg.read_at_ms.is_some()
            } else {
                msg.read_by.iter().any(|reader| reader == agent_id)
            };
            if already_read {
                continue;
            }

            if mark_read {
                let rec_id = Self::message_record_id(&msg);
                // Re-read the latest record inside the per-cluster mutex before mutating.
                if let Ok(Some(fresh)) = self
                    .store
                    .get_module_record::<AgentMessage>(KIND_CLUSTER_MESSAGE, &rec_id)
                {
                    msg = fresh;
                }
                let still_unread = if is_direct {
                    msg.read_at_ms.is_none()
                } else {
                    !msg.read_by.iter().any(|reader| reader == agent_id)
                };
                if !still_unread {
                    continue;
                }
                if is_direct {
                    msg.read_at_ms = Some(ts);
                } else {
                    msg.read_by.push(agent_id.to_string());
                }
                let _ = self
                    .store
                    .put_module_record(KIND_CLUSTER_MESSAGE, &rec_id, &msg);
                if is_broadcast {
                    // Expose read timestamp on the delivered copy without hiding the broadcast
                    // from other cluster agents.
                    let mut delivered = msg;
                    delivered.read_at_ms = Some(ts);
                    unread.push(delivered);
                    continue;
                }
            }
            unread.push(msg);
        }

        unread.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        unread
    }

    /// Block efficiently on `agent_id`'s dedicated Condvar until at least one unread message
    /// arrives, `timeout` elapses, or `cancel` is triggered.
    pub fn wait_for_message(
        &self,
        cluster_id: &str,
        agent_id: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Vec<AgentMessage> {
        struct WaiterCleanupGuard<'a> {
            bus: &'a ClusterBus,
            cluster_id: String,
            agent_id: String,
            signal: Option<AgentSignal>,
        }
        impl Drop for WaiterCleanupGuard<'_> {
            fn drop(&mut self) {
                // Drop our local Arc clone BEFORE checking Arc::strong_count == 1 in the map.
                self.signal.take();
                self.bus.maybe_evict_waiter(&self.cluster_id, &self.agent_id);
            }
        }

        let guard = WaiterCleanupGuard {
            bus: self,
            cluster_id: cluster_id.to_string(),
            agent_id: agent_id.to_string(),
            signal: Some(self.signal_for(cluster_id, agent_id)),
        };
        let deadline = Instant::now() + timeout;

        loop {
            let signal = guard.signal.as_ref().expect("waiter signal present");
            // Capture epoch BEFORE polling SQLite to prevent lost wakeups.
            let observed_epoch = {
                let (lock, _) = &**signal;
                *lock.lock().unwrap_or_else(|e| e.into_inner())
            };

            let msgs = self.poll_unread(cluster_id, agent_id, true);
            if !msgs.is_empty() {
                return msgs;
            }
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let now = Instant::now();
            if now >= deadline {
                return Vec::new();
            }
            let remaining = deadline.saturating_duration_since(now);
            let wait_slice = remaining.min(Duration::from_millis(250));

            let (lock, cvar) = &**signal;
            let epoch_guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            if *epoch_guard == observed_epoch {
                let _ = cvar.wait_timeout(epoch_guard, wait_slice);
            }
        }
    }
}

/// Durable transactional shared blackboard with per-cluster atomic CAS and file-claim locking.
pub struct ClusterBlackboard {
    store: Store,
    cluster_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl ClusterBlackboard {
    pub fn new(store: Store) -> Self {
        Self {
            store,
            cluster_locks: Mutex::new(HashMap::new()),
        }
    }

    fn cluster_lock(&self, cluster_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.cluster_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(cluster_id.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    fn record_id(cluster_id: &str, key: &str) -> String {
        format!("{cluster_id}:{key}")
    }

    /// Read a single blackboard entry by `(cluster_id, key)`.
    pub fn get(&self, cluster_id: &str, key: &str) -> Result<Option<BlackboardEntry>, String> {
        let rec_id = Self::record_id(cluster_id, key);
        self.store
            .get_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
            .map_err(|e| format!("blackboard get failed: {e}"))
    }

    /// List all blackboard entries in `cluster_id` whose key starts with `prefix`.
    /// Expired `claim:` entries are pruned and omitted.
    pub fn list(&self, cluster_id: &str, prefix: &str) -> Result<Vec<BlackboardEntry>, String> {
        let full_prefix = format!("{cluster_id}:{prefix}");
        let records: Vec<BlackboardEntry> = self
            .store
            .list_module_records_with_prefix(KIND_CLUSTER_BLACKBOARD, &full_prefix)
            .map_err(|e| format!("blackboard list failed: {e}"))?;
        let now = now_ms();
        let mut entries = Vec::with_capacity(records.len());
        for entry in records {
            if entry.cluster_id != cluster_id || !entry.key.starts_with(prefix) {
                continue;
            }
            if entry.key.starts_with(CLAIM_KEY_PREFIX) {
                let exp = entry
                    .value
                    .get("expires_at_ms")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if exp <= now {
                    let rec_id = Self::record_id(cluster_id, &entry.key);
                    let _ = self
                        .store
                        .delete_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id);
                    continue;
                }
            }
            entries.push(entry);
        }
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(entries)
    }

    /// Evict all SQLite blackboard entries and in-memory lock entries for `cluster_id`.
    pub fn cleanup_cluster(&self, cluster_id: &str) -> usize {
        let mut removed = 0usize;
        {
            let lock = self.cluster_lock(cluster_id);
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            let prefix = format!("{cluster_id}:");
            if let Ok(records) = self
                .store
                .list_module_records_with_prefix::<BlackboardEntry>(KIND_CLUSTER_BLACKBOARD, &prefix)
            {
                for entry in records {
                    if entry.cluster_id == cluster_id {
                        let rec_id = Self::record_id(cluster_id, &entry.key);
                        if self
                            .store
                            .delete_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
                            .unwrap_or(false)
                        {
                            removed += 1;
                        }
                    }
                }
            }
        }
        self.cluster_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(cluster_id);
        removed
    }

    /// Atomically write `(cluster_id, key)` with optimistic concurrency control.
    ///
    /// - `expected_version == None`: unconditional upsert (still increments version atomically).
    /// - `expected_version == Some(0)`: succeeds only if key does not yet exist.
    /// - `expected_version == Some(v)`: succeeds only if current entry has `version == v`.
    pub fn put_cas(
        &self,
        cluster_id: &str,
        key: &str,
        value: Value,
        author: &str,
        expected_version: Option<u64>,
    ) -> Result<BlackboardEntry, String> {
        if cluster_id.trim().is_empty() || key.trim().is_empty() {
            return Err("cluster_id and key must not be empty".into());
        }
        if key.trim().starts_with(CLAIM_KEY_PREFIX) {
            return Err(format!(
                "keys starting with '{CLAIM_KEY_PREFIX}' are reserved for claim_paths/release_paths"
            ));
        }
        let lock = self.cluster_lock(cluster_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let rec_id = Self::record_id(cluster_id, key);
        let existing: Option<BlackboardEntry> = self
            .store
            .get_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
            .map_err(|e| format!("blackboard read failed: {e}"))?;

        let cur_version = existing.as_ref().map_or(0, |e| e.version);
        if let Some(expected) = expected_version {
            if cur_version != expected {
                return Err(format!(
                    "blackboard version conflict on '{key}': expected {expected}, actual {cur_version}"
                ));
            }
        }

        let entry = BlackboardEntry {
            cluster_id: cluster_id.to_string(),
            key: key.to_string(),
            value,
            version: cur_version.saturating_add(1),
            author: author.to_string(),
            updated_at_ms: now_ms(),
        };
        self.store
            .put_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id, &entry)
            .map_err(|e| format!("blackboard write failed: {e}"))?;
        Ok(entry)
    }

    /// Atomically claim exclusive edit ownership of one or more workspace paths within `cluster_id`.
    /// All-or-nothing: if any path is actively claimed by another owner, no new claims are written.
    pub fn claim_paths(
        &self,
        cluster_id: &str,
        paths: &[String],
        owner: &str,
        ttl_ms: Option<i64>,
    ) -> Result<PathClaimResult, String> {
        if cluster_id.trim().is_empty() || owner.trim().is_empty() {
            return Err("cluster_id and owner must not be empty".into());
        }
        let lock = self.cluster_lock(cluster_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let now = now_ms();
        let ttl = ttl_ms.unwrap_or(DEFAULT_CLAIM_TTL_MS).clamp(1_000, 3_600_000);
        let expires_at = now.saturating_add(ttl);

        let mut normalized = Vec::with_capacity(paths.len());
        let mut seen = HashSet::with_capacity(paths.len());
        for raw in paths {
            let Some(clean) = normalize_claim_path(raw) else {
                return Err(format!(
                    "invalid claim path '{raw}': paths must be relative and cannot contain '..' or root prefixes"
                ));
            };
            if seen.insert(clean.clone()) {
                normalized.push(clean);
            }
        }

        // Load all existing claims in this cluster, pruning expired ones and checking
        // directory-vs-file prefix overlaps against all active claims.
        let claim_prefix = format!("{cluster_id}:{CLAIM_KEY_PREFIX}");
        let existing_claims: Vec<BlackboardEntry> = self
            .store
            .list_module_records_with_prefix(KIND_CLUSTER_BLACKBOARD, &claim_prefix)
            .map_err(|e| format!("failed to list existing claims: {e}"))?;

        let mut active_claims: Vec<(String, String, i64)> = Vec::new();
        let mut version_by_path: HashMap<String, u64> = HashMap::new();
        for entry in existing_claims {
            if entry.cluster_id != cluster_id || !entry.key.starts_with(CLAIM_KEY_PREFIX) {
                continue;
            }
            let Some(claimed_path) = entry
                .key
                .strip_prefix(CLAIM_KEY_PREFIX)
                .and_then(normalize_claim_path)
            else {
                continue;
            };
            let holder = entry
                .value
                .get("owner")
                .and_then(Value::as_str)
                .unwrap_or("");
            let exp = entry
                .value
                .get("expires_at_ms")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if exp <= now || holder.is_empty() {
                let rec_id = Self::record_id(cluster_id, &entry.key);
                let _ = self
                    .store
                    .delete_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id);
                continue;
            }
            version_by_path.insert(claimed_path.clone(), entry.version);
            active_claims.push((claimed_path, holder.to_string(), exp));
        }

        let mut conflicts = Vec::new();
        let mut existing_versions: Vec<(String, u64)> = Vec::with_capacity(normalized.len());

        for path in &normalized {
            for (active_path, holder, exp) in &active_claims {
                if holder != owner && claim_paths_overlap(path, active_path) {
                    conflicts.push(PathClaimConflict {
                        path: path.clone(),
                        holder: holder.clone(),
                        expires_at_ms: *exp,
                    });
                    break;
                }
            }
            let cur_ver = version_by_path.get(path).copied().unwrap_or(0);
            existing_versions.push((path.clone(), cur_ver));
        }

        if !conflicts.is_empty() {
            return Ok(PathClaimResult {
                claimed: Vec::new(),
                conflicts,
            });
        }

        let mut claimed = Vec::with_capacity(existing_versions.len());
        for (path, cur_ver) in existing_versions {
            let key = format!("{CLAIM_KEY_PREFIX}{path}");
            let rec_id = Self::record_id(cluster_id, &key);
            let entry = BlackboardEntry {
                cluster_id: cluster_id.to_string(),
                key,
                value: json!({
                    "owner": owner,
                    "path": path,
                    "claimed_at_ms": now,
                    "expires_at_ms": expires_at,
                }),
                version: cur_ver.saturating_add(1),
                author: owner.to_string(),
                updated_at_ms: now,
            };
            self.store
                .put_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id, &entry)
                .map_err(|e| format!("failed to persist claim '{path}': {e}"))?;
            claimed.push(path);
        }

        Ok(PathClaimResult {
            claimed,
            conflicts: Vec::new(),
        })
    }

    /// Release path claims currently held by `owner` within `cluster_id`.
    pub fn release_paths(
        &self,
        cluster_id: &str,
        paths: &[String],
        owner: &str,
    ) -> Result<Vec<String>, String> {
        let lock = self.cluster_lock(cluster_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let mut released = Vec::new();
        for raw in paths {
            let Some(path) = normalize_claim_path(raw) else {
                continue;
            };
            let key = format!("{CLAIM_KEY_PREFIX}{path}");
            let rec_id = Self::record_id(cluster_id, &key);
            let existing: Option<BlackboardEntry> = self
                .store
                .get_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
                .map_err(|e| format!("failed to inspect claim '{path}': {e}"))?;
            if let Some(entry) = existing {
                let holder = entry
                    .value
                    .get("owner")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if holder == owner || holder.is_empty() {
                    self.store
                        .delete_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
                        .map_err(|e| format!("failed to release claim '{path}': {e}"))?;
                    released.push(path);
                }
            }
        }
        Ok(released)
    }

    /// Release all path claims currently held by `owner` within `cluster_id`.
    pub fn release_all_for_owner(&self, cluster_id: &str, owner: &str) -> Result<usize, String> {
        if cluster_id.trim().is_empty() || owner.trim().is_empty() {
            return Ok(0);
        }
        let lock = self.cluster_lock(cluster_id);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

        let claim_prefix = format!("{cluster_id}:{CLAIM_KEY_PREFIX}");
        let entries: Vec<BlackboardEntry> = self
            .store
            .list_module_records_with_prefix(KIND_CLUSTER_BLACKBOARD, &claim_prefix)
            .map_err(|e| format!("failed to list claims for release: {e}"))?;

        let mut released = 0usize;
        for entry in entries {
            if entry.cluster_id != cluster_id || !entry.key.starts_with(CLAIM_KEY_PREFIX) {
                continue;
            }
            let holder = entry
                .value
                .get("owner")
                .and_then(Value::as_str)
                .unwrap_or("");
            if holder == owner {
                let rec_id = Self::record_id(cluster_id, &entry.key);
                if self
                    .store
                    .delete_module_record(KIND_CLUSTER_BLACKBOARD, &rec_id)
                    .map_err(|e| format!("failed to release claim '{}': {e}", entry.key))?
                {
                    released += 1;
                }
            }
        }
        Ok(released)
    }
}

fn normalize_claim_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slash_norm = trimmed.replace('\\', "/");
    if slash_norm.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for comp in Path::new(&slash_norm).components() {
        match comp {
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => return None,
            Component::CurDir => {}
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                if !s.is_empty() {
                    parts.push(s.into_owned());
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn claim_paths_overlap(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

// --- ToolHandlers ---

/// Agent-facing P2P & broadcast messaging tool (`agent_message`).
pub struct AgentMessageTool {
    pub bus: Arc<ClusterBus>,
    pub cluster_id: String,
    pub agent_id: String,
}

impl AgentMessageTool {
    pub fn new(
        bus: Arc<ClusterBus>,
        cluster_id: impl Into<String>,
        agent_id: impl Into<String>,
    ) -> Self {
        Self {
            bus,
            cluster_id: cluster_id.into(),
            agent_id: agent_id.into(),
        }
    }

    fn effective_cluster_id(&self, ctx: &ToolContext) -> String {
        let trimmed = self.cluster_id.trim();
        if trimmed.is_empty() {
            format!("cluster_{}", ctx.session_id)
        } else {
            trimmed.to_string()
        }
    }

    fn effective_agent_id<'a>(&'a self, ctx: &'a ToolContext) -> &'a str {
        if self.agent_id.trim().is_empty() {
            &ctx.session_id
        } else {
            &self.agent_id
        }
    }
}

impl ToolHandler for AgentMessageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "agent_message".into(),
                description: "Send direct P2P or cluster-wide broadcast messages to peer agents, inspect unread inbox messages, or wait for incoming peer messages.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["send", "broadcast", "inbox", "wait"]
                        },
                        "to_agent": {
                            "type": "string",
                            "description": "Target agent/session ID for 'send' (or '*' for broadcast)."
                        },
                        "kind": {
                            "type": "string",
                            "description": "Message category (e.g. 'handoff', 'question', 'status', 'artifact')."
                        },
                        "body": {
                            "type": "string",
                            "description": "Message text payload for 'send' or 'broadcast'."
                        },
                        "artifact_refs": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional list of file paths or artifact IDs attached to the message."
                        },
                        "mark_read": {
                            "type": "boolean",
                            "description": "Whether 'inbox' marks returned messages as read (default: true)."
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "description": "Wait timeout in milliseconds for 'wait' (default: 15000, max: 120000)."
                        }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured(
                "missing_param",
                "missing required 'action' parameter",
                None,
            );
        };
        let cluster_id = self.effective_cluster_id(ctx);
        let sender = self.effective_agent_id(ctx).to_string();
        let artifact_refs: Vec<String> = args
            .get("artifact_refs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        match action {
            "send" | "broadcast" => {
                let to_agent = if action == "broadcast" {
                    BROADCAST_TARGET.to_string()
                } else {
                    match args
                        .get("to_agent")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(t) => t.to_string(),
                        None => {
                            return ToolExecutionResult::err_structured(
                                "missing_param",
                                "'send' requires non-empty 'to_agent'",
                                None,
                            );
                        }
                    }
                };
                let Some(body) = args
                    .get("body")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        format!("'{action}' requires non-empty 'body'"),
                        None,
                    );
                };
                let kind = args
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if action == "broadcast" {
                        "broadcast"
                    } else {
                        "message"
                    })
                    .to_string();

                let msg = AgentMessage {
                    id: format!("cmsg_{}", new_id()),
                    cluster_id,
                    from_agent: sender,
                    to_agent,
                    kind,
                    body: body.to_string(),
                    artifact_refs,
                    created_at_ms: now_ms(),
                    read_at_ms: None,
                    read_by: Vec::new(),
                };
                match self.bus.send(msg) {
                    Ok(sent) => {
                        let summary = format!("Sent {} to {}", sent.kind, sent.to_agent);
                        ToolExecutionResult::ok_structured(
                            json!({ "ok": true, "message": sent }),
                            summary,
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("cluster_bus_error", e, None),
                }
            }
            "inbox" => {
                let mark_read = args
                    .get("mark_read")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let messages = self.bus.poll_unread(&cluster_id, &sender, mark_read);
                let count = messages.len();
                ToolExecutionResult::ok_structured(
                    json!({
                        "ok": true,
                        "count": count,
                        "messages": messages,
                    }),
                    format!("Inbox: {count} unread message(s)"),
                )
            }
            "wait" => {
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
                    .clamp(100, MAX_WAIT_TIMEOUT_MS);
                let fallback_cancel = AtomicBool::new(false);
                let cancel = ctx.cancel.as_deref().unwrap_or(&fallback_cancel);
                let messages = self.bus.wait_for_message(
                    &cluster_id,
                    &sender,
                    Duration::from_millis(timeout_ms),
                    cancel,
                );
                let count = messages.len();
                let summary = if count == 0 {
                    "Wait timed out with no new messages".to_string()
                } else {
                    format!("Received {count} peer message(s)")
                };
                ToolExecutionResult::ok_structured(
                    json!({
                        "ok": true,
                        "timed_out": count == 0,
                        "count": count,
                        "messages": messages,
                    }),
                    summary,
                )
            }
            other => ToolExecutionResult::err_structured(
                "invalid_param",
                format!("unsupported agent_message action '{other}'"),
                None,
            ),
        }
    }
}

/// Agent-facing transactional shared blackboard & file-claim tool (`cluster_blackboard`).
pub struct ClusterBlackboardTool {
    pub blackboard: Arc<ClusterBlackboard>,
    pub cluster_id: String,
    pub agent_id: String,
}

impl ClusterBlackboardTool {
    pub fn new(
        blackboard: Arc<ClusterBlackboard>,
        cluster_id: impl Into<String>,
        agent_id: impl Into<String>,
    ) -> Self {
        Self {
            blackboard,
            cluster_id: cluster_id.into(),
            agent_id: agent_id.into(),
        }
    }

    fn effective_cluster_id(&self, ctx: &ToolContext) -> String {
        let trimmed = self.cluster_id.trim();
        if trimmed.is_empty() {
            format!("cluster_{}", ctx.session_id)
        } else {
            trimmed.to_string()
        }
    }

    fn effective_agent_id<'a>(&'a self, ctx: &'a ToolContext) -> &'a str {
        if self.agent_id.trim().is_empty() {
            &ctx.session_id
        } else {
            &self.agent_id
        }
    }
}

impl ToolHandler for ClusterBlackboardTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "cluster_blackboard".into(),
                description: "Read/write versioned shared state across cluster agents with CAS concurrency control and cooperative workspace file-path claiming.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["get", "set", "list", "claim_paths", "release_paths"]
                        },
                        "key": {
                            "type": "string",
                            "description": "Blackboard key for 'get' or 'set'."
                        },
                        "value": {
                            "description": "Arbitrary JSON value to store for 'set'."
                        },
                        "expected_version": {
                            "type": "integer",
                            "description": "Optional CAS expected version for 'set' (0 requires key not to exist)."
                        },
                        "prefix": {
                            "type": "string",
                            "description": "Optional key prefix filter for 'list'."
                        },
                        "paths": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Workspace-relative file paths for 'claim_paths' or 'release_paths'."
                        },
                        "ttl_ms": {
                            "type": "integer",
                            "description": "Optional claim lease TTL in milliseconds for 'claim_paths'."
                        }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(action) = args.get("action").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured(
                "missing_param",
                "missing required 'action' parameter",
                None,
            );
        };
        let cluster_id = self.effective_cluster_id(ctx);
        let author = self.effective_agent_id(ctx);

        match action {
            "get" => {
                let Some(key) = args
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "'get' requires non-empty 'key'",
                        None,
                    );
                };
                match self.blackboard.get(&cluster_id, key) {
                    Ok(entry) => {
                        let found = entry.is_some();
                        let summary = if found {
                            format!("Loaded blackboard key '{key}'")
                        } else {
                            format!("Blackboard key '{key}' not found")
                        };
                        ToolExecutionResult::ok_structured(
                            json!({
                                "ok": true,
                                "found": found,
                                "entry": entry,
                            }),
                            summary,
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("blackboard_error", e, None),
                }
            }
            "set" => {
                let Some(key) = args
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "'set' requires non-empty 'key'",
                        None,
                    );
                };
                let Some(value) = args.get("value").cloned() else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "'set' requires 'value'",
                        None,
                    );
                };
                let expected_version = args.get("expected_version").and_then(Value::as_u64);
                match self
                    .blackboard
                    .put_cas(&cluster_id, key, value, author, expected_version)
                {
                    Ok(entry) => {
                        let summary = format!("Updated blackboard key '{key}' (v{})", entry.version);
                        ToolExecutionResult::ok_structured(
                            json!({ "ok": true, "entry": entry }),
                            summary,
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("blackboard_conflict", e, None),
                }
            }
            "list" => {
                let prefix = args
                    .get("prefix")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match self.blackboard.list(&cluster_id, prefix) {
                    Ok(entries) => {
                        let count = entries.len();
                        ToolExecutionResult::ok_structured(
                            json!({
                                "ok": true,
                                "count": count,
                                "entries": entries,
                            }),
                            format!("Listed {count} blackboard entry(ies)"),
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("blackboard_error", e, None),
                }
            }
            "claim_paths" => {
                let paths = extract_string_array(&args, "paths");
                if paths.is_empty() {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "'claim_paths' requires a non-empty 'paths' array",
                        None,
                    );
                }
                let ttl_ms = args.get("ttl_ms").and_then(Value::as_i64);
                match self
                    .blackboard
                    .claim_paths(&cluster_id, &paths, author, ttl_ms)
                {
                    Ok(res) => {
                        let ok = res.conflicts.is_empty();
                        let summary = if ok {
                            format!("Claimed {} path(s)", res.claimed.len())
                        } else {
                            format!("Path claim blocked by {} conflict(s)", res.conflicts.len())
                        };
                        ToolExecutionResult::ok_structured(
                            json!({
                                "ok": ok,
                                "claimed": res.claimed,
                                "conflicts": res.conflicts,
                            }),
                            summary,
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("blackboard_error", e, None),
                }
            }
            "release_paths" => {
                let paths = extract_string_array(&args, "paths");
                if paths.is_empty() {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "'release_paths' requires a non-empty 'paths' array",
                        None,
                    );
                }
                match self
                    .blackboard
                    .release_paths(&cluster_id, &paths, author)
                {
                    Ok(released) => {
                        let count = released.len();
                        ToolExecutionResult::ok_structured(
                            json!({
                                "ok": true,
                                "released": released,
                            }),
                            format!("Released {count} path claim(s)"),
                        )
                    }
                    Err(e) => ToolExecutionResult::err_structured("blackboard_error", e, None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_param",
                format!("unsupported cluster_blackboard action '{other}'"),
                None,
            ),
        }
    }
}

fn extract_string_array(args: &Value, field: &str) -> Vec<String> {
    args.get(field)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Register both `agent_message` and `cluster_blackboard` tools into a `ToolRegistry`.
pub fn register_cluster_tools(
    bus: Arc<ClusterBus>,
    blackboard: Arc<ClusterBlackboard>,
    cluster_id: impl Into<String>,
    agent_id: impl Into<String>,
    registry: &mut ToolRegistry,
) {
    let cid = cluster_id.into();
    let aid = agent_id.into();
    registry.register(Arc::new(AgentMessageTool::new(bus, cid.clone(), aid.clone())));
    registry.register(Arc::new(ClusterBlackboardTool::new(blackboard, cid, aid)));
}
