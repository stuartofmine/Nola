// SPDX-License-Identifier: AGPL-3.0-only
//! Unified Core Runtime Manager & Execution Environment Policies.
//!
//! Separates process execution environments cleanly into three explicit policies
//! managed by a single authoritative Core `RuntimeManager`:
//! - `isolated_agent`: Isolated environment for AI shell/command execution (and any
//!   external provider explicitly configured for isolation) with dedicated HOME/TMPDIR/XDG
//!   roots and stripped Nola internal secrets.
//! - `user_environment`: Real user environment for authorized user-installed software and
//!   external CLI providers (`codex`, `claude_code`, `antigravity`, `opencode`, etc.) that
//!   rely on user-owned auth/toolchains, with GUI minimal-PATH augmentation and stripped
//!   `NOLA_*` secrets.
//! - `plugin_dedicated`: Per-plugin dedicated environment (`<runtime_root>/environments/plugins/<plugin_id>/`)
//!   with isolated HOME/TMPDIR/XDG roots and plugin-local `bin/`, `venv/bin`, `node_modules/.bin`
//!   prepended to `PATH`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Authoritative execution environment policy enforced by Core `RuntimeManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionEnvironmentPolicy {
    /// Isolated environment for AI command execution.
    IsolatedAgent,
    /// Real user environment for authorized user-installed software / external CLIs.
    UserEnvironment,
    /// Dedicated per-plugin isolated environment for standalone plugins.
    PluginDedicated,
}

impl ExecutionEnvironmentPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IsolatedAgent => "isolated_agent",
            Self::UserEnvironment => "user_environment",
            Self::PluginDedicated => "plugin_dedicated",
        }
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "isolated_agent" | "isolated" => Ok(Self::IsolatedAgent),
            "user_environment" | "user" => Ok(Self::UserEnvironment),
            "plugin_dedicated" | "plugin" => Ok(Self::PluginDedicated),
            other => Err(format!(
                "invalid execution environment policy '{other}'; expected one of: isolated_agent, user_environment, plugin_dedicated"
            )),
        }
    }
}

/// Request specification for preparing a runtime execution environment.
#[derive(Debug, Clone)]
pub struct RuntimeEnvironmentSpec {
    pub policy: ExecutionEnvironmentPolicy,
    /// Logical scope identifier (required for `PluginDedicated` as `plugin_id`;
    /// optional for `IsolatedAgent`, defaulting to `"default"`).
    pub scope_id: Option<String>,
    /// Optional plugin source directory so `<plugin_dir>/bin` and `<plugin_dir>/node_modules/.bin`
    /// are prepended to the plugin's `PATH`.
    pub plugin_dir: Option<PathBuf>,
}

impl RuntimeEnvironmentSpec {
    pub fn isolated_agent(scope_id: Option<&str>) -> Self {
        Self {
            policy: ExecutionEnvironmentPolicy::IsolatedAgent,
            scope_id: scope_id.map(ToString::to_string),
            plugin_dir: None,
        }
    }

    pub fn user_environment() -> Self {
        Self {
            policy: ExecutionEnvironmentPolicy::UserEnvironment,
            scope_id: None,
            plugin_dir: None,
        }
    }

    pub fn plugin_dedicated(plugin_id: &str, plugin_dir: Option<PathBuf>) -> Self {
        Self {
            policy: ExecutionEnvironmentPolicy::PluginDedicated,
            scope_id: Some(plugin_id.to_string()),
            plugin_dir,
        }
    }
}

/// Concrete prepared execution environment produced by `RuntimeManager`.
#[derive(Debug, Clone, Serialize)]
pub struct PreparedEnvironment {
    pub policy: ExecutionEnvironmentPolicy,
    pub scope_id: Option<String>,
    pub root_dir: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub tmp_dir: Option<PathBuf>,
    pub env_set: BTreeMap<String, String>,
    pub env_remove: Vec<String>,
}

