// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-001 Authoritative Heterogeneous Verification Runtime in Rust Core:
//! - Scoped worker tokens (`nola_wrk_...`), online node registry & heartbeats
//! - Secret-scanned, cross-platform-preflighted read-only `git bundle` snapshots
//! - `SpawnGatekeeper`-validated job fan-out, Pull leasing, heartbeat renewal & cancel propagation
//! - Five-point secondary audit for remote Fixer patches before `git apply`
//! - Epoch-bound idempotent `(run_id, epoch, oid)` approvals updating `refs/heads/verified/{run_id}`
//!   without touching the Mac Host working tree or `.git/index`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use nola_engine::{
    audit_git_patch, normalize_rel_path, preflight_cross_platform_paths, ClusterGateSnapshot,
    SpawnGatekeeper, SubtaskDispatchSpec, VerifyAccessMode, VerifyTaskMode,
};
use nola_store::{db::StoreSnapshot, Store, StoreError, StoreTx};
use nola_types::{new_id, now_ms, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod coordination;
pub(crate) mod delegation;
use delegation::{Assignment, Batch, Directory};
pub(crate) mod dialogue;
mod questions;
pub(crate) mod worker_protocol;
pub(crate) use questions::worker_question;

pub(crate) const DEFAULT_VERIFY_BATCH_BUDGET_USD: f64 = 1.0;
pub(crate) mod envelope;
pub(crate) mod model;
pub(crate) mod pairing;
pub(crate) mod pair_code;
pub(crate) use coordination::{background_tasks, register_mobile_verification_tool, register_verification_tool};

pub const KIND_VERIFY_NODE: &str = "verify_node";
pub const KIND_VERIFY_RUN: &str = "verify_run";
pub const KIND_VERIFY_JOB: &str = "verify_job";
pub const KIND_VERIFY_APPROVAL: &str = "verify_approval";
pub const KIND_VERIFY_WORKER_TOKEN: &str = "verify_worker_token";

pub const WORKER_TOKEN_PREFIX: &str = "nola_wrk_";
pub const DEFAULT_NODE_TTL_MS: i64 = 45_000;
pub const DEFAULT_JOB_LEASE_MS: i64 = 45_000;
/// A job that lost this many workers would take down the next one too.
const MAX_JOB_CLAIMS: u32 = 3;
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ARTIFACT_BLOB_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn verify_mutation_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff: u8 = if ab.len() == bb.len() { 0 } else { 1 };
    for i in 0..max_len {
        diff |= ab.get(i).copied().unwrap_or(0) ^ bb.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

fn verify_artifacts_root(store: &Store) -> PathBuf {
    let base = store
        .database_path()
        .ok()
        .flatten()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    base.join("verify_artifacts")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyWorkerTokenRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure_source: Option<String>,
    pub token_id: String,
    pub token_hash: String,
    pub node_id: String,
    pub os: String,
    pub allowed_caps: Vec<String>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyNodeRecord {
    pub node_id: String,
    pub os: String,
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub task_scope: WorkerScope,
    #[serde(default)]
    pub model_source: Option<String>,
    pub max_slots: usize,
    pub busy_slots: usize,
    #[serde(default)]
    pub lockfile_hashes: Vec<String>,
    pub last_heartbeat_ms: i64,
    pub ttl_ms: i64,
}

// Persist the registration owner without adding a token identifier to a node
// reply. Existing v2 rows get their owner on the next actual heartbeat.
#[derive(Serialize, Deserialize)]
struct RegisteredNode {
    #[serde(flatten)]
    node: VerifyNodeRecord,
    #[serde(default)]
    registered_token_id: Option<String>,
    #[serde(default, skip_serializing_if = "Directory::is_empty")]
    directory: Directory,
}

impl RegisteredNode {
    fn belongs_to(&self, worker: &VerifyWorkerTokenRecord) -> bool {
        self.node.node_id == worker.node_id && self.node.os == worker.os
            && self.registered_token_id.as_ref().is_none_or(|id| id == &worker.token_id)
    }
}

fn authorization_active(view: &StoreSnapshot<'_>, worker: &VerifyWorkerTokenRecord) -> Result<bool, StoreError> {
    Ok(!worker.revoked && view.get_module_record::<VerifyWorkerTokenRecord>(
        KIND_VERIFY_WORKER_TOKEN, &worker.token_id,
    )?.as_ref() == Some(worker))
}

impl VerifyNodeRecord {
    fn supports_os(&self, os: &str) -> bool {
        os.trim().eq_ignore_ascii_case("any") || os.trim().eq_ignore_ascii_case(&self.os)
    }

    fn supports_cap(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == "*" || c.eq_ignore_ascii_case(cap.trim()))
    }

    fn supports(&self, os: &str, cap: &str) -> bool {
        self.supports_os(os) && self.supports_cap(cap)
    }

    pub fn is_online(&self, now: i64) -> bool {
        self.ttl_ms > 0 && now.saturating_sub(self.last_heartbeat_ms) <= self.ttl_ms.max(1_000)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRunRecord {
    pub run_id: String,
    pub conversation_id: String,
    pub epoch: u32,
    pub snapshot_oid: String,
    pub phase: String,
    pub repo_root: String,
    pub sandbox_path: String,
    pub bundle_path: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyArtifactRef {
    pub name: String,
    pub rel_path: String,
    pub sha256: String,
    pub bytes: usize,
    pub content_type: String,
    pub uploaded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyJobRecord {
    pub job_id: String,
    pub run_id: String,
    pub epoch: u32,
    pub subtask_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<Assignment>,
    pub mode: VerifyTaskMode,
    pub access: VerifyAccessMode,
    pub target_os: String,
    pub target_cap: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub touch_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_id: Option<usize>,
    #[serde(default)]
    pub lease_expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_token_id: Option<String>,
    /// A localized display label for automatically numbered checks only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_check_number: Option<u8>,
    /// Set only on a fenced model lease with a matching coordinator and peer.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub question_protocol: u8,
    /// Read projection only. Persisted truth lives in the lease mailbox.
    #[serde(skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_for_coordinator: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_source: Option<String>,
    #[serde(default)]
    pub hard_timeout_sec: u64,
    #[serde(default)]
    pub cancel_requested: bool,
    /// How many workers started this job.
    #[serde(default, skip_serializing_if = "no_claims")]
    pub claims: u32,
    pub status: String, // queued | running | completed | failed | cancelled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub artifacts: Vec<VerifyArtifactRef>,
    pub updated_at_ms: i64,
}

impl VerifyJobRecord {
    pub(crate) fn uses_model(&self) -> bool {
        self.mode.uses_model(self.command.as_deref(), &self.goal)
    }

    /// A receipt only carries the public identity. Never echo a saved duty,
    /// connection selection or registration on renew, complete or cancel.
    pub(crate) fn receipt(mut self) -> Self {
        if let Some(assignment) = &mut self.assignment {
            assignment.for_display();
        }
        self.claimed_token_id = None;
        self
    }

    pub(crate) fn task_only(&self) -> bool {
        self.assignment.is_some() && self.uses_model() && self.touch_paths.is_empty()
            && self.access == VerifyAccessMode::ReadOnly
    }
}

fn is_zero(v: &u8) -> bool { *v == 0 }
fn no_claims(v: &u32) -> bool { *v == 0 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyApprovalRecord {
    pub approval_key: String, // "{run_id}:{epoch}"
    pub run_id: String,
    pub epoch: u32,
    pub expected_oid: String,
    pub action: String, // APPROVE | REQUEST_CHANGES
    #[serde(default)]
    pub feedback: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_ref: Option<String>,
    pub decided_at_ms: i64,
}

/// Issue a scoped worker bearer token (`nola_wrk_...`). Only its SHA-256 hash is persisted.
pub fn issue_worker_token(store:&Store,node_id:&str,os:&str,allowed_caps:Vec<String>)
    -> Result<(String,VerifyWorkerTokenRecord),(&'static str,String)> {
    issue_scoped_worker_token(store,node_id,os,allowed_caps,None)
}

pub(crate) fn issue_scoped_worker_token(
    store: &Store,
    node_id: &str,
    os: &str,
    allowed_caps: Vec<String>,
    secure_source: Option<String>,
) -> Result<(String, VerifyWorkerTokenRecord), (&'static str, String)> {
    let (token, record) = prepare_scoped_worker_token(node_id, os, allowed_caps, secure_source)?;
    store.put_module_record(KIND_VERIFY_WORKER_TOKEN, &record.token_id, &record)
        .map_err(storage_error)?;
    Ok((token, record))
}

pub(crate) fn prepare_scoped_worker_token(
    node_id: &str,
    os: &str,
    allowed_caps: Vec<String>,
    secure_source: Option<String>,
) -> Result<(String, VerifyWorkerTokenRecord), (&'static str, String)> {
    let node_id = node_id.trim();
    let os = os.trim().to_ascii_lowercase();
    if node_id.is_empty() {
        return Err(("invalid_params", "node_id is required".into()));
    }
    if !matches!(os.as_str(), "windows" | "linux" | "macos" | "auto") {
        return Err((
            "invalid_params",
            "os must be one of windows | linux | macos | auto".into(),
        ));
    }
    let mut raw_bytes = [0u8; 24];
    getrandom::getrandom(&mut raw_bytes)
        .map_err(|e| ("internal_error", format!("csprng error: {e}")))?;
    let raw_token = format!("{WORKER_TOKEN_PREFIX}{}", hex::encode(raw_bytes));
    let token_id = new_id();
    let rec = VerifyWorkerTokenRecord {
        secure_source,
        token_id: token_id.clone(),
        token_hash: sha256_hex(raw_token.as_bytes()),
        node_id: node_id.to_string(),
        os,
        allowed_caps: if allowed_caps.is_empty() {
            vec!["default".to_string()]
        } else {
            allowed_caps
                .into_iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect()
        },
        created_at_ms: now_ms(),
        revoked: false,
    };
    Ok((raw_token, rec))
}

pub fn authenticate_worker_token(store: &Store, raw_token: &str) -> Option<VerifyWorkerTokenRecord> {
    if !raw_token.starts_with(WORKER_TOKEN_PREFIX) {
        return None;
    }
    let presented_hash = sha256_hex(raw_token.as_bytes());
    let rows: Vec<VerifyWorkerTokenRecord> = store.list_module_records(KIND_VERIFY_WORKER_TOKEN).ok()?;
    for rec in rows {
        if !rec.revoked && ct_eq(&rec.token_hash, &presented_hash) {
            return Some(rec);
        }
    }
    None
}

/// Bind an `"auto"` worker token to the worker's reported OS on first connect, or reject
/// cross-OS misuse if the token was explicitly locked to a different OS.
pub fn bind_or_verify_worker_os(
    store: &Store,
    worker: &mut VerifyWorkerTokenRecord,
    reported_os: Option<&str>,
) -> Result<(), (&'static str, String)> {
    let Some(raw) = reported_os.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let normalized = match raw.to_ascii_lowercase().as_str() {
        "windows" | "win" | "win32" => "windows",
        "macos" | "darwin" | "mac" => "macos",
        "linux" => "linux",
        _ => return Ok(()),
    };
    if worker.os.eq_ignore_ascii_case("auto") {
        let _guard = verify_mutation_guard();
        // Authenticate and pin in the same transaction. An earlier heartbeat
        // must never restore a revoked grant, even across two host processes.
        let updated = store.with_write_tx(|tx| {
            let Some(mut current) = tx.get_module_record::<VerifyWorkerTokenRecord>(
                KIND_VERIFY_WORKER_TOKEN, &worker.token_id,
            )? else { return Ok(None) };
            if current.revoked || current.token_hash != worker.token_hash || current.node_id != worker.node_id {
                return Ok(None);
            }
            if current.os == "auto" {
                current.os = normalized.to_string();
                tx.put_module_record(KIND_VERIFY_WORKER_TOKEN, &current.token_id, &current)?;
            }
            Ok(Some(current))
        }).map_err(storage_error)?;
        *worker = updated.ok_or(("worker_token_scope_denied", "Worker registration is no longer active".into()))?;
    }
    if !worker.os.eq_ignore_ascii_case(normalized) {
        return Err((
            "worker_os_mismatch",
            format!(
                "worker token '{}' is scoped to '{}', but this worker is running on '{}'",
                worker.node_id, worker.os, normalized
            ),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkerScope {
    #[default]
    All,
    Commands,
    Models,
}

impl WorkerScope {
    fn allows(self, model: bool) -> bool {
        match self {
            Self::All => true,
            Self::Commands => !model,
            Self::Models => model,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn register_worker(
    store: &Store, worker: &VerifyWorkerTokenRecord, capabilities: Vec<String>,
    max_slots: usize, busy_slots: usize, lockfile_hashes: Vec<String>,
    scope: WorkerScope, source: Option<&str>, directory: Directory,
) -> Result<(VerifyNodeRecord, Vec<String>), (&'static str, String)> {
    let source = source.or(worker.secure_source.as_deref());
    if source.is_some_and(|s| !matches!(s, "worker" | "host" | "delegated"))
        || ((worker.secure_source.is_some() || source == Some("delegated"))
            && worker.secure_source.as_deref() != source)
    {
        return Err(("worker_token_scope_denied", "Model source is outside the paired scope".into()));
    }
    let caps: Vec<String> = if capabilities.is_empty() {
        worker.allowed_caps.clone()
    } else {
        capabilities
            .into_iter()
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty() && (worker.allowed_caps.contains(c) || worker.allowed_caps.iter().any(|a| a == "*")))
            .collect()
    };
    if caps.is_empty() {
        return Err(("worker_token_scope_denied", "Worker has no permitted capability".into()));
    }
    let _guard = verify_mutation_guard();
    let rec = VerifyNodeRecord {
        task_scope: scope,
        model_source: source.map(str::to_owned),
        node_id: worker.node_id.clone(),
        os: worker.os.clone(),
        capabilities: caps,
        max_slots: max_slots.max(1),
        busy_slots,
        lockfile_hashes,
        last_heartbeat_ms: now_ms(),
        ttl_ms: DEFAULT_NODE_TTL_MS,
    };
    let registration = RegisteredNode {
        node: rec,
        registered_token_id: Some(worker.token_id.clone()),
        directory,
    };
    let accepted = store.with_write_tx(|tx| {
        if !authorization_active(&tx.snapshot(), worker)? { return Ok(false); }
        tx.put_module_record(KIND_VERIFY_NODE, &worker.node_id, &registration)?;
        Ok(true)
    }).map_err(storage_error)?;
    if !accepted {
        return Err(("worker_token_scope_denied", "Worker authorization is no longer active".into()));
    }
    let rec = registration.node;

    // Cancellation receipts must remain visible until the original lease
    // expires. A heartbeat never needs to decode every completed job.
    let cancel_job_ids = store.pending_worker_cancellations(
        &worker.node_id, &worker.token_id, rec.last_heartbeat_ms,
    ).map_err(storage_error)?;
    Ok((rec, cancel_job_ids))
}

pub fn list_nodes(store: &Store) -> Vec<VerifyNodeRecord> {
    let mut nodes: Vec<VerifyNodeRecord> = store
        .list_module_records(KIND_VERIFY_NODE)
        .unwrap_or_default();
    nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    nodes
}

// Validate eligibility and build the gate snapshot from the same heartbeats.
fn validated_capabilities(
    store: &Store, specs: &[SubtaskDispatchSpec], batch: &Batch,
) -> Result<BTreeSet<String>, (&'static str, String)> {
    let nodes = store.list_module_records::<RegisteredNode>(KIND_VERIFY_NODE).map_err(storage_error)?;
    let now = now_ms();
    for spec in specs {
        batch.check_target(spec, &nodes, now)?;
        let model = spec.mode.uses_model(spec.command.as_deref(), &spec.goal);
        let mut matching = nodes.iter().map(|r| &r.node)
            .filter(|n| n.is_online(now) && n.supports(&spec.target_os, &spec.target_cap)).peekable();
        // Preserve unbound "any" queues when no matching worker is online yet.
        if matching.peek().is_some() && !matching.any(|node| node.task_scope.allows(model)) {
            return Err(("spawn_gate_rejected", "No matching online worker allows this task type".into()));
        }
    }
    Ok(online_capabilities_for(nodes.iter().map(|n| &n.node), now))
}

fn online_capabilities_for<'a>(nodes: impl IntoIterator<Item = &'a VerifyNodeRecord>, now: i64) -> BTreeSet<String> {
    let mut caps = BTreeSet::new();
    for node in nodes {
        if node.is_online(now) {
            for cap in &node.capabilities {
                caps.insert(format!("{}:{}", node.os, cap));
            }
        }
    }
    caps
}

pub(crate) fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    run_git_env(dir, args, &[])
}

fn looks_like_secret_filename(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    file == ".env"
        || file.starts_with(".env.") && !file.ends_with(".example") && !file.ends_with(".sample")
        || file.ends_with(".pem")
        || file.ends_with(".p12")
        || file == "id_rsa"
        || file == "id_ed25519"
}

fn run_git_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Result<String, String> {
    let bytes = snapshot_git_bytes(dir, args, envs)?;
    String::from_utf8(bytes).map_err(|_| "Invalid Git response encoding".into())
}

fn snapshot_git_bytes(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    const LIMIT: usize = 32 * 1024 * 1024;
    let bin = nola_modules::local_models_plugins::find_binary_on_path("git")
        .unwrap_or_else(|| PathBuf::from("git"));
    let bytes = nola_tools::git::workspace_git_bytes(
        &bin, dir, args, envs, std::time::Duration::from_secs(90), LIMIT,
    )?;
    if bytes.len() > LIMIT { return Err("Git output exceeded snapshot limit".into()); }
    Ok(bytes)
}

fn preflight_and_bundle_snapshot(
    sandbox_path: &Path,
    bundle_path: &Path,
    include_dirty_worktree: bool,
    specs: &[SubtaskDispatchSpec],
) -> Result<String, (&'static str, String)> {
    // A bundle includes the entire repository, even when git -C points into
    // a subfolder. Do not widen the project displayed in the confirmation.
    let scope = run_git(sandbox_path, &["rev-parse", "--is-inside-work-tree", "--show-prefix"])
        .map_err(|e| ("git_error", e))?;
    if scope.trim_end_matches(['\r', '\n']) != "true" || scope.lines().count() != 2 {
        return Err(("git_error", "Select the Git repository root before dispatch".into()));
    }

    let mut all_paths = Vec::new();
    for untracked in [false, true] {
        let args = if untracked {
            &["ls-files", "-z", "--others", "--exclude-standard"][..]
        } else {
            &["ls-files", "-z", "--cached"][..]
        };
        let bytes = snapshot_git_bytes(sandbox_path, args, &[]).map_err(|e| ("git_error", e))?;
        for entry in bytes.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
            let path = std::str::from_utf8(entry).map_err(|_| (
                "cross_platform_preflight_failed", "Git paths must use UTF-8".to_string(),
            ))?;
            if looks_like_secret_filename(path) {
                return Err(("secret_blocked", "Snapshot includes a sensitive file".into()));
            }
            if untracked {
                let meta = fs::symlink_metadata(sandbox_path.join(path))
                    .map_err(|e| ("io_error", e.to_string()))?;
                if !meta.is_file() {
                    return Err(("cross_platform_preflight_failed", "Unsupported untracked file type".into()));
                }
                if meta.len() > MAX_UNTRACKED_FILE_BYTES {
                    return Err(("untracked_file_too_large", "An untracked file exceeds 16 MiB".into()));
                }
            }
            all_paths.push(path.to_owned());
        }
    }

    if let Err(errs) = preflight_cross_platform_paths(&all_paths) {
        return Err((
            "cross_platform_preflight_failed",
            errs.join("; "),
        ));
    }

    let head_oid = run_git(sandbox_path, &["rev-parse", "HEAD"])
        .map_err(|e| ("git_error", e))?
        .trim()
        .to_string();
    if let Some(parent) = bundle_path.parent() {
        fs::create_dir_all(parent).map_err(|e| ("io_error", e.to_string()))?;
    }
    let bundle_str = bundle_path.to_string_lossy().to_string();

    let porcelain = run_git(sandbox_path, &["status", "--porcelain", "-z"])
        .map_err(|e| ("git_error", e))?;
    if !include_dirty_worktree && !porcelain.trim().is_empty() {
        return Err(("dirty_workspace", "Commit changes or provide an isolated sandbox before verification".into()));
    }
    if porcelain.trim().is_empty() {
        model::validate_inputs(sandbox_path, &head_oid, specs).map_err(|e| ("spawn_gate_rejected", e))?;
        run_git(sandbox_path, &["bundle", "create", &bundle_str, "HEAD"])
            .map_err(|e| ("git_error", e))?;
        let bundled = run_git(sandbox_path, &["bundle", "list-heads", &bundle_str, "HEAD"])
            .map_err(|e| ("git_error", e))?;
        if bundled.split_whitespace().next() != Some(head_oid.as_str()) {
            let _ = fs::remove_file(bundle_path);
            return Err(("dirty_workspace", "Branch changed while packing the snapshot".into()));
        }
        return Ok(head_oid);
    }

    let tmp_index = bundle_path.with_extension("tmp.index");
    let _ = fs::remove_file(&tmp_index);
    let tmp_index_str = tmp_index.to_string_lossy().to_string();
    let tmp_ref = format!("refs/nola-verify-snap/{}", new_id().replace('-', ""));
    let snapshot_result = (|| -> Result<String, String> {
        let idx_env = [("GIT_INDEX_FILE", tmp_index_str.as_str())];
        run_git_env(sandbox_path, &["read-tree", "HEAD"], &idx_env)?;
        run_git_env(sandbox_path, &["add", "-A"], &idx_env)?;
        let tree_oid = run_git_env(sandbox_path, &["write-tree"], &idx_env)?.trim().to_string();
        let commit_envs = [
            ("GIT_INDEX_FILE", tmp_index_str.as_str()),
            ("GIT_AUTHOR_NAME", "Nola Verify"),
            ("GIT_AUTHOR_EMAIL", "verify@nola.local"),
            ("GIT_COMMITTER_NAME", "Nola Verify"),
            ("GIT_COMMITTER_EMAIL", "verify@nola.local"),
        ];
        let snap_oid = run_git_env(
            sandbox_path,
            &["commit-tree", &tree_oid, "-p", &head_oid, "-m", "nola verify working-tree snapshot"],
            &commit_envs,
        )?
        .trim()
        .to_string();
        Ok(snap_oid)
    })();
    let _ = fs::remove_file(&tmp_index);
    let snap_oid = snapshot_result.map_err(|e| ("git_error", e))?;
    model::validate_inputs(sandbox_path, &snap_oid, specs).map_err(|e| ("spawn_gate_rejected", e))?;
    run_git(sandbox_path, &["update-ref", &tmp_ref, &snap_oid]).map_err(|e| ("git_error", e))?;
    let bundle = run_git(sandbox_path, &["bundle", "create", &bundle_str, &tmp_ref]);
    let _ = run_git(sandbox_path, &["update-ref", "-d", &tmp_ref, &snap_oid]);
    bundle.map(|_| snap_oid).map_err(|e| ("git_error", e))
}

#[derive(Debug, Clone)]
pub struct CreateVerifyRunInput {
    pub conversation_id: String,
    pub repo_root: PathBuf,
    pub sandbox_path: Option<PathBuf>,
    pub specs: Vec<SubtaskDispatchSpec>,
    pub current_depth: u8,
    pub max_depth: u8,
    pub remaining_budget_usd: f64,
    pub lockfile_hash: Option<String>,
}

pub fn create_verify_run(
    store: &Store,
    input: CreateVerifyRunInput,
) -> Result<(VerifyRunRecord, Vec<VerifyJobRecord>), (&'static str, String)> {
    create_run(store, input, Batch::default())
}

fn create_run(
    store: &Store, input: CreateVerifyRunInput, mut batch: Batch,
) -> Result<(VerifyRunRecord, Vec<VerifyJobRecord>), (&'static str, String)> {
    // New runs have a unique id. Never block unrelated claims, heartbeats or
    // conversation deletion while Git packs a potentially large repository.
    let owner = input.conversation_id.trim();
    if owner.is_empty() {
        return Err(("invalid_params", "Missing conversation id".into()));
    }
    if store.conversation_deleted(owner).map_err(storage_error)? {
        return Err(("not_found", "Conversation was deleted".into()));
    }
    let repo_root = input
        .repo_root
        .canonicalize()
        .map_err(|e| ("invalid_params", format!("invalid repo_root: {e}")))?;
    let sandbox_path = input
        .sandbox_path
        .unwrap_or_else(|| repo_root.clone())
        .canonicalize()
        .map_err(|e| ("invalid_params", format!("invalid sandbox_path: {e}")))?;

    if !input.specs.is_empty() {
        let online_caps = validated_capabilities(store, &input.specs, &batch)?;
        let cluster = ClusterGateSnapshot {
            current_depth: input.current_depth,
            max_depth: input.max_depth,
            remaining_budget_usd: input.remaining_budget_usd,
            online_caps,
        };
        SpawnGatekeeper::validate_batch(&input.specs, &cluster)
            .map_err(|reason| ("spawn_gate_rejected", reason))?;
    }

    let run_id = format!("vr_{}", new_id().replace('-', ""));
    let epoch = 1u32;
    let bundle_path = verify_artifacts_root(store)
        .join(&run_id)
        .join(format!("epoch-{epoch}.bundle"));
    let needs_git = batch.requires_snapshot(&input.specs);
    let snapshot_oid = if needs_git {
        preflight_and_bundle_snapshot(&sandbox_path, &bundle_path, sandbox_path != repo_root, &input.specs)?
    } else { String::new() };

    let phase = if input.specs.is_empty() {
        "CODING"
    } else {
        "VERIFYING"
    };
    let run = VerifyRunRecord {
        run_id: run_id.clone(),
        conversation_id: owner.to_owned(),
        epoch,
        snapshot_oid,
        phase: phase.to_string(),
        repo_root: repo_root.to_string_lossy().to_string(),
        sandbox_path: sandbox_path.to_string_lossy().to_string(),
        bundle_path: if needs_git { bundle_path.to_string_lossy().into_owned() } else { String::new() },
        updated_at_ms: now_ms(),
    };
    let mut jobs = Vec::with_capacity(input.specs.len());
    for spec in input.specs {
        let job = make_job_record(&run, spec, input.lockfile_hash.clone(), jobs.len() + 1, &mut batch);
        jobs.push(job);
    }
    let _guard = verify_mutation_guard();
    if let Err(error) = save_batch(store, None, &run, &jobs, batch.coordinated) {
        // This uncommitted bundle belongs exclusively to the new run.
        let _ = fs::remove_file(&bundle_path);
        return Err(error);
    }
    Ok((run, jobs))
}

/// Optional selection from an existing v2 control page. Old clients can
/// still identify a run by ID alone. Every supplied field must match the
/// same stored run, even if the page was open across retries.
pub(crate) struct VerifySelection<'a> {
    pub id: &'a str,
    pub fields: &'a Value,
}

impl VerifySelection<'_> {
    fn validate(&self, run: &VerifyRunRecord) -> Result<(), (&'static str, String)> {
        if self.id != run.run_id || self.fields.get("conversation_id").is_some_and(|v| v != &run.conversation_id) {
            return Err(("not_found", "Run does not belong to this conversation".into()));
        }
        if self.fields.get("epoch").is_some_and(|v| v.as_u64() != Some(u64::from(run.epoch))) {
            return Err(("epoch_mismatch", "Task round changed".into()));
        }
        if self.fields.get("oid").is_some_and(|v| v != &run.snapshot_oid) {
            return Err(("oid_mismatch", "Task snapshot changed".into()));
        }
        if self.fields.get("phase").is_some_and(|v| v != &run.phase) {
            return Err(("invalid_phase", "Task phase changed".into()));
        }
        Ok(())
    }
}

pub(crate) fn dispatch_selected_run(
    store: &Store,
    selection: VerifySelection<'_>,
    dispatch: ControlDispatch,
) -> Result<(VerifyRunRecord, Vec<VerifyJobRecord>), (&'static str, String)> {
    let ControlDispatch { specs, current_depth, max_depth, remaining_budget_usd, lockfile_hash } = dispatch;
    let guard = verify_mutation_guard();
    let run = load_run(store, selection.id)?;
    selection.validate(&run)?;
    if list_jobs_for_run(store, &run.run_id)?.iter().any(|j| j.epoch == run.epoch && j.assignment.is_some()) {
        return Err(("invalid_phase", "Only the original coordinator may redispatch an assigned task.".into()));
    }
    let batch = Batch::default();
    // An isolated sandbox may be in the middle of patch application. A
    // clean project can be packed without blocking unrelated heartbeats.
    let _sandbox_guard = (run.repo_root != run.sandbox_path).then_some(guard);
    let cluster = ClusterGateSnapshot {
        current_depth,
        max_depth,
        remaining_budget_usd,
        online_caps: validated_capabilities(store, &specs, &batch)?,
    };
    dispatch_from_record(store, &run, None, specs, cluster, lockfile_hash, batch)
}

fn dispatch_from_record(
    store: &Store,
    expected: &VerifyRunRecord,
    repair_sandbox: Option<&Path>,
    specs: Vec<SubtaskDispatchSpec>,
    cluster: ClusterGateSnapshot,
    lockfile_hash: Option<String>,
    mut batch: Batch,
) -> Result<(VerifyRunRecord, Vec<VerifyJobRecord>), (&'static str, String)> {
    SpawnGatekeeper::validate_batch(&specs, &cluster)
        .map_err(|reason| ("spawn_gate_rejected", reason))?;

    if !matches!(expected.phase.as_str(), "CODING" | "FAILED" | "AWAITING_APPROVAL") {
        return Err(("invalid_phase", "Run is not ready for dispatch".into()));
    }
    let mut run = expected.clone();
    if let Some(sandbox) = repair_sandbox {
        run.sandbox_path = sandbox.to_string_lossy().into_owned();
    }
    if run.phase != "CODING" || list_jobs_for_run(store, &run.run_id)?.iter().any(|j| j.epoch == run.epoch) {
        run.epoch = run.epoch.checked_add(1).ok_or(("epoch_mismatch", "Epoch exhausted".into()))?;
    }
    let path = verify_artifacts_root(store).join(&run.run_id)
        .join(format!("epoch-{}-{}.bundle", run.epoch, new_id()));
    if batch.requires_snapshot(&specs) {
        run.snapshot_oid = preflight_and_bundle_snapshot(
            Path::new(&run.sandbox_path), &path, run.sandbox_path != run.repo_root, &specs,
        )?;
        run.bundle_path = path.to_string_lossy().into_owned();
    } else {
        run.snapshot_oid.clear();
        run.bundle_path.clear();
    }
    let mut jobs = Vec::with_capacity(specs.len());
    for spec in specs {
        let job = make_job_record(&run, spec, lockfile_hash.clone(), jobs.len() + 1, &mut batch);
        jobs.push(job);
    }
    run.phase = "VERIFYING".to_string();
    run.updated_at_ms = now_ms();
    if let Err(error) = save_batch(store, Some(expected), &run, &jobs, batch.coordinated) {
        // The filename belongs to this dispatch alone.
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok((run, jobs))
}

fn make_job_record(
    run: &VerifyRunRecord,
    spec: SubtaskDispatchSpec,
    lockfile_hash: Option<String>,
    index: usize,
    batch: &mut Batch,
) -> VerifyJobRecord {
    let assignment = batch.take(&spec.subtask_id);
    // A named Bot or role already has a human-readable title. Number only
    // anonymous checks. The subtask id still identifies every job on the wire.
    let named = assignment.as_ref().is_some_and(|a| a.identity.name.is_some());
    let verify_check_number = (batch.coordinated && !named).then_some(index)
        .filter(|n| spec.subtask_id == format!("check-{n}")).and_then(|n| u8::try_from(n).ok());
    VerifyJobRecord {
        assignment,
        verify_check_number,
        job_id: format!("vj_{}", new_id().replace('-', "")),
        run_id: run.run_id.clone(),
        epoch: run.epoch,
        subtask_id: spec.subtask_id,
        mode: spec.mode,
        access: spec.access,
        target_os: spec.target_os.trim().to_ascii_lowercase(),
        target_cap: spec.target_cap.trim().to_ascii_lowercase(),
        goal: spec.goal,
        touch_paths: spec.touch_paths,
        command: spec.command,
        lockfile_hash,
        claimed_by_node_id: None,
        slot_id: None,
        lease_expires_at_ms: 0,
        lease_id: None,
        claimed_token_id: None,
        question_protocol: 0,
        waiting_for_coordinator: false,
        model_source: None,
        hard_timeout_sec: spec.hard_timeout_sec,
        cancel_requested: false,
        claims: 0,
        status: "queued".to_string(),
        exit_code: None,
        summary: String::new(),
        artifacts: Vec::new(),
        updated_at_ms: now_ms(),
    }
}

pub(crate) fn pull_worker_job_scoped(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    slot_id: usize,
    lockfile_hashes: &[String],
    fenced: bool,
    model_source: Option<&str>,
    task_scope: &str,
    supports_questions: bool,
    accepts_assignments: bool,
) -> Result<Option<VerifyJobRecord>, (&'static str, String)> {
    if !matches!(task_scope,"all"|"models"|"commands"){
        return Err(("invalid_params","Unknown worker task scope".into()));
    }
    if (worker.secure_source.is_some() || model_source == Some("delegated"))
        && worker.secure_source.as_deref() != model_source {
        return Err(("worker_token_scope_denied", "Model source is outside the paired scope".into()));
    }
    let _guard = verify_mutation_guard();
    let now = now_ms();
    let registration = store.get_module_record::<RegisteredNode>(KIND_VERIFY_NODE, &worker.node_id)
        .map_err(storage_error)?
        .filter(|registration| registration.belongs_to(worker))
        .filter(|r| r.node.is_online(now) && slot_id < r.node.max_slots)
        .ok_or(("worker_token_scope_denied", "Worker must register an active slot".into()))?;
    let node = &registration.node;
    let candidate = store.with_read_snapshot(|view| {
        let jobs = view.list_module_records_matching::<VerifyJobRecord>(
            KIND_VERIFY_JOB, "$.status", &["queued", "running"],
        )?;
        let mut epochs = BTreeMap::new();
        // Prefer a warm lockfile cache, then the oldest queued job. Use the id to
        // break timestamp ties deterministically, without sorting the queue.
        let rank = |job: &VerifyJobRecord| {
            let warm = job.lockfile_hash.as_ref().is_some_and(|hash| lockfile_hashes.contains(hash));
            (!warm, job.updated_at_ms)
        };
        let mut best: Option<VerifyJobRecord> = None;
        for job in jobs {
            if job.status == "running" && job.lease_expires_at_ms > now
                && job.slot_id == Some(slot_id) && job.claimed_by_node_id.as_ref() == Some(&worker.node_id)
            {
                return Ok(None);
            }
            let reclaimable = fenced && job.status == "running"
                && job.lease_expires_at_ms > 0 && job.lease_expires_at_ms <= now;
            if job.cancel_requested || (job.status != "queued" && !reclaimable) { continue; }
            let model = job.uses_model();
            if let Some(a) = &job.assignment {
                if !fenced || !accepts_assignments || !a.can_resolve(&registration, model_source)
                    || (model && model_source != node.model_source.as_deref()) {
                    continue;
                }
            }
            if (model && (!fenced || !matches!(model_source, Some("host" | "worker" | "delegated"))))
                || !node.task_scope.allows(model)
                || (task_scope == "models" && !model) || (task_scope == "commands" && model)
            { continue; }
            let accepts = |cap: &String| cap == "*" || cap.eq_ignore_ascii_case(&job.target_cap);
            if !node.supports(&job.target_os, &job.target_cap) || !worker.allowed_caps.iter().any(accepts)
            { continue; }
            let epoch = match epochs.entry(job.run_id.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => *entry.insert(
                    view.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &job.run_id)?
                        .filter(|run| run.phase == "VERIFYING").map(|run| run.epoch)
                ),
            };
            if epoch == Some(job.epoch) && best.as_ref().is_none_or(|prev|
                (rank(&job), &job.job_id) < (rank(prev), &prev.job_id))
            {
                best = Some(job);
            }
        }
        Ok(best)
    }).map_err(storage_error)?;
    let Some(mut chosen) = candidate else { return Ok(None); };
    let previous_lease = chosen.lease_expires_at_ms;
    let previous_lease_id = chosen.lease_id.take();
    chosen.claimed_by_node_id = Some(worker.node_id.clone());
    chosen.slot_id = Some(slot_id);
    chosen.model_source = if chosen.uses_model() {
        model_source.map(str::to_owned)
    } else { None };
    chosen.lease_id = fenced.then(new_id);
    chosen.claimed_token_id = Some(worker.token_id.clone());
    chosen.artifacts.clear();
    chosen.summary.clear();
    chosen.claims = chosen.claims.saturating_add(1);
    chosen.status = "running".to_string();
    chosen.lease_expires_at_ms = now + DEFAULT_JOB_LEASE_MS;
    chosen.updated_at_ms = now;
    let supports_questions = supports_questions && match chosen.model_source.as_deref() {
        Some("host" | "delegated") => model::supports_questions(store, &chosen),
        Some("worker") => true,
        _ => false,
    };
    store.with_write_tx(|tx| {
        // Another Host process may have retired the run or revoked this
        // registration between the queue snapshot and lease publication.
        if !authorization_active(&tx.snapshot(), worker)?
            || !tx.get_module_record::<RegisteredNode>(KIND_VERIFY_NODE, &worker.node_id)?
                .is_some_and(|row| row.belongs_to(worker) && row.node.is_online(now)
                    && row.node.last_heartbeat_ms == node.last_heartbeat_ms
                    && row.directory.heartbeat_id == registration.directory.heartbeat_id)
            || !tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &chosen.run_id)?
                .is_some_and(|run| run.phase == "VERIFYING" && run.epoch == chosen.epoch)
        {
            return Ok(None);
        }
        let Some(mut current) = tx.get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, &chosen.job_id)? else {
            return Ok(None);
        };
        if current.cancel_requested || !matches!(current.status.as_str(), "queued" | "running")
            || current.lease_expires_at_ms != previous_lease || current.lease_id != previous_lease_id
            || current.epoch != chosen.epoch || current.run_id != chosen.run_id
        {
            return Ok(None);
        }
        if current.claims >= MAX_JOB_CLAIMS {
            current.status = "failed".into();
            current.summary = format!("Stopped after {MAX_JOB_CLAIMS} workers disappeared while they ran this task");
            current.lease_expires_at_ms = 0;
            current.updated_at_ms = now;
            questions::close(tx, &current)?;
            tx.put_module_record(KIND_VERIFY_JOB, &current.job_id, &current)?;
            if let Some(mut run) = tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &current.run_id)? { finish_epoch(tx, &mut run, now)?; }
            return Ok(None);
        }
        if let Some(a) = &current.assignment {
            // A paused, deleted, or replaced Bot must not run a stale profile
            // or be quietly substituted with a generic model reviewer.
            if !a.current(&tx.snapshot(), &current, now)? {
                current.status = "failed".into();
                current.summary = "Assigned Bot changed or is no longer available".into();
                current.lease_expires_at_ms = 0;
                current.updated_at_ms = now;
                questions::close(tx, &current)?;
                tx.put_module_record(KIND_VERIFY_JOB, &current.job_id, &current)?;
                if let Some(mut run) = tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &current.run_id)? {
                    finish_epoch(tx, &mut run, now)?;
                }
                return Ok(None);
            }
        }
        questions::on_claim(tx, &mut chosen, supports_questions)?;
        tx.put_module_record(KIND_VERIFY_JOB, &chosen.job_id, &chosen)?;
        Ok(Some(chosen))
    }).map_err(storage_error)
}

fn check_lease(
    store: &Store,
    job: &VerifyJobRecord,
    lease_id: Option<&str>,
) -> Result<(), (&'static str, String)> {
    let run = load_run(store, &job.run_id)?;
    // Past its time a lease is still good while nobody else took the job: a worker
    // that lost its connection or slept keeps its work. A new claim replaces the lease id.
    if job.lease_id.as_deref() != lease_id || (lease_id.is_none() && job.lease_expires_at_ms <= now_ms())
        || job.status != "running" || job.cancel_requested
        || run.phase != "VERIFYING" || run.epoch != job.epoch
    {
        return Err(("stale_lease", "Job lease no longer active".into()));
    }
    Ok(())
}

pub fn renew_worker_job(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    lease_id: Option<&str>,
    job_id: &str,
    progress_summary: Option<String>,
) -> Result<(VerifyJobRecord, bool), (&'static str, String)> {
    let _guard = verify_mutation_guard();
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str())
        || job.claimed_token_id.as_ref().is_some_and(|id| id != &worker.token_id)
    {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
    if job.cancel_requested && job.lease_id.as_deref() == lease_id {
        return Ok((job, true));
    }
    check_lease(store, &job, lease_id)?;
    let now = now_ms();
    job.lease_expires_at_ms = now + DEFAULT_JOB_LEASE_MS;
    // Earlier Workers sent the state as a placeholder on every renewal.
    // A heartbeat must not replace a meaningful progress note.
    if let Some(summary) = progress_summary.filter(|s| !s.trim().is_empty() && s.trim() != job.status) {
        job.summary = summary;
    }
    job.updated_at_ms = now;
    let cancel = job.cancel_requested;
    commit_worker_job(store, worker, &job)?;
    Ok((job, cancel))
}

pub fn verify_worker_bundle_access(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    run_id: &str,
    epoch: u32,
) -> Result<PathBuf, (&'static str, String)> {
    let _guard = verify_mutation_guard();
    if !store.with_read_snapshot(|view| authorization_active(view, worker)).map_err(storage_error)? {
        return Err(("worker_token_scope_denied", "Worker authorization is no longer active".into()));
    }
    let run = load_run(store, run_id)?;
    if run.phase != "VERIFYING" || run.epoch != epoch {
        return Err(("not_found", format!("epoch {epoch} not active for run '{run_id}'")));
    }
    let owns_job = list_jobs_for_run(store, run_id)?
        .into_iter()
        .any(|j| j.epoch == epoch && j.status == "running" && !j.cancel_requested && !j.task_only()
            && j.claimed_token_id.as_ref().is_none_or(|id| id == &worker.token_id)
            && j.lease_expires_at_ms > now_ms() && j.claimed_by_node_id.as_deref() == Some(worker.node_id.as_str()));
    if !owns_job {
        return Err((
            "job_ownership_mismatch",
            format!("worker '{}' has no active job lease for run '{run_id}'", worker.node_id),
        ));
    }
    let path = PathBuf::from(&run.bundle_path);
    if !path.is_file() {
        return Err(("not_found", "snapshot bundle file not found".into()));
    }
    Ok(path)
}

pub fn record_worker_blob(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    lease_id: Option<&str>,
    job_id: &str,
    raw_name: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<VerifyArtifactRef, (&'static str, String)> {
    let _guard = verify_mutation_guard();
    if bytes.len() > MAX_ARTIFACT_BLOB_BYTES {
        return Err(("payload_too_large", "artifact exceeds 32 MiB limit".into()));
    }
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str())
        || job.claimed_token_id.as_ref().is_some_and(|id| id != &worker.token_id)
    {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
    check_lease(store, &job, lease_id)?;
    let safe_name = normalize_rel_path(raw_name)
        .map_err(|e| ("invalid_params", format!("invalid blob name: {e}")))?;
    if safe_name.contains('/') {
        return Err((
            "invalid_params",
            "blob name must be a single filename without slashes".into(),
        ));
    }
    let dir = verify_artifacts_root(store).join(&job.run_id).join(&job.job_id);
    fs::create_dir_all(&dir).map_err(|e| ("io_error", e.to_string()))?;
    let dest = dir.join(&safe_name);
    if dest.symlink_metadata().is_ok_and(|m| !m.file_type().is_file()) {
        return Err(("invalid_params", "Artifact is not a regular file".into()));
    }
    nola_store::atomic_write_restricted(&dest, bytes).map_err(|e| ("io_error", e.to_string()))?;

    let artifact = VerifyArtifactRef {
        name: safe_name.clone(),
        rel_path: format!("{}/{}/{}", job.run_id, job.job_id, safe_name),
        sha256: sha256_hex(bytes),
        bytes: bytes.len(),
        content_type: if content_type.trim().is_empty() {
            "application/octet-stream".to_string()
        } else {
            content_type.to_string()
        },
        uploaded_at_ms: now_ms(),
    };
    job.artifacts.retain(|a| a.name != safe_name);
    job.artifacts.push(artifact.clone());
    job.updated_at_ms = now_ms();
    commit_worker_job(store, worker, &job)?;
    Ok(artifact)
}

pub fn complete_worker_job(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    lease_id: Option<&str>,
    job_id: &str,
    status: &str,
    exit_code: Option<i32>,
    summary: String,
) -> Result<(VerifyJobRecord, VerifyRunRecord), (&'static str, String)> {
    let _guard = verify_mutation_guard();
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str())
        || job.claimed_token_id.as_ref().is_some_and(|id| id != &worker.token_id)
    {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
    let normalized_status = match status.trim().to_ascii_lowercase().as_str() {
        "completed" | "ok" | "passed" if exit_code == Some(0) => "completed",
        "cancelled" | "canceled" => "cancelled",
        _ => "failed",
    };
    // The worker repeats a report whose answer got lost.
    if lease_id.is_some() && job.lease_id.as_deref() == lease_id && !job.cancel_requested
        && job.status == normalized_status && job.exit_code == exit_code
    {
        let run = load_run(store, &job.run_id)?;
        return Ok((job, run));
    }
    check_lease(store, &job, lease_id)?;
    if status == "released" { return release_job(store, worker, job); }
    job.status = normalized_status.to_string();
    job.exit_code = exit_code;
    job.summary = summary;
    job.updated_at_ms = now_ms();
    let run = commit_worker_job(store, worker, &job)?;
    Ok((job, run))
}

/// The worker shuts down in the middle of a job. Another one can start it over at once.
fn release_job(
    store: &Store, worker: &VerifyWorkerTokenRecord, mut job: VerifyJobRecord,
) -> Result<(VerifyJobRecord, VerifyRunRecord), (&'static str, String)> {
    let given_back = store.with_write_tx(|tx| {
        let current = tx.get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, &job.job_id)?;
        if !authorization_active(&tx.snapshot(), worker)?
            || !current.is_some_and(|now| now.status == "running" && now.lease_id == job.lease_id && !now.cancel_requested) { return Ok(false); }
        questions::close(tx, &job)?;
        job.status = "queued".into();
        (job.claimed_by_node_id, job.claimed_token_id, job.slot_id, job.lease_id) = (None, None, None, None);
        job.lease_expires_at_ms = 0;
        // Handed back in good order, which says nothing against the job.
        job.claims = job.claims.saturating_sub(1);
        job.artifacts.clear();
        job.updated_at_ms = now_ms();
        tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, &job)?;
        Ok(true)
    }).map_err(storage_error)?;
    if !given_back { return Err(("stale_lease", "Job lease no longer active".into())); }
    let run = load_run(store, &job.run_id)?;
    Ok((job, run))
}

fn cancel_active_job(job: &mut VerifyJobRecord, now: i64) -> bool {
    if !matches!(job.status.as_str(), "queued" | "running") { return false; }
    job.cancel_requested = true;
    job.status = "cancelled".to_owned();
    job.updated_at_ms = now;
    true
}

/// Called inside the session-tree deletion transaction. Keep the audit records
/// and invalidate all outstanding leases before any worker can claim the work.
pub(crate) fn retire_conversation_runs(
    tx: &nola_store::StoreTx<'_>, owners: &[String],
) -> Result<(), StoreError> {
    let owners: Vec<_> = owners.iter().map(String::as_str).collect();
    let mut runs = tx.snapshot().conversation_records::<VerifyRunRecord>(KIND_VERIFY_RUN, &owners)?;
    let now = now_ms();
    for run in &mut runs {
        if matches!(run.phase.as_str(), "VERIFYING" | "FIXING" | "AWAITING_APPROVAL" | "CODING") {
            run.phase = "CANCELLED".into();
            run.updated_at_ms = now;
            tx.put_module_record(KIND_VERIFY_RUN, &run.run_id, run)?;
        }
    }
    let ids: Vec<_> = runs.iter().filter(|r| r.phase != "APPROVED")
        .map(|r| r.run_id.as_str()).collect();
    for mut job in tx.list_module_records_matching::<VerifyJobRecord>(KIND_VERIFY_JOB, "$.run_id", &ids)? {
        if cancel_active_job(&mut job, now) {
            questions::close(tx, &job)?;
            tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, &job)?;
        }
    }
    Ok(())
}

pub fn cancel_verify_run(
    store: &Store,
    run_id: &str,
) -> Result<(VerifyRunRecord, usize), (&'static str, String)> {
    cancel_selected_run(store, VerifySelection { id: run_id, fields: &Value::Null })
}

pub(crate) fn cancel_selected_run(
    store: &Store,
    selection: VerifySelection<'_>,
) -> Result<(VerifyRunRecord, usize), (&'static str, String)> {
    let _guard = verify_mutation_guard();
    store.with_write_tx(|tx| {
        let Some(mut run) = tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, selection.id)? else {
            return Ok(Err(("not_found", "Task not found".into())));
        };
        if let Err(error) = selection.validate(&run) { return Ok(Err(error)); }
        if run.phase == "APPROVED" {
            return Ok(Err(("invalid_phase", "Approved run is immutable".into())));
        }
        if tx.conversation_deleted(&run.conversation_id)? {
            return Ok(Err(("not_found", "Conversation was deleted".into())));
        }
        if run.phase == "CANCELLED" { return Ok(Ok((run, 0))); }
        run.phase = "CANCELLED".into();
        run.updated_at_ms = now_ms();
        let mut cancelled = 0;
        for mut job in tx.list_module_records_matching::<VerifyJobRecord>(KIND_VERIFY_JOB, "$.run_id", &[selection.id])? {
            if cancel_active_job(&mut job, run.updated_at_ms) {
                questions::close(tx, &job)?;
                tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, &job)?;
                cancelled += 1;
            }
        }
        tx.put_module_record(KIND_VERIFY_RUN, selection.id, &run)?;
        Ok(Ok((run, cancelled)))
    }).map_err(storage_error)?
}

