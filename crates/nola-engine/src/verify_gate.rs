// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-001 Core Verification Gatekeeper, Monotonic Capability Attenuation,
//! Cross-Platform Path Preflight, Clean Subprocess Environment, and Git Patch Secondary Audit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleProfile {
    SuperAgent,
    ExplorerRo,
    FixerRw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyTaskMode {
    DeterministicJob,
    AgentLoop,
}

impl VerifyTaskMode {
    /// A repair can be performed by a sandboxed command or by a model.
    /// The mode alone therefore cannot select a model slot or charge a call.
    /// Existing v2 manual patch leases supply neither command nor goal.
    pub fn uses_model(self, command: Option<&str>, goal: &str) -> bool {
        self == Self::AgentLoop && command.is_none() && !goal.trim().is_empty()
    }
}

/// Independent calls emitted together by a provider represent a single fan-out.
/// Resolve them before policy and admission so the permission prompt, snapshot,
/// budget and commit all cover exactly the same checks. A retry of an existing
/// run keeps its own epoch and can never be folded into a fresh run.
pub(crate) fn parallel_dispatch(
    calls: &[nola_types::ModelToolCall],
) -> Option<Result<nola_types::ModelToolCall, &'static str>> {
    if calls.len() < 2 || !calls.iter().all(|call| {
        call.name == "verify_work" && call.arguments["action"] == "dispatch"
            && call.arguments.get("run_id").is_none()
    }) {
        return None;
    }
    let mut checks = Vec::new();
    for call in calls {
        let Some(items) = call.arguments["checks"].as_array() else {
            return Some(Err("Dispatch the entire batch with one non-empty checks array."));
        };
        if items.is_empty() || checks.len() + items.len() > 16 {
            return Some(Err("Send 1 to 16 checks in one batch. No tasks were started."));
        }
        if call.arguments.as_object().is_none_or(|args| args.len() != 2) {
            return Some(Err("Use only action and checks. Put all constraints inside each check."));
        }
        checks.extend(items.iter().cloned());
    }
    Some(Ok(nola_types::ModelToolCall {
        call_id: calls[0].call_id.clone(),
        name: calls[0].name.clone(),
        arguments: serde_json::json!({"action":"dispatch", "checks": checks}),
    }))
}

/// Presentation-safe identity. A target identifies a constraint on the claim;
/// only the lease records which worker actually executed the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerAssignment {
    pub kind: AssignmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentKind {
    Bot,
    Role,
    NodeBot,
    Node,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyAccessMode {
    ReadOnly,
    ReadWrite,
}

/// Protected metadata & build-hook prefixes that Fixer / remote patches must never touch.
pub const HARD_PROTECTED_PREFIXES: &[&str] = &[
    ".git",
    ".github/workflows",
    ".gitattributes",
    ".gitmodules",
    ".cargo/config.toml",
];

const WIN32_RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

const SAFE_ENV_KEYS_COMMON: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "TERM",
    "TEMP",
    "TMP",
    "TMPDIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "UV_CACHE_DIR",
    "NOLA_SMOKE_READY_FILE",
];

