// SPDX-License-Identifier: Apache-2.0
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
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use nola_engine::{
    audit_git_patch, normalize_rel_path, preflight_cross_platform_paths, ClusterGateSnapshot,
    SpawnGatekeeper, SubtaskDispatchSpec, VerifyAccessMode, VerifyTaskMode,
};
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const KIND_VERIFY_NODE: &str = "verify_node";
pub const KIND_VERIFY_RUN: &str = "verify_run";
pub const KIND_VERIFY_JOB: &str = "verify_job";
pub const KIND_VERIFY_APPROVAL: &str = "verify_approval";
pub const KIND_VERIFY_WORKER_TOKEN: &str = "verify_worker_token";

pub const WORKER_TOKEN_PREFIX: &str = "nola_wrk_";
pub const DEFAULT_NODE_TTL_MS: i64 = 45_000;
pub const DEFAULT_JOB_LEASE_MS: i64 = 45_000;
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_ARTIFACT_BLOB_BYTES: usize = 32 * 1024 * 1024;

fn verify_mutation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyWorkerTokenRecord {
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
    pub max_slots: usize,
    pub busy_slots: usize,
    #[serde(default)]
    pub lockfile_hashes: Vec<String>,
    pub last_heartbeat_ms: i64,
    pub ttl_ms: i64,
}

