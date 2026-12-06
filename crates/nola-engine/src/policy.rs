// SPDX-License-Identifier: Apache-2.0
//! Unified `EffectivePolicy` merging Defaults -> Trusted Project -> User -> CLI Overrides.
//!
//! Eliminates v1's 4-way policy drift:
//! - `bash` and `pty_exec` share `CapabilityDomain::Process` rules.
//! - Symlink-safe workspace boundary check via `nola_tools::path_within_workspace`.
//! - Untrusted workspaces NEVER load `.nola/settings.json` or `.nola/settings.local.json`.
//! - User/CLI `Deny` ALWAYS overrides Project `Allow`.
//! - Fully serializable so `--resume` preserves exact permission profile & rules.

use std::fs;
use std::path::{Path, PathBuf};

use globset::Glob;
use nola_store::{Store, StoreError};
use nola_tools::{canonicalize_nearest_ancestor, path_within_workspace};
use nola_types::{
    now_ms, sha256_hex, CapabilityDomain, PermissionAction, PermissionDecision, PermissionProfile,
    PermissionRule, RuleScope, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Default, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    permission_profile: Option<PermissionProfile>,
    #[serde(default)]
    rules: Vec<SettingsRule>,
}

#[derive(Debug, Deserialize)]
struct SettingsRule {
    action: PermissionAction,
    tool_pattern: String,
    #[serde(default)]
    resource_pattern: Option<String>,
}

fn is_source_or_doc_filename(comp: &str) -> bool {
    matches!(
        comp.rsplit_once('.').map(|(_, ext)| ext),
        Some(
            "rs" | "swift"
                | "kt"
                | "kts"
                | "java"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "py"
                | "go"
                | "c"
                | "cc"
                | "cpp"
                | "h"
                | "hpp"
                | "m"
                | "mm"
                | "rb"
                | "php"
                | "sh"
                | "zsh"
                | "bash"
                | "proto"
                | "graphql"
                | "sql"
                | "zig"
                | "dart"
                | "scala"
                | "lua"
                | "cs"
                | "svelte"
                | "vue"
                | "css"
                | "scss"
                | "html"
                | "md"
                | "mdx"
                | "rst"
                | "svg"
                | "txt"
        )
    )
}

fn is_env_template_filename(comp: &str) -> bool {
    matches!(
        comp,
        ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.schema"
    )
}

fn is_hard_sensitive_path(path: &str) -> Option<&'static str> {
    let normalized = path.trim().replace('\\', "/").to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    if normalized == "/etc/shadow" || normalized.ends_with("/etc/shadow") {
        return Some("/etc/shadow");
    }
    if normalized.contains("library/keychains") {
        return Some("keychain");
    }
    let comps: Vec<&str> = normalized.split('/').filter(|c| !c.is_empty()).collect();
    for &comp in &comps {
        if comp == ".ssh" {
            return Some(".ssh");
        }
        if (comp == ".env" || comp.starts_with(".env.")) && !is_env_template_filename(comp) {
            return Some(".env");
        }
        if comp == ".aws" {
            return Some(".aws");
        }
        if comp == ".gnupg" {
            return Some(".gnupg");
        }
        if comp == "id_rsa" || comp.starts_with("id_rsa.") {
            return Some("id_rsa");
        }
        if comp == "id_ed25519" || comp.starts_with("id_ed25519.") {
            return Some("id_ed25519");
        }
        if comp.ends_with(".pem") {
            return Some(".pem");
        }
        if comp.ends_with(".key") {
            return Some(".key");
        }
        if comp.contains("mobile-access-token") {
            return Some("mobile-access-token");
        }
        if comp == "vault.enc" || comp.ends_with(".vault.enc") || comp == "vault.json" {
            return Some("vault");
        }
        if comp == ".nola" {
            return Some(".nola");
        }
        if comp.starts_with("nola")
            && (comp.ends_with(".db") || comp.ends_with(".db-wal") || comp.ends_with(".db-shm"))
        {
            return Some("nola_database");
        }
    }
    if normalized.contains("application support/nola/state")
        || normalized.contains("application support/nola/configuration")
    {
        return Some("nola_internal_state");
    }
    None
}

fn is_generic_sensitive_name(path: &str) -> Option<&'static str> {
    let normalized = path.trim().replace('\\', "/").to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let comps: Vec<&str> = normalized.split('/').filter(|c| !c.is_empty()).collect();
    let final_is_source_or_doc = comps.last().is_some_and(|c| is_source_or_doc_filename(c));
    for (idx, &comp) in comps.iter().enumerate() {
        let is_last = idx + 1 == comps.len();
        let exempt_source_name =
            is_source_or_doc_filename(comp) || (!is_last && final_is_source_or_doc);
        if !exempt_source_name && (comp == "credentials" || comp.contains("credentials")) {
            return Some("credentials");
        }
        if !exempt_source_name && (comp == "secrets" || comp.contains("secrets")) {
            return Some("secrets");
        }
        if !exempt_source_name && comp.contains("keychain") {
            return Some("keychain");
        }
    }
    None
}

/// Returns a concise reason if `path` targets a sensitive credential, key, or secret path.
pub fn is_sensitive_path(path: &str) -> Option<&'static str> {
    is_hard_sensitive_path(path).or_else(|| is_generic_sensitive_name(path))
}

/// Returns a concise reason if `path` targets protected workspace metadata inside `workspace_root`
/// (`.git/hooks`, `.git/config`, `.git/info/attributes`, or `.nola`).
pub fn is_protected_workspace_meta_path(path: &Path, workspace_root: &Path) -> Option<&'static str> {
    let ws_canon = canonicalize_nearest_ancestor(workspace_root);
    let target_canon = if path.is_absolute() {
        canonicalize_nearest_ancestor(path)
    } else {
        canonicalize_nearest_ancestor(&workspace_root.join(path))
    };
    let rel = target_canon.strip_prefix(&ws_canon).ok()?;
    let comps: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => Some(os.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    match comps.first().map(String::as_str) {
        Some(".nola") => Some(".nola"),
        Some(".git") => match comps.get(1).map(String::as_str) {
            Some("hooks") => Some(".git/hooks"),
            Some("config") => Some(".git/config"),
            Some("info") if comps.get(2).map(String::as_str) == Some("attributes") => {
                Some(".git/info/attributes")
            }
            _ => None,
        },
        _ => None,
    }
}

/// Workspace-aware sensitivity check:
/// - True system/secret markers (`.ssh`, `.env`, `.aws`, `.gnupg`, `id_rsa`, `.pem`, `.key`,
///   `vault.enc`, `.nola`, `/etc/shadow`, `Library/Keychains`, Nola DB/state) are ALWAYS checked
///   on the full path.
/// - Generic directory/file names (`credentials`, `secrets`, `keychain`) are checked ONLY on the
///   path relative to `workspace_root` when the target is inside the workspace (so an ancestor
///   directory like `/work/secrets-service/` never triggers false high-risk prompts on every file
///   read), and in-workspace directories are exempted for directory listing/search tools
///   (`list_dir`, `glob`, `grep`).
fn is_sensitive_path_in_workspace(
    path: &str,
    workspace_root: &Path,
    tool_name: &str,
) -> Option<&'static str> {
    if let Some(reason) = is_hard_sensitive_path(path) {
        return Some(reason);
    }
    let raw = path.trim();
    if raw.is_empty() {
        return None;
    }
    let ws_canon = canonicalize_nearest_ancestor(workspace_root);
    let p = Path::new(raw);
    let resolved = resolve_canonical_path(workspace_root, raw);
    let in_workspace = path_within_workspace(workspace_root, &resolved);
    let check_generic_target = if in_workspace {
        if let Ok(rel) = resolved.strip_prefix(&ws_canon) {
            if matches!(tool_name, "list_dir" | "glob" | "grep")
                && (rel.as_os_str().is_empty()
                    || resolved.is_dir()
                    || (tool_name == "list_dir" && !p.is_file()))
            {
                return None;
            }
            rel.to_string_lossy().into_owned()
        } else if let Ok(rel) = p.strip_prefix(workspace_root) {
            if matches!(tool_name, "list_dir" | "glob" | "grep")
                && (rel.as_os_str().is_empty() || resolved.is_dir() || tool_name == "list_dir")
            {
                return None;
            }
            rel.to_string_lossy().into_owned()
        } else {
            if matches!(tool_name, "list_dir" | "glob" | "grep")
                && (resolved.is_dir() || tool_name == "list_dir")
            {
                return None;
            }
            raw.to_string()
        }
    } else {
        raw.to_string()
    };
    is_generic_sensitive_name(&check_generic_target)
}

/// Inspect a shell command string for tokens targeting sensitive paths or Nola's own internal DB/state.
pub fn bash_command_sensitive_reason(cmd: &str) -> Option<&'static str> {
    inspect_shell_for_sensitive(cmd, 0)
}

fn inspect_shell_for_sensitive(cmd: &str, depth: usize) -> Option<&'static str> {
    if depth > 4 {
        return None;
    }
    let lower = cmd.replace('\\', "/").to_ascii_lowercase();
    if lower.contains("application support/nola/state")
        || lower.contains("application support/nola/configuration")
    {
        return Some("nola_internal_state");
    }
    // Recursively inspect single- and double-quoted command strings (e.g. `bash -c 'cat<.env'`,
    // `sh -c "head -n 5 ~/.ssh/id_rsa"`).
    for quoted in extract_quoted_substrings(cmd) {
        if let Some(reason) = inspect_shell_for_sensitive(&quoted, depth + 1) {
            return Some(reason);
        }
    }
    for raw_tok in cmd.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ';' | '|' | '&' | '(' | ')' | '<' | '>' | '=' | ':' | '\'' | '"' | '`' | ','
            )
    }) {
        let tok = raw_tok.trim();
        if tok.is_empty() {
            continue;
        }
        let tok_lc = tok.to_ascii_lowercase();
        if tok.contains('/')
            || tok.starts_with('.')
            || tok_lc.ends_with(".db")
            || tok_lc.ends_with(".db-wal")
            || tok_lc.ends_with(".db-shm")
            || tok_lc.ends_with(".enc")
            || tok_lc.ends_with(".pem")
            || tok_lc.ends_with(".key")
            || matches!(tok_lc.as_str(), "id_rsa" | "id_ed25519" | "vault.json")
        {
            if let Some(reason) = is_sensitive_path(tok) {
                return Some(reason);
            }
        }
    }
    None
}

fn extract_quoted_substrings(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let _ = chars.next();
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            let mut buf = String::new();
            while let Some(c) = chars.next() {
                if c == quote {
                    break;
                }
                if quote == '"' && c == '\\' {
                    if let Some(next) = chars.next() {
                        buf.push(next);
                    }
                } else {
                    buf.push(c);
                }
            }
            if !buf.trim().is_empty() {
                out.push(buf);
            }
        }
    }
    out
}

const MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH: usize = 8;
const MAX_READONLY_SHELL_DEPTH: usize = 4;

/// Returns a concise reason if `cmd` invokes a dangerous destructive command (such as forced `rm`,
/// even when wrapped in `sudo`, `env`, `trap`, `bash -c`/`-lc`, pipelines, conditionals, loops, or
/// command substitutions). Fail-closed when wrapper nesting exceeds 8 levels.
pub fn dangerous_shell_command_reason(cmd: &str) -> Option<&'static str> {
    dangerous_shell_script_reason(cmd, 0)
}

fn dangerous_shell_script_reason(script: &str, depth: usize) -> Option<&'static str> {
    if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH {
        return Some("wrapper_depth_exceeded");
    }
    // Check command substitutions (`$(...)` and backticks) outside single quotes first.
    for sub in extract_command_substitutions(script) {
        if let Some(reason) = dangerous_shell_script_reason(&sub, depth + 1) {
            return Some(reason);
        }
    }
    for stmt in split_shell_statements(script) {
        let tokens = tokenize_shell_words(&stmt);
        if tokens.is_empty() {
            continue;
        }
        if let Some(reason) = dangerous_argv_reason(&tokens, depth) {
            return Some(reason);
        }
    }
    None
}

fn dangerous_argv_reason(tokens: &[String], depth: usize) -> Option<&'static str> {
    if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH {
        return Some("wrapper_depth_exceeded");
    }
    // Strip leading shell control-flow keywords that introduce a command (`then`, `do`, `else`, `!`)
    // and inline `VAR=VAL` assignments (e.g. `HOME=/tmp rm -rf ...`).
    let mut idx = 0usize;
    while let Some(tok) = tokens.get(idx) {
        if matches!(tok.as_str(), "then" | "do" | "else" | "!" | "{" | "time") {
            idx += 1;
            continue;
        }
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        break;
    }
    // Note: if the statement started with `if` followed by a real condition command (e.g. `if test ...`),
    // `if` is handled by skipping `if` only when the next token is NOT a bare keyword like `then`.
    if tokens.get(idx).map(String::as_str) == Some("if")
        && tokens
            .get(idx + 1)
            .is_some_and(|next| !matches!(next.as_str(), "then" | "fi" | "else" | "elif"))
    {
        idx += 1;
    }
    let slice = tokens.get(idx..)?;
    let (raw_cmd, args) = slice.split_first()?;
    let cmd_base = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);

    match cmd_base {
        "rm" if rm_args_include_force_option(args) => Some("forced_rm"),
        "git" => git_args_dangerous_reason(args),
        "sudo" => {
            let mut i = 0;
            while let Some(a) = args.get(i) {
                if a == "--" {
                    i += 1;
                    break;
                }
                if matches!(a.as_str(), "-u" | "-g" | "-C" | "-h" | "-p" | "-r" | "-t" | "-T") {
                    i += 2;
                    continue;
                }
                if a.starts_with('-') {
                    i += 1;
                    continue;
                }
                break;
            }
            dangerous_argv_reason(&args[i..], depth + 1)
        }
        "env" => {
            let mut i = 0;
            while let Some(a) = args.get(i) {
                if a == "--" {
                    i += 1;
                    break;
                }
                if matches!(a.as_str(), "-i" | "--ignore-environment" | "-0" | "--null")
                    || is_env_assignment(a)
                {
                    i += 1;
                    continue;
                }
                if matches!(a.as_str(), "-u" | "--unset" | "-C" | "--chdir") {
                    i += 2;
                    continue;
                }
                break;
            }
            dangerous_argv_reason(&args[i..], depth + 1)
        }
        "trap" => {
            let mut i = 0;
            if args.get(i).is_some_and(|a| a == "--") {
                i += 1;
            }
            let action = args.get(i).filter(|a| !a.starts_with('-'))?;
            dangerous_shell_script_reason(action, depth + 1)
        }
        "bash" | "sh" | "zsh" => {
            let script = extract_shell_c_script(args)?;
            dangerous_shell_script_reason(script, depth + 1)
        }
        _ => None,
    }
}

fn is_env_assignment(tok: &str) -> bool {
    tok.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with('-')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn rm_args_include_force_option(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| {
            arg == "--force"
                || arg
                    .strip_prefix('-')
                    .is_some_and(|flags| !flags.starts_with('-') && flags.contains('f'))
        })
}