/// Secondary audit + safe `git apply` of a Fixer `.patch` artifact into the Mac sandbox.
pub fn apply_audited_worker_patch(
    store: &Store,
    run_id: &str,
    job_id: &str,
    blob_name: &str,
) -> Result<Vec<String>, (&'static str, String)> {
    let _guard = verify_mutation_guard();
    let run = load_run(store, run_id)?;
    let job = load_job(store, job_id)?;
    if job.run_id != run.run_id {
        return Err(("invalid_params", "job does not belong to run".into()));
    }
    if run.repo_root == run.sandbox_path || run.epoch != job.epoch || run.phase != "FAILED"
        || job.status != "completed" || job.access != VerifyAccessMode::ReadWrite
        || job.mode != VerifyTaskMode::AgentLoop || !blob_name.ends_with(".patch")
        || !job.artifacts.iter().any(|a| a.name == blob_name)
    {
        return Err(("invalid_params", "Patch requires a completed fixer in an isolated sandbox".into()));
    }
    let safe_name = normalize_rel_path(blob_name)
        .map_err(|e| ("invalid_params", format!("invalid blob name: {e}")))?;
    let patch_path = verify_artifacts_root(store)
        .join(&run.run_id)
        .join(&job.job_id)
        .join(&safe_name);
    let patch_text = fs::read_to_string(&patch_path)
        .map_err(|e| ("not_found", format!("patch artifact not found: {e}")))?;

    if !job.artifacts.iter().any(|a| a.name == safe_name && a.sha256 == sha256_hex(patch_text.as_bytes())) {
        return Err(("patch_audit_rejected", "Patch contents changed after upload".into()));
    }
    let touched = audit_git_patch(&patch_text, &job.touch_paths)
        .map_err(|reason| ("patch_audit_rejected", reason))?;

    let sandbox = PathBuf::from(&run.sandbox_path);
    let managed = sandbox == coordination::repair_path(store, &run.run_id, run.epoch);
    let mut batch = Batch::default();
    let checks = if managed {
        let checks: Vec<_> = list_jobs_for_run(store, run_id)?.into_iter()
            .filter(|j| j.epoch.checked_add(1) == Some(run.epoch) && j.access == VerifyAccessMode::ReadOnly)
            .map(|j| {
                batch.preserve(j.subtask_id.clone(), j.assignment);
                SubtaskDispatchSpec {
                    subtask_id: j.subtask_id, mode: j.mode, access: j.access, target_os: j.target_os,
                    target_cap: j.target_cap, goal: j.goal, touch_paths: j.touch_paths, max_steps: 1,
                    hard_timeout_sec: j.hard_timeout_sec, command: j.command,
                }
            }).collect();
        let online_caps = validated_capabilities(store, &checks, &batch)?;
        let cluster = ClusterGateSnapshot {
            current_depth: 0, max_depth: 1, remaining_budget_usd: DEFAULT_VERIFY_BATCH_BUDGET_USD, online_caps,
        };
        SpawnGatekeeper::validate_batch(&checks, &cluster).map_err(|e| ("spawn_gate_rejected", e))?;
        Some((checks, cluster))
    } else { None };
    for rel in &touched {
        let mut cursor = sandbox.clone();
        for comp in std::path::Path::new(rel).components() {
            cursor.push(comp);
            if let Ok(meta) = std::fs::symlink_metadata(&cursor) {
                if meta.file_type().is_symlink() {
                    return Err((
                        "patch_audit_rejected",
                        format!("patch target '{rel}' traverses symlink '{}'", cursor.display()),
                    ));
                }
            }
        }
        if !nola_tools::path_within_workspace(&sandbox, &cursor) {
            return Err((
                "patch_audit_rejected",
                format!("patch target '{rel}' escapes sandbox root"),
            ));
        }
    }
    let patch_arg = patch_path.to_string_lossy().to_string();
    run_git(&sandbox, &["apply", "--check", &patch_arg])
        .map_err(|e| ("git_apply_failed", e))?;
    run_git(&sandbox, &["apply", &patch_arg])
        .map_err(|e| ("git_apply_failed", e))?;
    if let Some((checks, cluster)) = checks {
        if let Err(e) = dispatch_from_record(store, &run, None, checks, cluster, None, batch) {
            run_git(&sandbox, &["apply", "--reverse", &patch_arg])
                .map_err(|rollback| ("git_apply_failed", format!("{}; rollback failed: {rollback}", e.1)))?;
            return Err(e);
        }
    }
    Ok(touched)
}