impl VerifyNodeRecord {
    pub fn is_online(&self, now: i64) -> bool {
        now.saturating_sub(self.last_heartbeat_ms) <= self.ttl_ms.max(1_000)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    #[serde(default)]
    pub cancel_requested: bool,
    pub status: String, // queued | running | completed | failed | cancelled
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub artifacts: Vec<VerifyArtifactRef>,
    pub updated_at_ms: i64,
}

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
pub fn issue_worker_token(
    store: &Store,
    node_id: &str,
    os: &str,
    allowed_caps: Vec<String>,
) -> Result<(String, VerifyWorkerTokenRecord), (&'static str, String)> {
    let node_id = node_id.trim();
    let os = os.trim().to_ascii_lowercase();
    if node_id.is_empty() {
        return Err(("invalid_params", "node_id is required".into()));
    }
    if !matches!(os.as_str(), "windows" | "linux" | "macos") {
        return Err((
            "invalid_params",
            "os must be one of windows | linux | macos".into(),
        ));
    }
    let mut raw_bytes = [0u8; 24];
    getrandom::getrandom(&mut raw_bytes)
        .map_err(|e| ("internal_error", format!("csprng error: {e}")))?;
    let raw_token = format!("{WORKER_TOKEN_PREFIX}{}", hex::encode(raw_bytes));
    let token_id = new_id();
    let rec = VerifyWorkerTokenRecord {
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
    let val = serde_json::to_value(&rec).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .put_module_record(KIND_VERIFY_WORKER_TOKEN, &token_id, &val)
        .map_err(|e| ("storage_error", e.to_string()))?;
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

pub fn upsert_worker_heartbeat(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    capabilities: Vec<String>,
    max_slots: usize,
    busy_slots: usize,
    lockfile_hashes: Vec<String>,
) -> Result<(VerifyNodeRecord, Vec<String>), (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let caps: Vec<String> = if capabilities.is_empty() {
        worker.allowed_caps.clone()
    } else {
        capabilities
            .into_iter()
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty() && (worker.allowed_caps.contains(c) || worker.allowed_caps.iter().any(|a| a == "*")))
            .collect()
    };
    let rec = VerifyNodeRecord {
        node_id: worker.node_id.clone(),
        os: worker.os.clone(),
        capabilities: if caps.is_empty() {
            worker.allowed_caps.clone()
        } else {
            caps
        },
        max_slots: max_slots.max(1),
        busy_slots,
        lockfile_hashes,
        last_heartbeat_ms: now_ms(),
        ttl_ms: DEFAULT_NODE_TTL_MS,
    };
    let val = serde_json::to_value(&rec).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .put_module_record(KIND_VERIFY_NODE, &rec.node_id, &val)
        .map_err(|e| ("storage_error", e.to_string()))?;

    let mut cancel_job_ids = Vec::new();
    for job in store
        .list_module_records::<VerifyJobRecord>(KIND_VERIFY_JOB)
        .unwrap_or_default()
    {
        if job.claimed_by_node_id.as_deref() == Some(worker.node_id.as_str())
            && job.status == "running"
            && job.cancel_requested
        {
            cancel_job_ids.push(job.job_id);
        }
    }
    Ok((rec, cancel_job_ids))
}

pub fn list_nodes(store: &Store) -> Vec<VerifyNodeRecord> {
    let mut nodes: Vec<VerifyNodeRecord> = store
        .list_module_records(KIND_VERIFY_NODE)
        .unwrap_or_default();
    nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    nodes
}

pub fn online_capability_set(store: &Store) -> BTreeSet<String> {
    let now = now_ms();
    let mut caps = BTreeSet::new();
    for node in list_nodes(store) {
        if node.is_online(now) {
            for cap in &node.capabilities {
                caps.insert(format!("{}:{}", node.os, cap));
            }
        }
    }
    caps
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run git {:?}: {e}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!("git {:?} failed: {msg}", args));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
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
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| format!("failed to run git {:?}: {e}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return Err(format!("git {:?} failed: {msg}", args));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn preflight_and_bundle_snapshot(
    sandbox_path: &Path,
    bundle_path: &Path,
    include_dirty_worktree: bool,
) -> Result<String, (&'static str, String)> {
    let tracked = run_git(sandbox_path, &["ls-files"])
        .map_err(|e| ("git_error", e))?;
    let untracked = run_git(sandbox_path, &["ls-files", "--others", "--exclude-standard"])
        .map_err(|e| ("git_error", e))?;

    let mut all_paths = Vec::new();
    for line in tracked.lines().chain(untracked.lines()) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if looks_like_secret_filename(trimmed) {
            return Err((
                "secret_blocked",
                format!("snapshot blocked: sensitive file '{trimmed}' present in sandbox"),
            ));
        }
        all_paths.push(trimmed.to_string());
    }

    for line in untracked.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let full = sandbox_path.join(trimmed);
        if let Ok(meta) = fs::metadata(&full) {
            if meta.len() > MAX_UNTRACKED_FILE_BYTES {
                return Err((
                    "untracked_file_too_large",
                    format!(
                        "untracked file '{trimmed}' exceeds 16 MiB limit ({} bytes)",
                        meta.len()
                    ),
                ));
            }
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

    // When bundling an isolated agent sandbox (`sandbox_path != repo_root`) with
    // uncommitted tracked/untracked changes, synthesize a snapshot commit using a
    // temporary GIT_INDEX_FILE so workers compile the latest edits without ever
    // touching `.git/index` or `HEAD`. When bundling `repo_root` directly, keep
    // `HEAD` so unrelated local dirty files on the Host are not swept in.
    let porcelain = if include_dirty_worktree {
        run_git(sandbox_path, &["status", "--porcelain"]).unwrap_or_default()
    } else {
        String::new()
    };
    if porcelain.trim().is_empty() {
        run_git(sandbox_path, &["bundle", "create", &bundle_str, "HEAD"])
            .map_err(|e| ("git_error", e))?;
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
        run_git(sandbox_path, &["update-ref", &tmp_ref, &snap_oid])?;
        run_git(sandbox_path, &["bundle", "create", &bundle_str, &tmp_ref])?;
        Ok(snap_oid)
    })();
    let _ = run_git(sandbox_path, &["update-ref", "-d", &tmp_ref]);
    let _ = fs::remove_file(&tmp_index);
    snapshot_result.map_err(|e| ("git_error", e))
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
    let _guard = verify_mutation_lock().lock().unwrap();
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
        let cluster = ClusterGateSnapshot {
            current_depth: input.current_depth,
            max_depth: input.max_depth.max(1),
            remaining_budget_usd: input.remaining_budget_usd,
            online_caps: online_capability_set(store),
        };
        SpawnGatekeeper::validate_batch(&input.specs, &cluster)
            .map_err(|reason| ("spawn_gate_rejected", reason))?;
    }