/// Places in the person's own home that a command in the sandbox may read: who commits, where packages come
/// from, and toolchains that look for themselves in the home. The sandbox keeps them from being written.
const READ_FROM_HOME: &[&str] = &[
    ".gitconfig", ".config/git", ".npmrc", ".yarnrc", ".yarnrc.yml", ".cargo/config.toml", ".pip", ".config/pip", ".config/uv",
    ".m2/settings.xml", ".gradle/gradle.properties", ".gradle/init.gradle", ".gradle/init.d",
    ".rustup", ".pyenv", ".rbenv", ".asdf", ".asdfrc", ".tool-versions", ".volta", ".config/mise", ".local/share/mise",
];

/// Folders that package managers fill, and their place among the shared downloads.
const DOWNLOADS: &[(&str, &str)] = &[
    (".cargo/registry", "cargo-registry"), (".cargo/git", "cargo-git"), (".npm", "npm"), ("go", "go"),
    (".gradle/caches", "gradle-caches"), (".gradle/wrapper", "gradle-wrapper"), (".m2/repository", "maven"),
    (".cache", "cache"), ("Library/Caches", "cache"),
];

/// Without these a build in the sandbox finds no toolchain, downloads everything again, and commits under a made-up name.
/// Best effort: what is already there stays.
fn furnish_isolated_home(root: &Path, real_home: Option<&Path>, downloads: &Path) {
    let link = |target: &Path, name: &str| {
        // The folders of XDG stand next to the home.
        let place = match name.split_once('/') {
            Some((".config", rest)) => root.join("xdg_config").join(rest),
            Some((".local", rest)) if rest.starts_with("share/") => root.join("xdg_data").join(&rest["share/".len()..]),
            _ => root.join("home").join(name),
        };
        if place.symlink_metadata().is_ok() { return; }
        if let Some(parent) = place.parent() { let _ = fs::create_dir_all(parent); }
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(target, &place);
        #[cfg(not(unix))]
        let _ = (target, place);
    };
    for name in READ_FROM_HOME {
        if let Some(target) = real_home.map(|home| home.join(name)).filter(|target| target.exists()) { link(&target, name); }
    }
    for (name, shared) in DOWNLOADS {
        let shared = downloads.join(shared);
        if fs::create_dir_all(&shared).is_ok() { link(&shared, name); }
    }
}

/// Single authoritative Core Runtime Manager governing all execution environments.
pub struct RuntimeManager;