/// Idempotent epoch-bound approval (`APPROVE` or `REQUEST_CHANGES`).
pub fn decide_verify_approval(
    store: &Store,
    run_id: &str,
    epoch: u32,
    expected_oid: &str,
    action: &str,
    feedback: String,
    actor: String,
) -> Result<(VerifyApprovalRecord, VerifyRunRecord), (&'static str, String)> {
    let _guard = verify_mutation_guard();
    let mut run = load_run(store, run_id)?;
    let normalized_action = match action.trim().to_ascii_uppercase().as_str() {
        "APPROVE" => "APPROVE",
        "REQUEST_CHANGES" | "REJECT" => "REQUEST_CHANGES",
        other => {
            return Err((
                "invalid_params",
                format!("unsupported approval action '{other}' (expected APPROVE or REQUEST_CHANGES)"),
            ));
        }
    };
    if run.epoch != epoch {
        return Err((
            "epoch_mismatch",
            format!("run '{run_id}' is on epoch {}, got {epoch}", run.epoch),
        ));
    }
    if run.snapshot_oid != expected_oid.trim() {
        return Err((
            "oid_mismatch",
            format!(
                "expected oid '{}' does not match active snapshot '{}'",
                expected_oid.trim(),
                run.snapshot_oid
            ),
        ));
    }

    let approval_key = format!("{run_id}:{epoch}");
    if store
        .get_module_record::<VerifyApprovalRecord>(KIND_VERIFY_APPROVAL, &approval_key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .is_some()
    {
        return Err((
            "already_decided",
            format!("approval for ({run_id}, epoch {epoch}) already recorded"),
        ));
    }

    if !matches!(run.phase.as_str(), "AWAITING_APPROVAL" | "FAILED" | "CODING") {
        return Err(("invalid_phase", "Run is not ready for review".into()));
    }
    let mut verified_ref = None;
    if normalized_action == "APPROVE" {
        let jobs = list_jobs_for_run(store, run_id)?;
        let mut current = jobs.iter().filter(|job| job.epoch == epoch).peekable();
        if run.phase != "AWAITING_APPROVAL" || current.peek().is_none()
            || !current.clone().any(|j| j.mode == VerifyTaskMode::DeterministicJob)
            || !current.all(|job| job.status == "completed" && job.exit_code == Some(0)
                && !job.cancel_requested && job.access == VerifyAccessMode::ReadOnly
                && (job.model_source.is_some() || job.command.as_deref().is_some_and(|c| !c.trim().is_empty() && c.trim() != "true")))
        {
            return Err(("invalid_phase", "Current snapshot has not passed verification".into()));
        }
        let repo_root = PathBuf::from(&run.repo_root);
        let bundle = PathBuf::from(&run.bundle_path);
        if bundle.is_file() {
            let bundle_str = bundle.to_string_lossy().to_string();
            let fetch_ref = run_git(&repo_root, &["bundle", "list-heads", &bundle_str])
                .ok()
                .and_then(|out| {
                    out.lines()
                        .filter_map(|l| l.split_whitespace().nth(1))
                        .next()
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| "HEAD".to_string());
            run_git(&repo_root, &["fetch", "--no-write-fetch-head", &bundle_str, &fetch_ref])
                .map_err(|e| ("git_error", e))?;
        }
        let ref_name = format!("refs/heads/verified/{run_id}");
        run_git(&repo_root, &["update-ref", &ref_name, &run.snapshot_oid, ""])
            .map_err(|e| ("git_error", e))?;
        verified_ref = Some(ref_name);
        run.phase = "APPROVED".to_string();
    } else {
        run.epoch = run.epoch.saturating_add(1);
        run.phase = "CODING".to_string();
    }
    run.updated_at_ms = now_ms();

    let approval = VerifyApprovalRecord {
        approval_key: approval_key.clone(),
        run_id: run_id.to_string(),
        epoch,
        expected_oid: run.snapshot_oid.clone(),
        action: normalized_action.to_string(),
        feedback,
        actor,
        verified_ref,
        decided_at_ms: now_ms(),
    };
    store.with_write_tx(|tx| {
        tx.put_module_record(KIND_VERIFY_APPROVAL, &approval_key, &approval)?;
        tx.put_module_record(KIND_VERIFY_RUN, &run.run_id, &run)
    }).map_err(|e| ("storage_error", e.to_string()))?;
    Ok((approval, run))
}

fn storage_error(error: StoreError) -> (&'static str, String) {
    ("storage_error", error.to_string())
}

fn error_json((code, message): (&'static str, String)) -> Value {
    json!({ "ok": false, "error": code, "message": message })
}

fn runs_for_conversation(
    view: &StoreSnapshot<'_>,
    conversation_id: &str,
) -> Result<Vec<VerifyRunRecord>, StoreError> {
    if conversation_id.is_empty() { return Ok(Vec::new()); }
    view.conversation_records(KIND_VERIFY_RUN, &[conversation_id])
}

fn records_for_runs<T: serde::de::DeserializeOwned>(
    view: &StoreSnapshot<'_>,
    kind: &str,
    runs: &[VerifyRunRecord],
) -> Result<Vec<T>, StoreError> {
    let ids: Vec<_> = runs.iter().map(|run| run.run_id.as_str()).collect();
    view.list_module_records_matching(kind, "$.run_id", &ids)
}

fn sort_jobs(jobs: &mut [VerifyJobRecord]) {
    // Lease renewals and completions change updated_at_ms independently.
    // A live board must keep the same rows in place while workers run.
    jobs.sort_unstable_by(|a, b| {
        (a.epoch, a.verify_check_number, &a.subtask_id, &a.job_id)
            .cmp(&(b.epoch, b.verify_check_number, &b.subtask_id, &b.job_id))
    });
}

fn present_jobs(jobs: &mut [VerifyJobRecord], locale: crate::tui::i18n::TuiLocale) {
    sort_jobs(jobs);
    for job in jobs {
        // Only a runner failure uses -1. Keep command output and model replies verbatim.
        if job.status == "failed" && job.exit_code == Some(-1) {
            job.summary = crate::reasons::worker_failure(&job.summary, locale);
        }
    }
}

pub fn list_verify_runs_json(store: &Store, conversation_id: Option<&str>) -> Value {
    try_list_verify_runs_json(store, conversation_id, crate::tui::i18n::TuiLocale::detect())
        .unwrap_or_else(error_json)
}

pub(crate) fn try_list_verify_runs_json(
    store: &Store, conversation_id: Option<&str>, locale: crate::tui::i18n::TuiLocale,
) -> Result<Value, (&'static str, String)> {
    let (mut runs, jobs, approvals) = store.with_read_snapshot(|view| {
        let runs = match conversation_id.map(str::trim) {
            Some(id) => runs_for_conversation(view, id)?,
            None => view.list_module_records(KIND_VERIFY_RUN)?,
        };
        let mut jobs = records_for_runs::<VerifyJobRecord>(view, KIND_VERIFY_JOB, &runs)?;
        questions::project(view, &mut jobs)?;
        let approvals = records_for_runs::<VerifyApprovalRecord>(view, KIND_VERIFY_APPROVAL, &runs)?;
        Ok((runs, jobs, approvals))
    }).map_err(storage_error)?;

    // Release the WAL snapshot before grouping and serializing a potentially long history.
    runs.sort_unstable_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms).then_with(|| a.run_id.cmp(&b.run_id)));
    let mut by_run = BTreeMap::<_, Vec<_>>::new();
    for job in jobs {
        by_run.entry(job.run_id.clone()).or_default().push(job);
    }
    let mut decisions = BTreeMap::<_, Vec<_>>::new();
    for approval in approvals {
        decisions.entry(approval.run_id.clone()).or_default().push(approval);
    }
    let items: Vec<_> = runs.into_iter().map(|run| {
        let mut jobs = by_run.remove(&run.run_id).unwrap_or_default();
        present_jobs(&mut jobs, locale);
        let approvals = decisions.remove(&run.run_id).unwrap_or_default();
        json!({ "run": run, "jobs": jobs, "approvals": approvals })
    }).collect();
    Ok(json!({ "ok": true, "runs": items }))
}

pub fn get_verify_run_snapshot(store: &Store, run_id: &str) -> Result<Value, (&'static str, String)> {
    verify_run_for_reader(store, run_id, crate::tui::i18n::TuiLocale::detect())
}

pub(crate) fn verify_run_for_reader(
    store: &Store, run_id: &str, locale: crate::tui::i18n::TuiLocale,
) -> Result<Value, (&'static str, String)> {
    let (run, mut jobs, approvals) = store.with_read_snapshot(|view| {
        let Some(run) = view.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, run_id)? else {
            return Ok(None);
        };
        let mut jobs = records_for_runs::<VerifyJobRecord>(view, KIND_VERIFY_JOB, std::slice::from_ref(&run))?;
        questions::project(view, &mut jobs)?;
        let approvals = records_for_runs::<VerifyApprovalRecord>(view, KIND_VERIFY_APPROVAL, std::slice::from_ref(&run))?;
        Ok(Some((run, jobs, approvals)))
    }).map_err(storage_error)?
        .ok_or_else(|| ("not_found", format!("verify run '{run_id}' not found")))?;
    present_jobs(&mut jobs, locale);
    Ok(json!({ "ok": true, "run": run, "jobs": jobs, "approvals": approvals }))
}