    let run_id = format!("vr_{}", new_id().replace('-', ""));
    let epoch = 1u32;
    let bundle_path = verify_artifacts_root(store)
        .join(&run_id)
        .join(format!("epoch-{epoch}.bundle"));
    let snapshot_oid = preflight_and_bundle_snapshot(&sandbox_path, &bundle_path, sandbox_path != repo_root)?;

    let phase = if input.specs.is_empty() {
        "CODING"
    } else {
        "VERIFYING"
    };
    let run = VerifyRunRecord {
        run_id: run_id.clone(),
        conversation_id: input.conversation_id,
        epoch,
        snapshot_oid,
        phase: phase.to_string(),
        repo_root: repo_root.to_string_lossy().to_string(),
        sandbox_path: sandbox_path.to_string_lossy().to_string(),
        bundle_path: bundle_path.to_string_lossy().to_string(),
        updated_at_ms: now_ms(),
    };
    save_run(store, &run)?;

    let mut jobs = Vec::with_capacity(input.specs.len());
    for spec in input.specs {
        let job = make_job_record(&run, spec, input.lockfile_hash.clone());
        save_job(store, &job)?;
        jobs.push(job);
    }
    Ok((run, jobs))
}

pub fn dispatch_verify_jobs(
    store: &Store,
    run_id: &str,
    specs: Vec<SubtaskDispatchSpec>,
    current_depth: u8,
    max_depth: u8,
    remaining_budget_usd: f64,
    lockfile_hash: Option<String>,
) -> Result<(VerifyRunRecord, Vec<VerifyJobRecord>), (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let mut run = load_run(store, run_id)?;
    let cluster = ClusterGateSnapshot {
        current_depth,
        max_depth: max_depth.max(1),
        remaining_budget_usd,
        online_caps: online_capability_set(store),
    };
    SpawnGatekeeper::validate_batch(&specs, &cluster)
        .map_err(|reason| ("spawn_gate_rejected", reason))?;

    let mut jobs = Vec::with_capacity(specs.len());
    for spec in specs {
        let job = make_job_record(&run, spec, lockfile_hash.clone());
        save_job(store, &job)?;
        jobs.push(job);
    }
    run.phase = "VERIFYING".to_string();
    run.updated_at_ms = now_ms();
    save_run(store, &run)?;
    Ok((run, jobs))
}

fn make_job_record(
    run: &VerifyRunRecord,
    spec: SubtaskDispatchSpec,
    lockfile_hash: Option<String>,
) -> VerifyJobRecord {
    VerifyJobRecord {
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
        cancel_requested: false,
        status: "queued".to_string(),
        exit_code: None,
        summary: String::new(),
        artifacts: Vec::new(),
        updated_at_ms: now_ms(),
    }
}

pub fn pull_next_worker_job(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    slot_id: usize,
    lockfile_hashes: &[String],
) -> Result<Option<VerifyJobRecord>, (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let now = now_ms();
    let mut candidates: Vec<VerifyJobRecord> = store
        .list_module_records::<VerifyJobRecord>(KIND_VERIFY_JOB)
        .unwrap_or_default()
        .into_iter()
        .filter(|job| {
            let os_ok = job.target_os == "any" || job.target_os == worker.os;
            let cap_ok = worker.allowed_caps.iter().any(|c| c == "*" || c == &job.target_cap);
            let claimable = !job.cancel_requested
                && (job.status == "queued"
                    || (job.status == "running" && job.lease_expires_at_ms > 0 && job.lease_expires_at_ms < now));
            os_ok && cap_ok && claimable
        })
        .collect();

    if candidates.is_empty() {
        return Ok(None);
    }

    // Prefer lockfile_hash affinity first, then FIFO by updated_at_ms.
    candidates.sort_by_key(|j| {
        let affinity = j
            .lockfile_hash
            .as_ref()
            .is_some_and(|h| lockfile_hashes.iter().any(|lh| lh == h));
        (!affinity, j.updated_at_ms)
    });

    let mut chosen = candidates.remove(0);
    chosen.claimed_by_node_id = Some(worker.node_id.clone());
    chosen.slot_id = Some(slot_id);
    chosen.status = "running".to_string();
    chosen.lease_expires_at_ms = now + DEFAULT_JOB_LEASE_MS;
    chosen.updated_at_ms = now;
    save_job(store, &chosen)?;
    Ok(Some(chosen))
}

