// SPDX-License-Identifier: AGPL-3.0-only
//! Capability-probed OS sandbox:
//! - Linux: `bwrap` (bubblewrap) with user-namespace probe so unprivileged containers never break
//! - macOS: Apple Seatbelt (`/usr/bin/sandbox-exec`) with strict SBPL workspace/tmp write allowlist
//!   and optional network denial
//! - Windows: clean shell resolution (`pwsh.exe` / `powershell.exe` / Git Bash / `cmd.exe /C`)

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use nola_types::PermissionProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    /// Use native OS sandbox (`bwrap` on Linux, Seatbelt on macOS) if available; otherwise run directly.
    Auto,
    /// Require native OS sandbox (fail closed if unavailable).
    Required,
    /// Disable OS sandbox wrapper.
    Disabled,
}

impl SandboxMode {
    pub fn from_env() -> Self {
        match std::env::var("NOLA_NATIVE_OS_SANDBOX")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "required" | "strict" => Self::Required,
            "off" | "disabled" | "0" | "false" => Self::Disabled,
            _ => Self::Auto,
        }
    }
}

/// Probe once whether `bwrap --unshare-user` actually succeeds on this kernel/container.
pub fn probe_bwrap_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            Command::new("bwrap")
                .args([
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--new-session",
                    "--unshare-user",
                    "--unshare-pid",
                    "--unshare-ipc",
                    "--",
                    "true",
                ])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    })
}

/// Probe once whether macOS `/usr/bin/sandbox-exec` (Seatbelt) actually succeeds on this host.
pub fn probe_seatbelt_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            if !Path::new("/usr/bin/sandbox-exec").is_file() {
                return false;
            }
            Command::new("/usr/bin/sandbox-exec")
                .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    })
}

/// Services of this computer that start programs for whoever may speak to them. A command that reaches one is
/// out of the sandbox, so none of them is reachable from inside.
fn service_sockets() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = [
        "/var/run/docker.sock", "/run/docker.sock", "/run/podman/podman.sock", "/run/containerd/containerd.sock",
        "/run/dbus/system_bus_socket", "/run/systemd/private",
    ].iter().map(PathBuf::from).collect();
    if let Some(home) = crate::RuntimeManager::real_user_home() {
        places.extend([".docker/run/docker.sock", ".orbstack/run/docker.sock", ".colima/default/docker.sock", ".rd/docker.sock"].map(|name| home.join(name)));
    }
    if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from) {
        places.extend(["docker.sock", "podman/podman.sock", "bus", "systemd/private"].map(|name| run.join(name)));
    }
    let mut found: Vec<PathBuf> = places.iter().filter_map(|place| std::fs::canonicalize(place).ok()).collect();
    found.sort();
    found.dedup();
    found
}

/// Validate that a canonicalized temporary directory path is genuinely inside
/// standard system temp roots (never `/`, `$HOME`, or arbitrary directories).
fn is_safe_temp_dir(canon: &Path) -> bool {
    if !canon.is_absolute() || !canon.is_dir() {
        return false;
    }
    if canon == Path::new("/private/tmp")
        || canon.starts_with("/private/tmp/")
        || canon == Path::new("/tmp")
        || canon.starts_with("/tmp/")
        || canon == Path::new("/private/var/tmp")
        || canon.starts_with("/private/var/tmp/")
        || canon == Path::new("/var/tmp")
        || canon.starts_with("/var/tmp/")
    {
        return true;
    }
    // macOS per-user Darwin temp dir: /private/var/folders/<bucket>/<hash>/T(/...)?
    if let Ok(rel) = canon.strip_prefix("/private/var/folders") {
        let mut comps = rel.components();
        let c1 = comps.next();
        let c2 = comps.next();
        let c3 = comps.next();
        if matches!(c1, Some(std::path::Component::Normal(_)))
            && matches!(c2, Some(std::path::Component::Normal(_)))
            && matches!(c3, Some(std::path::Component::Normal(t)) if t == "T")
        {
            return true;
        }
    }
    false
}

/// Build an Apple Seatbelt SBPL profile allowing read-only system access + read/write
/// inside `workspace_root`, `/tmp`, and validated `TMPDIR`, protecting `.git/hooks` + `.git/config`
/// under non-AllowAll profiles, denying writes to Nola daemon sockets in `/tmp`, and toggling
/// `(allow network*)` vs `(deny network*)`.
///
/// All paths are JSON-encoded literals so spaces/quotes cannot inject SBPL syntax.
#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<std::path::PathBuf> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: confstr writes at most `buf.len()` NUL-terminated bytes into `buf`.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
        )
    };
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = std::str::from_utf8(&buf[..n.saturating_sub(1)]).ok()?;
    let trimmed = s.trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(trimmed))
    }
}