pub fn resolve_run_blob_path(
    store: &Store,
    run_id: &str,
    job_id: &str,
    raw_name: &str,
) -> Result<PathBuf, (&'static str, String)> {
    let safe_name = normalize_rel_path(raw_name)
        .map_err(|e| ("invalid_params", format!("invalid blob name: {e}")))?;
    if safe_name.contains('/') {
        return Err(("invalid_params", "blob name must not contain slashes".into()));
    }
    let job = load_job(store, job_id)?;
    if job.run_id != run_id || !job.artifacts.iter().any(|a| a.name == safe_name) {
        return Err(("not_found", "Artifact not registered for this job".into()));
    }
    let path = verify_artifacts_root(store)
        .join(run_id)
        .join(job_id)
        .join(&safe_name);
    if !path.is_file() {
        return Err(("not_found", "artifact blob not found".into()));
    }
    Ok(path)
}

fn load_run(store: &Store, run_id: &str) -> Result<VerifyRunRecord, (&'static str, String)> {
    store
        .get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, run_id)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", format!("verify run '{run_id}' not found")))
}

fn save_batch(
    store: &Store, expected: Option<&VerifyRunRecord>, run: &VerifyRunRecord, jobs: &[VerifyJobRecord], coordinated: bool,
) -> Result<(), (&'static str, String)> {
    let committed = store.with_write_tx(|tx| {
        if tx.conversation_deleted(&run.conversation_id)? {
            return Err(StoreError::Other("conversation_deleted".into()));
        }
        if tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &run.run_id)?.as_ref() != expected {
            return Ok(false);
        }
        // Snapshot generation may have outlived the Bot or its pairing.
        // Check the entire batch in this transaction, before publishing any job.
        let now = now_ms();
        for job in jobs {
            if let Some(a) = &job.assignment {
                if !a.current(&tx.snapshot(), job, now)? { return Ok(false); }
            }
        }
        tx.put_module_record(KIND_VERIFY_RUN, &run.run_id, run)?;
        for job in jobs {
            tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, job)?;
            if coordinated { questions::open(tx, job)?; }
        }
        Ok(true)
    }).map_err(storage_error)?;
    committed.then_some(()).ok_or(("invalid_phase", "Task changed while preparing the snapshot".into()))
}