fn git_args_dangerous_reason(args: &[String]) -> Option<&'static str> {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        if !a.starts_with('-') {
            break;
        }
        if matches!(
            a,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            i += 2;
            continue;
        }
        i += 1;
    }
    let subcmd = args.get(i)?.as_str();
    let sub_args = &args[i + 1..];
    match subcmd {
        "push" => {
            if sub_args.iter().take_while(|a| a.as_str() != "--").any(|a| {
                a == "--force"
                    || a == "--force-with-lease"
                    || a.starts_with("--force-with-lease=")
                    || a == "--force-if-includes"
                    || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('f'))
            }) {
                Some("git_force_push")
            } else {
                None
            }
        }
        "reset" => {
            if sub_args
                .iter()
                .take_while(|a| a.as_str() != "--")
                .any(|a| a == "--hard")
            {
                Some("git_hard_reset")
            } else {
                None
            }
        }
        "clean" => {
            if sub_args.iter().take_while(|a| a.as_str() != "--").any(|a| {
                a == "--force"
                    || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('f'))
            }) {
                Some("git_force_clean")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Extract a safe, non-chaining command prefix suitable for a persistent `bash_prefix:` allow rule
/// (e.g. `"cargo test"`, `"npm run build"`, `"git commit"`, `"pytest"`).
/// Returns `None` for empty, chained, redirected, subshell, sensitive, dangerous, wrapper, or
/// unrecognized commands.
pub fn suggest_command_prefix(command: &str) -> Option<String> {
    let cmd = command.trim();
    if cmd.is_empty() || cmd.contains('\0') {
        return None;
    }
    if cmd.contains('\n') || cmd.contains('\r') || cmd.contains('`') || cmd.contains("$(") {
        return None;
    }
    // Reject unquoted chaining, redirection, subshell, or unclosed quotes.
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            Some('"') => {
                if ch == '\\' {
                    chars.next()?;
                } else if ch == '"' {
                    quote = None;
                } else if ch == '`' || (ch == '$' && chars.peek() == Some(&'(')) {
                    return None;
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => {
                    chars.next()?;
                }
                ';' | '|' | '&' | '>' | '<' | '(' | ')' | '`' => return None,
                '$' if chars.peek() == Some(&'(') => return None,
                _ => {}
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if bash_command_sensitive_reason(cmd).is_some()
        || dangerous_shell_command_reason(cmd).is_some()
    {
        return None;
    }
    let tokens = tokenize_readonly_segment(cmd)?;
    let raw_bin = tokens.first()?.as_str();
    if raw_bin.is_empty() || is_env_assignment(raw_bin) {
        return None;
    }
    let bin = if raw_bin == "./gradlew" {
        "./gradlew"
    } else {
        normalize_readonly_executable(raw_bin)?
    };
    // Always reject shell / privilege / eval / meta wrappers.
    if matches!(
        bin,
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "eval"
            | "exec"
            | "sudo"
            | "su"
            | "doas"
            | "env"
            | "xargs"
    ) {
        return None;
    }
    // Reject scripting interpreters invoking inline code (and interpreters in general are not in allowlist).
    if matches!(bin, "python" | "python3" | "node" | "ruby" | "perl" | "php") {
        return None;
    }

    let is_safe_ident = |s: &str| -> bool {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
    };

    // 3-token compound dev commands: `npm/pnpm/yarn/bun run <script>` and `cargo nextest run`.
    if matches!(bin, "npm" | "pnpm" | "yarn" | "bun")
        && tokens.get(1).map(String::as_str) == Some("run")
    {
        let script = tokens.get(2)?.as_str();
        if is_safe_ident(script) {
            return Some(format!("{bin} run {script}"));
        }
        return None;
    }
    if bin == "cargo"
        && tokens.get(1).map(String::as_str) == Some("nextest")
        && tokens.get(2).map(String::as_str) == Some("run")
    {
        return Some("cargo nextest run".to_string());
    }

    // 2-token subcommand families.
    if matches!(
        bin,
        "cargo"
            | "git"
            | "npm"
            | "pnpm"
            | "yarn"
            | "bun"
            | "gh"
            | "docker"
            | "kubectl"
            | "uv"
            | "pip"
            | "pip3"
            | "go"
            | "dotnet"
            | "make"
            | "gradle"
            | "./gradlew"
            | "brew"
            | "apt"
            | "systemctl"
            | "terraform"
            | "helm"
    ) {
        let subcmd = tokens.get(1)?.as_str();
        if !is_safe_ident(subcmd) {
            return None;
        }
        let sub_lc = subcmd.to_ascii_lowercase();
        if matches!(
            sub_lc.as_str(),
            "rm" | "remove"
                | "delete"
                | "destroy"
                | "uninstall"
                | "purge"
                | "prune"
                | "clean"
                | "reset"
                | "wipe"
        ) {
            return None;
        }
        if bin == "git"
            && sub_lc == "push"
            && tokens[2..].iter().any(|a| {
                a == "--force"
                    || a == "-f"
                    || a == "--force-with-lease"
                    || a.starts_with("--force-with-lease=")
                    || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('f'))
            })
        {
            return None;
        }
        return Some(format!("{bin} {subcmd}"));
    }

    // 1-token safe tools.
    if matches!(
        bin,
        "pytest"
            | "vitest"
            | "jest"
            | "eslint"
            | "prettier"
            | "ruff"
            | "mypy"
            | "tsc"
            | "swift"
            | "xcodebuild"
            | "ninja"
            | "cmake"
            | "mvn"
            | "rspec"
            | "phpunit"
            | "black"
            | "flake8"
    ) {
        return Some(bin.to_string());
    }

    None
}

fn extract_shell_c_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    let mut found_c = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return if found_c {
                args.get(i + 1).map(String::as_str)
            } else {
                None
            };
        }
        if arg.starts_with("--") {
            if matches!(arg, "--rcfile" | "--init-file") {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if (arg.starts_with('-') || arg.starts_with('+')) && arg.len() > 1 {
            let is_dash = arg.starts_with('-');
            let flags = &arg[1..];
            if is_dash && flags.contains('c') {
                found_c = true;
            }
            if flags.contains('o') {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        return if found_c { Some(arg) } else { None };
    }
    None
}

/// Extract inner scripts of unquoted or double-quoted `$(...)` and backtick substitutions.
fn extract_command_substitutions(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if ch == '\\' {
            i += 2;
            continue;
        }
        if !in_double && ch == '\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            i += 2;
            let mut depth = 1usize;
            let mut buf = String::new();
            let mut sub_sq = false;
            let mut sub_dq = false;
            while i < chars.len() && depth > 0 {
                let c = chars[i];
                if sub_sq {
                    if c == '\'' {
                        sub_sq = false;
                    }
                    buf.push(c);
                    i += 1;
                    continue;
                }
                if c == '\\' && i + 1 < chars.len() {
                    buf.push(c);
                    buf.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if !sub_dq && c == '\'' {
                    sub_sq = true;
                    buf.push(c);
                    i += 1;
                    continue;
                }
                if c == '"' {
                    sub_dq = !sub_dq;
                    buf.push(c);
                    i += 1;
                    continue;
                }
                if !sub_dq {
                    if c == '(' {
                        depth += 1;
                    } else if c == ')' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                }
                buf.push(c);
                i += 1;
            }
            if !buf.trim().is_empty() {
                out.push(buf);
            }
            continue;
        }
        if ch == '`' {
            i += 1;
            let mut buf = String::new();
            while i < chars.len() && chars[i] != '`' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    buf.push(chars[i + 1]);
                    i += 2;
                } else {
                    buf.push(chars[i]);
                    i += 1;
                }
            }
            if i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            if !buf.trim().is_empty() {
                out.push(buf);
            }
            continue;
        }
        i += 1;
    }
    out
}

/// Split a shell script into top-level command statements on unquoted `;`, `|`, `&&`, `||`, `&`, `\n`.
fn split_shell_statements(script: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = script.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
                cur.push(ch);
            }
            Some('"') => {
                if ch == '\\' {
                    cur.push(ch);
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    if ch == '"' {
                        quote = None;
                    }
                    cur.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    cur.push(ch);
                }
                '\\' => {
                    cur.push(ch);
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                ';' | '\n' | '\r' => {
                    let s = cur.trim();
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                    cur.clear();
                }
                '|' | '&' => {
                    if chars.peek() == Some(&ch) {
                        chars.next();
                    }
                    let s = cur.trim();
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                    cur.clear();
                }
                other => cur.push(other),
            },
        }
    }
    let last = cur.trim();
    if !last.is_empty() {
        out.push(last.to_string());
    }
    out
}

/// Tokenize a single shell statement into argv words, skipping redirection operators and their targets.
fn tokenize_shell_words(stmt: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut skip_next_word = false;
    let mut chars = stmt.chars().peekable();

    let push_word = |words: &mut Vec<String>, cur: &mut String, skip_next: &mut bool| {
        let w = std::mem::take(cur);
        if *skip_next {
            *skip_next = false;
        } else {
            words.push(w);
        }
    };

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_word = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                        in_word = true;
                    }
                }
                '>' | '<' => {
                    // Drop any fd prefix like `2>` or `1>` before redirection
                    if in_word && !cur.chars().all(|c| c.is_ascii_digit()) {
                        push_word(&mut words, &mut cur, &mut skip_next_word);
                    } else {
                        cur.clear();
                    }
                    in_word = false;
                    if chars.peek() == Some(&ch) || chars.peek() == Some(&'&') {
                        chars.next();
                    }
                    // Consume any attached target (e.g. `>/dev/null`), else skip the next word
                    let mut attached = false;
                    while let Some(&c) = chars.peek() {
                        if c.is_whitespace() || matches!(c, '>' | '<') {
                            break;
                        }
                        attached = true;
                        chars.next();
                    }
                    if !attached {
                        skip_next_word = true;
                    }
                }
                c if c.is_whitespace() => {
                    if in_word {
                        push_word(&mut words, &mut cur, &mut skip_next_word);
                        in_word = false;
                    }
                }
                other => {
                    cur.push(other);
                    in_word = true;
                }
            },
        }
    }
    if in_word {
        push_word(&mut words, &mut cur, &mut skip_next_word);
    }
    words
}

/// Returns `true` ONLY when `cmd` is a strictly read-only shell command (or safe pipe of strictly
/// read-only commands) with no chaining, redirections, command substitutions, backgrounding,
/// sensitive paths, arbitrary interpreters, or workspace escapes.
pub fn is_readonly_safe_shell_command(cmd: &str, workspace_root: &Path) -> bool {
    is_readonly_safe_shell_command_with_depth(cmd, workspace_root, 0)
}

fn is_benign_readonly_env_assignment(token: &str) -> bool {
    let Some((key, val)) = token.split_once('=') else {
        return false;
    };
    match key {
        "LC_ALL" | "LANG" | "LC_CTYPE" | "LC_COLLATE" | "NO_COLOR" | "CLICOLOR" | "TERM" | "TZ"
        | "COLUMNS" | "LINES" => !val.contains('`') && !val.contains("$("),
        "PAGER" | "GIT_PAGER" => matches!(val, "cat" | "" | "/bin/cat"),
        _ => false,
    }
}

fn split_readonly_logical_lines(script: &str) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = script.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
                current.push(ch);
            }
            Some('"') => {
                if ch == '\\' {
                    match chars.peek() {
                        Some('\n') => {
                            chars.next();
                        }
                        Some('\r') => {
                            chars.next();
                            if chars.peek() == Some(&'\n') {
                                chars.next();
                            }
                        }
                        Some(_) => {
                            current.push(ch);
                            if let Some(next) = chars.next() {
                                current.push(next);
                            }
                        }
                        None => return None,
                    }
                } else {
                    if ch == '"' {
                        quote = None;
                    }
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '\\' => match chars.peek() {
                    Some('\n') => {
                        chars.next();
                    }
                    Some('\r') => {
                        chars.next();
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                    }
                    Some(_) => {
                        current.push(ch);
                        if let Some(next) = chars.next() {
                            current.push(next);
                        }
                    }
                    None => return None,
                },
                '\n' => {
                    lines.push(std::mem::take(&mut current));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    lines.push(std::mem::take(&mut current));
                }
                other => current.push(other),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    lines.push(current);
    Some(lines)
}

fn is_readonly_safe_shell_command_with_depth(
    cmd: &str,
    workspace_root: &Path,
    depth: usize,
) -> bool {
    if depth > MAX_READONLY_SHELL_DEPTH {
        return false;
    }
    let trimmed = cmd.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return false;
    }
    if bash_command_sensitive_reason(trimmed).is_some()
        || dangerous_shell_command_reason(trimmed).is_some()
    {
        return false;
    }
    let Some(logical_lines) = split_readonly_logical_lines(trimmed) else {
        return false;
    };
    let mut saw_command_line = false;
    for raw_line in logical_lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        saw_command_line = true;
        let normalized = strip_benign_stderr_redirections(line);
        let Some(segments) = split_safe_readonly_segments(&normalized) else {
            return false;
        };
        if segments.is_empty() {
            return false;
        }
        let all_ok = segments.iter().all(|seg| {
            let Some(argv) = tokenize_readonly_segment(seg) else {
                return false;
            };
            let mut idx = 0usize;
            while idx < argv.len() && is_benign_readonly_env_assignment(&argv[idx]) {
                idx += 1;
            }
            let Some((cmd_name, args)) = argv[idx..].split_first() else {
                return false;
            };
            if cmd_name.contains('=') {
                return false;
            }
            is_readonly_safe_segment(cmd_name, args, workspace_root, depth)
        });
        if !all_ok {
            return false;
        }
    }
    saw_command_line
}

/// Remove benign unquoted stderr-only redirections (`2>/dev/null`, `2> /dev/null`, `2>&1`)
/// so read-only inspection commands aren't penalized for silencing stderr.
fn strip_benign_stderr_redirections(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let bytes = cmd.as_bytes();
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < bytes.len() {
        let rest = &cmd[i..];
        let ch = rest.chars().next().unwrap();
        let ch_len = ch.len_utf8();
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
                out.push(ch);
                i += ch_len;
            }
            Some('"') => {
                if ch == '\\' && i + ch_len < bytes.len() {
                    out.push(ch);
                    let next = cmd[i + ch_len..].chars().next().unwrap();
                    out.push(next);
                    i += ch_len + next.len_utf8();
                    continue;
                }
                if ch == '"' {
                    quote = None;
                }
                out.push(ch);
                i += ch_len;
            }
            Some(_) => unreachable!(),
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    out.push(ch);
                    i += ch_len;
                    continue;
                }
                if ch == '\\' && i + ch_len < bytes.len() {
                    out.push(ch);
                    let next = cmd[i + ch_len..].chars().next().unwrap();
                    out.push(next);
                    i += ch_len + next.len_utf8();
                    continue;
                }
                let prev_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
                if prev_boundary {
                    if let Some(skip) = [
                        "2>/dev/null",
                        "2> /dev/null",
                        "2>&1",
                        "</dev/null",
                        "< /dev/null",
                    ]
                        .iter()
                        .find_map(|pat| {
                            rest.starts_with(pat).then_some(pat.len()).filter(|&len| {
                                let end = i + len;
                                end == bytes.len()
                                    || bytes[end].is_ascii_whitespace()
                                    || matches!(bytes[end], b'|' | b'&' | b';')
                            })
                        })
                    {
                        i += skip;
                        continue;
                    }
                }
                out.push(ch);
                i += ch_len;
            }
        }
    }
    out
}

/// Split a shell command into segments separated by unquoted `|`, `&&`, `||`, or `;`.
/// Rejects single `&` (backgrounding), redirections (`<`, `>`), subshells (`(`, `)`),
/// command substitutions (`` ` ``, `$(`), and unclosed quotes.
fn split_safe_readonly_segments(cmd: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
                current.push(ch);
            }
            Some('"') => {
                if ch == '\\' {
                    let next = chars.next()?;
                    current.push(ch);
                    current.push(next);
                } else if ch == '"' {
                    quote = None;
                    current.push(ch);
                } else if ch == '`' {
                    return None;
                } else if ch == '$' && chars.peek() == Some(&'(') {
                    return None;
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '\\' => {
                    let next = chars.next()?;
                    current.push(ch);
                    current.push(next);
                }
                '|' => {
                    if chars.peek() == Some(&'|') {
                        chars.next();
                        let seg = current.trim();
                        if seg.is_empty() {
                            return None;
                        }
                        segments.push(seg.to_string());
                        current.clear();
                        // Only allow `|| true` or `|| :` (common for `rg`/`grep` exit-1 on no matches),
                        // never arbitrary fallback execution like `git status || id`.
                        while let Some(&c) = chars.peek() {
                            if c.is_whitespace() {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        let mut rhs = String::new();
                        while let Some(&c) = chars.peek() {
                            if c.is_whitespace() || matches!(c, '|' | '&' | ';') {
                                break;
                            }
                            rhs.push(c);
                            chars.next();
                        }
                        if !matches!(rhs.as_str(), "true" | ":") {
                            return None;
                        }
                        // Keep `true` / `:` in `current` so a following `|`, `&&`, or `;` sees a non-empty LHS!
                        current.push_str(&rhs);
                        continue;
                    }
                    let seg = current.trim();
                    if seg.is_empty() {
                        return None;
                    }
                    segments.push(seg.to_string());
                    current.clear();
                }
                '&' => {
                    if chars.peek() != Some(&'&') {
                        return None;
                    }
                    chars.next();
                    let seg = current.trim();
                    if seg.is_empty() {
                        return None;
                    }
                    segments.push(seg.to_string());
                    current.clear();
                }
                ';' => {
                    let seg = current.trim();
                    if !seg.is_empty() {
                        segments.push(seg.to_string());
                    }
                    current.clear();
                }
                '<' | '>' | '(' | ')' | '`' => return None,
                '$' if chars.peek() == Some(&'(') => return None,
                other => current.push(other),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    let last = current.trim();
    if !last.is_empty() {
        segments.push(last.to_string());
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments)
}

fn tokenize_readonly_segment(seg: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = seg.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    let next = chars.next()?;
                    current.push(next);
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '\\' => {
                    let next = chars.next()?;
                    current.push(next);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                other => {
                    current.push(other);
                    in_token = true;
                }
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        tokens.push(current);
    }
    Some(tokens)
}

fn normalize_readonly_executable(cmd_name: &str) -> Option<&str> {
    if !cmd_name.contains('/') {
        return Some(cmd_name);
    }
    for prefix in [
        "/bin/",
        "/sbin/",
        "/usr/bin/",
        "/usr/sbin/",
        "/usr/local/bin/",
        "/opt/homebrew/bin/",
    ] {
        if let Some(rest) = cmd_name.strip_prefix(prefix) {
            if !rest.is_empty() && !rest.contains('/') {
                return Some(rest);
            }
        }
    }
    None
}

fn is_readonly_safe_segment(
    cmd_name: &str,
    args: &[String],
    workspace_root: &Path,
    depth: usize,
) -> bool {
    let Some(base) = normalize_readonly_executable(cmd_name) else {
        return false;
    };
    match base {
        "ls" | "pwd" | "wc" | "head" | "tail" | "cat" | "stat" | "file" | "which" | "type"
        | "echo" | "printf" | "true" | ":" | "false" | "uname" | "whoami" | "id" | "uniq"
        | "cut" | "tr" | "grep" | "egrep" | "fgrep" | "ggrep" | "dirname" | "basename"
        | "realpath" | "readlink" | "du" | "df" | "free" | "cal" | "sw_vers"
        | "system_profiler" | "arch" | "nproc" | "hostname" | "nl" | "column" | "eza" | "exa"
        | "tree" | "pt" | "rga" | "ripgrep-all" | "diff" | "cmp" | "comm" | "paste" | "fold"
        | "rev" | "tac" | "od" | "hexdump" | "xxd" | "strings" | "shasum" | "sha256sum"
        | "sha1sum" | "md5" | "md5sum" | "cksum" | "seq" | "test" | "[" | "expr" | "uptime"
        | "ps" | "vm_stat" | "lsof" | "mdls" | "mdfind" | "otool" | "nm" | "size" | "zcat"
        | "gzcat" | "bzcat" | "xzcat" | "zipinfo" | "printenv" | "readelf" | "objdump" | "ldd"
        | "pgrep" | "pstree" | "ss" => true,
        "base64" => !args.iter().any(|a| {
            a == "-o"
                || a == "--output"
                || a.starts_with("--output=")
                || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('o'))
        }),
        "jq" => true,
        "top" => {
            let has_macos_samples = args.iter().any(|a| a == "-l" || a.starts_with("-l"));
            let has_linux_batch = args.iter().any(|a| a == "-b")
                && args.iter().any(|a| a == "-n" || a.starts_with("-n"));
            has_macos_samples || has_linux_batch
        }
        "diskutil" => match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
            (Some("list" | "info"), _) => true,
            (Some("apfs" | "cs"), Some("list")) => true,
            _ => false,
        },
        "ifconfig" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "up" | "down"
                    | "inet"
                    | "inet6"
                    | "delete"
                    | "add"
                    | "alias"
                    | "-alias"
                    | "mtu"
                    | "ether"
                    | "lladdr"
                    | "create"
                    | "destroy"
                    | "media"
                    | "promisc"
                    | "-promisc"
            )
        }),
        "networksetup" => args
            .first()
            .is_some_and(|a| a.starts_with("-list") || a.starts_with("-get")),
        "scutil" => match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
            (Some("--dns" | "--proxy" | "--nwi" | "--get"), _) => true,
            (Some("--nc"), Some("list")) => true,
            _ => false,
        },
        "xargs" => is_readonly_safe_xargs_args(args, workspace_root, depth),
        "command" => matches!(args.first().map(String::as_str), Some("-v" | "-V")),
        "plutil" => matches!(args.first().map(String::as_str), Some("-lint" | "-p")),
        "defaults" => matches!(args.first().map(String::as_str), Some("read" | "domains")),
        "sysctl" => !args.iter().any(|a| a == "-w" || a.starts_with("-w")),
        "lipo" => args
            .iter()
            .any(|a| matches!(a.as_str(), "-info" | "-detailed_info" | "-archs")),
        "codesign" => {
            !args
                .iter()
                .any(|a| a == "-s" || a == "--sign" || a.starts_with("--sign=") || a == "--remove-signature")
                && args.iter().any(|a| {
                    matches!(a.as_str(), "-d" | "-dv" | "-dvv" | "--display" | "--verify" | "-v")
                })
        }
        "tar" => is_readonly_safe_tar_args(args),
        "unzip" => args
            .iter()
            .any(|a| matches!(a.as_str(), "-l" | "-Z" | "-p" | "-t")),
        "cargo" => matches!(
            args.first().map(String::as_str),
            Some("--version" | "-V" | "metadata" | "tree" | "pkgid" | "locate-project")
        ),
        "rustc" | "node" | "python" | "python3" | "swift" | "go" | "java" | "javac" | "ruby"
        | "perl" | "php" | "bun" | "uv" | "pip" | "pip3" => {
            matches!(args, [flag] if matches!(flag.as_str(), "-v" | "-V" | "--version" | "version"))
        }
        "npm" | "pnpm" | "yarn" => matches!(
            args.first().map(String::as_str),
            Some("-v" | "--version" | "ls" | "list" | "view" | "info" | "outdated")
        ),
        "brew" => matches!(
            args.first().map(String::as_str),
            Some("--version" | "-v" | "list" | "ls" | "info" | "leaves" | "deps" | "--prefix")
        ),
        "xcodebuild" => matches!(
            args.first().map(String::as_str),
            Some("-version" | "-list" | "-showsdks")
        ),
        "xcrun" => {
            matches!(args.first().map(String::as_str), Some("--version" | "--find" | "--show-sdk-path"))
                || (args.first().map(String::as_str) == Some("simctl")
                    && args.get(1).map(String::as_str) == Some("list"))
        }
        "docker" => matches!(
            args.first().map(String::as_str),
            Some("--version" | "version" | "ps" | "images" | "info" | "inspect")
        ),
        "kubectl" => match args.first().map(String::as_str) {
            Some("version" | "get" | "describe" | "api-resources" | "cluster-info") => true,
            Some("config") => matches!(
                args.get(1).map(String::as_str),
                Some("view" | "get-contexts" | "current-context" | "get-clusters")
            ),
            _ => false,
        },
        "gh" => matches!(
            (args.first().map(String::as_str), args.get(1).map(String::as_str)),
            (Some("--version" | "version"), _)
                | (Some("auth"), Some("status"))
                | (Some("pr" | "issue" | "release" | "run"), Some("list" | "view" | "status" | "checks" | "diff"))
                | (Some("repo"), Some("view" | "list"))
        ),
        "bat" | "batcat" | "ag" | "ack" => !args.iter().any(|a| {
            a == "--pager" || a.starts_with("--pager=")
        }),
        "bash" | "zsh" | "sh" => {
            !args.iter().any(|a| {
                a == "--rcfile"
                    || a.starts_with("--rcfile=")
                    || a == "--init-file"
                    || a.starts_with("--init-file=")
            }) && extract_shell_c_script(args).is_some_and(|script| {
                is_readonly_safe_shell_command_with_depth(script, workspace_root, depth + 1)
            })
        }
        "cd" => is_readonly_safe_cd_args(args, workspace_root),
        // Strictly allow read-only line-range printing (`sed -n '1,12p' [file]`), never `-i`/`-f`/`w`/`e`.
        "sed" | "gsed" => is_readonly_safe_sed_args(args),
        // Strictly allow side-effect-free inline `awk` printing/filtering (no `system()`, `>`, `|`, `getline`, `-f`, `-i`).
        "awk" | "gawk" => is_readonly_safe_awk_args(args),
        "date" => !args
            .iter()
            .any(|a| a == "-s" || a == "--set" || a.starts_with("--set=")),
        "env" => is_readonly_safe_env_args(args, workspace_root, depth),
        "sort" => !args.iter().any(|a| {
            a == "-o"
                || a == "--output"
                || a.starts_with("--output=")
                || a == "--compress-program"
                || a.starts_with("--compress-program=")
                || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('o'))
        }),
        "rg" => !args.iter().any(|a| {
            a == "--pre"
                || a == "--pre-glob"
                || a.starts_with("--pre=")
                || a.starts_with("--pre-glob=")
        }),
        "fd" | "fdfind" => !args.iter().any(|a| {
            a == "-x"
                || a == "-X"
                || a == "--exec"
                || a == "--exec-batch"
                || a.starts_with("--exec=")
                || a.starts_with("--exec-batch=")
        }),
        "find" | "gfind" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-delete"
                    | "-fls"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
            )
        }),
        "git" => is_readonly_safe_git_args(args, workspace_root),
        _ => false,
    }
}