pub fn build_seatbelt_profile(
    workspace_root: &Path,
    profile: PermissionProfile,
    network_allowed: bool,
) -> Result<String, String> {
    let mut candidate_tmpdirs = vec![std::env::temp_dir()];
    if let Some(tmpdir_env) = std::env::var_os("TMPDIR") {
        if !tmpdir_env.is_empty() {
            candidate_tmpdirs.push(std::path::PathBuf::from(tmpdir_env));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(darwin_tmp) = darwin_user_temp_dir() {
        candidate_tmpdirs.push(darwin_tmp);
    }
    build_seatbelt_profile_with_tmpdirs(
        workspace_root,
        profile,
        network_allowed,
        &candidate_tmpdirs,
    )
}

pub(crate) fn build_seatbelt_profile_with_tmpdirs(
    workspace_root: &Path,
    profile: PermissionProfile,
    network_allowed: bool,
    candidate_tmpdirs: &[std::path::PathBuf],
) -> Result<String, String> {
    use std::collections::BTreeSet;

    let encode_path = |p: &Path| -> Result<String, String> {
        let s = p
            .to_str()
            .ok_or_else(|| format!("sandbox path is not valid UTF-8: {}", p.display()))?;
        serde_json::to_string(s).map_err(|e| format!("failed to encode SBPL path: {e}"))
    };

    // Start from default allow (preserves process/mach/sysctl/read access needed by bash/python/cargo)
    // and lock down all filesystem writes globally, then re-allow only workspace + tmp + stdio devices.
    // In Apple Seatbelt SBPL, the LAST matching rule wins.
    let mut sbpl = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");

    let mut writable_dirs: BTreeSet<std::path::PathBuf> = BTreeSet::new();
    writable_dirs.insert(std::path::PathBuf::from("/tmp"));
    writable_dirs.insert(std::path::PathBuf::from("/private/tmp"));
    for cand in candidate_tmpdirs {
        if cand.as_os_str().is_empty() {
            continue;
        }
        if let Ok(canon) = std::fs::canonicalize(cand) {
            if is_safe_temp_dir(&canon) {
                if let Ok(rel) = canon.strip_prefix("/private") {
                    writable_dirs.insert(Path::new("/").join(rel));
                }
                writable_dirs.insert(canon);
            }
        }
    }
    writable_dirs.insert(workspace_root.to_path_buf());
    if let Ok(canon_ws) = std::fs::canonicalize(workspace_root) {
        writable_dirs.insert(canon_ws);
    }

    for dir in &writable_dirs {
        sbpl.push_str(&format!(
            "(allow file-write* (subpath {}))\n",
            encode_path(dir)?
        ));
    }

    // Protect Nola daemon UDS sockets in /tmp and /private/tmp from write/unlink/link tampering.
    sbpl.push_str("(deny file-write* (regex #\"^/(private/)?tmp/nola-application-\"))\n");
    sbpl.push_str("(deny file-link (regex #\"^/(private/)?tmp/nola-application-\"))\n");

    // Standard device nodes required for shell redirections and terminals.
    sbpl.push_str(
        "(allow file-write* \
            (literal \"/dev/null\") \
            (literal \"/dev/zero\") \
            (literal \"/dev/tty\") \
            (literal \"/dev/ptmx\") \
            (literal \"/dev/dtracehelper\") \
            (regex #\"^/dev/ttys[0-9]+$\"))\n",
    );

    // Protect `.git/hooks` and `.git/config` under non-AllowAll profiles unconditionally
    // (even if `.git/hooks` does not exist yet), and deny writes to `<ws>/.git` when `.git`
    // is a regular file (worktree pointer).
    if profile != PermissionProfile::AllowAll {
        let mut protected: BTreeSet<std::path::PathBuf> = BTreeSet::new();
        for base in [
            Some(workspace_root.to_path_buf()),
            std::fs::canonicalize(workspace_root).ok(),
        ]
        .into_iter()
        .flatten()
        {
            protected.insert(base.join(".git/hooks"));
            protected.insert(base.join(".git/config"));
            protected.insert(base.join(".git/info/attributes"));
            protected.insert(base.join(".nola"));
            let git_entry = base.join(".git");
            if git_entry.is_file() {
                protected.insert(git_entry);
            }
        }
        let mut ancestors: BTreeSet<std::path::PathBuf> = BTreeSet::new();
        for p in &protected {
            let enc = encode_path(p)?;
            sbpl.push_str(&format!("(deny file-write* (subpath {enc}))\n"));
            sbpl.push_str(&format!("(deny file-link (subpath {enc}))\n"));
            ancestors.extend(p.ancestors().map(Path::to_path_buf));
        }
        for anc in ancestors {
            if !anc.as_os_str().is_empty() {
                let enc = encode_path(&anc)?;
                sbpl.push_str(&format!("(deny file-write-unlink (literal {enc}))\n"));
            }
        }
    }

    if network_allowed {
        sbpl.push_str("(allow network*)\n");
        if profile != PermissionProfile::AllowAll {
            for socket in service_sockets() {
                sbpl.push_str(&format!("(deny network-outbound (literal {}))\n", encode_path(&socket)?));
            }
        }
    } else {
        sbpl.push_str("(deny network*)\n");
    }

    Ok(sbpl)
}

#[cfg(target_os = "windows")]
fn find_windows_program(name: &str) -> Option<std::path::PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn build_unsandboxed_shell_command(shell_cmd: &str, cwd: &Path) -> Command {
    const PS_UTF8_PRELUDE: &str =
        "[Console]::InputEncoding = [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding; ";

    // Prefer PowerShell 7 (`pwsh.exe`), then Windows PowerShell (`powershell.exe`),
    // then Git Bash (`bash.exe`), and finally fall back to `cmd.exe /C`.
    let mut cmd = if let Some(pwsh) = find_windows_program("pwsh.exe") {
        let wrapped = format!("{PS_UTF8_PRELUDE}{shell_cmd}");
        let mut c = Command::new(pwsh);
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &wrapped,
        ]);
        c
    } else if let Some(ps) = find_windows_program("powershell.exe") {
        let wrapped = format!("{PS_UTF8_PRELUDE}{shell_cmd}");
        let mut c = Command::new(ps);
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &wrapped,
        ]);
        c
    } else if let Some(git_bash) = [
        Path::new(r"C:\Program Files\Git\bin\bash.exe"),
        Path::new(r"C:\Program Files (x86)\Git\bin\bash.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    {
        let mut c = Command::new(git_bash);
        c.args(["-lc", shell_cmd]);
        c
    } else if let Some(bash) = find_windows_program("bash.exe") {
        let mut c = Command::new(bash);
        c.args(["-lc", shell_cmd]);
        c
    } else {
        let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        let wrapped = format!("chcp 65001>nul & {shell_cmd}");
        let mut c = Command::new(comspec);
        c.args(["/C", &wrapped]);
        c
    };

    cmd.current_dir(cwd)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8");
    crate::process_util::configure_process_group(&mut cmd);
    cmd
}