fn load_job(store: &Store, job_id: &str) -> Result<VerifyJobRecord, (&'static str, String)> {
    store
        .get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, job_id)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", format!("verify job '{job_id}' not found")))
}

/// Only the current lease may publish a result. Read the run and siblings
/// after the job update so simultaneous completions cannot strand an epoch.
fn commit_worker_job(
    store: &Store, worker: &VerifyWorkerTokenRecord, job: &VerifyJobRecord,
) -> Result<VerifyRunRecord, (&'static str, String)> {
    store.with_write_tx(|tx| {
        if !authorization_active(&tx.snapshot(), worker)? { return Ok(None); }
        let Some(mut run) = tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &job.run_id)?
        else { return Ok(None); };
        let Some(current) = tx.get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, &job.job_id)?
        else { return Ok(None); };
        if run.phase != "VERIFYING" || run.epoch != job.epoch || current.epoch != job.epoch
            || current.run_id != run.run_id || current.cancel_requested || current.status != "running"
            || current.lease_id != job.lease_id || (job.lease_id.is_none() && current.lease_expires_at_ms <= now_ms())
            || current.claimed_token_id != job.claimed_token_id || current.claimed_by_node_id != job.claimed_by_node_id
        {
            return Ok(None);
        }
        tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, job)?;
        if job.status != "running" {
            questions::close(tx, job)?;
            finish_epoch(tx, &mut run, job.updated_at_ms)?;
        }
        Ok(Some(run))
    }).map_err(storage_error)?.ok_or(("stale_lease", "Job lease no longer active".into()))
}