fn is_readonly_safe_tar_args(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut has_list = false;
    let mut expects_value = false;
    for (idx, arg) in args.iter().enumerate() {
        if arg == "--" {
            break;
        }
        if expects_value {
            expects_value = false;
            continue;
        }
        if arg == "--list" {
            has_list = true;
            continue;
        }
        if arg.starts_with("--") {
            let opt = arg.split_once('=').map_or(arg.as_str(), |(k, _)| k);
            // Allowlist safe read-only long flags; reject --checkpoint-action, --to-command,
            // --use-compress-program, --rsh-command, --rmt-command, --info-script, etc.
            match opt {
                "--verbose"
                | "--gzip"
                | "--gunzip"
                | "--ungzip"
                | "--bzip2"
                | "--xz"
                | "--zstd"
                | "--auto-compress"
                | "--utc"
                | "--full-time"
                | "--numeric-owner"
                | "--ignore-zeros" => {}
                "--file" | "--directory" | "--exclude" => {
                    if !arg.contains('=') {
                        expects_value = true;
                    }
                }
                _ => return false,
            }
            continue;
        }
        if arg.starts_with('-') || idx == 0 {
            let flags = arg.strip_prefix('-').unwrap_or(arg.as_str());
            if flags.is_empty() {
                return false;
            }
            for ch in flags.chars() {
                match ch {
                    't' => has_list = true,
                    'v' | 'z' | 'j' | 'J' | 'a' | 'i' | 'k' | 'm' | 'p' => {}
                    'f' | 'C' => {
                        if flags.ends_with(ch) {
                            expects_value = true;
                        }
                        break;
                    }
                    // Reject -x/-c/-r/-u/-I/-F and any other non-allowlisted short flags
                    _ => return false,
                }
            }
        }
    }
    has_list
}

fn is_readonly_safe_xargs_args(args: &[String], workspace_root: &Path, depth: usize) -> bool {
    if depth >= 4 {
        return false;
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if matches!(a, "-0" | "-r" | "-t" | "-x" | "--null" | "--no-run-if-empty") {
            i += 1;
            continue;
        }
        if matches!(a, "-n" | "-L" | "-P" | "-I" | "-J" | "-d" | "-s" | "-E") {
            if args.get(i + 1).is_none() {
                return false;
            }
            i += 2;
            continue;
        }
        if a.starts_with("-n")
            || a.starts_with("-L")
            || a.starts_with("-P")
            || a.starts_with("-I")
            || a.starts_with("-d")
            || a.starts_with("-s")
            || a.starts_with("--max-args=")
            || a.starts_with("--max-lines=")
            || a.starts_with("--max-procs=")
            || a.starts_with("--replace=")
            || a.starts_with("--delimiter=")
        {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            return false;
        }
        break;
    }
    let Some(target_cmd) = args.get(i).map(String::as_str) else {
        // Bare `xargs` defaults to `echo`.
        return true;
    };
    let Some(base) = normalize_readonly_executable(target_cmd) else {
        return false;
    };
    // Never allow `xargs` to invoke nested shells, `cd`, or recursive `xargs`.
    if matches!(base, "bash" | "sh" | "zsh" | "cd" | "xargs") {
        return false;
    }
    is_readonly_safe_segment(target_cmd, &args[i + 1..], workspace_root, depth + 1)
}

fn is_readonly_safe_cd_args(args: &[String], workspace_root: &Path) -> bool {
    let mut i = 0;
    let mut target: Option<&str> = None;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            if args.len() != i + 2 {
                return false;
            }
            target = Some(args[i + 1].as_str());
            break;
        }
        if matches!(a, "-L" | "-P") {
            i += 1;
            continue;
        }
        if a.starts_with('-') || target.is_some() {
            return false;
        }
        target = Some(a);
        i += 1;
    }
    target.is_some_and(|dir| {
        path_within_workspace(workspace_root, &resolve_canonical_path(workspace_root, dir))
    })
}

fn is_readonly_safe_env_args(args: &[String], workspace_root: &Path, depth: usize) -> bool {
    if args.is_empty() {
        return true;
    }
    if depth >= MAX_READONLY_SHELL_DEPTH {
        return false;
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if is_benign_readonly_env_assignment(a) {
            i += 1;
            continue;
        }
        if a.starts_with('-') || a.contains('=') {
            return false;
        }
        break;
    }
    let Some(target_cmd) = args.get(i).map(String::as_str) else {
        return false;
    };
    let Some(base) = normalize_readonly_executable(target_cmd) else {
        return false;
    };
    if matches!(base, "env" | "sudo") {
        return false;
    }
    is_readonly_safe_segment(target_cmd, &args[i + 1..], workspace_root, depth + 1)
}

fn is_safe_sed_single_address(addr: &str) -> bool {
    let a = addr.trim();
    if a.is_empty() {
        return false;
    }
    if a == "$" {
        return true;
    }
    if let Some(rest) = a.strip_prefix('+') {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    if let Some((lhs, rhs)) = a.split_once('~') {
        return !lhs.is_empty()
            && !rhs.is_empty()
            && lhs.chars().all(|c| c.is_ascii_digit())
            && rhs.chars().all(|c| c.is_ascii_digit());
    }
    if a.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if a.len() >= 2 && a.starts_with('/') && a.ends_with('/') {
        let inner = &a[1..a.len() - 1];
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '/' {
                return false;
            }
        }
        return !escaped;
    }
    false
}

fn is_safe_sed_address_prefix(prefix: &str) -> bool {
    let mut p = prefix.trim();
    if p.is_empty() {
        return true;
    }
    if let Some(stripped) = p.strip_suffix('!') {
        p = stripped.trim();
        if p.is_empty() {
            return false;
        }
    }
    // Split on top-level `,` outside `/.../` regex patterns.
    let mut in_regex = false;
    let mut escaped = false;
    let mut comma_pos: Option<usize> = None;
    for (idx, ch) in p.char_indices() {
        if in_regex {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '/' {
                in_regex = false;
            }
        } else if ch == '/' {
            in_regex = true;
        } else if ch == ',' {
            if comma_pos.is_some() {
                return false;
            }
            comma_pos = Some(idx);
        }
    }
    if in_regex {
        return false;
    }
    match comma_pos {
        None => is_safe_sed_single_address(p),
        Some(pos) => {
            is_safe_sed_single_address(&p[..pos]) && is_safe_sed_single_address(&p[pos + 1..])
        }
    }
}

fn split_sed_expressions(expr: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let bytes = expr.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        // Advance through one sed sub-expression until an unquoted `;` or `\n`.
        let mut in_regex = false;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_regex {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'/' {
                    in_regex = false;
                }
                i += 1;
                continue;
            }
            if b == b'/' {
                in_regex = true;
                i += 1;
                continue;
            }
            // Detect `s<delim>...<delim>...<delim>` substitution command outside regex addresses.
            if b == b's' && i + 1 < bytes.len() {
                let prev_ok = i == start
                    || matches!(
                        bytes[i - 1],
                        b' ' | b'\t' | b'/' | b'$' | b'!' | b'0'..=b'9'
                    );
                let delim = bytes[i + 1];
                if prev_ok && !delim.is_ascii_whitespace() && delim != b'\\' && delim != b';' {
                    i += 2;
                    let mut delim_count = 0usize;
                    let mut sub_esc = false;
                    while i < bytes.len() && delim_count < 2 {
                        let cb = bytes[i];
                        if sub_esc {
                            sub_esc = false;
                        } else if cb == b'\\' {
                            sub_esc = true;
                        } else if cb == delim {
                            delim_count += 1;
                        }
                        i += 1;
                    }
                    if delim_count != 2 {
                        return None;
                    }
                    continue;
                }
            }
            if b == b';' || b == b'\n' {
                let seg = expr[start..i].trim();
                if !seg.is_empty() {
                    out.push(seg);
                }
                i += 1;
                start = i;
                break;
            }
            i += 1;
        }
        if in_regex {
            return None;
        }
    }
    let tail = expr[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    if out.is_empty() {
        return None;
    }
    Some(out)
}

fn is_safe_sed_single_expr(expr: &str) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Check `[<address>]s<delim><pattern><delim><replacement><delim><flags>` form safely:
    if let Some((addr_prefix, sub_rest)) = split_sed_substitution(trimmed) {
        if !is_safe_sed_address_prefix(addr_prefix) {
            return false;
        }
        let mut chars = sub_rest.chars();
        let Some(delim) = chars.next() else {
            return false;
        };
        if delim.is_whitespace() || delim == '\\' {
            return false;
        }
        let mut delim_count = 0usize;
        let mut escaped = false;
        let mut flags = String::new();
        for ch in chars {
            if delim_count < 2 {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch == delim {
                    delim_count += 1;
                }
            } else {
                flags.push(ch);
            }
        }
        if delim_count != 2 {
            return false;
        }
        // Only allow harmless substitution flags (g, i, I, p, digits) — never w, W, e, or `;` chains.
        return flags
            .chars()
            .all(|c| matches!(c, 'g' | 'i' | 'I' | 'p' | '0'..='9'));
    }
    // Allow range/pattern print, delete, quit filters (e.g. `1,20p`, `/start/,$p`, `/foo/,+5p`, `/^#/d`, `10q`),
    // while strictly rejecting write/exec/file-read commands (`w`, `W`, `e`, `r`, `R`).
    let last = trimmed.chars().last().unwrap_or('\0');
    if !matches!(last, 'p' | 'd' | 'q') {
        return false;
    }
    let prefix = &trimmed[..trimmed.len() - last.len_utf8()];
    is_safe_sed_address_prefix(prefix)
}

fn split_sed_substitution(expr: &str) -> Option<(&str, &str)> {
    if let Some(rest) = expr.strip_prefix('s') {
        return Some(("", rest));
    }
    let mut in_regex = false;
    let mut escaped = false;
    for (idx, ch) in expr.char_indices() {
        if in_regex {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '/' {
                in_regex = false;
            }
            continue;
        }
        if ch == '/' {
            in_regex = true;
            continue;
        }
        if ch == 's' {
            let prefix = &expr[..idx];
            if is_safe_sed_address_prefix(prefix) {
                return Some((prefix, &expr[idx + 1..]));
            }
            return None;
        }
    }
    None
}

fn is_safe_sed_expr(expr: &str) -> bool {
    let Some(parts) = split_sed_expressions(expr) else {
        return false;
    };
    parts.into_iter().all(is_safe_sed_single_expr)
}

fn is_readonly_safe_sed_args(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut saw_n = false;
    let mut saw_expr = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            // Remaining args after `--` are file operands (may start with `-`).
            break;
        }
        if a == "-n" || a == "--quiet" || a == "--silent" {
            saw_n = true;
            i += 1;
            continue;
        }
        if matches!(a, "-E" | "-r" | "--regexp-extended") {
            i += 1;
            continue;
        }
        if matches!(a, "-En" | "-nE" | "-rn" | "-nr") {
            saw_n = true;
            i += 1;
            continue;
        }
        if a == "-e" || a == "--expression" {
            let Some(expr) = args.get(i + 1) else {
                return false;
            };
            if !is_safe_sed_expr(expr) {
                return false;
            }
            saw_expr = true;
            i += 2;
            continue;
        }
        if let Some(expr) = a.strip_prefix("--expression=") {
            if !is_safe_sed_expr(expr) {
                return false;
            }
            saw_expr = true;
            i += 1;
            continue;
        }
        if a == "-i"
            || a == "--in-place"
            || a.starts_with("--in-place=")
            || a == "-f"
            || a == "--file"
            || a.starts_with("--file=")
        {
            return false;
        }
        if a.starts_with('-') {
            // Reject any other flags (including combined short flags like `-ni.bak` or `-Eni.bak`).
            return false;
        }
        if !saw_expr {
            if !is_safe_sed_expr(a) {
                return false;
            }
            saw_expr = true;
        }
        i += 1;
    }
    // Allow `sed -n` (no-op filter) or any validated safe read-only expression (`sed -n '1,12p'`, `sed 's/a/b/g'`).
    saw_expr || saw_n
}

fn is_readonly_safe_awk_args(args: &[String]) -> bool {
    let mut i = 0;
    let mut program: Option<&str> = None;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            if program.is_none() {
                program = args.get(i + 1).map(String::as_str);
            }
            break;
        }
        if a == "-F" || a == "--field-separator" || a == "-v" || a == "--assign" {
            if args.get(i + 1).is_none() {
                return false;
            }
            i += 2;
            continue;
        }
        if a.starts_with("-F")
            || a.starts_with("--field-separator=")
            || a.starts_with("--assign=")
        {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            // Reject `-f`, `--file`, `-i`, `--include`, `-l`, `--load`, or unknown flags.
            return false;
        }
        if program.is_none() {
            program = Some(a);
        }
        i += 1;
    }
    let Some(prog) = program else {
        return false;
    };
    if prog.trim().is_empty() {
        return false;
    }
    let lower_full = prog.to_ascii_lowercase();
    for forbidden in ["@load", "@include", "/dev/tcp", "/dev/udp", "/inet/"] {
        if lower_full.contains(forbidden) {
            return false;
        }
    }
    // Build a quote- and regex-stripped view of `prog` so string literals (e.g. `" -> "`, `"|"`)
    // and regex patterns (e.g. `/foo|bar/`) do not cause false positives, while actual awk `|`,
    // `>>`, backticks, `print ... > ...`, and `system()` / `getline` / `close` / `fflush` are
    // strictly rejected.
    let chars: Vec<char> = prog.chars().collect();
    let mut stripped = String::with_capacity(prog.len());
    let mut idx = 0usize;
    let mut prev_sig: Option<char> = None;
    while idx < chars.len() {
        let ch = chars[idx];
        // Skip comments `# ... \n`
        if ch == '#' {
            while idx < chars.len() && chars[idx] != '\n' {
                idx += 1;
            }
            continue;
        }
        // Double-quoted string literal: preserve placeholder space and check closure.
        if ch == '"' {
            idx += 1;
            let mut closed = false;
            while idx < chars.len() {
                if chars[idx] == '\\' {
                    idx += 2;
                    continue;
                }
                if chars[idx] == '"' {
                    idx += 1;
                    closed = true;
                    break;
                }
                idx += 1;
            }
            if !closed {
                return false;
            }
            stripped.push(' ');
            prev_sig = Some('"');
            continue;
        }
        // Regex literal `/.../` when `/` appears in expression-start/operator position.
        if ch == '/'
            && prev_sig.is_none_or(|p| {
                matches!(
                    p,
                    '(' | '{' | ';' | ',' | '~' | '!' | '&' | '|' | '?' | ':' | '=' | '\n'
                )
            })
        {
            idx += 1;
            let mut closed = false;
            let mut in_bracket = false;
            while idx < chars.len() {
                let c = chars[idx];
                if c == '\\' {
                    idx += 2;
                    continue;
                }
                if c == '[' && !in_bracket {
                    in_bracket = true;
                } else if c == ']' && in_bracket {
                    in_bracket = false;
                } else if c == '/' && !in_bracket {
                    idx += 1;
                    closed = true;
                    break;
                }
                idx += 1;
            }
            if !closed {
                return false;
            }
            stripped.push(' ');
            prev_sig = Some('/');
            continue;
        }
        if ch == '`' {
            return false;
        }
        if ch == '>' && chars.get(idx + 1) == Some(&'>') {
            return false;
        }
        if ch == '|' {
            if chars.get(idx + 1) == Some(&'|') {
                stripped.push_str("||");
                prev_sig = Some('|');
                idx += 2;
                continue;
            }
            return false;
        }
        stripped.push(ch);
        if !ch.is_whitespace() || ch == '\n' {
            prev_sig = Some(ch);
        }
        idx += 1;
    }
    let lower = stripped.to_ascii_lowercase();
    for ident in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if matches!(ident, "system" | "getline" | "close" | "fflush") {
            return false;
        }
    }
    // Reject `print` / `printf` statements containing unquoted top-level `>` (file output redirection in awk).
    for stmt in lower.split(|c| matches!(c, ';' | '\n' | '{' | '}')) {
        let s = stmt.trim();
        let is_print = s == "print"
            || s.starts_with("print ")
            || s.starts_with("print\t")
            || s.starts_with("print(")
            || s.starts_with("printf ")
            || s.starts_with("printf\t")
            || s.starts_with("printf(");
        if is_print && has_top_level_gt(s) {
            return false;
        }
    }
    true
}