pub fn renew_worker_job(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    progress_summary: Option<String>,
) -> Result<(VerifyJobRecord, bool), (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str()) {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
    let now = now_ms();
    job.lease_expires_at_ms = now + DEFAULT_JOB_LEASE_MS;
    if let Some(summary) = progress_summary.filter(|s| !s.trim().is_empty()) {
        job.summary = summary;
    }
    job.updated_at_ms = now;
    let cancel = job.cancel_requested;
    save_job(store, &job)?;
    Ok((job, cancel))
}

pub fn verify_worker_bundle_access(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    run_id: &str,
    epoch: u32,
) -> Result<PathBuf, (&'static str, String)> {
    let run = load_run(store, run_id)?;
    if run.epoch != epoch {
        return Err(("not_found", format!("epoch {epoch} not active for run '{run_id}'")));
    }
    let owns_job = list_jobs_for_run(store, run_id)
        .into_iter()
        .any(|j| j.epoch == epoch && j.claimed_by_node_id.as_deref() == Some(worker.node_id.as_str()));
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
    job_id: &str,
    raw_name: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<VerifyArtifactRef, (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    if bytes.len() > MAX_ARTIFACT_BLOB_BYTES {
        return Err(("payload_too_large", "artifact exceeds 32 MiB limit".into()));
    }
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str()) {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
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
    fs::write(&dest, bytes).map_err(|e| ("io_error", e.to_string()))?;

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
    save_job(store, &job)?;
    Ok(artifact)
}

pub fn complete_worker_job(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    job_id: &str,
    status: &str,
    exit_code: Option<i32>,
    summary: String,
) -> Result<(VerifyJobRecord, VerifyRunRecord), (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let mut job = load_job(store, job_id)?;
    if job.claimed_by_node_id.as_deref() != Some(worker.node_id.as_str()) {
        return Err((
            "job_ownership_mismatch",
            format!("job '{job_id}' is not owned by worker '{}'", worker.node_id),
        ));
    }
    let normalized_status = match status.trim().to_ascii_lowercase().as_str() {
        "completed" | "ok" | "passed" => "completed",
        "cancelled" | "canceled" => "cancelled",
        _ => "failed",
    };
    job.status = normalized_status.to_string();
    job.exit_code = exit_code;
    job.summary = summary;
    job.updated_at_ms = now_ms();
    save_job(store, &job)?;

    let mut run = load_run(store, &job.run_id)?;
    if run.phase != "CANCELLED" && run.phase != "APPROVED" {
        let epoch_jobs: Vec<VerifyJobRecord> = list_jobs_for_run(store, &run.run_id)
            .into_iter()
            .filter(|j| j.epoch == run.epoch)
            .collect();
        let all_done = !epoch_jobs.is_empty()
            && epoch_jobs
                .iter()
                .all(|j| matches!(j.status.as_str(), "completed" | "failed" | "cancelled"));
        if all_done {
            if epoch_jobs.iter().all(|j| j.status == "completed") {
                run.phase = "AWAITING_APPROVAL".to_string();
            } else {
                run.phase = "FAILED".to_string();
            }
            run.updated_at_ms = now_ms();
            save_run(store, &run)?;
        }
    }
    Ok((job, run))
}

pub fn cancel_verify_run(
    store: &Store,
    run_id: &str,
) -> Result<(VerifyRunRecord, usize), (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let mut run = load_run(store, run_id)?;
    let mut cancelled_jobs = 0usize;
    for mut job in list_jobs_for_run(store, run_id) {
        if matches!(job.status.as_str(), "queued" | "running") {
            job.cancel_requested = true;
            if job.status == "queued" {
                job.status = "cancelled".to_string();
            }
            job.updated_at_ms = now_ms();
            save_job(store, &job)?;
            cancelled_jobs += 1;
        }
    }
    run.phase = "CANCELLED".to_string();
    run.updated_at_ms = now_ms();
    save_run(store, &run)?;
    Ok((run, cancelled_jobs))
}

/// Secondary audit + safe `git apply` of a Fixer `.patch` artifact into the Mac sandbox.
pub fn apply_audited_worker_patch(
    store: &Store,
    run_id: &str,
    job_id: &str,
    blob_name: &str,
) -> Result<Vec<String>, (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    let run = load_run(store, run_id)?;
    let job = load_job(store, job_id)?;
    if job.run_id != run.run_id {
        return Err(("invalid_params", "job does not belong to run".into()));
    }
    let safe_name = normalize_rel_path(blob_name)
        .map_err(|e| ("invalid_params", format!("invalid blob name: {e}")))?;
    let patch_path = verify_artifacts_root(store)
        .join(&run.run_id)
        .join(&job.job_id)
        .join(&safe_name);
    let patch_text = fs::read_to_string(&patch_path)
        .map_err(|e| ("not_found", format!("patch artifact not found: {e}")))?;

    let touched = audit_git_patch(&patch_text, &job.touch_paths)
        .map_err(|reason| ("patch_audit_rejected", reason))?;

    let sandbox = PathBuf::from(&run.sandbox_path);
    let patch_arg = patch_path.to_string_lossy().to_string();
    run_git(&sandbox, &["apply", "--check", &patch_arg])
        .map_err(|e| ("git_apply_failed", e))?;
    run_git(&sandbox, &["apply", &patch_arg])
        .map_err(|e| ("git_apply_failed", e))?;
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
    let _guard = verify_mutation_lock().lock().unwrap();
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

    let mut verified_ref = None;
    if normalized_action == "APPROVE" {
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
            let _ = run_git(&repo_root, &["fetch", &bundle_str, &fetch_ref]);
        }
        let ref_name = format!("refs/heads/verified/{run_id}");
        run_git(&repo_root, &["update-ref", &ref_name, &run.snapshot_oid])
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
    let val = serde_json::to_value(&approval).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .put_module_record(KIND_VERIFY_APPROVAL, &approval_key, &val)
        .map_err(|e| ("storage_error", e.to_string()))?;
    save_run(store, &run)?;
    Ok((approval, run))
}

pub fn list_verify_runs_json(store: &Store, conversation_id: Option<&str>) -> Value {
    let mut runs: Vec<VerifyRunRecord> = store
        .list_module_records::<VerifyRunRecord>(KIND_VERIFY_RUN)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            conversation_id
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .is_none_or(|cid| r.conversation_id == cid)
        })
        .collect();
    runs.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));

    let all_jobs: Vec<VerifyJobRecord> = store
        .list_module_records::<VerifyJobRecord>(KIND_VERIFY_JOB)
        .unwrap_or_default();
    let all_approvals: Vec<VerifyApprovalRecord> = store
        .list_module_records::<VerifyApprovalRecord>(KIND_VERIFY_APPROVAL)
        .unwrap_or_default();

    let items: Vec<Value> = runs
        .into_iter()
        .map(|run| {
            let mut jobs: Vec<&VerifyJobRecord> = all_jobs
                .iter()
                .filter(|j| j.run_id == run.run_id)
                .collect();
            jobs.sort_by_key(|j| j.updated_at_ms);
            let approvals: Vec<&VerifyApprovalRecord> = all_approvals
                .iter()
                .filter(|a| a.run_id == run.run_id)
                .collect();
            json!({
                "run": run,
                "jobs": jobs,
                "approvals": approvals,
            })
        })
        .collect();
    json!({ "ok": true, "runs": items })
}