fn finish_epoch(tx: &StoreTx<'_>, run: &mut VerifyRunRecord, now: i64) -> Result<(), StoreError> {
    if run.phase != "VERIFYING" { return Ok(()); }
    let jobs = tx.list_module_records_matching::<VerifyJobRecord>(
        KIND_VERIFY_JOB, "$.run_id", &[&run.run_id],
    )?;
    let mut current = jobs.iter().filter(|j| j.epoch == run.epoch);
    if current.clone().next().is_none()
        || !current.clone().all(|j| matches!(j.status.as_str(), "completed" | "failed" | "cancelled"))
    {
        return Ok(());
    }
    let passed = current.clone().all(|j| j.status == "completed" && j.access == VerifyAccessMode::ReadOnly);
    run.phase = if !passed {
        "FAILED"
    } else if current.any(|j| j.mode == VerifyTaskMode::DeterministicJob) {
        "AWAITING_APPROVAL"
    } else {
        "CODING"
    }.into();
    run.updated_at_ms = now;
    tx.put_module_record(KIND_VERIFY_RUN, &run.run_id, run)
}

fn list_jobs_for_run(store: &Store, run_id: &str) -> Result<Vec<VerifyJobRecord>, (&'static str, String)> {
    let mut jobs: Vec<VerifyJobRecord> = store
        .list_module_records_matching::<VerifyJobRecord>(KIND_VERIFY_JOB, "$.run_id", &[run_id])
        .map_err(|e| ("storage_error", e.to_string()))?
        .into_iter()
        .filter(|j| j.run_id == run_id)
        .collect();
    sort_jobs(&mut jobs);
    Ok(jobs)
}