#[cfg(target_os = "macos")]
const SAFE_ENV_KEYS_OS: &[&str] = &["DEVELOPER_DIR", "SDKROOT"];
#[cfg(target_os = "linux")]
const SAFE_ENV_KEYS_OS: &[&str] = &["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];
#[cfg(target_os = "windows")]
const SAFE_ENV_KEYS_OS: &[&str] = &[
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "NUMBER_OF_PROCESSORS",
];
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
const SAFE_ENV_KEYS_OS: &[&str] = &[];

/// Strictly normalize a workspace-relative POSIX path.
/// Rejects empty strings, NUL bytes, absolute paths, Windows drive prefixes, and `..` traversal.
pub fn normalize_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("path must be non-empty and free of NUL bytes".into());
    }
    let replaced = trimmed.replace('\\', "/");
    if replaced.starts_with('/') || replaced.as_bytes().get(1) == Some(&b':') {
        return Err(format!("absolute or drive-prefixed path rejected: '{raw}'"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for comp in Path::new(&replaced).components() {
        match comp {
            Component::Normal(s) => {
                let text = s
                    .to_str()
                    .ok_or_else(|| format!("non-UTF8 path segment in '{raw}'"))?;
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path traversal rejected: '{raw}'"));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("empty normalized path: '{raw}'"));
    }
    Ok(parts.join("/"))
}

/// Case-insensitive subpath containment check (safe on macOS/Windows case-insensitive filesystems).
pub fn is_subpath_ci(child_norm: &str, parent_norm: &str) -> bool {
    let c = child_norm.to_lowercase();
    let p = parent_norm.to_lowercase();
    c == p || (c.starts_with(&p) && c.as_bytes().get(p.len()) == Some(&b'/'))
}

/// Returns true if two normalized paths are equal or one is an ancestor of the other (case-insensitive).
pub fn paths_overlap_ci(a_norm: &str, b_norm: &str) -> bool {
    is_subpath_ci(a_norm, b_norm) || is_subpath_ci(b_norm, a_norm)
}

pub fn is_hard_protected_rel_path(norm: &str) -> bool {
    HARD_PROTECTED_PREFIXES
        .iter()
        .any(|prefix| is_subpath_ci(norm, prefix))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtaskDispatchSpec {
    pub subtask_id: String,
    pub mode: VerifyTaskMode,
    pub access: VerifyAccessMode,
    pub target_os: String,
    #[serde(default = "default_target_cap")]
    pub target_cap: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub touch_paths: Vec<String>,
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
    #[serde(default = "default_hard_timeout_sec")]
    pub hard_timeout_sec: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

fn default_target_cap() -> String {
    "default".to_string()
}

fn default_max_steps() -> usize {
    12
}

fn default_hard_timeout_sec() -> u64 {
    600
}

#[derive(Debug, Clone, Default)]
pub struct ClusterGateSnapshot {
    pub current_depth: u8,
    pub max_depth: u8,
    pub remaining_budget_usd: f64,
    pub online_caps: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct CapabilityGrant {
    pub role: RoleProfile,
    pub workspace_root: PathBuf,
    pub allowed_tools: BTreeSet<String>,
    pub writable_prefixes: Vec<String>,
    pub depth: u8,
    pub max_depth: u8,
}

impl CapabilityGrant {
    pub fn attenuate_for_child(
        &self,
        child_role: RoleProfile,
        child_workspace: PathBuf,
        raw_touch_paths: &[String],
    ) -> Result<Self, String> {
        if self.depth >= self.max_depth {
            return Err(format!("max agent tree depth ({}) reached", self.max_depth));
        }
        if matches!(child_role, RoleProfile::SuperAgent) {
            return Err("cannot spawn a child with SuperAgent role".into());
        }

        let mut child_tools = self.allowed_tools.clone();
        child_tools.remove("dispatch_subtasks");
        child_tools.remove("request_human_gate");
        if matches!(child_role, RoleProfile::ExplorerRo) {
            child_tools.remove("edit_file");
            child_tools.remove("write_file");
        }

        let writable_prefixes = match child_role {
            RoleProfile::ExplorerRo => Vec::new(),
            RoleProfile::FixerRw => {
                if self.writable_prefixes.is_empty() || raw_touch_paths.is_empty() {
                    return Err(
                        "fixer_rw requires writable parent and explicit non-empty touch_paths"
                            .into(),
                    );
                }
                let mut normalized = Vec::with_capacity(raw_touch_paths.len());
                for tp in raw_touch_paths {
                    let norm = normalize_rel_path(tp)?;
                    if is_hard_protected_rel_path(&norm) {
                        return Err(format!("touch_path '{norm}' hits protected prefix"));
                    }
                    let allowed_by_parent = self
                        .writable_prefixes
                        .iter()
                        .any(|p| p == "*" || is_subpath_ci(&norm, p));
                    if !allowed_by_parent {
                        return Err(format!("touch_path '{norm}' exceeds parent grant"));
                    }
                    normalized.push(norm);
                }
                normalized
            }
            RoleProfile::SuperAgent => unreachable!(),
        };

        let canonical_root = child_workspace
            .canonicalize()
            .map_err(|e| format!("invalid child workspace '{}': {e}", child_workspace.display()))?;

        Ok(Self {
            role: child_role,
            workspace_root: canonical_root,
            allowed_tools: child_tools,
            writable_prefixes,
            depth: self.depth + 1,
            max_depth: self.max_depth,
        })
    }

    pub fn check_tool(&self, tool_name: &str) -> Result<(), String> {
        if self.allowed_tools.contains(tool_name) {
            Ok(())
        } else {
            Err(format!(
                "tool '{tool_name}' denied for role '{:?}'",
                self.role
            ))
        }
    }

    pub fn check_write_rel_path(&self, raw_rel: &str) -> Result<PathBuf, String> {
        if self.writable_prefixes.is_empty() {
            return Err("workspace is read-only".into());
        }
        let norm = normalize_rel_path(raw_rel)?;
        if is_hard_protected_rel_path(&norm) {
            return Err(format!("protected metadata write blocked: '{norm}'"));
        }
        let within_lease = self
            .writable_prefixes
            .iter()
            .any(|p| p == "*" || is_subpath_ci(&norm, p));
        if !within_lease {
            return Err(format!(
                "write '{norm}' outside leased touch_paths {:?}",
                self.writable_prefixes
            ));
        }
        let full = self.workspace_root.join(&norm);
        if let Ok(meta) = std::fs::symlink_metadata(&full) {
            if meta.file_type().is_symlink() {
                return Err(format!("symlink write blocked: '{norm}'"));
            }
        }
        Ok(full)
    }
}

pub struct SpawnGatekeeper;

impl SpawnGatekeeper {
    /// Validate a subtask batch before dispatch. Returns `Ok(())` or a structured rejection reason.
    pub fn validate_batch(
        specs: &[SubtaskDispatchSpec],
        cluster: &ClusterGateSnapshot,
    ) -> Result<(), String> {
        if specs.len() > 64 { return Err("Too many checks in one batch".into()); }
        if specs.is_empty() {
            return Err("empty subtask batch".into());
        }
        if cluster.current_depth >= cluster.max_depth {
            return Err(format!(
                "depth limit ({}) reached",
                cluster.max_depth
            ));
        }
        let estimated_cost: f64 = specs
            .iter()
            .filter(|s| s.mode.uses_model(s.command.as_deref(), &s.goal))
            .map(|_| 0.03)
            .sum();
        if estimated_cost > cluster.remaining_budget_usd {
            return Err(format!(
                "insufficient budget ({:.4} < {:.4}) for SubAgent fan-out",
                cluster.remaining_budget_usd, estimated_cost
            ));
        }

        let mut normalized_rw: Vec<(&str, Vec<String>)> = Vec::new();
        let mut task_ids = BTreeSet::new();
        for s in specs {
            if !task_ids.insert(s.subtask_id.trim()) {
                return Err("Duplicate subtask_id".into());
            }
            if !(1..=3600).contains(&s.hard_timeout_sec) {
                return Err("hard_timeout_sec must be between 1 and 3600".into());
            }
            if s.mode == VerifyTaskMode::DeterministicJob &&
                (s.access != VerifyAccessMode::ReadOnly ||
                s.command.as_deref().is_none_or(|c| matches!(c.trim(), "" | "true"))) {
                return Err("Verification requires a read-only job with an explicit command".into());
            }
            if s.command.as_deref().is_some_and(|c| c.trim().is_empty()) {
                return Err("An empty worker command cannot be executed".into());
            }
            if s.subtask_id.trim().is_empty() {
                return Err("subtask_id must be non-empty".into());
            }
            if !s.target_os.eq_ignore_ascii_case("any") {
                let cap_key = format!(
                    "{}:{}",
                    s.target_os.trim().to_ascii_lowercase(),
                    s.target_cap.trim().to_ascii_lowercase()
                );
                let all = format!("{}:*", s.target_os.trim().to_ascii_lowercase());
                if !cluster.online_caps.contains(&cap_key) && !cluster.online_caps.contains(&all) {
                    return Err(format!(
                        "required capability '{cap_key}' is currently offline"
                    ));
                }
            }
            if matches!(s.access, VerifyAccessMode::ReadWrite) {
                if s.touch_paths.is_empty() {
                    return Err(format!(
                        "subtask '{}' requests read_write without touch_paths",
                        s.subtask_id
                    ));
                }
                let mut norms = Vec::with_capacity(s.touch_paths.len());
                for tp in &s.touch_paths {
                    let norm = normalize_rel_path(tp)?;
                    if is_hard_protected_rel_path(&norm) {
                        return Err(format!(
                            "subtask '{}' touch_path '{}' hits protected metadata",
                            s.subtask_id, norm
                        ));
                    }
                    norms.push(norm);
                }
                normalized_rw.push((s.subtask_id.as_str(), norms));
            }
        }

        for i in 0..normalized_rw.len() {
            for j in (i + 1)..normalized_rw.len() {
                let (left_id, left_paths) = &normalized_rw[i];
                let (right_id, right_paths) = &normalized_rw[j];
                for lp in left_paths {
                    for rp in right_paths {
                        if paths_overlap_ci(lp, rp) {
                            return Err(format!(
                                "write-set conflict between '{left_id}' ('{lp}') and '{right_id}' ('{rp}')"
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Cross-platform filename & case-collision preflight check before bundling a snapshot.
pub fn preflight_cross_platform_paths(paths: &[String]) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut seen_ci: BTreeMap<String, String> = BTreeMap::new();
    let mut dir_case: BTreeMap<String, String> = BTreeMap::new();

    for raw in paths {
        // This is a Git tree, not a path typed into the UI. Preserve trailing
        // spaces, backslashes and control characters until they are checked.
        if raw.ends_with(' ') || raw.chars().any(|c| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*')) {
            errors.push("Filename cannot be represented on Windows".to_string());
            continue;
        }
        let norm = match normalize_rel_path(raw) {
            Ok(n) => n,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        let lower = norm.to_lowercase();
        if let Some(prev) = seen_ci.insert(lower, norm.clone()) {
            if prev != norm {
                errors.push(format!(
                    "case-fold path collision between '{prev}' and '{norm}'"
                ));
            }
        }

        let segments: Vec<&str> = norm.split('/').collect();
        let mut prefix = String::new();
        for (idx, seg) in segments.iter().enumerate() {
            if seg.ends_with(' ') || seg.ends_with('.') {
                errors.push(format!(
                    "Win32 invalid trailing space/dot in path '{norm}' (segment '{seg}')"
                ));
            }
            let stem = seg.split('.').next().unwrap_or("").to_ascii_lowercase();
            if WIN32_RESERVED_NAMES.contains(&stem.as_str()) {
                errors.push(format!(
                    "Win32 reserved device name '{seg}' in path '{norm}'"
                ));
            }
            if idx + 1 < segments.len() {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(seg);
                let dir_lower = prefix.to_lowercase();
                if let Some(prev_dir) = dir_case.insert(dir_lower, prefix.clone()) {
                    if prev_dir != prefix {
                        errors.push(format!(
                            "parent directory case split between '{prev_dir}' and '{prefix}'"
                        ));
                    }
                }
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Five-point secondary audit for remote Fixer git patches before `git apply` on Mac Host:
/// 1. Reject symlinks (`mode 120000`) and submodules (`mode 160000`)
/// 2. Reject binary patches
/// 3. Strictly normalize all touched paths (no `..`, no absolute paths)
/// 4. Block all `HARD_PROTECTED_PREFIXES` (case-insensitive)
/// 5. Enforce `allowed_touch_paths` lease containment
pub fn audit_git_patch(
    patch_text: &str,
    allowed_touch_paths: &[String],
) -> Result<Vec<String>, String> {
    if patch_text.trim().is_empty() {
        return Err("empty patch".into());
    }
    let normalized_lease: Vec<String> = allowed_touch_paths
        .iter()
        .map(|p| {
            if p.trim() == "*" {
                Ok("*".to_string())
            } else {
                normalize_rel_path(p)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if normalized_lease.is_empty() {
        return Err("patch audit requires non-empty allowed_touch_paths".into());
    }

    let mut touched = BTreeSet::new();
    for line in patch_text.lines() {
        if line == "GIT binary patch"
            || (line.starts_with("Binary files ") && line.ends_with(" differ"))
        {
            return Err("binary patches are rejected by secondary audit".into());
        }
        if line.starts_with("new file mode 120000")
            || line.starts_with("old mode 120000")
            || line.starts_with("new mode 120000")
            || line.starts_with("deleted file mode 120000")
        {
            return Err("symlink (mode 120000) change rejected by secondary audit".into());
        }
        if line.starts_with("new file mode 160000")
            || line.starts_with("old mode 160000")
            || line.starts_with("new mode 160000")
            || line.starts_with("deleted file mode 160000")
        {
            return Err("submodule (mode 160000) change rejected by secondary audit".into());
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let (a_raw, b_raw) = parse_diff_git_header_pair(rest)?;
            for raw in [a_raw, b_raw] {
                let stripped = raw
                    .strip_prefix("a/")
                    .or_else(|| raw.strip_prefix("b/"))
                    .unwrap_or(&raw);
                touched.insert(validate_patch_path(stripped, &normalized_lease)?);
            }
        } else if let Some(raw) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("--- "))
        {
            let parsed = parse_single_patch_header_path(raw)?;
            if parsed != "/dev/null" {
                let stripped = parsed
                    .strip_prefix("a/")
                    .or_else(|| parsed.strip_prefix("b/"))
                    .unwrap_or(&parsed);
                touched.insert(validate_patch_path(stripped, &normalized_lease)?);
            }
        } else if let Some(raw) = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("rename to "))
            .or_else(|| line.strip_prefix("copy from "))
            .or_else(|| line.strip_prefix("copy to "))
        {
            let parsed = parse_single_patch_header_path(raw)?;
            touched.insert(validate_patch_path(&parsed, &normalized_lease)?);
        }
    }

    if touched.is_empty() {
        return Err("patch contains no recognizable file headers".into());
    }
    Ok(touched.into_iter().collect())
}

fn unquote_patch_token(token: &str) -> Result<String, String> {
    let trimmed = token.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        if inner.contains('\\') {
            return Err("C-escaped backslash path in git patch header rejected by secondary audit".into());
        }
        Ok(inner.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

fn parse_single_patch_header_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        let end = trimmed[1..].find('"').ok_or_else(|| "unterminated quoted path in git patch header".to_string())? + 1;
        unquote_patch_token(&trimmed[..=end])
    } else {
        let without_ts = trimmed.split('\t').next().unwrap_or(trimmed).trim();
        Ok(without_ts.to_string())
    }
}

fn parse_diff_git_header_pair(rest: &str) -> Result<(String, String), String> {
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        let end_a = trimmed[1..].find('"').ok_or_else(|| "unterminated quoted a-path in diff --git header".to_string())? + 1;
        let a = unquote_patch_token(&trimmed[..=end_a])?;
        let rem = trimmed[end_a + 1..].trim_start();
        let b = parse_single_patch_header_path(rem)?;
        return Ok((a, b));
    }
    if let Some(split_idx) = trimmed.find(" b/").or_else(|| trimmed.find(" \"b/")) {
        let a = unquote_patch_token(&trimmed[..split_idx])?;
        let b = parse_single_patch_header_path(trimmed[split_idx + 1..].trim_start())?;
        return Ok((a, b));
    }
    let mut parts = trimmed.split_whitespace();
    let a = parts.next().ok_or_else(|| "malformed diff --git header".to_string())?;
    let b = parts.next().ok_or_else(|| "malformed diff --git header".to_string())?;
    Ok((unquote_patch_token(a)?, unquote_patch_token(b)?))
}

fn validate_patch_path(raw: &str, normalized_lease: &[String]) -> Result<String, String> {
    let norm = normalize_rel_path(raw)?;
    if is_hard_protected_rel_path(&norm) {
        return Err(format!("patch touches protected path '{norm}'"));
    }
    let within = normalized_lease
        .iter()
        .any(|p| p == "*" || is_subpath_ci(&norm, p));
    if !within {
        return Err(format!(
            "patch path '{norm}' outside leased touch_paths {normalized_lease:?}"
        ));
    }
    Ok(norm)
}

/// Construct a secret-scrubbed subprocess environment allowlist appropriate for the host OS.
pub fn clean_subprocess_env(sandbox_home: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let mut keys: Vec<&str> = SAFE_ENV_KEYS_COMMON.to_vec();
    keys.extend_from_slice(SAFE_ENV_KEYS_OS);

    for key in keys {
        if let Ok(val) = std::env::var(key) {
            env.insert(key.to_string(), val);
        }
    }
    let home_str = sandbox_home.to_string_lossy().to_string();
    env.insert("HOME".to_string(), home_str.clone());
    env.insert("USERPROFILE".to_string(), home_str);
    env.insert("GIT_TERMINAL_PROMPT".to_string(), "0".to_string());
    env
}