pub fn get_verify_run_snapshot(store: &Store, run_id: &str) -> Result<Value, (&'static str, String)> {
    let run = load_run(store, run_id)?;
    let jobs = list_jobs_for_run(store, run_id);
    let approvals: Vec<VerifyApprovalRecord> = store
        .list_module_records::<VerifyApprovalRecord>(KIND_VERIFY_APPROVAL)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.run_id == run_id)
        .collect();
    Ok(json!({
        "ok": true,
        "run": run,
        "jobs": jobs,
        "approvals": approvals,
    }))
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

fn save_run(store: &Store, run: &VerifyRunRecord) -> Result<(), (&'static str, String)> {
    let val = serde_json::to_value(run).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .put_module_record(KIND_VERIFY_RUN, &run.run_id, &val)
        .map_err(|e| ("storage_error", e.to_string()))
}

fn load_job(store: &Store, job_id: &str) -> Result<VerifyJobRecord, (&'static str, String)> {
    store
        .get_module_record::<VerifyJobRecord>(KIND_VERIFY_JOB, job_id)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", format!("verify job '{job_id}' not found")))
}

fn save_job(store: &Store, job: &VerifyJobRecord) -> Result<(), (&'static str, String)> {
    let val = serde_json::to_value(job).map_err(|e| ("internal_error", e.to_string()))?;
    store
        .put_module_record(KIND_VERIFY_JOB, &job.job_id, &val)
        .map_err(|e| ("storage_error", e.to_string()))
}