/// The two control endpoints must use identical admission limits. Defaults
/// apply only to omitted values, never to malformed or overflowing limits.
#[derive(Deserialize)]
pub(crate) struct ControlDispatch {
    #[serde(skip)]
    pub specs: Vec<SubtaskDispatchSpec>,
    #[serde(default)]
    pub current_depth: u8,
    #[serde(default = "default_verify_depth")]
    pub max_depth: u8,
    #[serde(default = "default_verify_budget")]
    pub remaining_budget_usd: f64,
    pub lockfile_hash: Option<String>,
}

fn default_verify_depth() -> u8 { 1 }
fn default_verify_budget() -> f64 { DEFAULT_VERIFY_BATCH_BUDGET_USD }

impl ControlDispatch {
    pub fn parse(body: &Value) -> Result<Self, (&'static str, String)> {
        reject_unresolved_assignment(body)?;
        let mut dispatch = Self::deserialize(body).map_err(|e| ("invalid_params", e.to_string()))?;
        if !dispatch.remaining_budget_usd.is_finite() || dispatch.remaining_budget_usd < 0.0 {
            return Err(("invalid_params", "remaining_budget_usd".into()));
        }
        if let Some(specs) = body.get("specs") {
            dispatch.specs = parse_dispatch_specs(specs)?;
        }
        Ok(dispatch)
    }
}