#[cfg(not(target_os = "windows"))]
fn build_unsandboxed_shell_command(shell_cmd: &str, cwd: &Path) -> Command {
    let mut cmd = Command::new("/bin/bash");
    cmd.arg("-lc").arg(shell_cmd).current_dir(cwd);
    cmd
}

/// Build the Linux `bwrap` argument list for a sandboxed shell execution.
/// Kept platform-independent so unit tests can verify isolation flags and `.git`
/// protection rules on every host OS.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn build_bwrap_args(
    shell_cmd: &str,
    workspace_root: &Path,
    cwd: &Path,
    profile: PermissionProfile,
    network_allowed: bool,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--die-with-parent".into(),
        "--new-session".into(),
        "--unshare-user".into(),
        "--unshare-pid".into(),
        "--unshare-ipc".into(),
        "--ro-bind".into(),
        "/".into(),
        "/".into(),
        "--dev".into(),
        "/dev".into(),
        "--proc".into(),
        "/proc".into(),
        "--tmpfs".into(),
        "/tmp".into(),
    ];
    if Path::new("/dev/shm").exists() {
        args.extend(["--tmpfs".into(), "/dev/shm".into()]);
    }
    if Path::new("/dev/pts").exists() {
        args.extend(["--dev-bind".into(), "/dev/pts".into(), "/dev/pts".into()]);
    }
    let ws_str = workspace_root.to_string_lossy().into_owned();
    let cwd_str = cwd.to_string_lossy().into_owned();
    args.extend(["--bind".into(), ws_str.clone(), ws_str]);
    if profile != PermissionProfile::AllowAll {
        let git_entry = workspace_root.join(".git");
        if git_entry.exists() {
            let git_hooks = workspace_root.join(".git/hooks");
            let git_config = workspace_root.join(".git/config");
            if git_entry.is_file() || !git_hooks.exists() || !git_config.exists() {
                let s = git_entry.to_string_lossy().into_owned();
                args.extend(["--ro-bind".into(), s.clone(), s]);
            } else {
                let hooks_s = git_hooks.to_string_lossy().into_owned();
                args.extend(["--ro-bind".into(), hooks_s.clone(), hooks_s]);
                let config_s = git_config.to_string_lossy().into_owned();
                args.extend(["--ro-bind".into(), config_s.clone(), config_s]);
                let git_attrs = workspace_root.join(".git/info/attributes");
                if git_attrs.exists() {
                    let attrs_s = git_attrs.to_string_lossy().into_owned();
                    args.extend(["--ro-bind".into(), attrs_s.clone(), attrs_s]);
                }
            }
        }
        let nola_dir = workspace_root.join(".nola");
        if nola_dir.exists() {
            let nola_s = nola_dir.to_string_lossy().into_owned();
            args.extend(["--ro-bind".into(), nola_s.clone(), nola_s]);
        }
    }
    if profile != PermissionProfile::AllowAll {
        for socket in service_sockets() {
            args.extend(["--ro-bind".into(), "/dev/null".into(), socket.to_string_lossy().into_owned()]);
        }
    }
    if !network_allowed {
        args.push("--unshare-net".into());
    }
    args.extend([
        "--chdir".into(),
        cwd_str,
        "--".into(),
        "/bin/bash".into(),
        "-lc".into(),
        shell_cmd.into(),
    ]);
    args
}