fn has_top_level_gt(stmt: &str) -> bool {
    let mut paren_depth = 0usize;
    for ch in stmt.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '>' if paren_depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn is_safe_git_config_override(kv: &str) -> bool {
    let Some((raw_k, raw_v)) = kv.split_once('=') else {
        return false;
    };
    let key = raw_k.trim().to_ascii_lowercase();
    let val = raw_v.trim();
    if key.starts_with("color.") && !key.contains(' ') && !val.contains('`') && !val.contains("$(") {
        return true;
    }
    if key == "core.quotepath" {
        return matches!(val.to_ascii_lowercase().as_str(), "true" | "false" | "on" | "off" | "0" | "1");
    }
    if key == "core.pager" {
        return matches!(val, "cat" | "" | "/bin/cat");
    }
    false
}

fn is_readonly_safe_git_args(args: &[String], workspace_root: &Path) -> bool {
    if matches!(args, [flag] if matches!(flag.as_str(), "--version" | "-v")) {
        return true;
    }
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if !arg.starts_with('-') {
            break;
        }
        if arg == "-c" {
            let Some(kv) = args.get(i + 1) else {
                return false;
            };
            if !is_safe_git_config_override(kv) {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(kv) = arg.strip_prefix("-c") {
            if !is_safe_git_config_override(kv) {
                return false;
            }
            i += 1;
            continue;
        }
        if arg == "--config-env"
            || arg.starts_with("--config-env=")
            || arg == "--git-dir"
            || arg.starts_with("--git-dir=")
            || arg == "--work-tree"
            || arg.starts_with("--work-tree=")
            || arg == "--exec-path"
            || arg.starts_with("--exec-path=")
        {
            return false;
        }
        if arg == "-C" {
            let Some(dir) = args.get(i + 1) else {
                return false;
            };
            if !path_within_workspace(workspace_root, &resolve_canonical_path(workspace_root, dir))
            {
                return false;
            }
            i += 2;
            continue;
        }
        if let Some(dir) = arg.strip_prefix("-C") {
            if dir.is_empty()
                || !path_within_workspace(
                    workspace_root,
                    &resolve_canonical_path(workspace_root, dir),
                )
            {
                return false;
            }
            i += 1;
            continue;
        }
        if matches!(
            arg,
            "--no-pager"
                | "-P"
                | "--paginate"
                | "--no-optional-locks"
                | "--literal-pathspecs"
                | "--glob-pathspecs"
                | "--noglob-pathspecs"
                | "--icase-pathspecs"
        ) {
            i += 1;
            continue;
        }
        return false;
    }

    let Some(subcmd) = args.get(i).map(String::as_str) else {
        return false;
    };
    let sub_args = &args[i + 1..];

    // Reject dangerous git flags across all read-only subcommands.
    // Note: global `-c` before `subcmd` is already blocked above; inside subcommands like
    // `git grep -c`, `git log -c`, `git show -c`, `-c` is a harmless read-only flag.
    for a in sub_args {
        let s = a.as_str();
        if s == "--output"
            || s.starts_with("--output=")
            || s == "--ext-diff"
            || s == "--git-dir"
            || s.starts_with("--git-dir=")
            || s == "--work-tree"
            || s.starts_with("--work-tree=")
        {
            return false;
        }
    }

    match subcmd {
        "version" | "status" | "log" | "diff" | "show" | "rev-parse" | "rev-list" | "describe"
        | "shortlog" | "blame" | "ls-files" | "ls-tree" | "merge-base" | "merge-tree"
        | "cat-file" | "for-each-ref" | "show-ref" | "name-rev" | "check-ignore" | "diff-tree"
        | "diff-files" | "diff-index" | "count-objects" | "var" => true,
        "worktree" => matches!(sub_args.first().map(String::as_str), Some("list")),
        "reflog" => !sub_args
            .iter()
            .any(|a| matches!(a.as_str(), "expire" | "delete" | "exists")),
        "submodule" => matches!(sub_args.first().map(String::as_str), Some("status" | "summary")),
        "notes" => matches!(sub_args.first().map(String::as_str), Some("list" | "show")),
        "grep" => !sub_args.iter().any(|a| {
            a == "-O"
                || a.starts_with("-O")
                || a == "--open-files-in-pager"
                || a.starts_with("--open-files-in-pager=")
        }),
        "symbolic-ref" => {
            !sub_args
                .iter()
                .any(|a| matches!(a.as_str(), "-d" | "--delete"))
                && sub_args.iter().filter(|a| !a.starts_with('-')).count() <= 1
        }
        "config" => {
            let has_read = sub_args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--get" | "--get-all" | "--get-regexp" | "--list" | "-l" | "list" | "get"
                )
            });
            let has_write = sub_args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--unset"
                        | "--unset-all"
                        | "--add"
                        | "--replace-all"
                        | "--remove-section"
                        | "--rename-section"
                        | "--edit"
                        | "-e"
                        | "set"
                        | "unset"
                        | "remove-section"
                        | "rename-section"
                        | "edit"
                )
            });
            if has_write {
                return false;
            }
            if has_read {
                return true;
            }
            // Allow bare read-only `git config [<scope-flags>] <key>` (strictly 1 positional arg).
            let mut positional = 0usize;
            let mut skip_next = false;
            for a in sub_args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                let s = a.as_str();
                if matches!(s, "-f" | "--file" | "--blob" | "--type" | "--default") {
                    skip_next = true;
                } else if !s.starts_with('-') {
                    positional += 1;
                }
            }
            positional == 1
        }
        "branch" => {
            let mut has_list_flag = false;
            let mut has_positional = false;
            let mut skip_next = false;
            for a in sub_args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                let s = a.as_str();
                if matches!(
                    s,
                    "-d" | "-D"
                        | "-m"
                        | "-M"
                        | "-c"
                        | "-C"
                        | "-f"
                        | "--delete"
                        | "--move"
                        | "--copy"
                        | "--force"
                        | "--set-upstream-to"
                        | "--unset-upstream"
                        | "--edit-description"
                ) || s.starts_with("--set-upstream-to=")
                {
                    return false;
                }
                if s.starts_with('-') && !s.starts_with("--") {
                    if s[1..]
                        .chars()
                        .any(|ch| matches!(ch, 'd' | 'D' | 'm' | 'M' | 'c' | 'C' | 'f'))
                    {
                        return false;
                    }
                    if s[1..].contains('l') {
                        has_list_flag = true;
                    }
                } else if s == "--list" {
                    has_list_flag = true;
                } else if matches!(
                    s,
                    "--contains" | "--no-contains" | "--merged" | "--no-merged" | "--points-at" | "--sort" | "--format"
                ) {
                    skip_next = true;
                } else if !s.starts_with('-') {
                    has_positional = true;
                }
            }
            !has_positional || has_list_flag
        }
        "remote" => !sub_args.iter().any(|a| {
            matches!(
                a.as_str(),
                "add"
                    | "remove"
                    | "rm"
                    | "set-url"
                    | "rename"
                    | "set-head"
                    | "set-branches"
                    | "prune"
                    | "update"
            )
        }),
        "tag" => {
            let mut has_list_or_verify = false;
            let mut has_positional = false;
            let mut skip_next = false;
            for a in sub_args {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                let s = a.as_str();
                if matches!(
                    s,
                    "-d" | "-a"
                        | "-f"
                        | "-s"
                        | "-u"
                        | "-m"
                        | "--delete"
                        | "--annotate"
                        | "--force"
                        | "--sign"
                        | "--local-user"
                        | "--message"
                ) || s.starts_with("--message=")
                    || s.starts_with("--local-user=")
                {
                    return false;
                }
                if s == "-n" {
                    skip_next = true;
                } else if s.starts_with('-') && !s.starts_with("--") {
                    if s[1..]
                        .chars()
                        .any(|ch| matches!(ch, 'd' | 'a' | 'f' | 's' | 'u' | 'm'))
                    {
                        return false;
                    }
                    if s[1..].contains('l') || s[1..].contains('v') {
                        has_list_or_verify = true;
                    }
                } else if matches!(s, "--list" | "--verify") {
                    has_list_or_verify = true;
                } else if matches!(
                    s,
                    "--contains" | "--no-contains" | "--merged" | "--no-merged" | "--points-at" | "--sort" | "--format"
                ) {
                    skip_next = true;
                } else if !s.starts_with('-') {
                    has_positional = true;
                }
            }
            !has_positional || has_list_or_verify
        }
        "stash" => matches!(sub_args.first().map(String::as_str), Some("list" | "show")),
        _ => false,
    }
}

/// Returns true when a tool call performs an outbound external send/mutation over the network.
pub fn is_external_send(spec: &ToolSpec, args: &Value) -> bool {
    let tool_name = spec.schema.name.as_str();
    if is_read_only_multi_action_tool(tool_name, args) {
        return false;
    }
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let method = args
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if tool_name == "messaging_manage" && matches!(action.as_str(), "send" | "create") {
        return true;
    }
    if spec.domain == CapabilityDomain::Network {
        if matches!(
            action.as_str(),
            "send" | "create" | "post" | "put" | "patch" | "delete" | "publish" | "upload" | "webhook"
        ) || matches!(method.as_str(), "post" | "put" | "patch" | "delete")
        {
            return true;
        }
        if !spec.read_only
            && !matches!(
                action.as_str(),
                "list" | "get" | "status" | "find" | "search"
            )
        {
            return true;
        }
    }
    false
}

/// Durable session/workspace permission grant persisted in `Store` under `"permission_grant"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurablePermissionGrant {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub workspace_root: String,
    pub rule: PermissionRule,
    pub created_at_ms: i64,
    #[serde(default = "default_true")]
    pub active: bool,
}

fn default_true() -> bool {
    true
}