impl RuntimeManager {
    /// Root directory under which Core manages isolated agent and per-plugin environments.
    pub fn runtime_root() -> PathBuf {
        if let Some(explicit) = std::env::var_os("NOLA_RUNTIME_ROOT").filter(|v| !v.is_empty()) {
            return PathBuf::from(explicit);
        }
        if let Some(nola_home) = std::env::var_os("NOLA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(nola_home).join("runtime_manager");
        }
        if let Some(home) = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|v| !v.is_empty())
        {
            return PathBuf::from(home).join(".nola").join("runtime_manager");
        }
        PathBuf::from(".nola").join("runtime_manager")
    }

    pub fn isolated_environments_root() -> PathBuf {
        Self::runtime_root().join("environments").join("isolated")
    }

    /// Downloads of package managers. Commands in the sandbox share them, so not every conversation fetches them again.
    pub fn shared_downloads_root() -> PathBuf {
        Self::runtime_root().join("environments").join("downloads")
    }

    pub fn plugin_environments_root() -> PathBuf {
        Self::runtime_root().join("environments").join("plugins")
    }

    /// Resolve the real user home directory even when running inside macOS GUI runtime
    /// isolation (`HOME=.../Library/Application Support/Nola/Runtime/Home`).
    pub fn real_user_home() -> Option<PathBuf> {
        if let Some(real) = std::env::var_os("NOLA_REAL_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(real));
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let s = home.to_string_lossy();
            if let Some((prefix, _)) = s.split_once("/Library/Application Support/Nola/") {
                if !prefix.is_empty() {
                    return Some(PathBuf::from(prefix));
                }
            }
            return Some(PathBuf::from(home));
        }
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// Strict scope/plugin ID sanitizer rejecting path traversal or empty values.
    pub fn sanitize_scope_id(raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("environment scope_id cannot be empty".into());
        }
        if trimmed.len() > 128
            || trimmed.contains("..")
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(format!(
                "invalid environment scope_id '{trimmed}': only [A-Za-z0-9._-] without '..' allowed"
            ));
        }
        Ok(trimmed.to_string())
    }

    /// Build a GUI-safe `PATH` augmenting minimal macOS GUI PATHs with standard user
    /// toolchain directories, optionally prepending higher-priority directories (such as
    /// a plugin's own `bin/`, `venv/bin`, and `node_modules/.bin`).
    pub fn augmented_path(real_home: Option<&Path>, prepend_dirs: &[PathBuf]) -> Option<OsString> {
        let mut merged: Vec<PathBuf> = Vec::new();
        let mut push_unique = |dir: PathBuf| {
            if !dir.as_os_str().is_empty() && !merged.iter().any(|p| p == &dir) {
                merged.push(dir);
            }
        };

        for dir in prepend_dirs {
            if dir.is_dir() {
                push_unique(dir.clone());
            }
        }
        let existing_path = std::env::var_os("PATH").unwrap_or_default();
        for dir in std::env::split_paths(&existing_path) {
            push_unique(dir);
        }

        let mut extra_dirs: Vec<PathBuf> = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/Applications/Antigravity.app/Contents/Resources/app/bin"),
        ];
        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                extra_dirs.push(PathBuf::from(&appdata).join("npm"));
            }
            if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
                let la = PathBuf::from(&local_appdata);
                extra_dirs.push(la.join("pnpm"));
                extra_dirs.push(la.join("Microsoft/WinGet/Links"));
            }
            extra_dirs.push(PathBuf::from(r"C:\Program Files\nodejs"));
            extra_dirs.push(PathBuf::from(r"C:\Program Files\Git\cmd"));
        }
        if let Some(home) = real_home {
            extra_dirs.extend([
                home.join("bin"),
                home.join(".local/bin"),
                home.join(".cargo/bin"),
                home.join("go/bin"),
                home.join(".bun/bin"),
                home.join(".volta/bin"),
                home.join(".asdf/shims"),
                home.join(".mise/shims"),
                home.join(".local/share/mise/shims"),
                home.join(".fnm/aliases/default/bin"),
                home.join(".npm-global/bin"),
                home.join("Library/pnpm"),
                home.join(".local/share/pnpm"),
                home.join(".opencode/bin"),
                home.join(".claude/local"),
                home.join(".gemini/antigravity-cli/bin"),
                home.join(".antigravity/antigravity/bin"),
                home.join(".cursor/bin"),
                home.join(".kimi/bin"),
                home.join(".copilot/bin"),
                home.join(".goose/bin"),
                home.join("scoop/shims"),
            ]);
            if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
                let mut nvm_bins: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("bin"))
                    .filter(|p| p.is_dir())
                    .collect();
                nvm_bins.sort();
                nvm_bins.reverse();
                extra_dirs.extend(nvm_bins);
            }
        }
        for dir in extra_dirs {
            if dir.is_dir() {
                push_unique(dir);
            }
        }
        std::env::join_paths(&merged).ok()
    }

    /// The environment of a command that runs in the OS sandbox, and the folders it may fill beside the workspace.
    pub fn prepare_sandboxed(scope_id: Option<&str>) -> Result<(PreparedEnvironment, Vec<PathBuf>), String> {
        let mut prepared = Self::prepare(&RuntimeEnvironmentSpec::isolated_agent(scope_id))?;
        let downloads = Self::shared_downloads_root();
        let root = prepared.root_dir.clone().ok_or("the isolated environment has no folder")?;
        furnish_isolated_home(&root, Self::real_user_home().as_deref(), &downloads);
        prepared.env_set.insert("XDG_CACHE_HOME".into(), downloads.join("cache").to_string_lossy().into_owned());
        Ok((prepared, vec![root, downloads]))
    }

    /// Prepare directories and compute exact environment variables for a given policy.
    pub fn prepare(spec: &RuntimeEnvironmentSpec) -> Result<PreparedEnvironment, String> {
        let mut env_set = BTreeMap::new();
        let mut env_remove: Vec<String> = std::env::vars_os()
            .filter_map(|(k, _)| {
                let s = k.to_string_lossy();
                s.starts_with("NOLA_").then(|| s.into_owned())
            })
            .collect();

        match spec.policy {
            ExecutionEnvironmentPolicy::UserEnvironment => {
                let real_home = Self::real_user_home();
                if let Some(ref home) = real_home {
                    env_set.insert("HOME".into(), home.to_string_lossy().into_owned());
                    for key in [
                        "XDG_CONFIG_HOME",
                        "XDG_DATA_HOME",
                        "XDG_CACHE_HOME",
                        "XDG_STATE_HOME",
                    ] {
                        if let Some(val) = std::env::var_os(key) {
                            let s = val.to_string_lossy();
                            if s.contains("/Library/Application Support/Nola/")
                                || s.contains("/Library/Caches/com.gaojc.Nola")
                                || s.contains("/Library/Caches/Nola")
                                || s.contains("/runtime_manager/environments/")
                            {
                                env_remove.push(key.into());
                            }
                        }
                    }
                }
                if let Some(path) = Self::augmented_path(real_home.as_deref(), &[]) {
                    env_set.insert("PATH".into(), path.to_string_lossy().into_owned());
                }
                env_set.insert("NOLA_EXECUTION_ENV_POLICY".into(), spec.policy.as_str().into());
                Ok(PreparedEnvironment {
                    policy: spec.policy,
                    scope_id: None,
                    root_dir: None,
                    home_dir: real_home,
                    tmp_dir: None,
                    env_set,
                    env_remove,
                })
            }
            ExecutionEnvironmentPolicy::IsolatedAgent => {
                let scope = match spec.scope_id.as_deref() {
                    Some(raw) if !raw.trim().is_empty() => Self::sanitize_scope_id(raw)?,
                    _ => "default".to_string(),
                };
                let root = Self::isolated_environments_root().join(&scope);
                let home = root.join("home");
                let tmp = root.join("tmp");
                let xdg_config = root.join("xdg_config");
                let xdg_data = root.join("xdg_data");
                let xdg_cache = root.join("xdg_cache");
                let xdg_state = root.join("xdg_state");
                for dir in [&root, &home, &tmp, &xdg_config, &xdg_data, &xdg_cache, &xdg_state] {
                    fs::create_dir_all(dir).map_err(|e| {
                        format!("failed to create isolated agent env dir {}: {e}", dir.display())
                    })?;
                }
                let home_str = home.to_string_lossy().into_owned();
                let tmp_str = tmp.to_string_lossy().into_owned();
                env_set.insert("HOME".into(), home_str.clone());
                env_set.insert("USERPROFILE".into(), home_str);
                env_set.insert("TMPDIR".into(), tmp_str.clone());
                env_set.insert("TEMP".into(), tmp_str.clone());
                env_set.insert("TMP".into(), tmp_str);
                env_set.insert("APPDATA".into(), xdg_config.to_string_lossy().into_owned());
                env_set.insert("LOCALAPPDATA".into(), xdg_data.to_string_lossy().into_owned());
                env_set.insert("XDG_CONFIG_HOME".into(), xdg_config.to_string_lossy().into_owned());
                env_set.insert("XDG_DATA_HOME".into(), xdg_data.to_string_lossy().into_owned());
                env_set.insert("XDG_CACHE_HOME".into(), xdg_cache.to_string_lossy().into_owned());
                env_set.insert("XDG_STATE_HOME".into(), xdg_state.to_string_lossy().into_owned());
                env_set.insert("NOLA_EXECUTION_ENV_POLICY".into(), spec.policy.as_str().into());
                let real_home = Self::real_user_home();
                if let Some(path) = Self::augmented_path(real_home.as_deref(), &[]) {
                    env_set.insert("PATH".into(), path.to_string_lossy().into_owned());
                }
                Ok(PreparedEnvironment {
                    policy: spec.policy,
                    scope_id: Some(scope),
                    root_dir: Some(root),
                    home_dir: Some(home),
                    tmp_dir: Some(tmp),
                    env_set,
                    env_remove,
                })
            }
            ExecutionEnvironmentPolicy::PluginDedicated => {
                let plugin_id = Self::sanitize_scope_id(
                    spec.scope_id
                        .as_deref()
                        .ok_or_else(|| "plugin_dedicated policy requires a non-empty plugin_id".to_string())?,
                )?;
                let root = Self::plugin_environments_root().join(&plugin_id);
                let home = root.join("home");
                let tmp = root.join("tmp");
                let cache = root.join("cache");
                let bin_dir = root.join("bin");
                let xdg_config = root.join("xdg_config");
                let xdg_data = root.join("xdg_data");
                let xdg_state = root.join("xdg_state");
                for dir in [&root, &home, &tmp, &cache, &bin_dir, &xdg_config, &xdg_data, &xdg_state] {
                    fs::create_dir_all(dir).map_err(|e| {
                        format!("failed to create plugin env dir {}: {e}", dir.display())
                    })?;
                }
                let mut prepend = vec![bin_dir];
                let venv_dir = root.join("venv");
                let venv_bin = if cfg!(windows) {
                    venv_dir.join("Scripts")
                } else {
                    venv_dir.join("bin")
                };
                if venv_bin.is_dir() {
                    prepend.push(venv_bin);
                    env_set.insert("VIRTUAL_ENV".into(), venv_dir.to_string_lossy().into_owned());
                }
                let root_node_bin = root.join("node_modules/.bin");
                if root_node_bin.is_dir() {
                    prepend.push(root_node_bin);
                }
                if let Some(ref pdir) = spec.plugin_dir {
                    let p_bin = pdir.join("bin");
                    if p_bin.is_dir() {
                        prepend.push(p_bin);
                    }
                    let p_node_bin = pdir.join("node_modules/.bin");
                    if p_node_bin.is_dir() {
                        prepend.push(p_node_bin);
                    }
                }
                let real_home = Self::real_user_home();
                if let Some(path) = Self::augmented_path(real_home.as_deref(), &prepend) {
                    env_set.insert("PATH".into(), path.to_string_lossy().into_owned());
                }
                let home_str = home.to_string_lossy().into_owned();
                let tmp_str = tmp.to_string_lossy().into_owned();
                env_set.insert("HOME".into(), home_str.clone());
                env_set.insert("USERPROFILE".into(), home_str);
                env_set.insert("TMPDIR".into(), tmp_str.clone());
                env_set.insert("TEMP".into(), tmp_str.clone());
                env_set.insert("TMP".into(), tmp_str);
                env_set.insert("APPDATA".into(), xdg_config.to_string_lossy().into_owned());
                env_set.insert("LOCALAPPDATA".into(), xdg_data.to_string_lossy().into_owned());
                env_set.insert("XDG_CONFIG_HOME".into(), xdg_config.to_string_lossy().into_owned());
                env_set.insert("XDG_DATA_HOME".into(), xdg_data.to_string_lossy().into_owned());
                env_set.insert("XDG_CACHE_HOME".into(), cache.to_string_lossy().into_owned());
                env_set.insert("XDG_STATE_HOME".into(), xdg_state.to_string_lossy().into_owned());
                env_set.insert("NOLA_PLUGIN_ID".into(), plugin_id.clone());
                env_set.insert("NOLA_PLUGIN_ENV_ROOT".into(), root.to_string_lossy().into_owned());
                env_set.insert("NOLA_EXECUTION_ENV_POLICY".into(), spec.policy.as_str().into());
                Ok(PreparedEnvironment {
                    policy: spec.policy,
                    scope_id: Some(plugin_id),
                    root_dir: Some(root),
                    home_dir: Some(home),
                    tmp_dir: Some(tmp),
                    env_set,
                    env_remove,
                })
            }
        }
    }

    /// Apply a prepared execution environment policy directly onto a `std::process::Command`.
    pub fn apply_to_command(
        cmd: &mut Command,
        spec: &RuntimeEnvironmentSpec,
    ) -> Result<PreparedEnvironment, String> {
        let prepared = Self::prepare(spec)?;
        for key in &prepared.env_remove {
            cmd.env_remove(key);
        }
        for (key, val) in &prepared.env_set {
            cmd.env(key, val);
        }
        Ok(prepared)
    }

    /// Provision or verify a plugin's dedicated runtime environment directory.
    pub fn ensure_plugin_environment(
        plugin_id: &str,
        plugin_dir: Option<PathBuf>,
    ) -> Result<PreparedEnvironment, String> {
        Self::prepare(&RuntimeEnvironmentSpec::plugin_dedicated(plugin_id, plugin_dir))
    }

    /// Remove a plugin's dedicated runtime environment directory cleanly (e.g. on uninstall).
    pub fn remove_plugin_environment(plugin_id: &str) -> Result<bool, String> {
        let safe_id = Self::sanitize_scope_id(plugin_id)?;
        let root = Self::plugin_environments_root().join(&safe_id);
        if !root.exists() {
            return Ok(false);
        }
        fs::remove_dir_all(&root).map_err(|e| {
            format!("failed to remove plugin environment {}: {e}", root.display())
        })?;
        Ok(true)
    }

    /// List all currently provisioned plugin-dedicated environments.
    pub fn list_plugin_environments() -> Vec<Value> {
        let root = Self::plugin_environments_root();
        let Ok(entries) = fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let plugin_id = entry.file_name().to_string_lossy().into_owned();
            out.push(json!({
                "plugin_id": plugin_id,
                "root_dir": path.to_string_lossy(),
                "home_dir": path.join("home").to_string_lossy(),
                "tmp_dir": path.join("tmp").to_string_lossy(),
                "has_venv": path.join("venv").is_dir(),
                "has_node_modules": path.join("node_modules").is_dir(),
            }));
        }
        out.sort_by(|a, b| {
            a["plugin_id"]
                .as_str()
                .unwrap_or("")
                .cmp(b["plugin_id"].as_str().unwrap_or(""))
        });
        out
    }

    /// Canonical RuntimeManager inventory snapshot for HTTP/Daemon/FFI inspection.
    pub fn summary_json() -> Value {
        json!({
            "runtime_root": Self::runtime_root().to_string_lossy(),
            "isolated_root": Self::isolated_environments_root().to_string_lossy(),
            "plugins_root": Self::plugin_environments_root().to_string_lossy(),
            "real_user_home": Self::real_user_home().map(|p| p.to_string_lossy().into_owned()),
            "policies": [
                {
                    "id": ExecutionEnvironmentPolicy::IsolatedAgent.as_str(),
                    "purpose": "AI command execution in isolated home/tmp/xdg environment with OS sandbox"
                },
                {
                    "id": ExecutionEnvironmentPolicy::UserEnvironment.as_str(),
                    "purpose": "Authorized user-installed software and external CLI providers using real user auth/toolchains"
                },
                {
                    "id": ExecutionEnvironmentPolicy::PluginDedicated.as_str(),
                    "purpose": "Standalone plugins with isolated per-plugin home/tmp/cache/venv/node_modules runtime"
                }
            ],
            "plugin_environments": Self::list_plugin_environments(),
        })
    }
}