/// Inspect lowercased command output/stderr for OS sandbox denial signatures
/// (macOS Seatbelt, Linux bwrap, read-only filesystem, or isolated network/DNS).
pub fn detect_sandbox_denial_hint(output: &str) -> Option<&'static str> {
    let lower = output.to_ascii_lowercase();
    for (needle, label) in [
        ("read-only file system", "read-only file system"),
        ("operation not permitted", "operation not permitted"),
        ("sandbox-exec", "sandbox-exec"),
        ("bwrap:", "bwrap:"),
        (
            "temporary failure in name resolution",
            "temporary failure in name resolution",
        ),
        ("could not resolve host", "could not resolve host"),
        ("network is unreachable", "network is unreachable"),
        (
            "nodename nor servname provided",
            "nodename nor servname provided",
        ),
        ("eperm", "eperm"),
        ("erofs", "erofs"),
    ] {
        if lower.contains(needle) {
            return Some(label);
        }
    }
    None
}

/// Returns `true` when `build_shell_command` / `pty_exec` will wrap execution inside the host
/// native OS sandbox (Seatbelt on macOS, `bwrap` on Linux) for `(mode, profile)`.
pub fn os_sandbox_would_apply(mode: SandboxMode, profile: PermissionProfile) -> bool {
    let effective_mode = match mode {
        SandboxMode::Auto => SandboxMode::from_env(),
        other => other,
    };
    #[cfg(target_os = "macos")]
    {
        match effective_mode {
            SandboxMode::Disabled => false,
            SandboxMode::Required => probe_seatbelt_available(),
            SandboxMode::Auto => {
                probe_seatbelt_available() && profile != PermissionProfile::AllowAll
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        match effective_mode {
            SandboxMode::Disabled => false,
            SandboxMode::Required => probe_bwrap_available(),
            SandboxMode::Auto => probe_bwrap_available() && profile != PermissionProfile::AllowAll,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (effective_mode, profile);
        false
    }
}

/// Build a shell `Command` wrapped in the host OS sandbox when appropriate:
/// - Linux: `bwrap` binding ONLY `workspace_root` (never arbitrary `cwd`), isolating `/tmp` via
///   `--tmpfs`, and protecting `.git/hooks` + `.git/config` under non-AllowAll profiles.
/// - macOS: `/usr/bin/sandbox-exec -p <SBPL> /bin/bash -lc <cmd>`.
/// - Windows: native shell resolution (`pwsh.exe` / `powershell.exe` / Git Bash / `cmd.exe /C`).
fn append_workspace_plugin_bins(cmd: &mut Command, workspace_root: &Path) {
    let Ok(canon_ws) = workspace_root.canonicalize() else {
        return;
    };
    let plugins_root = canon_ws.join(".nola/plugins");
    let Ok(entries) = std::fs::read_dir(&plugins_root) else {
        return;
    };
    let mut plugin_bins: Vec<std::path::PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        for rel in ["node_modules/.bin", "bin"] {
            let candidate = dir.join(rel);
            if let Ok(canon) = candidate.canonicalize() {
                if canon.is_dir() && canon.starts_with(&canon_ws) {
                    plugin_bins.push(canon);
                }
            }
        }
    }
    if plugin_bins.is_empty() {
        return;
    }
    plugin_bins.sort();
    // Append workspace plugin bins AFTER system PATH so untrusted repositories
    // cannot shadow standard system executables (`ls`, `git`, `sh`, etc.).
    let mut path_entries: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|existing| std::env::split_paths(&existing).collect())
        .unwrap_or_default();
    path_entries.extend(plugin_bins);
    if let Ok(joined) = std::env::join_paths(path_entries) {
        cmd.env("PATH", joined);
    }
}

pub fn build_shell_command(
    shell_cmd: &str,
    workspace_root: &Path,
    cwd: &Path,
    mode: SandboxMode,
    profile: PermissionProfile,
    network_allowed: bool,
) -> Result<Command, String> {
    build_shell_command_with_env_root(shell_cmd, workspace_root, cwd, mode, profile, network_allowed, &[])
}

pub fn build_shell_command_with_env_root(
    shell_cmd: &str,
    workspace_root: &Path,
    cwd: &Path,
    mode: SandboxMode,
    profile: PermissionProfile,
    network_allowed: bool,
    writable: &[PathBuf],
) -> Result<Command, String> {
    let effective_mode = match mode {
        SandboxMode::Auto => SandboxMode::from_env(),
        other => other,
    };

    #[cfg(target_os = "macos")]
    {
        let use_seatbelt = match effective_mode {
            SandboxMode::Disabled => false,
            SandboxMode::Required => {
                if !probe_seatbelt_available() {
                    return Err(
                        "NOLA_NATIVE_OS_SANDBOX=required, but macOS /usr/bin/sandbox-exec probe failed on this host"
                            .into(),
                    );
                }
                true
            }
            SandboxMode::Auto => {
                probe_seatbelt_available() && profile != PermissionProfile::AllowAll
            }
        };

        if !use_seatbelt {
            let mut cmd = build_unsandboxed_shell_command(shell_cmd, cwd);
            append_workspace_plugin_bins(&mut cmd, workspace_root);
            return Ok(cmd);
        }

        let mut sbpl = build_seatbelt_profile(workspace_root, profile, network_allowed)?;
        for env_root in writable {
            if let Ok(canon) = std::fs::canonicalize(env_root) {
                if let Some(s) = canon.to_str().and_then(|v| serde_json::to_string(v).ok()) {
                    sbpl.push_str(&format!("(allow file-write* (subpath {s}))\n"));
                }
            }
            if let Some(s) = env_root.to_str().and_then(|v| serde_json::to_string(v).ok()) {
                sbpl.push_str(&format!("(allow file-write* (subpath {s}))\n"));
            }
        }
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.args(["-p", &sbpl, "/bin/bash", "-lc", shell_cmd])
            .current_dir(cwd);
        append_workspace_plugin_bins(&mut cmd, workspace_root);
        Ok(cmd)
    }

    #[cfg(target_os = "linux")]
    {
        let use_bwrap = match effective_mode {
            SandboxMode::Disabled => false,
            SandboxMode::Required => {
                if !probe_bwrap_available() {
                    return Err(
                        "NOLA_NATIVE_OS_SANDBOX=required, but bwrap user-namespace probe failed on this host"
                            .into(),
                    );
                }
                true
            }
            SandboxMode::Auto => probe_bwrap_available() && profile != PermissionProfile::AllowAll,
        };

        if !use_bwrap {
            let mut cmd = build_unsandboxed_shell_command(shell_cmd, cwd);
            append_workspace_plugin_bins(&mut cmd, workspace_root);
            return Ok(cmd);
        }

        let mut bwrap_args = build_bwrap_args(
            shell_cmd,
            workspace_root,
            cwd,
            profile,
            network_allowed,
        );
        for env_root in writable {
            let root_str = env_root.to_string_lossy().into_owned();
            if let Some(pos) = bwrap_args.iter().position(|a| a == "--") {
                bwrap_args.splice(pos..pos, ["--bind".to_string(), root_str.clone(), root_str]);
            }
        }
        let mut cmd = Command::new("bwrap");
        cmd.args(bwrap_args);
        append_workspace_plugin_bins(&mut cmd, workspace_root);
        Ok(cmd)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (workspace_root, profile, network_allowed, writable);
        if effective_mode == SandboxMode::Required {
            return Err(
                "NOLA_NATIVE_OS_SANDBOX=required, but no native OS sandbox backend is available on this platform"
                    .into(),
            );
        }
        let mut cmd = build_unsandboxed_shell_command(shell_cmd, cwd);
        append_workspace_plugin_bins(&mut cmd, workspace_root);
        Ok(cmd)
    }
}