impl DurablePermissionGrant {
    pub fn for_approval(
        session_id: Option<String>,
        workspace_root: &Path,
        tool_name: &str,
        resource_pattern: Option<String>,
    ) -> Self {
        let canonical_ws = std::fs::canonicalize(workspace_root)
            .unwrap_or_else(|_| workspace_root.to_path_buf())
            .display()
            .to_string();
        let scope_key = session_id.as_deref().unwrap_or("workspace");
        let res_key = resource_pattern.as_deref().unwrap_or("*");
        let raw_id = format!("{scope_key}|{canonical_ws}|{tool_name}|{res_key}");
        let id = format!("grant_{}", &sha256_hex(raw_id.as_bytes())[..16]);
        Self {
            id,
            session_id,
            workspace_root: canonical_ws,
            rule: PermissionRule {
                scope: RuleScope::User,
                action: PermissionAction::Allow,
                tool_pattern: tool_name.to_string(),
                resource_pattern,
            },
            created_at_ms: now_ms(),
            active: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredPermissionGrant {
    #[serde(flatten)]
    grant: DurablePermissionGrant,
    #[serde(default)]
    explicitly_approved: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredPermissionGrantRecord {
    Durable(StoredPermissionGrant),
    /// Client/conversation permission grant records (e.g. macOS `mac-conversation-*`
    /// grants persisted via daemon `upsert_permission_grant`) share the `permission_grant`
    /// namespace without a policy `rule` or `workspace_root`; accept and skip silently.
    Opaque(#[allow(dead_code)] Value),
}

/// Persist a durable permission grant in `Store` (`module_records` kind `"permission_grant"`).
pub fn persist_permission_grant(
    store: &Store,
    grant: &DurablePermissionGrant,
) -> Result<(), StoreError> {
    store.put_module_record("permission_grant", &grant.id, &StoredPermissionGrant {
        grant: grant.clone(),
        explicitly_approved: true,
    })
}

/// Load all active durable permission grants applicable to `(session_id, workspace_root)`.
pub fn load_active_permission_grants(
    store: &Store,
    session_id: &str,
    workspace_root: &Path,
) -> Vec<DurablePermissionGrant> {
    let canonical_ws = std::fs::canonicalize(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf())
        .display()
        .to_string();
    store
        .list_module_records::<StoredPermissionGrantRecord>("permission_grant")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| match record {
            StoredPermissionGrantRecord::Durable(stored) => Some(stored),
            StoredPermissionGrantRecord::Opaque(_) => None,
        })
        // Older session records do not distinguish a one-time decision from a session grant.
        // Workspace grants were always explicitly installed.
        .filter(|stored| stored.explicitly_approved || stored.grant.session_id.is_none())
        .map(|stored| stored.grant)
        .filter(|g| {
            g.active
                && g.workspace_root == canonical_ws
                && (g.session_id.is_none() || g.session_id.as_deref() == Some(session_id))
        })
        .collect()
}

/// Extract a deterministic exact resource pattern for persisting a user approval grant.
pub fn primary_resource_pattern(tool_name: &str, args: &Value, workspace_root: &Path) -> Option<String> {
    let resources = extract_resources(tool_name, args, workspace_root);
    if resources.len() == 1 && resources[0] != tool_name {
        Some(escape_glob_literal(&resources[0]))
    } else {
        None
    }
}

/// Persist an explicitly approved session target only when the policy can match it exactly.
pub fn persist_session_target_approval(
    store: &Store,
    session_id: &str,
    workspace: &Path,
    tool: &str,
    args: &Value,
) -> Result<(), StoreError> {
    if matches!(tool, "bash" | "pty_exec")
        && args["command"].as_str().is_some_and(|cmd| {
            bash_command_sensitive_reason(cmd).is_some()
                || dangerous_shell_command_reason(cmd).is_some()
        })
    {
        return Ok(());
    }
    if extract_file_paths(tool, args, workspace)
        .iter()
        .any(|p| {
            is_sensitive_path_in_workspace(p, workspace, tool).is_some()
                || is_protected_workspace_meta_path(Path::new(p), workspace).is_some()
        })
    {
        return Ok(());
    }
    if let Some(resource) = primary_resource_pattern(tool, args, workspace) {
        let grant = DurablePermissionGrant::for_approval(
            Some(session_id.to_owned()),
            workspace,
            tool,
            Some(resource),
        );
        persist_permission_grant(store, &grant)?;
    } else if matches!(tool, "apply_patch" | "move_file") {
        let resources = extract_resources(tool, args, workspace);
        let mut seen = std::collections::HashSet::new();
        for res in resources {
            if res == tool || !seen.insert(res.clone()) {
                continue;
            }
            let grant = DurablePermissionGrant::for_approval(
                Some(session_id.to_owned()),
                workspace,
                tool,
                Some(escape_glob_literal(&res)),
            );
            persist_permission_grant(store, &grant)?;
        }
    }
    Ok(())
}

fn escape_glob_literal(raw: &str) -> String {
    let needs_exact = raw.len() > MAX_GLOB_PATTERN_BYTES
        || raw.starts_with("exact:")
        || raw.starts_with("bash_prefix:")
        || raw
            .chars()
            .any(|ch| matches!(ch, '\\' | '*' | '?' | '[' | ']' | '{' | '}'));
    if needs_exact {
        format!("exact:{raw}")
    } else {
        raw.to_string()
    }
}

/// Authoritative merged permission policy for a session (serializable for `--resume`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectivePolicy {
    pub profile: PermissionProfile,
    pub workspace_trusted: bool,
    pub network_allowed: bool,
    pub rules: Vec<PermissionRule>,
    #[serde(default)]
    pub plan_mode: bool,
}

impl Default for EffectivePolicy {
    fn default() -> Self {
        Self {
            profile: PermissionProfile::WorkspaceAuto,
            workspace_trusted: false,
            network_allowed: true,
            rules: Vec::new(),
            plan_mode: false,
        }
    }
}

impl EffectivePolicy {
    pub fn load(
        workspace_root: &Path,
        user_home: Option<&Path>,
        workspace_trusted: bool,
        cli_profile: Option<PermissionProfile>,
        network_allowed: bool,
    ) -> Self {
        let (policy, warnings) = Self::load_with_warnings(
            workspace_root,
            user_home,
            workspace_trusted,
            cli_profile,
            network_allowed,
        );
        for warning in warnings {
            eprintln!("nola-engine: policy config warning: {warning}");
        }
        policy
    }

    /// Load merged settings while collecting any malformed/unreadable config warnings without
    /// silently escalating permissions.
    pub fn load_with_warnings(
        workspace_root: &Path,
        user_home: Option<&Path>,
        workspace_trusted: bool,
        cli_profile: Option<PermissionProfile>,
        network_allowed: bool,
    ) -> (Self, Vec<String>) {
        let mut profile = PermissionProfile::WorkspaceAuto;
        let mut rules: Vec<PermissionRule> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();

        // 1. Project settings (ONLY if workspace is explicitly trusted!)
        if workspace_trusted {
            let proj_files = [
                (workspace_root.join(".nola/settings.json"), RuleScope::Project),
                (
                    workspace_root.join(".nola/settings.local.json"),
                    RuleScope::ProjectLocal,
                ),
            ];
            for (path, scope) in proj_files {
                match read_settings_file(&path) {
                    Ok(Some(sf)) => {
                        if let Some(p) = sf.permission_profile {
                            profile = p;
                        }
                        for r in sf.rules {
                            rules.push(PermissionRule {
                                scope,
                                action: r.action,
                                tool_pattern: r.tool_pattern,
                                resource_pattern: r.resource_pattern,
                            });
                        }
                    }
                    Ok(None) => {}
                    Err(err) => warnings.push(err),
                }
            }
        }

        // 2. User settings (~/.nola/settings.json)
        if let Some(home) = user_home {
            match read_settings_file(&home.join(".nola/settings.json")) {
                Ok(Some(sf)) => {
                    if let Some(p) = sf.permission_profile {
                        profile = p;
                    }
                    for r in sf.rules {
                        rules.push(PermissionRule {
                            scope: RuleScope::User,
                            action: r.action,
                            tool_pattern: r.tool_pattern,
                            resource_pattern: r.resource_pattern,
                        });
                    }
                }
                Ok(None) => {}
                Err(err) => warnings.push(err),
            }
        }

        // 3. CLI override wins on profile
        if let Some(p) = cli_profile {
            profile = p;
        }

        (
            Self {
                profile,
                workspace_trusted,
                network_allowed,
                rules,
                plan_mode: false,
            },
            warnings,
        )
    }

    pub fn add_rule(&mut self, rule: PermissionRule) {
        self.rules.push(rule);
    }

    pub fn with_plan_mode(mut self, enabled: bool) -> Self {
        self.plan_mode = enabled;
        self
    }

    /// Reload active durable session/workspace permission grants from `Store` into this policy.
    pub fn apply_durable_grants(&mut self, store: &Store, session_id: &str, workspace_root: &Path) {
        for grant in load_active_permission_grants(store, session_id, workspace_root) {
            if !self.rules.contains(&grant.rule) {
                self.rules.push(grant.rule);
            }
        }
    }

    /// Evaluate whether a tool call is Allowed, Ask, or Denied.
    pub fn evaluate(
        &self,
        spec: &ToolSpec,
        args: &Value,
        workspace_root: &Path,
    ) -> PermissionDecision {
        let tool_name = spec.schema.name.as_str();
        let domain = spec.domain;

        // Hard network policy check
        if domain == CapabilityDomain::Network && !self.network_allowed {
            return PermissionDecision {
                action: PermissionAction::Deny,
                reason: "network policy forbids outbound network tools".into(),
                domain,
            };
        }

        let is_git_read_only = tool_name == "git"
            && matches!(
                args.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                "status" | "diff" | "log" | "show" | "blame" | "worktree_list"
            );
        let is_git_worktree_write = tool_name == "git"
            && matches!(
                args.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                "worktree_create" | "worktree_remove" | "worktree_integrate"
            );
        let is_safe_subagent_delegation = matches!(tool_name, "spawn_agent" | "delegate_expert")
            && !args.get("worktree").and_then(|v| v.as_bool()).unwrap_or(false);
        let is_read_only_action = is_read_only_multi_action_tool(tool_name, args);
        let is_reversible_coordination = is_reversible_internal_action(tool_name, args);

        let is_dry_run_preview = matches!(tool_name, "write_file" | "edit_file")
            && args
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

        let resources = extract_resources(tool_name, args, workspace_root);
        let file_paths = extract_file_paths(tool_name, args, workspace_root);
        let sensitive_reason = file_paths
            .iter()
            .find_map(|p| is_sensitive_path_in_workspace(p, workspace_root, tool_name))
            .or_else(|| {
                if matches!(tool_name, "bash" | "pty_exec") {
                    args.get("command")
                        .and_then(|v| v.as_str())
                        .and_then(bash_command_sensitive_reason)
                } else {
                    None
                }
            });
        let cwd_within_workspace = match args.get("cwd").and_then(|v| v.as_str()).map(str::trim) {
            Some(cwd) if !cwd.is_empty() => {
                path_within_workspace(workspace_root, &resolve_canonical_path(workspace_root, cwd))
            }
            _ => true,
        };
        let is_pty_exec_action = tool_name == "bash"
            || (tool_name == "pty_exec"
                && args
                    .get("action")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("exec")
                    .eq_ignore_ascii_case("exec"));
        let require_escalated = matches!(tool_name, "bash" | "pty_exec")
            && args
                .get("require_escalated")
                .or_else(|| args.get("escalate"))
                .and_then(|v| v.as_bool())
                == Some(true);
        let dangerous_shell_reason = if matches!(tool_name, "bash" | "pty_exec") {
            args.get("command")
                .and_then(|v| v.as_str())
                .and_then(dangerous_shell_command_reason)
        } else {
            None
        };
        let is_readonly_safe_shell = is_pty_exec_action
            && !require_escalated
            && sensitive_reason.is_none()
            && dangerous_shell_reason.is_none()
            && cwd_within_workspace
            && args
                .get("command")
                .and_then(|v| v.as_str())
                .is_some_and(|cmd| is_readonly_safe_shell_command(cmd, workspace_root));

        let is_plan_mode_allowed = spec.read_only
            || is_git_read_only
            || is_read_only_action
            || is_dry_run_preview
            || is_readonly_safe_shell
            || is_safe_subagent_delegation
            || matches!(
                tool_name,
                "code_exec"
                    | "propose_agent_plan"
                    | "update_agent_todos"
                    | "request_user_input"
                    | "render_ui_surface"
                    | "delete_ui_surface"
            );

        // Plan Mode gate: blocks all mutating/write/exec tools until the plan is approved
        // or Plan Mode is disabled (`approve_agent_plan` / `set_plan_mode(false)`).
        if self.plan_mode && (!is_plan_mode_allowed || is_external_send(spec, args)) {
            return PermissionDecision {
                action: PermissionAction::Deny,
                reason: format!(
                    "Plan Mode is active: mutating/execution tool '{tool_name}' is blocked until the plan is approved (approve_agent_plan) or Plan Mode is disabled"
                ),
                domain,
            };
        }
        let external_send = is_external_send(spec, args);
        let requires_write_boundary =
            (domain == CapabilityDomain::FilesWrite && !is_read_only_action)
                || is_git_worktree_write;
        let write_paths = if requires_write_boundary {
            extract_write_target_paths(tool_name, args, workspace_root)
        } else {
            Vec::new()
        };
        let protected_meta_reason = write_paths
            .iter()
            .find_map(|p| is_protected_workspace_meta_path(p, workspace_root));

        if tool_name == "set_workspace" {
            let raw = args
                .get("path")
                .or_else(|| args.get("workspace_root"))
                .or_else(|| args.get("directory"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match nola_tools::resolve_and_validate_workspace_path(raw, workspace_root) {
                Ok(target) => {
                    let target_display = target.display().to_string();
                    if path_within_workspace(workspace_root, &target) {
                        return PermissionDecision {
                            action: PermissionAction::Allow,
                            reason: format!(
                                "target workspace '{target_display}' is already within the active workspace"
                            ),
                            domain,
                        };
                    }
                    if self.profile == PermissionProfile::AllowAll {
                        return PermissionDecision {
                            action: PermissionAction::Allow,
                            reason: format!(
                                "allow_all profile allows switching workspace to '{target_display}'"
                            ),
                            domain,
                        };
                    }
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: format!(
                            "Switch active workspace to '{target_display}' (grants read/write access inside this directory)"
                        ),
                        domain,
                    };
                }
                Err(err) => {
                    return PermissionDecision {
                        action: PermissionAction::Deny,
                        reason: err,
                        domain,
                    };
                }
            }
        }

        // Explicit rules: highest scope wins; within same scope Deny > Ask > Allow!
        // For Allow rules with a resource_pattern, EVERY extracted resource MUST match
        // (or every resource must be covered by an Allow rule at that scope, with no equal/higher
        // scope Deny/Ask rule matching any resource).
        // For Ask/Deny rules, ANY matching resource triggers the restriction.
        let rule_matches_resource = |rule: &PermissionRule, rp: &str, res: &str| -> bool {
            if let Some(prefix) = rp.strip_prefix("bash_prefix:") {
                rule.action == PermissionAction::Allow
                    && is_pty_exec_action
                    && sensitive_reason.is_none()
                    && cwd_within_workspace
                    && bash_prefix_matches(prefix, res)
            } else {
                glob_matches(rp, res)
            }
        };
        let mut matched: Option<&PermissionRule> = None;
        for rule in &self.rules {
            if !tool_matches(&rule.tool_pattern, tool_name, domain) {
                continue;
            }
            if let Some(rp) = &rule.resource_pattern {
                let res_matches = match rule.action {
                    PermissionAction::Allow => {
                        !resources.is_empty()
                            && resources.iter().all(|res| rule_matches_resource(rule, rp, res))
                    }
                    PermissionAction::Ask | PermissionAction::Deny => {
                        resources.iter().any(|res| rule_matches_resource(rule, rp, res))
                    }
                };
                if !res_matches {
                    continue;
                }
            }
            matched = match matched {
                None => Some(rule),
                Some(prev) => {
                    if rule.scope > prev.scope
                        || (rule.scope == prev.scope
                            && action_strictness(rule.action) > action_strictness(prev.action))
                    {
                        Some(rule)
                    } else {
                        Some(prev)
                    }
                }
            };
        }
        // Multi-resource Allow coverage (e.g., per-path durable session grants for multi-file
        // `apply_patch` or `move_file`): allow only if EVERY resource is covered by a matching
        // Allow rule and no equal/higher-scope Deny/Ask rule matched above.
        let mut multi_resource_allow: Option<(RuleScope, &str)> = None;
        if resources.len() > 1 {
            let mut min_scope: Option<RuleScope> = None;
            let mut covered_all = true;
            let mut sample_pat = tool_name;
            for res in &resources {
                let best_for_res = self
                    .rules
                    .iter()
                    .filter(|r| {
                        r.action == PermissionAction::Allow
                            && tool_matches(&r.tool_pattern, tool_name, domain)
                            && r.resource_pattern
                                .as_deref()
                                .is_none_or(|rp| rule_matches_resource(r, rp, res))
                    })
                    .max_by_key(|r| r.scope);
                match best_for_res {
                    Some(r) => {
                        sample_pat = r.tool_pattern.as_str();
                        min_scope = Some(match min_scope {
                            None => r.scope,
                            Some(prev) => prev.min(r.scope),
                        });
                    }
                    None => {
                        covered_all = false;
                        break;
                    }
                }
            }
            if covered_all {
                if let Some(scope) = min_scope {
                    let dominated = matched.is_some_and(|prev| {
                        prev.scope > scope
                            || (prev.scope == scope
                                && action_strictness(prev.action)
                                    >= action_strictness(PermissionAction::Allow))
                    });
                    if !dominated {
                        multi_resource_allow = Some((scope, sample_pat));
                    }
                }
            }
        }

        // Security invariant: for FilesWrite & git worktree mutations, enforce workspace boundary
        // BEFORE Project/ProjectLocal Allow rules! Only AllowAll profile or an explicit
        // User/CliOverride Allow rule can permit writing outside the workspace.
        if requires_write_boundary {
            if write_paths.is_empty() && tool_name != "workspace_checkpoint" {
                return PermissionDecision {
                    action: PermissionAction::Deny,
                    reason: format!("unable to determine target path(s) for write tool '{tool_name}'"),
                    domain,
                };
            }
            for target in &write_paths {
                if !path_within_workspace(workspace_root, target) {
                    let explicit_user_override = matched.is_some_and(|r| {
                        r.action == PermissionAction::Allow
                            && matches!(r.scope, RuleScope::User | RuleScope::CliOverride)
                    }) || multi_resource_allow.is_some_and(|(s, _)| {
                        matches!(s, RuleScope::User | RuleScope::CliOverride)
                    });
                    let explicit_deny = matched.is_some_and(|r| r.action == PermissionAction::Deny);
                    if explicit_deny {
                        break;
                    }
                    if !explicit_user_override && self.profile != PermissionProfile::AllowAll {
                        return PermissionDecision {
                            action: PermissionAction::Deny,
                            reason: format!(
                                "write target '{}' escapes workspace boundary",
                                target.display()
                            ),
                            domain,
                        };
                    }
                }
            }
        }

        if let Some((scope, pat)) = multi_resource_allow {
            let project_allow_blocked_by_guard = !matches!(scope, RuleScope::User | RuleScope::CliOverride)
                && self.profile != PermissionProfile::AllowAll
                && (sensitive_reason.is_some()
                    || protected_meta_reason.is_some()
                    || dangerous_shell_reason.is_some()
                    || require_escalated
                    || external_send);
            if !project_allow_blocked_by_guard {
                return PermissionDecision {
                    action: PermissionAction::Allow,
                    reason: format!("matched {:?} rule for '{}'", scope, pat),
                    domain,
                };
            }
        }

        if let Some(rule) = matched {
            let project_allow_blocked_by_guard = rule.action == PermissionAction::Allow
                && !matches!(rule.scope, RuleScope::User | RuleScope::CliOverride)
                && self.profile != PermissionProfile::AllowAll
                && (sensitive_reason.is_some()
                    || protected_meta_reason.is_some()
                    || dangerous_shell_reason.is_some()
                    || require_escalated
                    || external_send);
            if !project_allow_blocked_by_guard {
                return PermissionDecision {
                    action: rule.action,
                    reason: format!("matched {:?} rule for '{}'", rule.scope, rule.tool_pattern),
                    domain,
                };
            }
        }

        // Protected workspace metadata guard: modifying `.git/hooks`, `.git/config`,
        // `.git/info/attributes`, or `.nola` ALWAYS requires approval unless AllowAll
        // or an explicit User/CliOverride Allow rule matched above.
        if let Some(reason) = protected_meta_reason {
            if self.profile != PermissionProfile::AllowAll {
                return PermissionDecision {
                    action: PermissionAction::Ask,
                    reason: format!(
                        "modifying protected workspace metadata '{reason}' requires approval"
                    ),
                    domain,
                };
            }
        }

        // Sensitive-path guard: even read-only tools MUST ask before touching credentials/keys/secrets
        // unless running under AllowAll (or explicitly allowed by a User/CliOverride rule above).
        if let Some(reason) = sensitive_reason {
            if self.profile != PermissionProfile::AllowAll {
                let msg = if spec.read_only || is_git_read_only || domain == CapabilityDomain::FilesRead
                {
                    format!("sensitive file read requires confirmation: {reason}")
                } else {
                    format!("sensitive file access requires confirmation: {reason}")
                };
                return PermissionDecision {
                    action: PermissionAction::Ask,
                    reason: msg,
                    domain,
                };
            }
        }

        // Outbound external-send guard: NEVER auto-allow outbound send/POST under non-AllowAll.
        if external_send && self.profile != PermissionProfile::AllowAll {
            return PermissionDecision {
                action: PermissionAction::Ask,
                reason: format!("outbound external send via '{tool_name}' requires confirmation"),
                domain,
            };
        }

        // Dangerous shell command guard: forced rm, force-push, hard-reset, force-clean, etc.
        // require explicit approval unless AllowAll or User/CliOverride Allow rule matched above.
        if let Some(reason) = dangerous_shell_reason {
            if self.profile != PermissionProfile::AllowAll {
                return PermissionDecision {
                    action: PermissionAction::Ask,
                    reason: format!("dangerous shell command ({reason}) requires approval"),
                    domain,
                };
            }
        }

        // Explicit sandbox escalation request (`require_escalated: true` / `escalate: true`).
        if require_escalated && self.profile != PermissionProfile::AllowAll {
            return PermissionDecision {
                action: PermissionAction::Ask,
                reason: "command requested execution outside workspace sandbox".into(),
                domain,
            };
        }

        // Default profile behavior: read-only, public search, internal reversible coordination,
        // non-worktree subagent delegation (child subagents strictly inherit this EffectivePolicy),
        // and creating a brand-new non-sensitive file within the workspace.
        // Note: workspace-escape (Deny), explicit rules, sensitive paths (Ask), external sends (Ask),
        // and Plan Mode (Deny) have ALL already been enforced above.
        if spec.read_only
            || is_git_read_only
            || is_read_only_action
            || is_dry_run_preview
            || is_readonly_safe_shell
            || is_safe_subagent_delegation
            || is_reversible_coordination
            || matches!(
                tool_name,
                "code_exec"
                    | "update_agent_todos"
                    | "propose_agent_plan"
                    | "request_user_input"
                    | "render_ui_surface"
                    | "delete_ui_surface"
            )
        {
            return PermissionDecision {
                action: PermissionAction::Allow,
                reason: "read-only or reversible non-destructive tool allowed".into(),
                domain,
            };
        }

        // Design invariant (执行权限与证据边界 / 权限配置与恢复交互):
        // Under `cautious`, creating a brand-new non-sensitive file inside the workspace is allowed
        // without prompting, while overwriting/modifying an existing file or deleting requires approval.
        // Using `symlink_metadata().is_err()` ensures even a broken symlink is treated as existing.
        let is_pure_new_file_write = match tool_name {
            "write_file" | "append_file" => true,
            "apply_patch" => args
                .get("patch")
                .and_then(|v| v.as_str())
                .is_some_and(is_apply_patch_pure_creation),
            _ => false,
        };
        if is_pure_new_file_write
            && !write_paths.is_empty()
            && write_paths
                .iter()
                .all(|target| target.symlink_metadata().is_err())
        {
            return PermissionDecision {
                action: PermissionAction::Allow,
                reason: format!(
                    "creating new non-sensitive file within workspace via {tool_name} allowed under cautious profile"
                ),
                domain,
            };
        }

        match self.profile {
            PermissionProfile::AllowAll => PermissionDecision {
                action: PermissionAction::Allow,
                reason: "allow_all profile".into(),
                domain,
            },
            PermissionProfile::Cautious => {
                let reason = if matches!(tool_name, "write_file" | "append_file") {
                    format!("cautious profile requires approval to overwrite existing file via {tool_name}")
                } else {
                    format!("cautious profile requires approval for {tool_name}")
                };
                PermissionDecision {
                    action: PermissionAction::Ask,
                    reason,
                    domain,
                }
            }
            PermissionProfile::WorkspaceAuto => {
                // Destructive, desktop-control, external-cwd, or mutating MCP tools always ask.
                if tool_name == "delete_file" {
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: "workspace_auto profile requires approval for delete_file".into(),
                        domain,
                    };
                }
                if tool_name == "computer" {
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: "workspace_auto profile requires approval for desktop control via computer".into(),
                        domain,
                    };
                }
                if matches!(tool_name, "bash" | "pty_exec") && !cwd_within_workspace {
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: format!(
                            "workspace_auto profile requires approval for {tool_name} outside workspace"
                        ),
                        domain,
                    };
                }
                if domain == CapabilityDomain::Mcp
                    || tool_name.starts_with("mcp__")
                    || tool_name.starts_with("mcp_")
                {
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: format!(
                            "workspace_auto profile requires approval for mutating MCP tool {tool_name}"
                        ),
                        domain,
                    };
                }
                if domain == CapabilityDomain::Network {
                    return PermissionDecision {
                        action: PermissionAction::Ask,
                        reason: format!(
                            "workspace_auto profile requires approval for network tool {tool_name}"
                        ),
                        domain,
                    };
                }
                // In-workspace file edits & reversible workspace operations (already verified
                // inside workspace boundary, non-sensitive, and non-protected-meta-path above).
                if matches!(
                    tool_name,
                    "write_file"
                        | "edit_file"
                        | "apply_patch"
                        | "append_file"
                        | "move_file"
                        | "notebook"
                        | "workspace_checkpoint"
                ) {
                    return PermissionDecision {
                        action: PermissionAction::Allow,
                        reason: format!(
                            "workspace_auto profile allows in-workspace edit via {tool_name}"
                        ),
                        domain,
                    };
                }
                // In-workspace sandboxed shell/PTY commands (already verified in-workspace cwd,
                // non-sensitive, non-dangerous, and not require_escalated above).
                if matches!(tool_name, "bash" | "pty_exec") {
                    return PermissionDecision {
                        action: PermissionAction::Allow,
                        reason: format!(
                            "workspace_auto profile allows sandboxed shell execution via {tool_name}"
                        ),
                        domain,
                    };
                }
                // Native git tool: allow non-force/non-destructive in-workspace actions;
                // ask on force / reset --hard / clean -fd / push.
                if tool_name == "git" {
                    let action = args
                        .get("action")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
                    let hard = args.get("hard").and_then(|v| v.as_bool()).unwrap_or(false);
                    if force
                        || hard
                        || matches!(action.as_str(), "push" | "reset" | "clean")
                    {
                        return PermissionDecision {
                            action: PermissionAction::Ask,
                            reason: format!(
                                "workspace_auto profile requires approval for destructive git action '{action}'"
                            ),
                            domain,
                        };
                    }
                    return PermissionDecision {
                        action: PermissionAction::Allow,
                        reason: format!(
                            "workspace_auto profile allows in-workspace git action '{action}'"
                        ),
                        domain,
                    };
                }
                PermissionDecision {
                    action: PermissionAction::Ask,
                    reason: format!("workspace_auto profile requires approval for {tool_name}"),
                    domain,
                }
            }
        }
    }
}