fn reject_unresolved_assignment(value: &Value) -> Result<(), (&'static str, String)> {
    if ["assignment", "target_node_id", "bot_id", "role", "node_id", "node_bot"]
        .iter().any(|key| value.get(*key).is_some())
    {
        return Err(("invalid_params", "Assigned tasks must be dispatched by the main conversation.".into()));
    }
    Ok(())
}

pub fn parse_dispatch_specs(val: &Value) -> Result<Vec<SubtaskDispatchSpec>, (&'static str, String)> {
    let arr = val.as_array().ok_or_else(|| ("invalid_params", "specs".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        reject_unresolved_assignment(item)?;
        let spec: SubtaskDispatchSpec = serde_json::from_value(item.clone())
            .map_err(|e| ("invalid_params", format!("invalid subtask spec: {e}")))?;
        out.push(spec);
    }
    Ok(out)
}

pub(crate) fn try_summarize_nodes_json(
    store: &Store, sharing: bool, runtime: &nola_engine::ConversationRuntime,
) -> Result<Value, (&'static str, String)> {
    let (mut raw_nodes, active_runs, jobs) = store.with_read_snapshot(|view| {
        let nodes = view.list_module_records::<VerifyNodeRecord>(KIND_VERIFY_NODE)?;
        let runs = view.list_module_records_matching::<VerifyRunRecord>(
            KIND_VERIFY_RUN, "$.phase", &["VERIFYING", "FIXING"],
        )?;
        let jobs = if runs.is_empty() {
            Vec::new()
        } else {
            view.list_module_records_matching::<VerifyJobRecord>(KIND_VERIFY_JOB, "$.status", &["running"])?
        };
        Ok((nodes, runs, jobs))
    }).map_err(storage_error)?;
    let now = now_ms();
    raw_nodes.sort_unstable_by(|a, b| a.node_id.cmp(&b.node_id));
    let online_caps = online_capabilities_for(&raw_nodes, now);
    let epochs: BTreeMap<_, _> = active_runs.iter().map(|r| (r.run_id.as_str(), r.epoch)).collect();
    let mut active_by_node = BTreeMap::<_, Vec<_>>::new();
    let mut active_job_count = 0usize;
    for job in jobs {
        if job.cancel_requested || job.lease_expires_at_ms <= now
            || epochs.get(job.run_id.as_str()) != Some(&job.epoch) { continue; }
        let Some(node_id) = job.claimed_by_node_id else { continue; };
        active_by_node.entry(node_id).or_default().push(json!({
            "job_id": job.job_id,
            "run_id": job.run_id,
            "subtask_id": job.subtask_id,
            "command": job.command,
            "slot_id": job.slot_id,
        }));
        active_job_count += 1;
    }
    let mut by_os: BTreeMap<String, usize> = BTreeMap::new();
    let mut online_nodes_count = 0usize;
    let mut busy_nodes_count = 0usize;
    let total_nodes_count = raw_nodes.len();
    let nodes: Vec<Value> = raw_nodes
        .into_iter()
        .map(|n| {
            let online = n.is_online(now);
            if online {
                online_nodes_count += 1;
                *by_os.entry(n.os.clone()).or_default() += 1;
            }
            let node_active_jobs = active_by_node.remove(&n.node_id).unwrap_or_default();
            let active_job_count = node_active_jobs.len();
            let effective_busy = n.busy_slots.max(active_job_count);
            let invoked = online && (active_job_count > 0 || effective_busy > 0);
            if invoked {
                busy_nodes_count += 1;
            }
            json!({
                "node_id": n.node_id,
                "os": n.os,
                "capabilities": n.capabilities,
                "task_scope": n.task_scope,
                "model_source": n.model_source,
                "max_slots": n.max_slots,
                "busy_slots": effective_busy,
                "lockfile_hashes": n.lockfile_hashes,
                "last_heartbeat_ms": n.last_heartbeat_ms,
                "online": online,
                "invoked": invoked,
                "active_job_count": active_job_count,
                "active_jobs": node_active_jobs,
            })
        })
        .collect();
    let host_os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    // Preserve verification-only counters. The compact device indicator
    // also covers conversations and work this machine accepts as a worker.
    let host_invoked = !active_runs.is_empty();
    let worker = crate::cli::desktop_worker_slots();
    let in_use = crate::continuity::collaboration_active(store)?;
    let sharing = sharing || worker.is_some() || online_nodes_count > 0 || in_use;
    let has_activity = in_use || host_invoked || busy_nodes_count > 0 || active_job_count > 0
        || worker.unwrap_or(0) > 0 || runtime.active_run_count() > 0;
    Ok(json!({
        "ok": true,
        "host": {
            "os": host_os,
            "invoked": host_invoked,
            "sharing": sharing,
            "has_activity": has_activity,
            "active_runs": active_runs.len(),
            "active_jobs": active_job_count,
            "online_nodes": online_nodes_count,
            "busy_nodes": busy_nodes_count,
            "total_nodes": total_nodes_count,
        },
        "nodes": nodes,
        "online_caps": online_caps,
        "online_by_os": by_os,
    }))
}