fn list_jobs_for_run(store: &Store, run_id: &str) -> Vec<VerifyJobRecord> {
    let mut jobs: Vec<VerifyJobRecord> = store
        .list_module_records::<VerifyJobRecord>(KIND_VERIFY_JOB)
        .unwrap_or_default()
        .into_iter()
        .filter(|j| j.run_id == run_id)
        .collect();
    jobs.sort_by_key(|j| j.updated_at_ms);
    jobs
}

pub fn parse_dispatch_specs(val: &Value) -> Result<Vec<SubtaskDispatchSpec>, (&'static str, String)> {
    let Some(arr) = val.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let spec: SubtaskDispatchSpec = serde_json::from_value(item.clone())
            .map_err(|e| ("invalid_params", format!("invalid subtask spec: {e}")))?;
        out.push(spec);
    }
    Ok(out)
}

pub fn summarize_nodes_json(store: &Store) -> Value {
    let now = now_ms();
    let all_jobs: Vec<VerifyJobRecord> = store
        .list_module_records::<VerifyJobRecord>(KIND_VERIFY_JOB)
        .unwrap_or_default();
    let all_runs: Vec<VerifyRunRecord> = store
        .list_module_records::<VerifyRunRecord>(KIND_VERIFY_RUN)
        .unwrap_or_default();

    let active_runs_count = all_runs
        .iter()
        .filter(|r| r.phase == "VERIFYING" || r.phase == "FIXING")
        .count();

    let running_jobs: Vec<&VerifyJobRecord> = all_jobs
        .iter()
        .filter(|j| j.status == "running" && !j.cancel_requested)
        .collect();

    let mut online_nodes_count = 0usize;
    let mut busy_nodes_count = 0usize;
    let raw_nodes = list_nodes(store);
    let total_nodes_count = raw_nodes.len();

    let nodes: Vec<Value> = raw_nodes
        .into_iter()
        .map(|n| {
            let online = n.is_online(now);
            if online {
                online_nodes_count += 1;
            }
            let node_active_jobs: Vec<Value> = running_jobs
                .iter()
                .filter(|j| j.claimed_by_node_id.as_deref() == Some(n.node_id.as_str()))
                .map(|j| {
                    json!({
                        "job_id": j.job_id,
                        "run_id": j.run_id,
                        "subtask_id": j.subtask_id,
                        "command": j.command,
                        "slot_id": j.slot_id,
                    })
                })
                .collect();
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
    let online_caps: Vec<String> = online_capability_set(store).into_iter().collect();
    let mut by_os: BTreeMap<String, usize> = BTreeMap::new();
    for n in &nodes {
        if n["online"].as_bool() == Some(true) {
            if let Some(os) = n["os"].as_str() {
                *by_os.entry(os.to_string()).or_default() += 1;
            }
        }
    }
    let host_os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let host_invoked = active_runs_count > 0 || !running_jobs.is_empty();
    json!({
        "ok": true,
        "host": {
            "os": host_os,
            "invoked": host_invoked,
            "active_runs": active_runs_count,
            "active_jobs": running_jobs.len(),
            "online_nodes": online_nodes_count,
            "busy_nodes": busy_nodes_count,
            "total_nodes": total_nodes_count,
        },
        "nodes": nodes,
        "online_caps": online_caps,
        "online_by_os": by_os,
    })
}