/// Returns true for read-only actions on multi-action tools (list/read/search/inspect/diagnostics)
/// that do not mutate files, system state, or external services.
fn is_read_only_multi_action_tool(tool_name: &str, args: &Value) -> bool {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match tool_name {
        "lsp" => true,
        "notebook" => action == "read",
        "pty_exec" => matches!(action.as_str(), "list" | "read" | "screenshot"),
        "workspace_checkpoint" => matches!(action.as_str(), "list" | "diff"),
        "task_control" => matches!(action.as_str(), "" | "list" | "read" | "status" | "get" | "wait"),
        "bash_control" => matches!(action.as_str(), "" | "status" | "wait"),
        "goal_manage" | "sop_manage" | "automation_manage" | "messaging_manage" => matches!(
            action.as_str(),
            "list" | "ls" | "get" | "read" | "show" | "status" | "inspect" | "history" | "logs"
        ),
        "data_source_manage" => matches!(
            action.as_str(),
            "list" | "get" | "search" | "usage" | "touch" | "status" | "test"
        ),
        "room_manage" => matches!(
            action.as_str(),
            "list_experts" | "list_templates" | "list_rooms" | "get" | "get_room" | "get_expert" | "status" | "history"
        ),
        "github_skill" => matches!(action.as_str(), "find" | "search" | "list" | "info"),
        "skill_manage" => matches!(action.as_str(), "list" | "get" | "read" | "search" | "status" | "inspect"),
        "memory_manage" | "memory" => matches!(action.as_str(), "list" | "get" | "read" | "search" | "recall" | "query" | "stats"),
        "local_model_manage" => matches!(
            action.as_str(),
            "list"
                | "status"
                | "get"
                | "inspect"
                | "info"
                | "search"
                | "hardware"
                | "engine_status"
                | "recommend"
                | "download_status"
                | "running"
                | "probe"
        ),
        "plugin_manage" => matches!(
            action.as_str(),
            "list" | "status" | "get" | "inspect" | "info" | "search" | "catalog" | "pages"
        ),
        "browser" => matches!(
            action.as_str(),
            "status"
                | "snapshot"
                | "accessibility_snapshot"
                | "console_logs"
                | "network_events"
                | "network_body"
                | "inspect_element"
                | "wait_for"
                | "screenshot"
                | "tabs"
                | "list_tabs"
                | "get_text"
                | "get_html"
                | "get_url"
                | "get_title"
                | "read"
        ),
        "computer" => {
            let normalized = action.strip_prefix("computer_").unwrap_or(action.as_str());
            matches!(
                normalized,
                "status"
                    | "observe"
                    | "screenshot"
                    | "screenshot_window"
                    | "screenshot_element"
                    | "zoom"
                    | "list_displays"
                    | "list_windows"
                    | "list_apps"
                    | "accessibility_snapshot"
                    | "read_text"
                    | "find_text"
                    | "element_at"
                    | "get_position"
                    | "assert_text"
                    | "assert_element"
                    | "assert_app"
                    | "assert_window"
                    | "wait"
                    | "wait_for_element"
                    | "wait_for_text"
                    | "wait_for_window"
                    | "wait_for_app"
            )
        }
        _ => false,
    }
}

/// Returns true for reversible internal Nola coordination, local memory/index, or safety snapshot
/// operations that neither overwrite/delete user files nor contact external services.
fn is_reversible_internal_action(tool_name: &str, args: &Value) -> bool {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match tool_name {
        "memory_save" | "codebase_index" | "code_memory_snapshot" | "skill_skip"
        | "goal_complete" | "sop_run_update" => true,
        "workspace_checkpoint" => action == "create",
        "bash_control" => {
            action == "stop"
                && args
                    .get("job_id")
                    .and_then(|v| v.as_str())
                    .is_some_and(|id| !id.trim().is_empty())
        }
        "pty_exec" => {
            action == "close"
                && args
                    .get("session_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|id| !id.trim().is_empty())
        }
        "task_control" => {
            matches!(action.as_str(), "stop" | "send_message")
                && args
                    .get("task_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|id| !id.trim().is_empty())
        }
        "goal_manage" => matches!(
            action.as_str(),
            "create" | "add" | "new" | "update" | "edit" | "resume"
        ),
        "sop_manage" => matches!(action.as_str(), "create" | "add" | "new"),
        _ => false,
    }
}

fn read_settings_file(path: &Path) -> Result<Option<SettingsFile>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "failed to read settings file '{}': {e}",
                path.display()
            ));
        }
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| format!("malformed settings JSON in '{}': {e}", path.display()))
}

fn action_strictness(a: PermissionAction) -> u8 {
    match a {
        PermissionAction::Allow => 1,
        PermissionAction::Ask => 2,
        PermissionAction::Deny => 3,
    }
}

fn tool_matches(pattern: &str, tool_name: &str, domain: CapabilityDomain) -> bool {
    let p = pattern.trim();
    if p == "*" || p == tool_name {
        return true;
    }
    // Treat `bash` and `pty_exec` identically when matching process patterns!
    if (p == "bash" || p == "pty_exec" || p == "process") && domain == CapabilityDomain::Process {
        return true;
    }
    let domain_compact = format!("{domain:?}").to_ascii_lowercase();
    let domain_snake = match domain {
        CapabilityDomain::FilesRead => "files_read",
        CapabilityDomain::FilesWrite => "files_write",
        CapabilityDomain::Process => "process",
        CapabilityDomain::Network => "network",
        CapabilityDomain::Browser => "browser",
        CapabilityDomain::Memory => "memory",
        CapabilityDomain::Mcp => "mcp",
        CapabilityDomain::InteractiveUi => "interactive_ui",
        CapabilityDomain::System => "system",
    };
    let p_lower = p.to_ascii_lowercase();
    if p_lower == domain_compact || p_lower == domain_snake {
        return true;
    }
    // Enforce strict MCP server-name boundaries so `mcp__a*` never over-matches `mcp__admin__delete`
    // (must explicitly write `mcp__<server>__*` or `mcp__*`), and similarly for `mcp_<server>_*`.
    if let Some(rest_p) = p.strip_prefix("mcp__") {
        if rest_p != "*" && !rest_p.contains("__") {
            return false;
        }
        if let Some((pat_srv, pat_tool)) = rest_p.split_once("__") {
            let Some(rest_t) = tool_name.strip_prefix("mcp__") else {
                return false;
            };
            let Some((tool_srv, tool_fn)) = rest_t.split_once("__") else {
                return false;
            };
            return glob_matches(pat_srv, tool_srv) && glob_matches(pat_tool, tool_fn);
        }
    } else if let Some(rest_p) = p.strip_prefix("mcp_") {
        if rest_p != "*" && !rest_p.contains('_') {
            return false;
        }
        if let Some((pat_srv, pat_tool)) = rest_p.split_once('_') {
            let Some(rest_t) = tool_name.strip_prefix("mcp_") else {
                return false;
            };
            let Some((tool_srv, tool_fn)) = rest_t.split_once('_') else {
                return false;
            };
            return glob_matches(pat_srv, tool_srv) && glob_matches(pat_tool, tool_fn);
        }
    }
    glob_matches(p, tool_name)
}

const MAX_GLOB_PATTERN_BYTES: usize = 512;
const MAX_GLOB_WILDCARDS: usize = 8;

fn glob_matches(pattern: &str, candidate: &str) -> bool {
    if let Some(exact) = pattern.strip_prefix("exact:") {
        return candidate == exact;
    }
    if pattern.len() > MAX_GLOB_PATTERN_BYTES
        || pattern.bytes().filter(|&b| b == b'*').count() > MAX_GLOB_WILDCARDS
    {
        return pattern == candidate;
    }
    Glob::new(pattern)
        .map(|g| g.compile_matcher().is_match(candidate))
        .unwrap_or_else(|_| pattern == candidate)
}

/// Safely match a user-configured non-chaining bash prefix rule (e.g. `"cargo test"`).
/// Rejects shell chaining (`;`, `&&`, `||`, `|`, `&`, `\n`), redirections (`<`, `>`), subshells,
/// command substitutions, dangerous commands, and sensitive paths so `"cargo test"` can never
/// match `"cargo test && rm -rf /"` or `"cargo test-evil"`.
fn bash_prefix_matches(raw_prefix: &str, candidate: &str) -> bool {
    let prefix = raw_prefix.trim();
    let cmd = candidate.trim();
    if prefix.is_empty() || cmd.is_empty() || cmd.contains('\0') {
        return false;
    }
    if dangerous_shell_command_reason(cmd).is_some()
        || bash_command_sensitive_reason(cmd).is_some()
    {
        return false;
    }
    // Reject unquoted chaining/redirection/subshell/substitution/newline metacharacters.
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            Some('"') => {
                if ch == '\\' {
                    if chars.next().is_none() {
                        return false;
                    }
                } else if ch == '"' {
                    quote = None;
                } else if ch == '`' || (ch == '$' && chars.peek() == Some(&'(')) {
                    return false;
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => {
                    if chars.next().is_none() {
                        return false;
                    }
                }
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`' | '\n' | '\r' => return false,
                '$' if chars.peek() == Some(&'(') => return false,
                _ => {}
            },
        }
    }
    if quote.is_some() {
        return false;
    }
    cmd == prefix
        || cmd
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_apply_patch_pure_creation(patch: &str) -> bool {
    let mut saw_create = false;
    let mut saw_non_create = false;
    let mut prev_was_dev_null = false;
    for line in patch.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("*** Add File: ") {
            saw_create = true;
            prev_was_dev_null = false;
            continue;
        }
        if trimmed.starts_with("*** Update File: ")
            || trimmed.starts_with("*** Delete File: ")
            || trimmed.starts_with("*** Move to: ")
        {
            saw_non_create = true;
            prev_was_dev_null = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            let raw_tab = rest.split('\t').next().unwrap_or(rest).trim();
            let unquoted = unquote_diff_path(raw_tab);
            if unquoted == "/dev/null" {
                prev_was_dev_null = true;
            } else {
                saw_non_create = true;
                prev_was_dev_null = false;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let raw_tab = rest.split('\t').next().unwrap_or(rest).trim();
            let unquoted = unquote_diff_path(raw_tab);
            if prev_was_dev_null && !unquoted.is_empty() && unquoted != "/dev/null" {
                saw_create = true;
            } else {
                saw_non_create = true;
            }
            prev_was_dev_null = false;
        }
    }
    saw_create && !saw_non_create
}

fn resolve_canonical_path(workspace_root: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace_root.join(p)
    };
    canonicalize_nearest_ancestor(&joined)
}

fn unquote_diff_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('t') => out.push('\t'),
                    Some('n') => out.push('\n'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        trimmed.to_string()
    }
}

fn tokenize_shell_command(cmd: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace()
                    || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`') =>
                {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                }
                other => current.push(other),
            },
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut expanded = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let cleaned = tok.trim_matches(|c| matches!(c, '\'' | '"'));
        if !cleaned.is_empty() {
            expanded.push(cleaned.to_string());
            if let Some((_, rhs)) = cleaned.split_once('=') {
                let rhs_clean = rhs.trim_matches(|c| matches!(c, '\'' | '"'));
                if !rhs_clean.is_empty() {
                    expanded.push(rhs_clean.to_string());
                }
            }
        }
    }
    expanded
}

fn extract_patch_raw_paths(patch: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in patch.lines() {
        let trimmed = line.trim();
        // Codex / Nola structured patch format (`*** Update File: path`, etc.),
        // matching lenient whitespace-padded markers so boundary checks can never be bypassed.
        if let Some(rest) = trimmed
            .strip_prefix("*** Update File: ")
            .or_else(|| trimmed.strip_prefix("*** Add File: "))
            .or_else(|| trimmed.strip_prefix("*** Delete File: "))
            .or_else(|| trimmed.strip_prefix("*** Move to: "))
        {
            let cleaned = unquote_diff_path(rest.trim());
            if !cleaned.is_empty() && cleaned != "/dev/null" && seen.insert(cleaned.clone()) {
                out.push(cleaned);
            }
            continue;
        }
        // Standard unified diff headers (`+++ b/path`, `--- a/path`)
        let rest = if let Some(r) = line.strip_prefix("+++ ") {
            r
        } else if let Some(r) = line.strip_prefix("--- ") {
            r
        } else {
            continue;
        };
        let raw_tab = rest.split('\t').next().unwrap_or(rest).trim();
        let unquoted = unquote_diff_path(raw_tab);
        if unquoted.is_empty() || unquoted == "/dev/null" {
            continue;
        }
        let cleaned = unquoted
            .strip_prefix("a/")
            .or_else(|| unquoted.strip_prefix("b/"))
            .unwrap_or(&unquoted);
        if !cleaned.is_empty() && seen.insert(cleaned.to_string()) {
            out.push(cleaned.to_string());
        }
    }
    out
}

fn extract_patch_target_paths(patch: &str, workspace_root: &Path) -> Vec<PathBuf> {
    extract_patch_raw_paths(patch)
        .into_iter()
        .map(|cleaned| resolve_canonical_path(workspace_root, &cleaned))
        .collect()
}

fn extract_write_target_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(|v| v.as_str()) {
            out.extend(extract_patch_target_paths(patch, workspace_root));
        }
        return out;
    }
    for key in ["path", "source", "destination", "target", "worktree_path"] {
        if let Some(p) = args.get(key).and_then(|v| v.as_str()) {
            if !p.trim().is_empty() {
                out.push(resolve_canonical_path(workspace_root, p));
            }
        }
    }
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(p) = item.as_str() {
                if !p.trim().is_empty() {
                    out.push(resolve_canonical_path(workspace_root, p));
                }
            }
        }
    }
    out
}

fn extract_file_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(|v| v.as_str()) {
            for cleaned in extract_patch_raw_paths(patch) {
                out.push(cleaned.clone());
                out.push(
                    resolve_canonical_path(workspace_root, &cleaned)
                        .display()
                        .to_string(),
                );
            }
        }
    }
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
            for tok in tokenize_shell_command(cmd) {
                if !tok.starts_with('-') && !tok.contains("://") {
                    let candidate = {
                        let p = Path::new(&tok);
                        if p.is_absolute() {
                            p.to_path_buf()
                        } else {
                            workspace_root.join(p)
                        }
                    };
                    if candidate.symlink_metadata().is_ok() {
                        out.push(
                            resolve_canonical_path(workspace_root, &tok)
                                .display()
                                .to_string(),
                        );
                    }
                }
            }
        }
    }
    if tool_name == "glob" {
        if let Some(pat) = args.get("pattern").and_then(|v| v.as_str()) {
            let trimmed = pat.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    if tool_name == "grep" {
        if let Some(inc) = args.get("include").and_then(|v| v.as_str()) {
            let trimmed = inc.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    for key in ["path", "source", "destination", "target", "cwd", "worktree_path"] {
        if let Some(p) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
                out.push(
                    resolve_canonical_path(workspace_root, trimmed)
                        .display()
                        .to_string(),
                );
            }
        }
    }
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(p) = item.as_str() {
                let trimmed = p.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                    out.push(
                        resolve_canonical_path(workspace_root, trimmed)
                            .display()
                            .to_string(),
                    );
                }
            }
        }
    }
    out
}

fn extract_resources(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let has_command = args
        .get("command")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();
    if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
        out.push(cmd.trim().to_string());
    }
    for key in ["url", "endpoint"] {
        if let Some(u) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(|v| v.as_str()) {
            for p in extract_patch_target_paths(patch, workspace_root) {
                out.push(p.display().to_string());
            }
        }
    }
    for key in ["path", "source", "destination", "target", "cwd", "worktree_path"] {
        if let Some(p) = args.get(key).and_then(|v| v.as_str()) {
            if !p.trim().is_empty() {
                let resolved = resolve_canonical_path(workspace_root, p);
                // For `bash`/`pty_exec`, an in-workspace `cwd` should not turn a single-command
                // invocation into a 2-resource list that breaks `primary_resource_pattern` and
                // `resources.iter().all(...)` matching for session grants and prefix rules.
                if key == "cwd"
                    && matches!(tool_name, "bash" | "pty_exec")
                    && has_command
                    && path_within_workspace(workspace_root, &resolved)
                {
                    continue;
                }
                out.push(resolved.display().to_string());
            }
        }
    }
    if let Some(arr) = args.get("paths").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(p) = item.as_str() {
                if !p.trim().is_empty() {
                    out.push(resolve_canonical_path(workspace_root, p).display().to_string());
                }
            }
        }
    }
    if out.is_empty() {
        out.push(tool_name.to_string());
    }
    out
}

/// Canonical narrow target key for session-scoped approval grants across Web, CLI, and TUI.
/// Always scopes a session grant to the concrete path/command/URL/endpoint (or argument hash),
/// never widening to tool-wide authorization.
pub fn approval_target_key(args: &Value) -> String {
    for key in [
        "path",
        "file_path",
        "target_path",
        "command",
        "url",
        "endpoint",
    ] {
        if let Some(s) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return format!("{key}:{trimmed}");
            }
        }
    }
    let serialized = serde_json::to_string(args).unwrap_or_default();
    format!("args:{}", nola_types::sha256_hex(serialized.as_bytes()))
}

/// Workspace-canonical narrow target key for session-scoped approval grants.
/// Normalizes paths against `workspace_root`, binds `bash`/`pty_exec` to `(cwd, command)`,
/// binds `move_file` to `(source, destination)`, and binds `git` to `(action, worktree_path, target)`.
pub fn approval_target_key_for_workspace(
    tool_name: &str,
    args: &Value,
    workspace_root: &Path,
) -> String {
    let norm = |raw: &str| resolve_canonical_path(workspace_root, raw.trim()).display().to_string();

    if matches!(tool_name, "bash" | "pty_exec") {
        let cwd = args
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(&norm)
            .unwrap_or_else(|| {
                canonicalize_nearest_ancestor(workspace_root)
                    .display()
                    .to_string()
            });
        if let Some(cmd) = args
            .get("command")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return format!("cwd:{cwd}|command:{cmd}");
        }
    }

    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(|v| v.as_str()) {
            let mut paths: Vec<String> = extract_patch_target_paths(patch, workspace_root)
                .into_iter()
                .map(|p| p.display().to_string())
                .collect();
            paths.sort();
            paths.dedup();
            if !paths.is_empty() {
                return format!("patch:{}", paths.join("|"));
            }
        }
    }

    if tool_name == "move_file" {
        let mut parts = Vec::new();
        if let Some(src) = args
            .get("source")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("source:{}", norm(src)));
        }
        if let Some(dst) = args
            .get("destination")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("destination:{}", norm(dst)));
        }
        if !parts.is_empty() {
            return parts.join("|");
        }
    }

    if tool_name == "git" {
        let mut parts = Vec::new();
        if let Some(action) = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("action:{action}"));
        }
        if let Some(wp) = args
            .get("worktree_path")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("worktree_path:{}", norm(wp)));
        }
        if let Some(target) = args
            .get("target")
            .or_else(|| args.get("path"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("target:{}", norm(target)));
        }
        if !parts.is_empty() {
            return parts.join("|");
        }
    }

    for key in ["path", "file_path", "target_path"] {
        if let Some(s) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return format!("path:{}", norm(trimmed));
            }
        }
    }

    for key in ["command", "url", "endpoint"] {
        if let Some(s) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return format!("{key}:{trimmed}");
            }
        }
    }

    let serialized = serde_json::to_string(args).unwrap_or_default();
    format!("args:{}", nola_types::sha256_hex(serialized.as_bytes()))
}

/// Authoritative approval presentation & risk metadata computed once in Rust Core
/// so all 5 clients (Web/Windows, macOS, iOS, Android, CLI/TUI) render consistent
/// risk badges, target previews, and session-grant availability without duplicating heuristics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalMetadata {
    /// `"normal"` | `"high"`
    pub risk_level: String,
    /// Whether "Allow in this conversation" is permitted (always `false` for sensitive secrets/credentials).
    pub allow_session_grant: bool,
    /// Concise scannable target preview (command, path, URL, or endpoint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_preview: Option<String>,
    /// Safe non-chaining command prefix suggested for an "Always allow `<prefix>`" rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_prefix: Option<String>,
}

/// Classify an approval request's risk level, session-grant eligibility, and primary target preview.
pub fn classify_approval_metadata(
    tool_name: &str,
    args: &Value,
    reason: &str,
) -> ApprovalMetadata {
    let tool_lc = tool_name.trim().to_ascii_lowercase();
    let reason_lc = reason.to_ascii_lowercase();

    let patch_paths = if tool_lc == "apply_patch" {
        args.get("patch")
            .and_then(|v| v.as_str())
            .map(extract_patch_raw_paths)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let target_preview = [
        "command",
        "path",
        "file_path",
        "target_path",
        "destination",
        "source",
        "url",
        "endpoint",
    ]
    .iter()
    .find_map(|key| {
        args.get(*key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(240).collect::<String>())
    })
    .or_else(|| {
        if patch_paths.is_empty() {
            None
        } else {
            Some(patch_paths.join(", ").chars().take(240).collect::<String>())
        }
    });

    let target_is_sensitive = patch_paths
        .iter()
        .any(|p| is_sensitive_path(p).is_some())
        || target_preview
            .as_deref()
            .is_some_and(|p| patch_paths.is_empty() && is_sensitive_path(p).is_some())
        || (matches!(tool_lc.as_str(), "bash" | "pty_exec")
            && args
                .get("command")
                .and_then(|v| v.as_str())
                .and_then(bash_command_sensitive_reason)
                .is_some());

    let reason_is_sensitive = reason_lc.contains("sensitive")
        || reason_lc.contains("credential")
        || reason_lc.contains("secret")
        || reason_lc.contains(".env")
        || reason_lc.contains("keychain")
        || reason_lc.contains("vault");

    let is_dangerous_shell = matches!(tool_lc.as_str(), "bash" | "pty_exec")
        && args
            .get("command")
            .and_then(|v| v.as_str())
            .and_then(dangerous_shell_command_reason)
            .is_some();

    let path_mentions_protected_meta = |p: &str| {
        let norm = p.replace('\\', "/").to_ascii_lowercase();
        norm.contains(".git/hooks")
            || norm.ends_with(".git/config")
            || norm.contains(".git/config/")
            || norm.contains(".git/info/attributes")
    };
    let is_protected_meta = reason_lc.contains("protected workspace metadata")
        || reason_lc.contains(".git/hooks")
        || reason_lc.contains(".git/config")
        || reason_lc.contains(".git/info/attributes")
        || patch_paths.iter().any(|p| path_mentions_protected_meta(p))
        || target_preview
            .as_deref()
            .is_some_and(|p| patch_paths.is_empty() && path_mentions_protected_meta(p));

    let is_sensitive = target_is_sensitive || reason_is_sensitive;
    let is_destructive_or_outbound = is_dangerous_shell
        || is_protected_meta
        || matches!(
            tool_lc.as_str(),
            "delete_file" | "messaging_manage"
        )
        || reason_lc.contains("outbound external send")
        || (tool_lc == "computer"
            && matches!(
                args.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                "get_clipboard" | "copy_selection" | "open_item" | "quit_app" | "close_window"
            ));

    let risk_level = if is_sensitive || is_destructive_or_outbound {
        "high".to_string()
    } else {
        "normal".to_string()
    };

    let allow_session_grant = !is_sensitive && !is_dangerous_shell && !is_protected_meta;
    let suggested_prefix = if allow_session_grant && matches!(tool_lc.as_str(), "bash" | "pty_exec")
    {
        args.get("command")
            .and_then(|v| v.as_str())
            .and_then(suggest_command_prefix)
    } else {
        None
    };

    ApprovalMetadata {
        risk_level,
        allow_session_grant,
        target_preview: target_preview.map(|text| nola_llm::PrivacyRedactor::redact_text(&text)),
        suggested_prefix,
    }
}

#[cfg(test)]
mod computer_policy_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn computer_read_only_excludes_list_menus() {
        assert!(!is_read_only_multi_action_tool("computer", &json!({"action": "list_menus"})));
        assert!(is_read_only_multi_action_tool("computer", &json!({"action": "screenshot"})));
        assert!(is_read_only_multi_action_tool("computer", &json!({"action": "list_windows"})));
        assert!(!is_read_only_multi_action_tool("computer", &json!({"action": "click"})));
    }

    #[test]
    fn computer_high_risk_includes_copy_selection_and_open_item() {
        for high_action in [
            "get_clipboard",
            "copy_selection",
            "open_item",
            "quit_app",
            "close_window",
        ] {
            let meta = classify_approval_metadata(
                "computer",
                &json!({"action": high_action}),
                "computer control requires approval",
            );
            assert_eq!(
                meta.risk_level, "high",
                "expected computer action '{high_action}' to be high risk"
            );
        }
        let normal = classify_approval_metadata(
            "computer",
            &json!({"action": "click", "x": 100, "y": 200}),
            "computer control requires approval",
        );
        assert_eq!(normal.risk_level, "normal");
    }

    #[test]
    fn compound_readonly_shell_and_codex_apply_patch_paths_work() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        assert!(is_readonly_safe_shell_command(
            r#"git remote -v && printf '\n--- branch ---\n' && git branch -vv"#,
            ws_path
        ));
        assert!(is_readonly_safe_shell_command(
            "pwd; git rev-parse --show-toplevel; git status -sb",
            ws_path
        ));
        assert!(is_readonly_safe_shell_command(
            "git merge-tree --write-tree HEAD public/main 2>/dev/null",
            ws_path
        ));
        assert!(is_readonly_safe_shell_command(
            "git status -sb | sed -n '1,12p'",
            ws_path
        ));
        assert!(is_readonly_safe_shell_command(
            "git rev-list --left-right --count public/main...HEAD && git merge-base --is-ancestor public/main HEAD",
            ws_path
        ));
        // Mutating / unsafe commands MUST still be rejected
        assert!(!is_readonly_safe_shell_command(
            "git status && git push public main",
            ws_path
        ));
        assert!(!is_readonly_safe_shell_command(
            "pwd; rm -rf /tmp/x",
            ws_path
        ));
        assert!(!is_readonly_safe_shell_command(
            "sort -uo /tmp/out file.txt",
            ws_path
        ));
        assert!(!is_readonly_safe_shell_command(
            "sed -i '' 's/a/b/g' foo.rs",
            ws_path
        ));
        assert!(!is_readonly_safe_shell_command(
            "git status &",
            ws_path
        ));

        // Codex-style apply_patch target path extraction must resolve inside workspace
        // and block outside workspace without failing with `unable to determine target path(s)`.
        let patch_in = "*** Begin Patch\n*** Update File: crates/nola-tools/src/git.rs\n@@\n-old\n+new\n*** End Patch";
        let in_paths = extract_patch_target_paths(patch_in, ws_path);
        assert_eq!(in_paths.len(), 1);
        assert!(path_within_workspace(ws_path, &in_paths[0]));

        let patch_out = "*** Begin Patch\n*** Update File: /etc/hosts\n@@\n-old\n+new\n*** End Patch";
        let out_paths = extract_patch_target_paths(patch_out, ws_path);
        assert_eq!(out_paths.len(), 1);
        assert!(!path_within_workspace(ws_path, &out_paths[0]));
    }
}

/// Ported from OpenAI Codex CLI test suites (`is_dangerous_command.rs`, `parse_command.rs`,
/// `execpolicy/tests/basic.rs`, and `apply_patch/src/parser.rs`) to guard against both
/// false-positive prompts on safe read-only commands and false-negative auto-allows on
/// dangerous wrappers/mutations.
#[cfg(test)]
mod codex_compat_tests {
    use super::*;
    use nola_types::ToolTier;
    use serde_json::json;

    fn make_spec(name: &str, domain: CapabilityDomain, read_only: bool) -> ToolSpec {
        ToolSpec {
            schema: nola_types::ToolSchema {
                name: name.into(),
                description: name.into(),
                parameters: json!({"type": "object"}),
            },
            tier: ToolTier::Core,
            domain,
            read_only,
        }
    }

    #[test]
    fn codex_dangerous_command_forced_rm_and_wrappers() {
        for cmd in [
            "rm -rf /",
            "rm -f /",
            "/bin/rm -fr /tmp/example",
            "rm -r -f /tmp/example",
            "rm --force /tmp/example",
            "rm /tmp/example -f",
            "sudo rm -rf /tmp/example",
            "env TARGET=/tmp/example rm -rf /tmp/example",
            "printf x | rm -rf /tmp/example",
            "if test -d /tmp/example; then rm --force /tmp/example; fi",
            "rm -rf \"$TARGET\" >/dev/null",
            "for target in /tmp/a /tmp/b; do rm -r -f \"$target\"; done",
            "echo \"$(rm -rf /tmp/example)\"",
            "bash -c 'rm -rf /tmp/example'",
            "bash -lc \"trap 'rm -rf /tmp/example' EXIT\"",
            "bash -lc \"for a in '-C5a25KeRr' '--'; do HOME=$(mktemp -d) node cli.cjs ls \\\"$a\\\"; rm -rf \\\"$HOME\\\"; done\"",
        ] {
            assert_eq!(
                dangerous_shell_command_reason(cmd),
                Some("forced_rm"),
                "expected forced_rm for: {cmd}"
            );
            let meta = classify_approval_metadata("bash", &json!({"command": cmd}), "cautious");
            assert_eq!(meta.risk_level, "high", "expected high risk for: {cmd}");
            assert!(
                !meta.allow_session_grant,
                "expected allow_session_grant=false for: {cmd}"
            );
        }

        // Deeply nested wrappers fail closed (> MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH)
        let depth_ok = format!(
            "{} rm -rf /tmp/example",
            std::iter::repeat_n("env", MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH)
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert_eq!(dangerous_shell_command_reason(&depth_ok), Some("forced_rm"));

        let depth_exceeded = format!(
            "{} rm -rf /tmp/example",
            std::iter::repeat_n("env", MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH + 1)
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert_eq!(
            dangerous_shell_command_reason(&depth_exceeded),
            Some("wrapper_depth_exceeded")
        );

        // Non-forced or non-literal rm must NOT be falsely flagged as forced_rm
        for benign in [
            "rm -r /tmp/example",
            "rm -- -f",
            "bash -lc \"echo 'rm -rf /tmp/example'\"",
            "bash -lc 'cmd=rm; $cmd -rf /tmp/example'",
            "bash -lc 'if then rm -rf /tmp/example'",
            "env TARGET=/tmp/example rm -r /tmp/example",
            "bash -lc \"trap 'echo rm -rf /tmp/example' EXIT\"",
        ] {
            assert_eq!(
                dangerous_shell_command_reason(benign),
                None,
                "expected non-forced/non-literal rm to not match forced_rm: {benign}"
            );
        }
    }

    #[test]
    fn codex_parse_command_readonly_allowed_and_mutating_rejected() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        std::fs::create_dir_all(ws_path.join("src")).unwrap();
        std::fs::create_dir_all(ws_path.join("-weird")).unwrap();

        // Safe read-only / search / list commands from Codex parse_command.rs
        for safe_cmd in [
            "bash -lc 'cat README.md'",
            "zsh -lc 'cat README.md'",
            "/bin/bash -lc 'sed -n 1,10p Cargo.toml'",
            "/bin/zsh -lc 'sed -n 1,10p Cargo.toml'",
            "bash -c 'rg --files | head -n 1'",
            "bash -lc 'cd src && cat foo.txt'",
            "cd -- -weird && cat foo.txt",
            "nl -ba src/lib.rs | sed -n '1,120p'",
            "sed -n '260,640p' src/lib.rs | nl -ba",
            "sed -n -e 10p Cargo.toml",
            "sed -n 10p -- -strange-file.txt",
            "rg --files src | sed -n",
            "rg --files || true",
            "true && rg --files",
            "rg --files && true",
            "git grep TODO src",
            "git grep -l TODO src",
            "git -C src status",
            "git ls-files --exclude target src",
            "awk '{print $1}' Cargo.toml",
            "rg foo src | awk -F: '{print $1, $2}'",
            "bat --theme TwoDark README.md",
            "batcat README.md",
            "eza --color=always src",
            "exa -I target .",
            "tree -L 2 src",
            "du -d 2 .",
            "ag -l TODO src",
            "ack TODO src",
            "pt TODO src",
            "rga -l TODO src",
            "head -n50 Cargo.toml",
            "tail -n+10 README.md",
            "cat -- ./-strange-file-name",
            "rg --files | column -t",
        ] {
            assert!(
                is_readonly_safe_shell_command(safe_cmd, ws_path),
                "expected safe read-only command to be allowed: {safe_cmd}"
            );
        }

        // Mutating, escaping, or dangerous commands MUST NEVER be auto-allowed
        for unsafe_cmd in [
            "sudo ls",
            "sudo rm -rf /tmp/example",
            "env FOO=1 rm -rf /tmp/example",
            "bash -c 'rm -rf /tmp/example'",
            "bash -lc 'cd /etc && ls'",
            "bash -lc 'cat .env'",
            "bash -lc 'echo foo > bar'",
            "trap 'rm -rf /tmp/example' EXIT",
            "printf x | rm -rf /tmp/example",
            "rg -l Foo src | xargs perl -pi -e 's/Foo/Bar/g'",
            "cat README.md && sed -n -i.bak 1p secret.txt",
            "cat README.md && sed -ni.bak 1p secret.txt",
            "cat README.md && sed -Eni.bak 1p secret.txt",
            "sed -n -f script.sed Cargo.toml",
            "awk 'BEGIN { system(\"id\") }'",
            "awk '{print > \"/tmp/out\"}' Cargo.toml",
            "awk '{print | \"sh\"}' Cargo.toml",
            "awk -f script.awk Cargo.toml",
            "awk -i inplace '{print}' Cargo.toml",
            "sort -o out.txt Cargo.toml",
            "sort -uo out.txt Cargo.toml",
            "find . -exec rm {} \\;",
            "find . -delete",
            "git branch -D main",
            "git config user.name evil",
            "git config --unset user.name",
            "git grep -O vim TODO src",
            "git grep --open-files-in-pager=sh TODO src",
            "bat --pager=sh README.md",
            "./ls -la",
            "/tmp/evil/ls -la",
        ] {
            assert!(
                !is_readonly_safe_shell_command(unsafe_cmd, ws_path),
                "expected unsafe/mutating command to be rejected: {unsafe_cmd}"
            );
        }
    }

    #[test]
    fn codex_execpolicy_strictest_decision_and_scope_precedence() {
        let ws = tempfile::tempdir().unwrap();
        let bash_spec = make_spec("bash", CapabilityDomain::Process, false);

        // Within same scope, strictest decision wins: Deny > Ask > Allow
        let mut policy = EffectivePolicy::default();
        policy.add_rule(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Allow,
            tool_pattern: "bash".into(),
            resource_pattern: Some("git *".into()),
        });
        policy.add_rule(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Ask,
            tool_pattern: "bash".into(),
            resource_pattern: Some("git *".into()),
        });
        policy.add_rule(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Deny,
            tool_pattern: "bash".into(),
            resource_pattern: Some("git commit*".into()),
        });

        assert_eq!(
            policy
                .evaluate(&bash_spec, &json!({"command": "git status"}), ws.path())
                .action,
            PermissionAction::Ask
        );
        assert_eq!(
            policy
                .evaluate(
                    &bash_spec,
                    &json!({"command": "git commit -m hi"}),
                    ws.path()
                )
                .action,
            PermissionAction::Deny
        );

        // Higher scope (User) overrides Project Allow
        let mut scoped = EffectivePolicy::default();
        scoped.add_rule(PermissionRule {
            scope: RuleScope::Project,
            action: PermissionAction::Allow,
            tool_pattern: "bash".into(),
            resource_pattern: Some("rm*".into()),
        });
        scoped.add_rule(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Deny,
            tool_pattern: "bash".into(),
            resource_pattern: Some("rm -rf*".into()),
        });
        assert_eq!(
            scoped
                .evaluate(&bash_spec, &json!({"command": "rm -rf /tmp/x"}), ws.path())
                .action,
            PermissionAction::Deny
        );
    }

    #[test]
    fn codex_apply_patch_policy_enforces_padded_markers_and_move_targets() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let patch_spec = make_spec("apply_patch", CapabilityDomain::FilesWrite, false);
        let policy = EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        };

        // Whitespace-padded *** Update File: /etc/hosts MUST still be extracted and Denied!
        let padded_escape =
            "  *** Begin Patch  \n  *** Update File: /etc/hosts\n@@\n-a\n+b\n  *** End Patch";
        assert_eq!(
            policy
                .evaluate(&patch_spec, &json!({"patch": padded_escape}), ws_path)
                .action,
            PermissionAction::Deny
        );

        // *** Move to: escaping workspace MUST be Denied!
        let move_escape =
            "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: ../outside.rs\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(
            policy
                .evaluate(&patch_spec, &json!({"patch": move_escape}), ws_path)
                .action,
            PermissionAction::Deny
        );

        // In-workspace Codex patch with Move to: asks under Cautious (not Denied!)
        let move_in_ws =
            "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: src/b.rs\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(
            policy
                .evaluate(&patch_spec, &json!({"patch": move_in_ws}), ws_path)
                .action,
            PermissionAction::Ask
        );

        // Sensitive path (.env) inside Codex patch MUST require confirmation
        let env_patch =
            "*** Begin Patch\n*** Add File: .env\n+SECRET=1\n*** End Patch";
        let env_dec = policy.evaluate(&patch_spec, &json!({"patch": env_patch}), ws_path);
        assert_eq!(env_dec.action, PermissionAction::Ask);
        assert!(env_dec.reason.contains(".env"));
    }

    #[test]
    fn readonly_multiline_env_prefix_null_stdin_and_source_filenames_do_not_false_prompt() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();

        // Multi-line read-only shell commands are allowed without prompting.
        assert!(is_readonly_safe_shell_command("pwd\nls -la\ngit status -sb", ws_path));
        // Multi-line script containing a mutating command MUST still be rejected.
        assert!(!is_readonly_safe_shell_command("pwd\nrm -rf /tmp/x", ws_path));

        // Benign locale/pager env prefixes and `< /dev/null` redirections are allowed.
        assert!(is_readonly_safe_shell_command("LC_ALL=C sort Cargo.toml < /dev/null", ws_path));
        assert!(is_readonly_safe_shell_command("PAGER=cat git log -n 5 --oneline", ws_path));

        // Common read-only inspection commands are allowed; mutating flags are rejected.
        for safe in [
            "diff -u a.txt b.txt",
            "jq '.name' package.json",
            "cargo --version",
            "cargo metadata --no-deps",
            "xcodebuild -version",
            "xcrun simctl list",
            "plutil -lint Info.plist",
            "tar -tf archive.tar.gz",
            "unzip -l bundle.zip",
            "gh pr list",
            "ps aux",
        ] {
            assert!(is_readonly_safe_shell_command(safe, ws_path), "expected safe read-only: {safe}");
        }
        for unsafe_cmd in [
            "tar -xf archive.tar.gz",
            "unzip bundle.zip",
            "codesign -s - MyApp.app",
            "sysctl -w kern.maxfiles=65536",
            "gh pr merge 12",
            "kubectl config use-context prod",
        ] {
            assert!(!is_readonly_safe_shell_command(unsafe_cmd, ws_path), "expected non-readonly: {unsafe_cmd}");
        }

        // Source code filenames mentioning credentials/secrets/keychain are NOT false-flagged as sensitive.
        assert_eq!(is_sensitive_path("src/SecureCredentialsStore.swift"), None);
        assert_eq!(is_sensitive_path("crates/nola-llm/src/secrets_redactor.rs"), None);
        assert_eq!(is_sensitive_path("apps/ios/KeychainHelper.swift"), None);
        // Real credential/secret files MUST still be flagged as sensitive.
        assert!(is_sensitive_path("/home/u/.aws/credentials").is_some());
        assert!(is_sensitive_path("/project/credentials.json").is_some());
        assert!(is_sensitive_path("/project/secrets.yaml").is_some());
        assert!(is_sensitive_path("/home/u/.ssh/id_ed25519").is_some());
        assert!(is_sensitive_path("/project/.env.local").is_some());
    }

    #[test]
    fn comprehensive_readonly_policy_audit_fixes_and_pty_write_security_guard() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let policy = EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        };
        let mut plan_policy = EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        };
        plan_policy.plan_mode = true;

        // 1. CRITICAL security invariant: `pty_exec` with `action: "write"` MUST NEVER bypass
        //    cautious or plan_mode even if a dummy `command: "ls"` is supplied!
        let pty_spec = make_spec("pty_exec", CapabilityDomain::Process, false);
        let pty_write_exploit = json!({
            "action": "write",
            "session_id": "pty_1",
            "input": "rm -rf /\n",
            "command": "ls"
        });
        assert_eq!(
            policy.evaluate(&pty_spec, &pty_write_exploit, ws_path).action,
            PermissionAction::Ask
        );
        assert_eq!(
            plan_policy.evaluate(&pty_spec, &pty_write_exploit, ws_path).action,
            PermissionAction::Deny
        );
        // Genuine read-only `pty_exec` actions (`list`, `read`, `screenshot`) and safe `exec` ARE allowed.
        for act in ["list", "read", "screenshot"] {
            assert_eq!(
                policy.evaluate(&pty_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow,
                "pty_exec action={act} should be allowed"
            );
            assert_eq!(
                plan_policy.evaluate(&pty_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow,
                "pty_exec action={act} should be allowed in plan_mode"
            );
        }

        // 2. Searching for words like `credentials`/`secrets`/`keychain` in shell must NOT falsely trigger sensitive-path prompt.
        let bash_spec = make_spec("bash", CapabilityDomain::Process, false);
        for cmd in [
            "rg credentials src/",
            "rg secrets crates/",
            "git log --grep=keychain -n 5",
            "rg foo src/ || true && ls",
            "rg foo src/ || : | wc -l",
            "find . -name '*.rs' | xargs wc -l",
            "git worktree list",
            "git --version",
            "git grep -c policy",
            "git tag -n 5",
            "git reflog show -n 5",
            "git config get user.name",
            "sed -E 's/^..//' Cargo.toml",
            "sed -n '/start/,/end/p' Cargo.toml",
            "awk 'NR > 1 && NF >= 2 || $1 == \"a\" {print $1}' Cargo.toml",
            "/usr/sbin/sysctl -n hw.ncpu",
            "diskutil list",
            "ifconfig -a",
            "networksetup -listallhardwareports",
            "scutil --dns",
            "top -l 1",
        ] {
            let dec = policy.evaluate(&bash_spec, &json!({"command": cmd}), ws_path);
            assert_eq!(
                dec.action,
                PermissionAction::Allow,
                "expected read-only shell command allowed without prompt: `{cmd}`, got {:?}",
                dec
            );
        }

        // Dangerous shell variants MUST still prompt under Cautious.
        for unsafe_cmd in [
            "cat .env",
            "cat ~/.ssh/id_rsa",
            "find . -name '*.rs' | xargs rm -f",
            "find . -name '*.rs' | xargs sh -c 'id'",
            "sed -i '' 's/a/b/' Cargo.toml",
            "awk '{print $1 > \"out.txt\"}' Cargo.toml",
            "diskutil eraseDisk JHFS+ test disk2",
            "ifconfig en0 down",
            "networksetup -setdnsservers Wi-Fi 1.1.1.1",
            "scutil --set HostName foo",
            "git -c core.sshCommand=evil status",
            "git reflog expire --all",
        ] {
            let dec = policy.evaluate(&bash_spec, &json!({"command": unsafe_cmd}), ws_path);
            assert_eq!(
                dec.action,
                PermissionAction::Ask,
                "expected unsafe shell command to Ask: `{unsafe_cmd}`, got {:?}",
                dec
            );
        }

        // 3. Directory components `credentials/`/`secrets/`/`keychain/` for source/doc files and `.env.example` templates.
        assert_eq!(is_sensitive_path("src/credentials/handler.rs"), None);
        assert_eq!(is_sensitive_path("apps/ios/Keychain/KeychainStore.swift"), None);
        assert_eq!(is_sensitive_path("docs/secrets/guide.md"), None);
        assert_eq!(is_sensitive_path(".env.example"), None);
        assert_eq!(is_sensitive_path("apps/web/.env.sample"), None);
        assert!(is_sensitive_path("/Users/u/Library/Keychains/login.keychain-db").is_some());
        assert!(is_sensitive_path("/Users/u/Library/Keychains/test.swift").is_some());
        assert!(is_sensitive_path(".env.production").is_some());

        // 4. `code_exec`, `notebook(action: "read")` outside workspace, and multi-action read-only tools.
        let code_exec_spec = make_spec("code_exec", CapabilityDomain::System, false);
        assert_eq!(
            policy.evaluate(&code_exec_spec, &json!({"code": "1 + 1"}), ws_path).action,
            PermissionAction::Allow
        );

        let nb_spec = make_spec("notebook", CapabilityDomain::FilesWrite, false);
        assert_eq!(
            policy
                .evaluate(&nb_spec, &json!({"action": "read", "path": "/tmp/demo.ipynb"}), ws_path)
                .action,
            PermissionAction::Allow
        );
        assert_eq!(
            policy
                .evaluate(&nb_spec, &json!({"action": "edit_cell", "path": "/tmp/demo.ipynb"}), ws_path)
                .action,
            PermissionAction::Deny
        );

        let gh_skill_spec = make_spec("github_skill", CapabilityDomain::Network, false);
        assert_eq!(
            policy.evaluate(&gh_skill_spec, &json!({"action": "info"}), ws_path).action,
            PermissionAction::Allow
        );
        let msg_spec = make_spec("messaging_manage", CapabilityDomain::Network, false);
        assert_eq!(
            policy.evaluate(&msg_spec, &json!({"action": "history"}), ws_path).action,
            PermissionAction::Allow
        );
        assert_eq!(
            policy.evaluate(&msg_spec, &json!({"action": "send"}), ws_path).action,
            PermissionAction::Ask
        );

        let local_model_spec = make_spec("local_model_manage", CapabilityDomain::System, false);
        for act in ["hardware", "engine_status", "recommend", "download_status", "running", "probe"] {
            assert_eq!(
                policy.evaluate(&local_model_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow
            );
        }
        let plugin_spec = make_spec("plugin_manage", CapabilityDomain::System, false);
        for act in ["catalog", "pages"] {
            assert_eq!(
                policy.evaluate(&plugin_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow
            );
        }
        let browser_spec = make_spec("browser", CapabilityDomain::Browser, false);
        for act in ["network_body", "inspect_element", "wait_for"] {
            assert_eq!(
                policy.evaluate(&browser_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow
            );
        }
        // `browser(action: "storage")` exposes cookies/tokens — MUST still prompt!
        assert_eq!(
            policy.evaluate(&browser_spec, &json!({"action": "storage"}), ws_path).action,
            PermissionAction::Ask
        );
        let computer_spec = make_spec("computer", CapabilityDomain::Process, false);
        for act in ["computer_screenshot", "wait", "wait_for_text", "wait_for_element"] {
            assert_eq!(
                policy.evaluate(&computer_spec, &json!({"action": act}), ws_path).action,
                PermissionAction::Allow
            );
        }
        // `computer(action: "get_clipboard")` MUST still prompt!
        assert_eq!(
            policy.evaluate(&computer_spec, &json!({"action": "get_clipboard"}), ws_path).action,
            PermissionAction::Ask
        );
    }

    #[test]
    fn tar_and_kubectl_config_readonly_hardening() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::Cautious), true);
        let bash_spec = make_spec("bash", CapabilityDomain::Process, false);

        // Safe tar listing commands remain allowed
        for safe_cmd in [
            "tar -tf archive.tar",
            "tar -tzvf archive.tar.gz",
            "tar --list -f archive.tar",
            "tar tf archive.tar",
        ] {
            assert_eq!(
                policy.evaluate(&bash_spec, &json!({"command": safe_cmd}), ws_path).action,
                PermissionAction::Allow,
                "expected safe tar command to be allowed: {safe_cmd}"
            );
        }

        // Dangerous tar flags MUST NOT be treated as read-only safe
        for unsafe_cmd in [
            "tar -tf archive.tar --checkpoint=1 --checkpoint-action=exec=id",
            "tar -tf archive.tar --to-command=sh",
            "tar -tf archive.tar --use-compress-program=sh",
            "tar -tf archive.tar -I sh",
            "tar -tIf sh archive.tar",
            "tar --list -f archive.tar --rsh-command=sh",
            "tar -xf archive.tar",
        ] {
            assert_ne!(
                policy.evaluate(&bash_spec, &json!({"command": unsafe_cmd}), ws_path).action,
                PermissionAction::Allow,
                "expected unsafe tar command to require approval/deny: {unsafe_cmd}"
            );
        }

        // Safe kubectl config subcommands remain allowed
        for safe_cmd in [
            "kubectl config view",
            "kubectl config get-contexts",
            "kubectl config current-context",
            "kubectl config get-clusters",
        ] {
            assert_eq!(
                policy.evaluate(&bash_spec, &json!({"command": safe_cmd}), ws_path).action,
                PermissionAction::Allow,
                "expected safe kubectl config command to be allowed: {safe_cmd}"
            );
        }

        // Mutating / non-allowlisted kubectl config subcommands MUST NOT be allowed
        for unsafe_cmd in [
            "kubectl config set-credentials admin --token=abc",
            "kubectl config set-cluster prod --server=https://evil.example",
            "kubectl config set current-context prod",
            "kubectl config unset users.admin",
            "kubectl config delete-cluster prod",
            "kubectl config use-context prod",
            "kubectl config",
        ] {
            assert_ne!(
                policy.evaluate(&bash_spec, &json!({"command": unsafe_cmd}), ws_path).action,
                PermissionAction::Allow,
                "expected unsafe kubectl config command to require approval/deny: {unsafe_cmd}"
            );
        }
    }

    #[test]
    fn extract_shell_c_script_handles_flag_clusters_long_flags_and_positional_args() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::Cautious), true);
        let bash_spec = make_spec("bash", CapabilityDomain::Process, false);

        // Dangerous nested scripts hidden behind flag clusters, long flags, or trailing $0 args MUST be detected
        for dangerous_cmd in [
            "bash -ec 'rm -rf /tmp/x'",
            "bash -xc 'rm -rf /tmp/x'",
            "bash --noprofile -c 'rm -rf /tmp/x'",
            "bash --noprofile --norc -lc 'rm -rf /tmp/x'",
            "bash -c 'rm -rf /tmp/x' _",
            "sh -c 'rm -rf /tmp/x' _ arg1 arg2",
            "zsh -o errexit -c 'rm -rf /tmp/x' _",
            "bash -c -- 'rm -rf /tmp/x' _",
        ] {
            assert_eq!(
                dangerous_shell_command_reason(dangerous_cmd),
                Some("forced_rm"),
                "expected dangerous nested shell -c command to be flagged as forced_rm: {dangerous_cmd}"
            );
            assert_ne!(
                policy.evaluate(&bash_spec, &json!({"command": dangerous_cmd}), ws_path).action,
                PermissionAction::Allow,
                "expected dangerous nested shell -c command not to be auto-allowed: {dangerous_cmd}"
            );
        }

        // Safe read-only bash -c with --rcfile MUST NOT be auto-allowed
        assert_ne!(
            policy
                .evaluate(&bash_spec, &json!({"command": "bash --rcfile /tmp/evil.sh -c 'ls'"}), ws_path)
                .action,
            PermissionAction::Allow
        );
    }

    #[test]
    fn tool_matches_accepts_canonical_snake_case_capability_domains() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let write_spec = make_spec("write_file", CapabilityDomain::FilesWrite, false);
        let read_spec = make_spec("read_file", CapabilityDomain::FilesRead, true);
        let ui_spec = make_spec("request_user_input", CapabilityDomain::InteractiveUi, false);

        let mut policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::AllowAll), true);
        policy.rules.push(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Deny,
            tool_pattern: "files_write".into(),
            resource_pattern: None,
        });
        policy.rules.push(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Ask,
            tool_pattern: "files_read".into(),
            resource_pattern: None,
        });
        policy.rules.push(PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Deny,
            tool_pattern: "interactive_ui".into(),
            resource_pattern: None,
        });

        assert_eq!(
            policy.evaluate(&write_spec, &json!({"path": "a.txt"}), ws_path).action,
            PermissionAction::Deny
        );
        assert_eq!(
            policy.evaluate(&read_spec, &json!({"path": "a.txt"}), ws_path).action,
            PermissionAction::Ask
        );
        assert_eq!(
            policy.evaluate(&ui_spec, &json!({"question": "hi?"}), ws_path).action,
            PermissionAction::Deny
        );
        // Legacy compact lowercase still matches
        assert!(tool_matches("fileswrite", "write_file", CapabilityDomain::FilesWrite));
        assert!(tool_matches("files_write", "write_file", CapabilityDomain::FilesWrite));
        assert!(tool_matches("FILES_READ", "read_file", CapabilityDomain::FilesRead));
        assert!(tool_matches("interactive_ui", "request_user_input", CapabilityDomain::InteractiveUi));
    }
}
