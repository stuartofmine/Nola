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

const SOURCE_OR_DOC_EXTS: &[&str] = &[
    "rs", "swift", "kt", "kts", "java", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "c",
    "cc", "cpp", "h", "hpp", "m", "mm", "rb", "php", "sh", "zsh", "bash", "proto", "graphql",
    "sql", "zig", "dart", "scala", "lua", "cs", "svelte", "vue", "css", "scss", "html", "md",
    "mdx", "rst", "svg", "txt",
];

fn is_source_or_doc_filename(comp: &str) -> bool {
    comp.rsplit_once('.')
        .is_some_and(|(_, ext)| SOURCE_OR_DOC_EXTS.contains(&ext))
}

fn is_env_template_filename(comp: &str) -> bool {
    matches!(
        comp,
        ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.schema"
    )
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn arg_action_lc(args: &Value) -> String {
    arg_str(args, "action").unwrap_or("").to_ascii_lowercase()
}

fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn has_flag_or_eq(arg: &str, flag: &str) -> bool {
    arg == flag || (arg.starts_with(flag) && arg.as_bytes().get(flag.len()) == Some(&b'='))
}

fn has_short_flag(arg: &str, ch: char) -> bool {
    arg.starts_with('-') && !arg.starts_with("--") && arg[1..].contains(ch)
}

fn has_any_flag_or_eq(args: &[String], flags: &[&str]) -> bool {
    args.iter().any(|a| flags.iter().any(|f| has_flag_or_eq(a, f)))
}

fn is_within_ws(workspace_root: &Path, raw: &str) -> bool {
    path_within_workspace(workspace_root, &resolve_canonical_path(workspace_root, raw))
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
    for comp in normalized.split('/').filter(|c| !c.is_empty()) {
        let reason = match comp {
            ".ssh" => Some(".ssh"),
            ".aws" => Some(".aws"),
            ".gnupg" => Some(".gnupg"),
            ".nola" => Some(".nola"),
            c if (c == ".env" || c.starts_with(".env.")) && !is_env_template_filename(c) => {
                Some(".env")
            }
            c if c == "id_rsa" || c.starts_with("id_rsa.") => Some("id_rsa"),
            c if c == "id_ed25519" || c.starts_with("id_ed25519.") => Some("id_ed25519"),
            c if c.ends_with(".pem") => Some(".pem"),
            c if c.ends_with(".key") => Some(".key"),
            c if c.contains("mobile-access-token") => Some("mobile-access-token"),
            c if c == "vault.enc" || c.ends_with(".vault.enc") || c == "vault.json" => {
                Some("vault")
            }
            c if c.starts_with("nola")
                && (c.ends_with(".db") || c.ends_with(".db-wal") || c.ends_with(".db-shm")) =>
            {
                Some("nola_database")
            }
            _ => None,
        };
        if reason.is_some() {
            return reason;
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
        let exempt = is_source_or_doc_filename(comp) || (idx + 1 < comps.len() && final_is_source_or_doc);
        if exempt {
            continue;
        }
        for kw in ["credentials", "secrets", "keychain"] {
            if comp.contains(kw) {
                return Some(kw);
            }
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
    match (
        comps.first().map(String::as_str),
        comps.get(1).map(String::as_str),
        comps.get(2).map(String::as_str),
    ) {
        (Some(".nola"), _, _) => Some(".nola"),
        (Some(".git"), Some("hooks"), _) => Some(".git/hooks"),
        (Some(".git"), Some("config"), _) => Some(".git/config"),
        (Some(".git"), Some("info"), Some("attributes")) => Some(".git/info/attributes"),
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
    let is_search_tool = matches!(tool_name, "list_dir" | "glob" | "grep");
    let check_generic_target = if path_within_workspace(workspace_root, &resolved) {
        if let Ok(rel) = resolved.strip_prefix(&ws_canon) {
            if is_search_tool
                && (rel.as_os_str().is_empty()
                    || resolved.is_dir()
                    || (tool_name == "list_dir" && !p.is_file()))
            {
                return None;
            }
            rel.to_string_lossy().into_owned()
        } else if let Ok(rel) = p.strip_prefix(workspace_root) {
            if is_search_tool
                && (rel.as_os_str().is_empty() || resolved.is_dir() || tool_name == "list_dir")
            {
                return None;
            }
            rel.to_string_lossy().into_owned()
        } else {
            if is_search_tool && (resolved.is_dir() || tool_name == "list_dir") {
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
    for quoted in ShellLexer::extract_quoted_substrings(cmd) {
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
        let looks_like_path_or_secret = tok.contains('/')
            || tok.starts_with('.')
            || [".db", ".db-wal", ".db-shm", ".enc", ".pem", ".key"]
                .iter()
                .any(|ext| tok_lc.ends_with(ext))
            || matches!(tok_lc.as_str(), "id_rsa" | "id_ed25519" | "vault.json");
        if looks_like_path_or_secret {
            if let Some(reason) = is_sensitive_path(tok) {
                return Some(reason);
            }
        }
    }
    None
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
    for sub in ShellLexer::extract_command_substitutions(script) {
        if let Some(reason) = dangerous_shell_script_reason(&sub, depth + 1) {
            return Some(reason);
        }
    }
    for stmt in ShellLexer::split_statements(script) {
        let tokens = ShellLexer::tokenize(&stmt, ShellTokenMode::WordsSkipRedirects)
            .unwrap_or_default();
        if !tokens.is_empty() {
            if let Some(reason) = dangerous_argv_reason(&tokens, depth) {
                return Some(reason);
            }
        }
    }
    None
}

fn dangerous_argv_reason(tokens: &[String], depth: usize) -> Option<&'static str> {
    if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH {
        return Some("wrapper_depth_exceeded");
    }
    // Strip leading shell control-flow keywords (`then`, `do`, `else`, `!`, `{`, `time`)
    // and inline `VAR=VAL` assignments (e.g. `HOME=/tmp rm -rf ...`).
    let mut idx = 0usize;
    while let Some(tok) = tokens.get(idx) {
        if matches!(tok.as_str(), "then" | "do" | "else" | "!" | "{" | "time")
            || is_env_assignment(tok)
        {
            idx += 1;
        } else {
            break;
        }
    }
    // Skip `if` only when the next token is a real condition command (not bare `then`/`fi`/`else`/`elif`).
    if tokens.get(idx).map(String::as_str) == Some("if")
        && tokens
            .get(idx + 1)
            .is_some_and(|next| !matches!(next.as_str(), "then" | "fi" | "else" | "elif"))
    {
        idx += 1;
    }
    let (raw_cmd, args) = tokens.get(idx..)?.split_first()?;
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
                } else if a.starts_with('-') {
                    i += 1;
                } else {
                    break;
                }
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
                } else if matches!(a.as_str(), "-u" | "--unset" | "-C" | "--chdir") {
                    i += 2;
                } else {
                    break;
                }
            }
            dangerous_argv_reason(&args[i..], depth + 1)
        }
        "trap" => {
            let i = usize::from(args.first().is_some_and(|a| a == "--"));
            let action = args.get(i).filter(|a| !a.starts_with('-'))?;
            dangerous_shell_script_reason(action, depth + 1)
        }
        "bash" | "sh" | "zsh" => {
            dangerous_shell_script_reason(extract_shell_c_script(args)?, depth + 1)
        }
        _ => None,
    }
}

fn is_env_assignment(tok: &str) -> bool {
    tok.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with('-')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn rm_args_include_force_option(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| arg == "--force" || has_short_flag(arg, 'f'))
}

fn git_args_dangerous_reason(args: &[String]) -> Option<&'static str> {
    let mut i = 0usize;
    while let Some(a) = args.get(i).map(String::as_str).filter(|a| a.starts_with('-')) {
        i += if matches!(
            a,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            2
        } else {
            1
        };
    }
    let subcmd = args.get(i)?.as_str();
    let mut pre_dash = args[i + 1..].iter().take_while(|a| a.as_str() != "--");
    match subcmd {
        "push" => pre_dash
            .any(|a| {
                a == "--force"
                    || has_flag_or_eq(a, "--force-with-lease")
                    || a == "--force-if-includes"
                    || has_short_flag(a, 'f')
            })
            .then_some("git_force_push"),
        "reset" => pre_dash.any(|a| a == "--hard").then_some("git_hard_reset"),
        "clean" => pre_dash
            .any(|a| a == "--force" || has_short_flag(a, 'f'))
            .then_some("git_force_clean"),
        _ => None,
    }
}

/// Extract a safe, non-chaining command prefix suitable for a persistent `bash_prefix:` allow rule
/// (e.g. `"cargo test"`, `"npm run build"`, `"git commit"`, `"pytest"`).
/// Returns `None` for empty, chained, redirected, subshell, sensitive, dangerous, wrapper, or
/// unrecognized commands.
pub fn suggest_command_prefix(command: &str) -> Option<String> {
    const REJECTED_BINS: &[&str] = &[
        "sh", "bash", "zsh", "fish", "dash", "eval", "exec", "sudo", "su", "doas", "env", "xargs",
        "python", "python3", "node", "ruby", "perl", "php",
    ];
    const TWO_TOKEN_BINS: &[&str] = &[
        "cargo", "git", "npm", "pnpm", "yarn", "bun", "gh", "docker", "kubectl", "uv", "pip",
        "pip3", "go", "dotnet", "make", "gradle", "./gradlew", "brew", "apt", "systemctl",
        "terraform", "helm",
    ];
    const DESTRUCTIVE_SUBCMDS: &[&str] = &[
        "rm", "remove", "delete", "destroy", "uninstall", "purge", "prune", "clean", "reset",
        "wipe",
    ];
    const ONE_TOKEN_BINS: &[&str] = &[
        "pytest", "vitest", "jest", "eslint", "prettier", "ruff", "mypy", "tsc", "swift",
        "xcodebuild", "ninja", "cmake", "mvn", "rspec", "phpunit", "black", "flake8",
    ];

    let cmd = command.trim();
    if cmd.is_empty()
        || cmd.contains('\0')
        || cmd.contains('\n')
        || cmd.contains('\r')
        || cmd.contains('`')
        || cmd.contains("$(")
        || !ShellLexer::is_simple_command(cmd)
        || bash_command_sensitive_reason(cmd).is_some()
        || dangerous_shell_command_reason(cmd).is_some()
    {
        return None;
    }
    let tokens = ShellLexer::tokenize(cmd, ShellTokenMode::StrictReadonly)?;
    let raw_bin = tokens.first()?.as_str();
    if raw_bin.is_empty() || is_env_assignment(raw_bin) {
        return None;
    }
    let bin = if raw_bin == "./gradlew" {
        "./gradlew"
    } else {
        normalize_readonly_executable(raw_bin)?
    };
    if REJECTED_BINS.contains(&bin) {
        return None;
    }
    let is_safe_ident = |s: &str| {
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
        return is_safe_ident(script).then(|| format!("{bin} run {script}"));
    }
    if bin == "cargo"
        && tokens.get(1).map(String::as_str) == Some("nextest")
        && tokens.get(2).map(String::as_str) == Some("run")
    {
        return Some("cargo nextest run".to_string());
    }
    if TWO_TOKEN_BINS.contains(&bin) {
        let subcmd = tokens.get(1)?.as_str();
        let sub_lc = subcmd.to_ascii_lowercase();
        if !is_safe_ident(subcmd) || DESTRUCTIVE_SUBCMDS.contains(&sub_lc.as_str()) {
            return None;
        }
        if bin == "git"
            && sub_lc == "push"
            && tokens[2..].iter().any(|a| {
                a == "--force" || has_flag_or_eq(a, "--force-with-lease") || has_short_flag(a, 'f')
            })
        {
            return None;
        }
        return Some(format!("{bin} {subcmd}"));
    }
    ONE_TOKEN_BINS.contains(&bin).then(|| bin.to_string())
}

fn extract_shell_c_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    let mut found_c = false;
    while let Some(arg) = args.get(i).map(String::as_str) {
        if arg == "--" {
            return found_c.then(|| args.get(i + 1).map(String::as_str)).flatten();
        }
        if arg.starts_with("--") {
            i += if matches!(arg, "--rcfile" | "--init-file") { 2 } else { 1 };
        } else if (arg.starts_with('-') || arg.starts_with('+')) && arg.len() > 1 {
            let flags = &arg[1..];
            if arg.starts_with('-') && flags.contains('c') {
                found_c = true;
            }
            i += if flags.contains('o') { 2 } else { 1 };
        } else {
            return found_c.then_some(arg);
        }
    }
    None
}

// =============================================================================
// Unified quote/escape-aware ShellLexer
// =============================================================================

#[derive(Clone, Copy)]
enum ShellTokenMode {
    WordsSkipRedirects,
    StrictReadonly,
    ResourcePaths,
}

#[derive(Clone, Copy)]
struct QuoteOpts {
    strict_escape: bool,
    reject_dq_sub: bool,
    join_escaped_newline: bool,
    keep_raw_syntax: bool,
}

struct ShellLexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    quote: Option<char>,
}

impl<'a> ShellLexer<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            chars: input.chars().peekable(),
            quote: None,
        }
    }

    /// Consume a backslash escape according to `opts`. Returns `Err(())` only on trailing `\` when
    /// `opts.strict_escape` is true.
    fn consume_backslash(
        &mut self,
        out: Option<&mut String>,
        opts: QuoteOpts,
    ) -> Result<(), ()> {
        if opts.join_escaped_newline {
            match self.chars.peek() {
                Some('\n') => {
                    self.chars.next();
                    return Ok(());
                }
                Some('\r') => {
                    self.chars.next();
                    if self.chars.peek() == Some(&'\n') {
                        self.chars.next();
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        match self.chars.next() {
            Some(next) => {
                if let Some(buf) = out {
                    if opts.keep_raw_syntax {
                        buf.push('\\');
                    }
                    buf.push(next);
                }
                Ok(())
            }
            None if opts.strict_escape => Err(()),
            None => {
                if opts.keep_raw_syntax {
                    if let Some(buf) = out {
                        buf.push('\\');
                    }
                }
                Ok(())
            }
        }
    }

    /// Advance one character when inside single or double quotes. Returns `Ok(true)` if the char
    /// was consumed in a quoted state, `Ok(false)` if currently unquoted, or `Err(())` on strict
    /// syntax failure (trailing escape or forbidden double-quoted command substitution).
    fn step_if_quoted(
        &mut self,
        ch: char,
        out: Option<&mut String>,
        opts: QuoteOpts,
    ) -> Result<bool, ()> {
        match self.quote {
            Some('\'') => {
                if ch == '\'' {
                    self.quote = None;
                    if opts.keep_raw_syntax {
                        if let Some(buf) = out {
                            buf.push(ch);
                        }
                    }
                } else if let Some(buf) = out {
                    buf.push(ch);
                }
                Ok(true)
            }
            Some('"') => {
                if ch == '\\' {
                    self.consume_backslash(out, opts)?;
                } else if ch == '"' {
                    self.quote = None;
                    if opts.keep_raw_syntax {
                        if let Some(buf) = out {
                            buf.push(ch);
                        }
                    }
                } else if opts.reject_dq_sub
                    && (ch == '`' || (ch == '$' && self.chars.peek() == Some(&'(')))
                {
                    return Err(());
                } else if let Some(buf) = out {
                    buf.push(ch);
                }
                Ok(true)
            }
            None => Ok(false),
            Some(_) => unreachable!(),
        }
    }

    /// Returns true if `cmd` has balanced quotes/escapes and no unquoted chaining, redirection,
    /// subshell, newline, or command-substitution metacharacters (including inside double quotes).
    fn is_simple_command(cmd: &'a str) -> bool {
        const OPTS: QuoteOpts = QuoteOpts {
            strict_escape: true,
            reject_dq_sub: true,
            join_escaped_newline: false,
            keep_raw_syntax: false,
        };
        let mut lex = Self::new(cmd);
        while let Some(ch) = lex.chars.next() {
            match lex.step_if_quoted(ch, None, OPTS) {
                Ok(true) => continue,
                Err(()) => return false,
                Ok(false) => match ch {
                    '\'' | '"' => lex.quote = Some(ch),
                    '\\' => {
                        if lex.consume_backslash(None, OPTS).is_err() {
                            return false;
                        }
                    }
                    ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`' | '\n' | '\r' => return false,
                    '$' if lex.chars.peek() == Some(&'(') => return false,
                    _ => {}
                },
            }
        }
        lex.quote.is_none()
    }

    /// Extract single- and double-quoted substring bodies (unescaping `\"` inside double quotes).
    fn extract_quoted_substrings(input: &'a str) -> Vec<String> {
        const OPTS: QuoteOpts = QuoteOpts {
            strict_escape: false,
            reject_dq_sub: false,
            join_escaped_newline: false,
            keep_raw_syntax: false,
        };
        let mut out = Vec::new();
        let mut lex = Self::new(input);
        while let Some(ch) = lex.chars.next() {
            if ch == '\\' {
                let _ = lex.chars.next();
            } else if ch == '\'' || ch == '"' {
                lex.quote = Some(ch);
                let mut buf = String::new();
                while let Some(c) = lex.chars.next() {
                    let _ = lex.step_if_quoted(c, Some(&mut buf), OPTS);
                    if lex.quote.is_none() {
                        break;
                    }
                }
                if !buf.trim().is_empty() {
                    out.push(buf);
                }
            }
        }
        out
    }

    /// Extract inner scripts of unquoted or double-quoted `$(...)` and backtick substitutions.
    fn extract_command_substitutions(input: &'a str) -> Vec<String> {
        let mut out = Vec::new();
        let mut lex = Self::new(input);
        while let Some(ch) = lex.chars.next() {
            if lex.quote == Some('\'') {
                if ch == '\'' {
                    lex.quote = None;
                }
                continue;
            }
            if ch == '\\' {
                let _ = lex.chars.next();
                continue;
            }
            if lex.quote.is_none() && ch == '\'' {
                lex.quote = Some('\'');
                continue;
            }
            if ch == '"' {
                lex.quote = if lex.quote == Some('"') { None } else { Some('"') };
                continue;
            }
            if ch == '$' && lex.chars.peek() == Some(&'(') {
                lex.chars.next();
                let mut depth = 1usize;
                let mut buf = String::new();
                let mut sub_q: Option<char> = None;
                while let Some(c) = lex.chars.next() {
                    if sub_q == Some('\'') {
                        if c == '\'' {
                            sub_q = None;
                        }
                        buf.push(c);
                        continue;
                    }
                    if c == '\\' {
                        buf.push(c);
                        if let Some(next) = lex.chars.next() {
                            buf.push(next);
                        }
                        continue;
                    }
                    if sub_q.is_none() && c == '\'' {
                        sub_q = Some('\'');
                    } else if c == '"' {
                        sub_q = if sub_q == Some('"') { None } else { Some('"') };
                    } else if sub_q.is_none() {
                        if c == '(' {
                            depth += 1;
                        } else if c == ')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                    }
                    buf.push(c);
                }
                if !buf.trim().is_empty() {
                    out.push(buf);
                }
            } else if ch == '`' {
                let mut buf = String::new();
                while let Some(c) = lex.chars.next() {
                    if c == '`' {
                        break;
                    }
                    if c == '\\' {
                        if let Some(next) = lex.chars.next() {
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

    /// Split a shell script into top-level command statements on unquoted `;`, `|`, `&&`, `||`, `&`, `\n`.
    fn split_statements(script: &'a str) -> Vec<String> {
        const OPTS: QuoteOpts = QuoteOpts {
            strict_escape: false,
            reject_dq_sub: false,
            join_escaped_newline: false,
            keep_raw_syntax: true,
        };
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut lex = Self::new(script);
        let flush = |out: &mut Vec<String>, cur: &mut String| {
            let s = cur.trim();
            if !s.is_empty() {
                out.push(s.to_string());
            }
            cur.clear();
        };
        while let Some(ch) = lex.chars.next() {
            if lex.step_if_quoted(ch, Some(&mut cur), OPTS).unwrap_or(false) {
                continue;
            }
            match ch {
                '\'' | '"' => {
                    lex.quote = Some(ch);
                    cur.push(ch);
                }
                '\\' => {
                    let _ = lex.consume_backslash(Some(&mut cur), OPTS);
                }
                ';' | '\n' | '\r' => flush(&mut out, &mut cur),
                '|' | '&' => {
                    if lex.chars.peek() == Some(&ch) {
                        lex.chars.next();
                    }
                    flush(&mut out, &mut cur);
                }
                other => cur.push(other),
            }
        }
        flush(&mut out, &mut cur);
        out
    }

    /// Split a script into logical lines, joining unquoted/double-quoted `\<newline>` continuations
    /// and rejecting unclosed quotes or trailing backslashes.
    fn split_readonly_lines(script: &'a str) -> Option<Vec<String>> {
        const OPTS: QuoteOpts = QuoteOpts {
            strict_escape: true,
            reject_dq_sub: false,
            join_escaped_newline: true,
            keep_raw_syntax: true,
        };
        let mut lines = Vec::new();
        let mut cur = String::new();
        let mut lex = Self::new(script);
        while let Some(ch) = lex.chars.next() {
            if lex.step_if_quoted(ch, Some(&mut cur), OPTS).ok()? {
                continue;
            }
            match ch {
                '\'' | '"' => {
                    lex.quote = Some(ch);
                    cur.push(ch);
                }
                '\\' => lex.consume_backslash(Some(&mut cur), OPTS).ok()?,
                '\n' => lines.push(std::mem::take(&mut cur)),
                '\r' => {
                    if lex.chars.peek() == Some(&'\n') {
                        lex.chars.next();
                    }
                    lines.push(std::mem::take(&mut cur));
                }
                other => cur.push(other),
            }
        }
        if lex.quote.is_some() {
            return None;
        }
        lines.push(cur);
        Some(lines)
    }

    /// Split a command into segments on unquoted `|`, `&&`, `||` (only `|| true` / `|| :`), or `;`.
    /// Rejects single `&`, redirections (`<`, `>`), subshells, command substitutions, and unclosed quotes.
    fn split_readonly_segments(cmd: &'a str) -> Option<Vec<String>> {
        const OPTS: QuoteOpts = QuoteOpts {
            strict_escape: true,
            reject_dq_sub: true,
            join_escaped_newline: false,
            keep_raw_syntax: true,
        };
        let mut segments = Vec::new();
        let mut cur = String::new();
        let mut lex = Self::new(cmd);
        let push_non_empty = |segments: &mut Vec<String>, cur: &mut String| -> Option<()> {
            let seg = cur.trim();
            if seg.is_empty() {
                return None;
            }
            segments.push(seg.to_string());
            cur.clear();
            Some(())
        };
        while let Some(ch) = lex.chars.next() {
            if lex.step_if_quoted(ch, Some(&mut cur), OPTS).ok()? {
                continue;
            }
            match ch {
                '\'' | '"' => {
                    lex.quote = Some(ch);
                    cur.push(ch);
                }
                '\\' => lex.consume_backslash(Some(&mut cur), OPTS).ok()?,
                '|' => {
                    let is_or = lex.chars.peek() == Some(&'|');
                    if is_or {
                        lex.chars.next();
                    }
                    push_non_empty(&mut segments, &mut cur)?;
                    if is_or {
                        // Only allow `|| true` or `|| :` (common for `rg`/`grep` exit-1 on no matches).
                        while lex.chars.peek().is_some_and(|c| c.is_whitespace()) {
                            lex.chars.next();
                        }
                        let mut rhs = String::new();
                        while let Some(&c) = lex.chars.peek() {
                            if c.is_whitespace() || matches!(c, '|' | '&' | ';') {
                                break;
                            }
                            rhs.push(c);
                            lex.chars.next();
                        }
                        if !matches!(rhs.as_str(), "true" | ":") {
                            return None;
                        }
                        // Keep `true` / `:` in `cur` so a following `|`, `&&`, or `;` sees a non-empty LHS.
                        cur.push_str(&rhs);
                    }
                }
                '&' => {
                    if lex.chars.peek() != Some(&'&') {
                        return None;
                    }
                    lex.chars.next();
                    push_non_empty(&mut segments, &mut cur)?;
                }
                ';' => {
                    let seg = cur.trim();
                    if !seg.is_empty() {
                        segments.push(seg.to_string());
                    }
                    cur.clear();
                }
                '<' | '>' | '(' | ')' | '`' => return None,
                '$' if lex.chars.peek() == Some(&'(') => return None,
                other => cur.push(other),
            }
        }
        if lex.quote.is_some() {
            return None;
        }
        let last = cur.trim();
        if !last.is_empty() {
            segments.push(last.to_string());
        }
        (!segments.is_empty()).then_some(segments)
    }

    /// Unified tokenizer supporting word/redirect-skipping, strict read-only, and resource-path modes.
    fn tokenize(input: &'a str, mode: ShellTokenMode) -> Option<Vec<String>> {
        let strict = matches!(mode, ShellTokenMode::StrictReadonly);
        let opts = QuoteOpts {
            strict_escape: strict,
            reject_dq_sub: false,
            join_escaped_newline: false,
            keep_raw_syntax: false,
        };
        let mut tokens = Vec::new();
        let mut cur = String::new();
        let mut in_word = false;
        let mut skip_next = false;
        let mut lex = Self::new(input);
        let push = |tokens: &mut Vec<String>, cur: &mut String, skip: &mut bool| {
            let w = std::mem::take(cur);
            if *skip {
                *skip = false;
            } else {
                tokens.push(w);
            }
        };

        while let Some(ch) = lex.chars.next() {
            if lex.step_if_quoted(ch, Some(&mut cur), opts).ok()? {
                continue;
            }
            match ch {
                '\'' | '"' => {
                    lex.quote = Some(ch);
                    if !matches!(mode, ShellTokenMode::ResourcePaths) {
                        in_word = true;
                    }
                }
                '\\' => {
                    let prev_len = cur.len();
                    lex.consume_backslash(Some(&mut cur), opts).ok()?;
                    if cur.len() > prev_len {
                        in_word = true;
                    }
                }
                '>' | '<' if matches!(mode, ShellTokenMode::WordsSkipRedirects) => {
                    // Drop any fd prefix like `2>` or `1>` before redirection.
                    if in_word && !cur.chars().all(|c| c.is_ascii_digit()) {
                        push(&mut tokens, &mut cur, &mut skip_next);
                    } else {
                        cur.clear();
                    }
                    in_word = false;
                    if matches!(lex.chars.peek(), Some(&c) if c == ch || c == '&') {
                        lex.chars.next();
                    }
                    let mut attached = false;
                    while let Some(&c) = lex.chars.peek() {
                        if c.is_whitespace() || matches!(c, '>' | '<') {
                            break;
                        }
                        attached = true;
                        lex.chars.next();
                    }
                    if !attached {
                        skip_next = true;
                    }
                }
                c if c.is_whitespace()
                    || (matches!(mode, ShellTokenMode::ResourcePaths)
                        && matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`')) =>
                {
                    if matches!(mode, ShellTokenMode::ResourcePaths) {
                        if !cur.is_empty() {
                            tokens.push(std::mem::take(&mut cur));
                        }
                    } else if in_word {
                        push(&mut tokens, &mut cur, &mut skip_next);
                        in_word = false;
                    }
                }
                other => {
                    cur.push(other);
                    in_word = true;
                }
            }
        }
        if strict && lex.quote.is_some() {
            return None;
        }
        if matches!(mode, ShellTokenMode::ResourcePaths) {
            if !cur.is_empty() {
                tokens.push(cur);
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
            return Some(expanded);
        }
        if in_word {
            push(&mut tokens, &mut cur, &mut skip_next);
        }
        Some(tokens)
    }

    /// Remove benign unquoted stderr/null-stdin redirections (`2>/dev/null`, `2> /dev/null`, `2>&1`,
    /// `</dev/null`, `< /dev/null`) so read-only inspection commands aren't penalized.
    fn strip_benign_redirections(cmd: &str) -> String {
        const REDIRS: &[&str] = &[
            "2>/dev/null",
            "2> /dev/null",
            "2>&1",
            "</dev/null",
            "< /dev/null",
        ];
        let mut out = String::with_capacity(cmd.len());
        let bytes = cmd.as_bytes();
        let mut i = 0;
        let mut quote: Option<char> = None;
        while i < bytes.len() {
            let rest = &cmd[i..];
            let ch = rest.chars().next().unwrap();
            let ch_len = ch.len_utf8();
            let escaped_len = if ch == '\\' && quote != Some('\'') && i + ch_len < bytes.len() {
                let next = cmd[i + ch_len..].chars().next().unwrap();
                out.push(ch);
                out.push(next);
                Some(ch_len + next.len_utf8())
            } else {
                None
            };
            if let Some(step) = escaped_len {
                i += step;
                continue;
            }
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                out.push(ch);
                i += ch_len;
                continue;
            }
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
                out.push(ch);
                i += ch_len;
                continue;
            }
            let prev_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
            if prev_boundary {
                if let Some(skip) = REDIRS.iter().find_map(|pat| {
                    rest.starts_with(pat).then_some(pat.len()).filter(|&len| {
                        let end = i + len;
                        end == bytes.len()
                            || bytes[end].is_ascii_whitespace()
                            || matches!(bytes[end], b'|' | b'&' | b';')
                    })
                }) {
                    i += skip;
                    continue;
                }
            }
            out.push(ch);
            i += ch_len;
        }
        out
    }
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

fn is_readonly_safe_shell_command_with_depth(
    cmd: &str,
    workspace_root: &Path,
    depth: usize,
) -> bool {
    if depth > MAX_READONLY_SHELL_DEPTH {
        return false;
    }
    let trimmed = cmd.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || bash_command_sensitive_reason(trimmed).is_some()
        || dangerous_shell_command_reason(trimmed).is_some()
    {
        return false;
    }
    let Some(logical_lines) = ShellLexer::split_readonly_lines(trimmed) else {
        return false;
    };
    let mut saw_command_line = false;
    for raw_line in logical_lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        saw_command_line = true;
        let normalized = ShellLexer::strip_benign_redirections(line);
        let Some(segments) = ShellLexer::split_readonly_segments(&normalized) else {
            return false;
        };
        let all_ok = !segments.is_empty()
            && segments.iter().all(|seg| {
                let Some(argv) = ShellLexer::tokenize(seg, ShellTokenMode::StrictReadonly) else {
                    return false;
                };
                let idx = argv
                    .iter()
                    .take_while(|a| is_benign_readonly_env_assignment(a))
                    .count();
                let Some((cmd_name, args)) = argv[idx..].split_first() else {
                    return false;
                };
                !cmd_name.contains('=')
                    && is_readonly_safe_segment(cmd_name, args, workspace_root, depth)
            });
        if !all_ok {
            return false;
        }
    }
    saw_command_line
}

fn normalize_readonly_executable(cmd_name: &str) -> Option<&str> {
    if !cmd_name.contains('/') {
        return Some(cmd_name);
    }
    [
        "/bin/",
        "/sbin/",
        "/usr/bin/",
        "/usr/sbin/",
        "/usr/local/bin/",
        "/opt/homebrew/bin/",
    ]
    .iter()
    .find_map(|prefix| cmd_name.strip_prefix(prefix))
    .filter(|rest| !rest.is_empty() && !rest.contains('/'))
}

const ALWAYS_READONLY_CMDS: &[&str] = &[
    "ls", "pwd", "wc", "head", "tail", "cat", "stat", "file", "which", "type", "echo", "printf",
    "true", ":", "false", "uname", "whoami", "id", "uniq", "cut", "tr", "grep", "egrep", "fgrep",
    "ggrep", "dirname", "basename", "realpath", "readlink", "du", "df", "free", "cal", "sw_vers",
    "system_profiler", "arch", "nproc", "hostname", "nl", "column", "eza", "exa", "tree", "pt",
    "rga", "ripgrep-all", "diff", "cmp", "comm", "paste", "fold", "rev", "tac", "od", "hexdump",
    "xxd", "strings", "shasum", "sha256sum", "sha1sum", "md5", "md5sum", "cksum", "seq", "test",
    "[", "expr", "uptime", "ps", "vm_stat", "lsof", "mdls", "mdfind", "otool", "nm", "size",
    "zcat", "gzcat", "bzcat", "xzcat", "zipinfo", "printenv", "readelf", "objdump", "ldd",
    "pgrep", "pstree", "ss", "jq",
];

fn is_readonly_safe_segment(
    cmd_name: &str,
    args: &[String],
    workspace_root: &Path,
    depth: usize,
) -> bool {
    let Some(base) = normalize_readonly_executable(cmd_name) else {
        return false;
    };
    if ALWAYS_READONLY_CMDS.contains(&base) {
        return true;
    }
    let a0 = args.first().map(String::as_str);
    let a1 = args.get(1).map(String::as_str);
    match base {
        "base64" => !args.iter().any(|a| has_flag_or_eq(a, "--output") || has_short_flag(a, 'o')),
        "top" => {
            args.iter().any(|a| a.starts_with("-l"))
                || (args.iter().any(|a| a == "-b") && args.iter().any(|a| a.starts_with("-n")))
        }
        "diskutil" => matches!((a0, a1), (Some("list" | "info"), _) | (Some("apfs" | "cs"), Some("list"))),
        "ifconfig" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "up" | "down" | "inet" | "inet6" | "delete" | "add" | "alias" | "-alias" | "mtu"
                    | "ether" | "lladdr" | "create" | "destroy" | "media" | "promisc" | "-promisc"
            )
        }),
        "networksetup" => a0.is_some_and(|a| a.starts_with("-list") || a.starts_with("-get")),
        "scutil" => matches!(
            (a0, a1),
            (Some("--dns" | "--proxy" | "--nwi" | "--get"), _) | (Some("--nc"), Some("list"))
        ),
        "xargs" => is_readonly_safe_xargs_args(args, workspace_root, depth),
        "command" => matches!(a0, Some("-v" | "-V")),
        "plutil" => matches!(a0, Some("-lint" | "-p")),
        "defaults" => matches!(a0, Some("read" | "domains")),
        "sysctl" => !args.iter().any(|a| a.starts_with("-w")),
        "lipo" => args.iter().any(|a| matches!(a.as_str(), "-info" | "-detailed_info" | "-archs")),
        "codesign" => {
            !has_any_flag_or_eq(args, &["-s", "--sign", "--remove-signature"])
                && args.iter().any(|a| {
                    matches!(a.as_str(), "-d" | "-dv" | "-dvv" | "--display" | "--verify" | "-v")
                })
        }
        "tar" => is_readonly_safe_tar_args(args),
        "unzip" => args.iter().any(|a| matches!(a.as_str(), "-l" | "-Z" | "-p" | "-t")),
        "cargo" => matches!(a0, Some("--version" | "-V" | "metadata" | "tree" | "pkgid" | "locate-project")),
        "rustc" | "node" | "python" | "python3" | "swift" | "go" | "java" | "javac" | "ruby"
        | "perl" | "php" | "bun" | "uv" | "pip" | "pip3" => {
            matches!(args, [flag] if matches!(flag.as_str(), "-v" | "-V" | "--version" | "version"))
        }
        "npm" | "pnpm" | "yarn" => matches!(a0, Some("-v" | "--version" | "ls" | "list" | "view" | "info" | "outdated")),
        "brew" => matches!(a0, Some("--version" | "-v" | "list" | "ls" | "info" | "leaves" | "deps" | "--prefix")),
        "xcodebuild" => matches!(a0, Some("-version" | "-list" | "-showsdks")),
        "xcrun" => matches!(
            (a0, a1),
            (Some("--version" | "--find" | "--show-sdk-path"), _) | (Some("simctl"), Some("list"))
        ),
        "docker" => matches!(a0, Some("--version" | "version" | "ps" | "images" | "info" | "inspect")),
        "kubectl" => matches!(
            (a0, a1),
            (Some("version" | "get" | "describe" | "api-resources" | "cluster-info"), _)
                | (Some("config"), Some("view" | "get-contexts" | "current-context" | "get-clusters"))
        ),
        "gh" => matches!(
            (a0, a1),
            (Some("--version" | "version"), _)
                | (Some("auth"), Some("status"))
                | (Some("pr" | "issue" | "release" | "run"), Some("list" | "view" | "status" | "checks" | "diff"))
                | (Some("repo"), Some("view" | "list"))
        ),
        "bat" | "batcat" | "ag" | "ack" => !has_any_flag_or_eq(args, &["--pager"]),
        "bash" | "zsh" | "sh" => {
            !has_any_flag_or_eq(args, &["--rcfile", "--init-file"])
                && extract_shell_c_script(args).is_some_and(|script| {
                    is_readonly_safe_shell_command_with_depth(script, workspace_root, depth + 1)
                })
        }
        "cd" => is_readonly_safe_cd_args(args, workspace_root),
        "sed" | "gsed" => is_readonly_safe_sed_args(args),
        "awk" | "gawk" => is_readonly_safe_awk_args(args),
        "date" => !has_any_flag_or_eq(args, &["-s", "--set"]),
        "env" => is_readonly_safe_env_args(args, workspace_root, depth),
        "sort" => !args.iter().any(|a| {
            has_flag_or_eq(a, "--output")
                || has_flag_or_eq(a, "--compress-program")
                || has_short_flag(a, 'o')
        }),
        "rg" => !has_any_flag_or_eq(args, &["--pre", "--pre-glob"]),
        "fd" | "fdfind" => !has_any_flag_or_eq(args, &["-x", "-X", "--exec", "--exec-batch"]),
        "find" | "gfind" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete" | "-fls" | "-fprint" | "-fprint0" | "-fprintf"
            )
        }),
        "git" => is_readonly_safe_git_args(args, workspace_root),
        _ => false,
    }
}

fn is_readonly_safe_tar_args(args: &[String]) -> bool {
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
            // Allowlist safe read-only long flags; reject --checkpoint-action, --to-command, etc.
            match opt {
                "--verbose" | "--gzip" | "--gunzip" | "--ungzip" | "--bzip2" | "--xz" | "--zstd"
                | "--auto-compress" | "--utc" | "--full-time" | "--numeric-owner"
                | "--ignore-zeros" => {}
                "--file" | "--directory" | "--exclude" => expects_value = !arg.contains('='),
                _ => return false,
            }
        } else if arg.starts_with('-') || idx == 0 {
            let flags = arg.strip_prefix('-').unwrap_or(arg.as_str());
            if flags.is_empty() {
                return false;
            }
            for ch in flags.chars() {
                match ch {
                    't' => has_list = true,
                    'v' | 'z' | 'j' | 'J' | 'a' | 'i' | 'k' | 'm' | 'p' => {}
                    'f' | 'C' => {
                        expects_value = flags.ends_with(ch);
                        break;
                    }
                    _ => return false,
                }
            }
        }
    }
    has_list
}

fn is_readonly_safe_xargs_args(args: &[String], workspace_root: &Path, depth: usize) -> bool {
    if depth >= MAX_READONLY_SHELL_DEPTH {
        return false;
    }
    const ATTACHED_PREFIXES: &[&str] = &[
        "-n", "-L", "-P", "-I", "-d", "-s", "--max-args=", "--max-lines=", "--max-procs=",
        "--replace=", "--delimiter=",
    ];
    let mut i = 0;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            i += 1;
            break;
        }
        if matches!(a, "-0" | "-r" | "-t" | "-x" | "--null" | "--no-run-if-empty") {
            i += 1;
        } else if matches!(a, "-n" | "-L" | "-P" | "-I" | "-J" | "-d" | "-s" | "-E") {
            if args.get(i + 1).is_none() {
                return false;
            }
            i += 2;
        } else if ATTACHED_PREFIXES.iter().any(|p| a.starts_with(p)) {
            i += 1;
        } else if a.starts_with('-') {
            return false;
        } else {
            break;
        }
    }
    let Some(target_cmd) = args.get(i).map(String::as_str) else {
        return true; // Bare `xargs` defaults to `echo`.
    };
    let Some(base) = normalize_readonly_executable(target_cmd) else {
        return false;
    };
    !matches!(base, "bash" | "sh" | "zsh" | "cd" | "xargs")
        && is_readonly_safe_segment(target_cmd, &args[i + 1..], workspace_root, depth + 1)
}

fn is_readonly_safe_cd_args(args: &[String], workspace_root: &Path) -> bool {
    let mut target: Option<&str> = None;
    let mut i = 0;
    while let Some(a) = args.get(i).map(String::as_str) {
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
    target.is_some_and(|dir| is_within_ws(workspace_root, dir))
}

fn is_readonly_safe_env_args(args: &[String], workspace_root: &Path, depth: usize) -> bool {
    if args.is_empty() {
        return true;
    }
    if depth >= MAX_READONLY_SHELL_DEPTH {
        return false;
    }
    let mut i = 0;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            i += 1;
            break;
        }
        if is_benign_readonly_env_assignment(a) {
            i += 1;
        } else if a.starts_with('-') || a.contains('=') {
            return false;
        } else {
            break;
        }
    }
    let Some(target_cmd) = args.get(i).map(String::as_str) else {
        return false;
    };
    let Some(base) = normalize_readonly_executable(target_cmd) else {
        return false;
    };
    !matches!(base, "env" | "sudo")
        && is_readonly_safe_segment(target_cmd, &args[i + 1..], workspace_root, depth + 1)
}

/// Scan an unescaped `delim`-terminated span starting at `start`, returning the byte index just
/// after the closing `delim` (or `None` if unclosed).
fn scan_escaped_delim_bytes(bytes: &[u8], mut i: usize, delim: u8) -> Option<usize> {
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == delim {
            return Some(i);
        }
    }
    None
}

fn is_safe_sed_single_address(addr: &str) -> bool {
    let a = addr.trim();
    if a.is_empty() {
        return false;
    }
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if a == "$" || all_digits(a) {
        return true;
    }
    if let Some(rest) = a.strip_prefix('+') {
        return all_digits(rest);
    }
    if let Some((lhs, rhs)) = a.split_once('~') {
        return all_digits(lhs) && all_digits(rhs);
    }
    a.starts_with('/')
        && a.ends_with('/')
        && a.len() >= 2
        && scan_escaped_delim_bytes(a.as_bytes(), 1, b'/') == Some(a.len())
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
    let bytes = p.as_bytes();
    let mut i = 0;
    let mut comma_pos = None;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            let Some(next) = scan_escaped_delim_bytes(bytes, i + 1, b'/') else {
                return false;
            };
            i = next;
        } else if bytes[i] == b',' {
            if comma_pos.is_some() {
                return false;
            }
            comma_pos = Some(i);
            i += 1;
        } else {
            i += 1;
        }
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
        let b = bytes[i];
        if b == b'/' {
            i = scan_escaped_delim_bytes(bytes, i + 1, b'/')?;
            continue;
        }
        // Detect `s<delim>...<delim>...<delim>` substitution outside regex addresses.
        if b == b's' && i + 1 < bytes.len() {
            let prev_ok = i == start
                || matches!(bytes[i - 1], b' ' | b'\t' | b'/' | b'$' | b'!' | b'0'..=b'9');
            let delim = bytes[i + 1];
            if prev_ok && !delim.is_ascii_whitespace() && delim != b'\\' && delim != b';' {
                let after_pat = scan_escaped_delim_bytes(bytes, i + 2, delim)?;
                i = scan_escaped_delim_bytes(bytes, after_pat, delim)?;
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
        } else {
            i += 1;
        }
    }
    let tail = expr[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    (!out.is_empty()).then_some(out)
}

fn split_sed_substitution(expr: &str) -> Option<(&str, &str)> {
    if let Some(rest) = expr.strip_prefix('s') {
        return Some(("", rest));
    }
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' {
            i = scan_escaped_delim_bytes(bytes, i + 1, b'/')?;
        } else if bytes[i] == b's' {
            let prefix = &expr[..i];
            return is_safe_sed_address_prefix(prefix).then_some((prefix, &expr[i + 1..]));
        } else {
            i += 1;
        }
    }
    None
}

fn is_safe_sed_single_expr(expr: &str) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return false;
    }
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
        for ch in chars {
            if delim_count < 2 {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == delim {
                    delim_count += 1;
                }
            } else if !matches!(ch, 'g' | 'i' | 'I' | 'p' | '0'..='9') {
                // Only harmless substitution flags (never w, W, e, or `;` chains).
                return false;
            }
        }
        return delim_count == 2;
    }
    // Allow range/pattern print, delete, quit filters (`p`, `d`, `q`), rejecting write/exec/read.
    let last = trimmed.chars().last().unwrap_or('\0');
    matches!(last, 'p' | 'd' | 'q')
        && is_safe_sed_address_prefix(&trimmed[..trimmed.len() - last.len_utf8()])
}

fn is_safe_sed_expr(expr: &str) -> bool {
    split_sed_expressions(expr).is_some_and(|parts| parts.into_iter().all(is_safe_sed_single_expr))
}

fn is_readonly_safe_sed_args(args: &[String]) -> bool {
    let mut saw_n = false;
    let mut saw_expr = false;
    let mut i = 0;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            break;
        }
        if matches!(a, "-n" | "--quiet" | "--silent" | "-En" | "-nE" | "-rn" | "-nr") {
            saw_n = true;
            i += 1;
        } else if matches!(a, "-E" | "-r" | "--regexp-extended") {
            i += 1;
        } else if matches!(a, "-e" | "--expression") {
            if !args.get(i + 1).is_some_and(|e| is_safe_sed_expr(e)) {
                return false;
            }
            saw_expr = true;
            i += 2;
        } else if let Some(expr) = a.strip_prefix("--expression=") {
            if !is_safe_sed_expr(expr) {
                return false;
            }
            saw_expr = true;
            i += 1;
        } else if a.starts_with('-') {
            // Reject `-i`, `--in-place`, `-f`, `--file`, and combined/unknown flags.
            return false;
        } else {
            if !saw_expr {
                if !is_safe_sed_expr(a) {
                    return false;
                }
                saw_expr = true;
            }
            i += 1;
        }
    }
    saw_expr || saw_n
}

fn is_readonly_safe_awk_args(args: &[String]) -> bool {
    let mut i = 0;
    let mut program: Option<&str> = None;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            program = program.or_else(|| args.get(i + 1).map(String::as_str));
            break;
        }
        if matches!(a, "-F" | "--field-separator" | "-v" | "--assign") {
            if args.get(i + 1).is_none() {
                return false;
            }
            i += 2;
        } else if a.starts_with("-F")
            || a.starts_with("--field-separator=")
            || a.starts_with("--assign=")
        {
            i += 1;
        } else if a.starts_with('-') {
            return false;
        } else {
            program.get_or_insert(a);
            i += 1;
        }
    }
    let Some(prog) = program.filter(|p| !p.trim().is_empty()) else {
        return false;
    };
    let lower_full = prog.to_ascii_lowercase();
    if ["@load", "@include", "/dev/tcp", "/dev/udp", "/inet/"]
        .iter()
        .any(|f| lower_full.contains(f))
    {
        return false;
    }
    // Strip string literals, regex literals, and comments so literals don't cause false positives,
    // while rejecting unquoted `|`, `>>`, backticks, `print ... > ...`, and `system`/`getline`/`close`/`fflush`.
    let chars: Vec<char> = prog.chars().collect();
    let mut stripped = String::with_capacity(prog.len());
    let mut idx = 0usize;
    let mut prev_sig: Option<char> = None;
    while idx < chars.len() {
        let ch = chars[idx];
        if ch == '#' {
            while idx < chars.len() && chars[idx] != '\n' {
                idx += 1;
            }
            continue;
        }
        if ch == '"' {
            idx += 1;
            let mut closed = false;
            while idx < chars.len() {
                if chars[idx] == '\\' {
                    idx += 2;
                } else if chars[idx] == '"' {
                    idx += 1;
                    closed = true;
                    break;
                } else {
                    idx += 1;
                }
            }
            if !closed {
                return false;
            }
            stripped.push(' ');
            prev_sig = Some('"');
            continue;
        }
        if ch == '/'
            && prev_sig.is_none_or(|p| {
                matches!(p, '(' | '{' | ';' | ',' | '~' | '!' | '&' | '|' | '?' | ':' | '=' | '\n')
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
        if ch == '`' || (ch == '>' && chars.get(idx + 1) == Some(&'>')) {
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
    if lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|ident| matches!(ident, "system" | "getline" | "close" | "fflush"))
    {
        return false;
    }
    !lower.split(|c| matches!(c, ';' | '\n' | '{' | '}')).any(|stmt| {
        let s = stmt.trim();
        let is_print = s == "print"
            || ["print ", "print\t", "print(", "printf ", "printf\t", "printf("]
                .iter()
                .any(|p| s.starts_with(p));
        is_print && has_top_level_gt(s)
    })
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
    match key.as_str() {
        "core.quotepath" => {
            matches!(val.to_ascii_lowercase().as_str(), "true" | "false" | "on" | "off" | "0" | "1")
        }
        "core.pager" => matches!(val, "cat" | "" | "/bin/cat"),
        _ => false,
    }
}

/// Shared read-only flag validator for `git branch` and `git tag` listing invocations.
fn is_readonly_git_ref_list(
    sub_args: &[String],
    forbidden_exact_or_eq: &[&str],
    forbidden_short_chars: &[char],
    list_long_flags: &[&str],
    list_short_chars: &[char],
    value_flags: &[&str],
) -> bool {
    let mut has_list_flag = false;
    let mut has_positional = false;
    let mut skip_next = false;
    for a in sub_args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = a.as_str();
        if forbidden_exact_or_eq.iter().any(|f| has_flag_or_eq(s, f)) {
            return false;
        }
        if value_flags.contains(&s) {
            skip_next = true;
        } else if s.starts_with('-') && !s.starts_with("--") {
            if s[1..].chars().any(|c| forbidden_short_chars.contains(&c)) {
                return false;
            }
            if s[1..].chars().any(|c| list_short_chars.contains(&c)) {
                has_list_flag = true;
            }
        } else if list_long_flags.contains(&s) {
            has_list_flag = true;
        } else if !s.starts_with('-') {
            has_positional = true;
        }
    }
    !has_positional || has_list_flag
}

fn is_readonly_safe_git_args(args: &[String], workspace_root: &Path) -> bool {
    const SAFE_GIT_SUBCMDS: &[&str] = &[
        "version", "status", "log", "diff", "show", "rev-parse", "rev-list", "describe",
        "shortlog", "blame", "ls-files", "ls-tree", "merge-base", "merge-tree", "cat-file",
        "for-each-ref", "show-ref", "name-rev", "check-ignore", "diff-tree", "diff-files",
        "diff-index", "count-objects", "var",
    ];
    if matches!(args, [flag] if matches!(flag.as_str(), "--version" | "-v")) {
        return true;
    }
    let mut i = 0;
    while let Some(arg) = args.get(i).map(String::as_str).filter(|a| a.starts_with('-')) {
        if arg == "-c" {
            if !args.get(i + 1).is_some_and(|kv| is_safe_git_config_override(kv)) {
                return false;
            }
            i += 2;
        } else if let Some(kv) = arg.strip_prefix("-c") {
            if !is_safe_git_config_override(kv) {
                return false;
            }
            i += 1;
        } else if arg == "-C" {
            if !args.get(i + 1).is_some_and(|dir| is_within_ws(workspace_root, dir)) {
                return false;
            }
            i += 2;
        } else if let Some(dir) = arg.strip_prefix("-C") {
            if dir.is_empty() || !is_within_ws(workspace_root, dir) {
                return false;
            }
            i += 1;
        } else if matches!(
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
        } else {
            return false;
        }
    }
    let Some(subcmd) = args.get(i).map(String::as_str) else {
        return false;
    };
    let sub_args = &args[i + 1..];
    if has_any_flag_or_eq(sub_args, &["--output", "--ext-diff", "--git-dir", "--work-tree"]) {
        return false;
    }
    if SAFE_GIT_SUBCMDS.contains(&subcmd) {
        return true;
    }
    let s0 = sub_args.first().map(String::as_str);
    match subcmd {
        "worktree" => s0 == Some("list"),
        "reflog" => !sub_args.iter().any(|a| matches!(a.as_str(), "expire" | "delete" | "exists")),
        "submodule" => matches!(s0, Some("status" | "summary")),
        "notes" | "stash" => matches!(s0, Some("list" | "show")),
        "grep" => !sub_args
            .iter()
            .any(|a| a.starts_with("-O") || has_flag_or_eq(a, "--open-files-in-pager")),
        "symbolic-ref" => {
            !sub_args.iter().any(|a| matches!(a.as_str(), "-d" | "--delete"))
                && sub_args.iter().filter(|a| !a.starts_with('-')).count() <= 1
        }
        "config" => {
            let has_write = sub_args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--unset" | "--unset-all" | "--add" | "--replace-all" | "--remove-section"
                        | "--rename-section" | "--edit" | "-e" | "set" | "unset" | "remove-section"
                        | "rename-section" | "edit"
                )
            });
            if has_write {
                return false;
            }
            if sub_args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--get" | "--get-all" | "--get-regexp" | "--list" | "-l" | "list" | "get"
                )
            }) {
                return true;
            }
            let (mut positional, mut skip_next) = (0usize, false);
            for a in sub_args {
                if skip_next {
                    skip_next = false;
                } else if matches!(a.as_str(), "-f" | "--file" | "--blob" | "--type" | "--default") {
                    skip_next = true;
                } else if !a.starts_with('-') {
                    positional += 1;
                }
            }
            positional == 1
        }
        "branch" => is_readonly_git_ref_list(
            sub_args,
            &[
                "--delete", "--move", "--copy", "--force", "--set-upstream-to", "--unset-upstream",
                "--edit-description",
            ],
            &['d', 'D', 'm', 'M', 'c', 'C', 'f'],
            &["--list"],
            &['l'],
            &["--contains", "--no-contains", "--merged", "--no-merged", "--points-at", "--sort", "--format"],
        ),
        "tag" => is_readonly_git_ref_list(
            sub_args,
            &["--delete", "--annotate", "--force", "--sign", "--local-user", "--message"],
            &['d', 'a', 'f', 's', 'u', 'm'],
            &["--list", "--verify"],
            &['l', 'v'],
            &["-n", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at", "--sort", "--format"],
        ),
        "remote" => !sub_args.iter().any(|a| {
            matches!(
                a.as_str(),
                "add" | "remove" | "rm" | "set-url" | "rename" | "set-head" | "set-branches" | "prune" | "update"
            )
        }),
        _ => false,
    }
}

/// Returns true when a tool call performs an outbound external send/mutation over the network.
pub fn is_external_send(spec: &ToolSpec, args: &Value) -> bool {
    let tool_name = spec.schema.name.as_str();
    if is_read_only_multi_action_tool(tool_name, args) {
        return false;
    }
    let action = arg_action_lc(args);
    let method = arg_str(args, "method").unwrap_or("").to_ascii_lowercase();
    if tool_name == "messaging_manage" && matches!(action.as_str(), "send" | "create") {
        return true;
    }
    spec.domain == CapabilityDomain::Network
        && (matches!(
            action.as_str(),
            "send" | "create" | "post" | "put" | "patch" | "delete" | "publish" | "upload" | "webhook"
        ) || matches!(method.as_str(), "post" | "put" | "patch" | "delete")
            || (!spec.read_only
                && !matches!(action.as_str(), "list" | "get" | "status" | "find" | "search")))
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

fn canonical_ws_string(workspace_root: &Path) -> String {
    std::fs::canonicalize(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf())
        .display()
        .to_string()
}

impl DurablePermissionGrant {
    pub fn for_approval(
        session_id: Option<String>,
        workspace_root: &Path,
        tool_name: &str,
        resource_pattern: Option<String>,
    ) -> Self {
        let canonical_ws = canonical_ws_string(workspace_root);
        let scope_key = session_id.as_deref().unwrap_or("workspace");
        let res_key = resource_pattern.as_deref().unwrap_or("*");
        let raw_id = format!("{scope_key}|{canonical_ws}|{tool_name}|{res_key}");
        Self {
            id: format!("grant_{}", &sha256_hex(raw_id.as_bytes())[..16]),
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
    store.put_module_record(
        "permission_grant",
        &grant.id,
        &StoredPermissionGrant {
            grant: grant.clone(),
            explicitly_approved: true,
        },
    )
}

/// Load all active durable permission grants applicable to `(session_id, workspace_root)`.
pub fn load_active_permission_grants(
    store: &Store,
    session_id: &str,
    workspace_root: &Path,
) -> Vec<DurablePermissionGrant> {
    let canonical_ws = canonical_ws_string(workspace_root);
    store
        .list_module_records::<StoredPermissionGrantRecord>("permission_grant")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| match record {
            StoredPermissionGrantRecord::Durable(stored)
                if stored.explicitly_approved || stored.grant.session_id.is_none() =>
            {
                Some(stored.grant)
            }
            _ => None,
        })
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
    (resources.len() == 1 && resources[0] != tool_name).then(|| escape_glob_literal(&resources[0]))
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
    if extract_file_paths(tool, args, workspace).iter().any(|p| {
        is_sensitive_path_in_workspace(p, workspace, tool).is_some()
            || is_protected_workspace_meta_path(Path::new(p), workspace).is_some()
    }) {
        return Ok(());
    }
    let persist_one = |res: String| {
        let grant = DurablePermissionGrant::for_approval(
            Some(session_id.to_owned()),
            workspace,
            tool,
            Some(res),
        );
        persist_permission_grant(store, &grant)
    };
    if let Some(resource) = primary_resource_pattern(tool, args, workspace) {
        persist_one(resource)?;
    } else if matches!(tool, "apply_patch" | "move_file") {
        let mut seen = std::collections::HashSet::new();
        for res in extract_resources(tool, args, workspace) {
            if res != tool && seen.insert(res.clone()) {
                persist_one(escape_glob_literal(&res))?;
            }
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
        let mut sources = Vec::new();
        // 1. Project settings (ONLY if workspace is explicitly trusted!)
        if workspace_trusted {
            sources.push((workspace_root.join(".nola/settings.json"), RuleScope::Project));
            sources.push((
                workspace_root.join(".nola/settings.local.json"),
                RuleScope::ProjectLocal,
            ));
        }
        // 2. User settings (~/.nola/settings.json)
        if let Some(home) = user_home {
            sources.push((home.join(".nola/settings.json"), RuleScope::User));
        }
        for (path, scope) in sources {
            match read_settings_file(&path) {
                Ok(Some(sf)) => {
                    if let Some(p) = sf.permission_profile {
                        profile = p;
                    }
                    rules.extend(sf.rules.into_iter().map(|r| PermissionRule {
                        scope,
                        action: r.action,
                        tool_pattern: r.tool_pattern,
                        resource_pattern: r.resource_pattern,
                    }));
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
        let decide = |action: PermissionAction, reason: String| PermissionDecision {
            action,
            reason,
            domain,
        };

        // Hard network policy check
        if domain == CapabilityDomain::Network && !self.network_allowed {
            return decide(
                PermissionAction::Deny,
                "network policy forbids outbound network tools".into(),
            );
        }

        let raw_action = args.get("action").and_then(Value::as_str).unwrap_or("");
        let is_git_read_only = tool_name == "git"
            && matches!(raw_action, "status" | "diff" | "log" | "show" | "blame" | "worktree_list");
        let is_git_worktree_write = tool_name == "git"
            && matches!(raw_action, "worktree_create" | "worktree_remove" | "worktree_integrate");
        let is_safe_subagent_delegation =
            matches!(tool_name, "spawn_agent" | "delegate_expert") && !arg_bool(args, "worktree");
        let is_read_only_action = is_read_only_multi_action_tool(tool_name, args);
        let is_reversible_coordination = is_reversible_internal_action(tool_name, args);
        let is_dry_run_preview =
            matches!(tool_name, "write_file" | "edit_file") && arg_bool(args, "dry_run");
        let is_shell_tool = matches!(tool_name, "bash" | "pty_exec");
        let shell_cmd = is_shell_tool
            .then(|| args.get("command").and_then(Value::as_str))
            .flatten();

        let resources = extract_resources(tool_name, args, workspace_root);
        let file_paths = extract_file_paths(tool_name, args, workspace_root);
        let sensitive_reason = file_paths
            .iter()
            .find_map(|p| is_sensitive_path_in_workspace(p, workspace_root, tool_name))
            .or_else(|| shell_cmd.and_then(bash_command_sensitive_reason));
        let cwd_within_workspace = arg_str(args, "cwd")
            .is_none_or(|cwd| is_within_ws(workspace_root, cwd));
        let is_pty_exec_action = tool_name == "bash"
            || (tool_name == "pty_exec"
                && arg_str(args, "action").unwrap_or("exec").eq_ignore_ascii_case("exec"));
        let require_escalated = is_shell_tool
            && (arg_bool(args, "require_escalated") || arg_bool(args, "escalate"));
        let dangerous_shell_reason = shell_cmd.and_then(dangerous_shell_command_reason);
        let is_readonly_safe_shell = is_pty_exec_action
            && !require_escalated
            && sensitive_reason.is_none()
            && dangerous_shell_reason.is_none()
            && cwd_within_workspace
            && shell_cmd.is_some_and(|cmd| is_readonly_safe_shell_command(cmd, workspace_root));

        let is_builtin_safe_tool = matches!(
            tool_name,
            "code_exec"
                | "propose_agent_plan"
                | "update_agent_todos"
                | "request_user_input"
                | "render_ui_surface"
                | "delete_ui_surface"
        );
        let is_plan_mode_allowed = spec.read_only
            || is_git_read_only
            || is_read_only_action
            || is_dry_run_preview
            || is_readonly_safe_shell
            || is_safe_subagent_delegation
            || is_builtin_safe_tool;
        let external_send = is_external_send(spec, args);

        // Plan Mode gate: blocks all mutating/write/exec tools until plan approval or disable.
        if self.plan_mode && (!is_plan_mode_allowed || external_send) {
            return decide(
                PermissionAction::Deny,
                format!(
                    "Plan Mode is active: mutating/execution tool '{tool_name}' is blocked until the plan is approved (approve_agent_plan) or Plan Mode is disabled"
                ),
            );
        }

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
                .and_then(Value::as_str)
                .unwrap_or("");
            return match nola_tools::resolve_and_validate_workspace_path(raw, workspace_root) {
                Ok(target) => {
                    let target_display = target.display().to_string();
                    if path_within_workspace(workspace_root, &target) {
                        decide(
                            PermissionAction::Allow,
                            format!(
                                "target workspace '{target_display}' is already within the active workspace"
                            ),
                        )
                    } else if self.profile == PermissionProfile::AllowAll {
                        decide(
                            PermissionAction::Allow,
                            format!("allow_all profile allows switching workspace to '{target_display}'"),
                        )
                    } else {
                        decide(
                            PermissionAction::Ask,
                            format!(
                                "Switch active workspace to '{target_display}' (grants read/write access inside this directory)"
                            ),
                        )
                    }
                }
                Err(err) => decide(PermissionAction::Deny, err),
            };
        }

        // Explicit rules: highest scope wins; within same scope Deny > Ask > Allow!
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
            if matched.is_none_or(|prev| {
                rule.scope > prev.scope
                    || (rule.scope == prev.scope
                        && action_strictness(rule.action) > action_strictness(prev.action))
            }) {
                matched = Some(rule);
            }
        }
        // Multi-resource Allow coverage (e.g., per-path durable grants for `apply_patch` / `move_file`).
        let mut multi_resource_allow: Option<(RuleScope, &str)> = None;
        if resources.len() > 1 {
            let mut min_scope: Option<RuleScope> = None;
            let mut sample_pat = tool_name;
            let covered_all = resources.iter().all(|res| {
                let Some(r) = self
                    .rules
                    .iter()
                    .filter(|r| {
                        r.action == PermissionAction::Allow
                            && tool_matches(&r.tool_pattern, tool_name, domain)
                            && r.resource_pattern
                                .as_deref()
                                .is_none_or(|rp| rule_matches_resource(r, rp, res))
                    })
                    .max_by_key(|r| r.scope)
                else {
                    return false;
                };
                sample_pat = r.tool_pattern.as_str();
                min_scope = Some(min_scope.map_or(r.scope, |prev| prev.min(r.scope)));
                true
            });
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

        // Security invariant: enforce workspace boundary BEFORE Project/ProjectLocal Allow rules.
        if requires_write_boundary {
            if write_paths.is_empty() && tool_name != "workspace_checkpoint" {
                return decide(
                    PermissionAction::Deny,
                    format!("unable to determine target path(s) for write tool '{tool_name}'"),
                );
            }
            let explicit_deny = matched.is_some_and(|r| r.action == PermissionAction::Deny);
            if !explicit_deny {
                let explicit_user_override = matched.is_some_and(|r| {
                    r.action == PermissionAction::Allow
                        && matches!(r.scope, RuleScope::User | RuleScope::CliOverride)
                }) || multi_resource_allow
                    .is_some_and(|(s, _)| matches!(s, RuleScope::User | RuleScope::CliOverride));
                if !explicit_user_override && self.profile != PermissionProfile::AllowAll {
                    if let Some(target) = write_paths
                        .iter()
                        .find(|t| !path_within_workspace(workspace_root, t))
                    {
                        return decide(
                            PermissionAction::Deny,
                            format!("write target '{}' escapes workspace boundary", target.display()),
                        );
                    }
                }
            }
        }

        let has_high_risk_guard = sensitive_reason.is_some()
            || protected_meta_reason.is_some()
            || dangerous_shell_reason.is_some()
            || require_escalated
            || external_send;
        let is_project_allow_blocked = |scope: RuleScope, action: PermissionAction| {
            action == PermissionAction::Allow
                && !matches!(scope, RuleScope::User | RuleScope::CliOverride)
                && self.profile != PermissionProfile::AllowAll
                && has_high_risk_guard
        };

        if let Some((scope, pat)) = multi_resource_allow {
            if !is_project_allow_blocked(scope, PermissionAction::Allow) {
                return decide(
                    PermissionAction::Allow,
                    format!("matched {:?} rule for '{}'", scope, pat),
                );
            }
        }
        if let Some(rule) = matched {
            if !is_project_allow_blocked(rule.scope, rule.action) {
                return decide(
                    rule.action,
                    format!("matched {:?} rule for '{}'", rule.scope, rule.tool_pattern),
                );
            }
        }

        // High-risk guards (require approval unless AllowAll or User/CliOverride Allow above).
        if self.profile != PermissionProfile::AllowAll {
            if let Some(reason) = protected_meta_reason {
                return decide(
                    PermissionAction::Ask,
                    format!("modifying protected workspace metadata '{reason}' requires approval"),
                );
            }
            if let Some(reason) = sensitive_reason {
                let kind = if spec.read_only
                    || is_git_read_only
                    || domain == CapabilityDomain::FilesRead
                {
                    "read"
                } else {
                    "access"
                };
                return decide(
                    PermissionAction::Ask,
                    format!("sensitive file {kind} requires confirmation: {reason}"),
                );
            }
            if external_send {
                return decide(
                    PermissionAction::Ask,
                    format!("outbound external send via '{tool_name}' requires confirmation"),
                );
            }
            if let Some(reason) = dangerous_shell_reason {
                return decide(
                    PermissionAction::Ask,
                    format!("dangerous shell command ({reason}) requires approval"),
                );
            }
            if require_escalated {
                return decide(
                    PermissionAction::Ask,
                    "command requested execution outside workspace sandbox".into(),
                );
            }
        }

        if is_plan_mode_allowed || is_reversible_coordination {
            return decide(
                PermissionAction::Allow,
                "read-only or reversible non-destructive tool allowed".into(),
            );
        }

        // Creating a brand-new non-sensitive file within the workspace is allowed under Cautious.
        let is_pure_new_file_write = match tool_name {
            "write_file" | "append_file" => true,
            "apply_patch" => args
                .get("patch")
                .and_then(Value::as_str)
                .is_some_and(is_apply_patch_pure_creation),
            _ => false,
        };
        if is_pure_new_file_write
            && !write_paths.is_empty()
            && write_paths.iter().all(|t| t.symlink_metadata().is_err())
        {
            return decide(
                PermissionAction::Allow,
                format!(
                    "creating new non-sensitive file within workspace via {tool_name} allowed under cautious profile"
                ),
            );
        }

        match self.profile {
            PermissionProfile::AllowAll => decide(PermissionAction::Allow, "allow_all profile".into()),
            PermissionProfile::Cautious => decide(
                PermissionAction::Ask,
                if matches!(tool_name, "write_file" | "append_file") {
                    format!("cautious profile requires approval to overwrite existing file via {tool_name}")
                } else {
                    format!("cautious profile requires approval for {tool_name}")
                },
            ),
            PermissionProfile::WorkspaceAuto => {
                if tool_name == "delete_file" {
                    return decide(
                        PermissionAction::Ask,
                        "workspace_auto profile requires approval for delete_file".into(),
                    );
                }
                if tool_name == "computer" {
                    return decide(
                        PermissionAction::Ask,
                        "workspace_auto profile requires approval for desktop control via computer".into(),
                    );
                }
                if is_shell_tool && !cwd_within_workspace {
                    return decide(
                        PermissionAction::Ask,
                        format!("workspace_auto profile requires approval for {tool_name} outside workspace"),
                    );
                }
                if domain == CapabilityDomain::Mcp
                    || tool_name.starts_with("mcp__")
                    || tool_name.starts_with("mcp_")
                {
                    return decide(
                        PermissionAction::Ask,
                        format!("workspace_auto profile requires approval for mutating MCP tool {tool_name}"),
                    );
                }
                if domain == CapabilityDomain::Network {
                    return decide(
                        PermissionAction::Ask,
                        format!("workspace_auto profile requires approval for network tool {tool_name}"),
                    );
                }
                if matches!(
                    tool_name,
                    "write_file" | "edit_file" | "apply_patch" | "append_file" | "move_file"
                        | "notebook" | "workspace_checkpoint"
                ) {
                    return decide(
                        PermissionAction::Allow,
                        format!("workspace_auto profile allows in-workspace edit via {tool_name}"),
                    );
                }
                if is_shell_tool {
                    return decide(
                        PermissionAction::Allow,
                        format!("workspace_auto profile allows sandboxed shell execution via {tool_name}"),
                    );
                }
                if tool_name == "git" {
                    let action = arg_action_lc(args);
                    if arg_bool(args, "force")
                        || arg_bool(args, "hard")
                        || matches!(action.as_str(), "push" | "reset" | "clean")
                    {
                        return decide(
                            PermissionAction::Ask,
                            format!("workspace_auto profile requires approval for destructive git action '{action}'"),
                        );
                    }
                    return decide(
                        PermissionAction::Allow,
                        format!("workspace_auto profile allows in-workspace git action '{action}'"),
                    );
                }
                decide(
                    PermissionAction::Ask,
                    format!("workspace_auto profile requires approval for {tool_name}"),
                )
            }
        }
    }
}

/// Returns true for read-only actions on multi-action tools (list/read/search/inspect/diagnostics)
/// that do not mutate files, system state, or external services.
fn is_read_only_multi_action_tool(tool_name: &str, args: &Value) -> bool {
    const TABLE: &[(&str, &[&str])] = &[
        ("notebook", &["read"]),
        ("pty_exec", &["list", "read", "screenshot"]),
        ("workspace_checkpoint", &["list", "diff"]),
        ("task_control", &["", "list", "read", "status", "get", "wait"]),
        ("bash_control", &["", "status", "wait"]),
        (
            "data_source_manage",
            &["list", "get", "search", "usage", "touch", "status", "test"],
        ),
        (
            "room_manage",
            &[
                "list_experts", "list_templates", "list_rooms", "get", "get_room", "get_expert",
                "status", "history",
            ],
        ),
        ("github_skill", &["find", "search", "list", "info"]),
        ("skill_manage", &["list", "get", "read", "search", "status", "inspect"]),
        (
            "local_model_manage",
            &[
                "list", "status", "get", "inspect", "info", "search", "hardware", "engine_status",
                "recommend", "download_status", "running", "probe",
            ],
        ),
        (
            "plugin_manage",
            &["list", "status", "get", "inspect", "info", "search", "catalog", "pages"],
        ),
        (
            "browser",
            &[
                "status", "snapshot", "accessibility_snapshot", "console_logs", "network_events",
                "network_body", "inspect_element", "wait_for", "screenshot", "tabs", "list_tabs",
                "get_text", "get_html", "get_url", "get_title", "read",
            ],
        ),
    ];
    const COMPUTER_RO: &[&str] = &[
        "status", "observe", "screenshot", "screenshot_window", "screenshot_element", "zoom",
        "list_displays", "list_windows", "list_apps", "accessibility_snapshot", "read_text",
        "find_text", "element_at", "get_position", "assert_text", "assert_element", "assert_app",
        "assert_window", "wait", "wait_for_element", "wait_for_text", "wait_for_window",
        "wait_for_app",
    ];
    if tool_name == "lsp" {
        return true;
    }
    let action = arg_action_lc(args);
    let act = action.as_str();
    match tool_name {
        "goal_manage" | "sop_manage" | "automation_manage" | "messaging_manage" => matches!(
            act,
            "list" | "ls" | "get" | "read" | "show" | "status" | "inspect" | "history" | "logs"
        ),
        "memory_manage" | "memory" => {
            matches!(act, "list" | "get" | "read" | "search" | "recall" | "query" | "stats")
        }
        "computer" => COMPUTER_RO.contains(&act.strip_prefix("computer_").unwrap_or(act)),
        _ => TABLE
            .iter()
            .find(|(t, _)| *t == tool_name)
            .is_some_and(|(_, acts)| acts.contains(&act)),
    }
}

/// Returns true for reversible internal Nola coordination, local memory/index, or safety snapshot
/// operations that neither overwrite/delete user files nor contact external services.
fn is_reversible_internal_action(tool_name: &str, args: &Value) -> bool {
    let action = arg_action_lc(args);
    let has_non_empty = |keys: &[&str]| keys.iter().any(|k| arg_str(args, k).is_some());
    match tool_name {
        "memory_save" | "codebase_index" | "code_memory_snapshot" | "skill_skip"
        | "goal_complete" | "sop_run_update" => true,
        "workspace_checkpoint" => action == "create",
        "bash_control" => action == "stop" && has_non_empty(&["job_id"]),
        "pty_exec" => action == "close" && has_non_empty(&["session_id", "id"]),
        "task_control" => {
            matches!(action.as_str(), "stop" | "send_message") && has_non_empty(&["task_id", "id"])
        }
        "goal_manage" => {
            matches!(action.as_str(), "create" | "add" | "new" | "update" | "edit" | "resume")
        }
        "sop_manage" => matches!(action.as_str(), "create" | "add" | "new"),
        _ => false,
    }
}

fn read_settings_file(path: &Path) -> Result<Option<SettingsFile>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("failed to read settings file '{}': {e}", path.display())),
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
    if matches!(p, "bash" | "pty_exec" | "process") && domain == CapabilityDomain::Process {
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
    // Enforce strict MCP server-name boundaries (`mcp__<srv>__<tool>` and `mcp_<srv>_<tool>`).
    for (prefix, sep) in [("mcp__", "__"), ("mcp_", "_")] {
        if let Some(rest_p) = p.strip_prefix(prefix) {
            if rest_p != "*" && !rest_p.contains(sep) {
                return false;
            }
            if let Some((pat_srv, pat_tool)) = rest_p.split_once(sep) {
                return tool_name
                    .strip_prefix(prefix)
                    .and_then(|rest_t| rest_t.split_once(sep))
                    .is_some_and(|(tool_srv, tool_fn)| {
                        glob_matches(pat_srv, tool_srv) && glob_matches(pat_tool, tool_fn)
                    });
            }
            break;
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
fn bash_prefix_matches(raw_prefix: &str, candidate: &str) -> bool {
    let (prefix, cmd) = (raw_prefix.trim(), candidate.trim());
    if prefix.is_empty()
        || cmd.is_empty()
        || cmd.contains('\0')
        || dangerous_shell_command_reason(cmd).is_some()
        || bash_command_sensitive_reason(cmd).is_some()
        || !ShellLexer::is_simple_command(cmd)
    {
        return false;
    }
    cmd == prefix
        || cmd
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_apply_patch_pure_creation(patch: &str) -> bool {
    let (mut saw_create, mut saw_non_create, mut prev_was_dev_null) = (false, false, false);
    for line in patch.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("*** Add File: ") {
            saw_create = true;
            prev_was_dev_null = false;
        } else if ["*** Update File: ", "*** Delete File: ", "*** Move to: "]
            .iter()
            .any(|p| trimmed.starts_with(p))
        {
            saw_non_create = true;
            prev_was_dev_null = false;
        } else if let Some(rest) = line.strip_prefix("--- ") {
            let unquoted = unquote_diff_path(rest.split('\t').next().unwrap_or(rest).trim());
            prev_was_dev_null = unquoted == "/dev/null";
            saw_non_create |= !prev_was_dev_null;
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let unquoted = unquote_diff_path(rest.split('\t').next().unwrap_or(rest).trim());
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
    let joined = if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) };
    canonicalize_nearest_ancestor(&joined)
}

fn unquote_diff_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return trimmed.to_string();
    };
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
}

fn extract_patch_raw_paths(patch: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in patch.lines() {
        let trimmed = line.trim();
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
        let Some(rest) = line.strip_prefix("+++ ").or_else(|| line.strip_prefix("--- ")) else {
            continue;
        };
        let unquoted = unquote_diff_path(rest.split('\t').next().unwrap_or(rest).trim());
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

fn iter_arg_paths<'a>(args: &'a Value, keys: &'a [&'a str]) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    for &key in keys {
        if let Some(p) = arg_str(args, key) {
            out.push((key, p));
        }
    }
    if let Some(arr) = args.get("paths").and_then(Value::as_array) {
        for item in arr {
            if let Some(p) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                out.push(("paths", p));
            }
        }
    }
    out
}

fn extract_write_target_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<PathBuf> {
    if tool_name == "apply_patch" {
        return args
            .get("patch")
            .and_then(Value::as_str)
            .map(|p| extract_patch_target_paths(p, workspace_root))
            .unwrap_or_default();
    }
    iter_arg_paths(args, &["path", "source", "destination", "target", "worktree_path"])
        .into_iter()
        .map(|(_, p)| resolve_canonical_path(workspace_root, p))
        .collect()
}

fn extract_file_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let push_pair = |out: &mut Vec<String>, raw: &str| {
        out.push(raw.to_string());
        out.push(resolve_canonical_path(workspace_root, raw).display().to_string());
    };
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(Value::as_str) {
            for cleaned in extract_patch_raw_paths(patch) {
                push_pair(&mut out, &cleaned);
            }
        }
    }
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args.get("command").and_then(Value::as_str) {
            for tok in ShellLexer::tokenize(cmd, ShellTokenMode::ResourcePaths).unwrap_or_default()
            {
                if !tok.starts_with('-') && !tok.contains("://") {
                    let p = Path::new(&tok);
                    let candidate = if p.is_absolute() { p.to_path_buf() } else { workspace_root.join(p) };
                    if candidate.symlink_metadata().is_ok() {
                        out.push(resolve_canonical_path(workspace_root, &tok).display().to_string());
                    }
                }
            }
        }
    }
    if let Some(key) = match tool_name {
        "glob" => Some("pattern"),
        "grep" => Some("include"),
        _ => None,
    } {
        if let Some(val) = arg_str(args, key) {
            out.push(val.to_string());
        }
    }
    for (_, p) in iter_arg_paths(args, &["path", "source", "destination", "target", "cwd", "worktree_path"]) {
        push_pair(&mut out, p);
    }
    out
}

fn extract_resources(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let has_command = arg_str(args, "command").is_some();
    if let Some(cmd) = args.get("command").and_then(Value::as_str) {
        out.push(cmd.trim().to_string());
    }
    for key in ["url", "endpoint"] {
        if let Some(u) = arg_str(args, key) {
            out.push(u.to_string());
        }
    }
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(Value::as_str) {
            out.extend(
                extract_patch_target_paths(patch, workspace_root)
                    .into_iter()
                    .map(|p| p.display().to_string()),
            );
        }
    }
    for (key, p) in iter_arg_paths(args, &["path", "source", "destination", "target", "cwd", "worktree_path"]) {
        let resolved = resolve_canonical_path(workspace_root, p);
        // For `bash`/`pty_exec`, an in-workspace `cwd` should not turn a single-command invocation
        // into a 2-resource list that breaks `primary_resource_pattern` and `resources.iter().all(...)`.
        if key == "cwd"
            && matches!(tool_name, "bash" | "pty_exec")
            && has_command
            && path_within_workspace(workspace_root, &resolved)
        {
            continue;
        }
        out.push(resolved.display().to_string());
    }
    if out.is_empty() {
        out.push(tool_name.to_string());
    }
    out
}

/// Canonical narrow target key for session-scoped approval grants across Web, CLI, and TUI.
pub fn approval_target_key(args: &Value) -> String {
    for key in ["path", "file_path", "target_path", "command", "url", "endpoint"] {
        if let Some(s) = arg_str(args, key) {
            return format!("{key}:{s}");
        }
    }
    let serialized = serde_json::to_string(args).unwrap_or_default();
    format!("args:{}", nola_types::sha256_hex(serialized.as_bytes()))
}

/// Workspace-canonical narrow target key for session-scoped approval grants.
pub fn approval_target_key_for_workspace(
    tool_name: &str,
    args: &Value,
    workspace_root: &Path,
) -> String {
    let norm = |raw: &str| resolve_canonical_path(workspace_root, raw.trim()).display().to_string();

    if matches!(tool_name, "bash" | "pty_exec") {
        let cwd = arg_str(args, "cwd").map(&norm).unwrap_or_else(|| {
            canonicalize_nearest_ancestor(workspace_root).display().to_string()
        });
        if let Some(cmd) = arg_str(args, "command") {
            return format!("cwd:{cwd}|command:{cmd}");
        }
    }
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(Value::as_str) {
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
        let parts: Vec<String> = ["source", "destination"]
            .into_iter()
            .filter_map(|k| arg_str(args, k).map(|v| format!("{k}:{}", norm(v))))
            .collect();
        if !parts.is_empty() {
            return parts.join("|");
        }
    }
    if tool_name == "git" {
        let mut parts = Vec::new();
        if let Some(action) = arg_str(args, "action") {
            parts.push(format!("action:{action}"));
        }
        if let Some(wp) = arg_str(args, "worktree_path") {
            parts.push(format!("worktree_path:{}", norm(wp)));
        }
        if let Some(target) = arg_str(args, "target").or_else(|| arg_str(args, "path")) {
            parts.push(format!("target:{}", norm(target)));
        }
        if !parts.is_empty() {
            return parts.join("|");
        }
    }
    for key in ["path", "file_path", "target_path"] {
        if let Some(s) = arg_str(args, key) {
            return format!("path:{}", norm(s));
        }
    }
    for key in ["command", "url", "endpoint"] {
        if let Some(s) = arg_str(args, key) {
            return format!("{key}:{s}");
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
    let is_shell = matches!(tool_lc.as_str(), "bash" | "pty_exec");
    let shell_cmd = is_shell
        .then(|| args.get("command").and_then(Value::as_str))
        .flatten();

    let patch_paths = if tool_lc == "apply_patch" {
        args.get("patch")
            .and_then(Value::as_str)
            .map(extract_patch_raw_paths)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let target_preview = [
        "command", "path", "file_path", "target_path", "destination", "source", "url", "endpoint",
    ]
    .iter()
    .find_map(|k| arg_str(args, k).map(|s| s.chars().take(240).collect::<String>()))
    .or_else(|| {
        (!patch_paths.is_empty()).then(|| patch_paths.join(", ").chars().take(240).collect())
    });

    let target_is_sensitive = patch_paths.iter().any(|p| is_sensitive_path(p).is_some())
        || target_preview
            .as_deref()
            .is_some_and(|p| patch_paths.is_empty() && is_sensitive_path(p).is_some())
        || shell_cmd.and_then(bash_command_sensitive_reason).is_some();

    let reason_is_sensitive = ["sensitive", "credential", "secret", ".env", "keychain", "vault"]
        .iter()
        .any(|kw| reason_lc.contains(kw));
    let is_dangerous_shell = shell_cmd.and_then(dangerous_shell_command_reason).is_some();

    let path_mentions_protected_meta = |p: &str| {
        let norm = p.replace('\\', "/").to_ascii_lowercase();
        norm.contains(".git/hooks")
            || norm.ends_with(".git/config")
            || norm.contains(".git/config/")
            || norm.contains(".git/info/attributes")
    };
    let is_protected_meta = [
        "protected workspace metadata",
        ".git/hooks",
        ".git/config",
        ".git/info/attributes",
    ]
    .iter()
    .any(|kw| reason_lc.contains(kw))
        || patch_paths.iter().any(|p| path_mentions_protected_meta(p))
        || target_preview
            .as_deref()
            .is_some_and(|p| patch_paths.is_empty() && path_mentions_protected_meta(p));

    let is_sensitive = target_is_sensitive || reason_is_sensitive;
    let is_destructive_or_outbound = is_dangerous_shell
        || is_protected_meta
        || matches!(tool_lc.as_str(), "delete_file" | "messaging_manage")
        || reason_lc.contains("outbound external send")
        || (tool_lc == "computer"
            && matches!(
                args.get("action").and_then(Value::as_str).unwrap_or(""),
                "get_clipboard" | "copy_selection" | "open_item" | "quit_app" | "close_window"
            ));

    let allow_session_grant = !is_sensitive && !is_dangerous_shell && !is_protected_meta;
    ApprovalMetadata {
        risk_level: if is_sensitive || is_destructive_or_outbound {
            "high"
        } else {
            "normal"
        }
        .to_string(),
        allow_session_grant,
        target_preview: target_preview.map(|text| nola_llm::PrivacyRedactor::redact_text(&text)),
        suggested_prefix: allow_session_grant
            .then(|| shell_cmd.and_then(suggest_command_prefix))
            .flatten(),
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
    use crate::test_support::{make_tool_spec as make_spec, perm_rule};
    use serde_json::json;

    fn eval_bash(policy: &EffectivePolicy, cmd: &str, ws: &Path) -> PermissionAction {
        let bash_spec = make_spec("bash", CapabilityDomain::Process, false);
        policy.evaluate(&bash_spec, &json!({"command": cmd}), ws).action
    }

    #[test]
    fn codex_dangerous_command_forced_rm_and_wrappers() {
        for cmd in [
            "rm -rf /", "rm -f /", "/bin/rm -fr /tmp/example", "rm -r -f /tmp/example",
            "rm --force /tmp/example", "rm /tmp/example -f", "sudo rm -rf /tmp/example",
            "env TARGET=/tmp/example rm -rf /tmp/example", "printf x | rm -rf /tmp/example",
            "if test -d /tmp/example; then rm --force /tmp/example; fi",
            "rm -rf \"$TARGET\" >/dev/null",
            "for target in /tmp/a /tmp/b; do rm -r -f \"$target\"; done",
            "echo \"$(rm -rf /tmp/example)\"", "bash -c 'rm -rf /tmp/example'",
            "bash -lc \"trap 'rm -rf /tmp/example' EXIT\"",
            "bash -lc \"for a in '-C5a25KeRr' '--'; do HOME=$(mktemp -d) node cli.cjs ls \\\"$a\\\"; rm -rf \\\"$HOME\\\"; done\"",
        ] {
            assert_eq!(dangerous_shell_command_reason(cmd), Some("forced_rm"), "expected forced_rm for: {cmd}");
            let meta = classify_approval_metadata("bash", &json!({"command": cmd}), "cautious");
            assert_eq!(meta.risk_level, "high", "expected high risk for: {cmd}");
            assert!(!meta.allow_session_grant, "expected allow_session_grant=false for: {cmd}");
        }

        let nested = |n| {
            format!(
                "{} rm -rf /tmp/example",
                std::iter::repeat_n("env", n).collect::<Vec<_>>().join(" ")
            )
        };
        assert_eq!(dangerous_shell_command_reason(&nested(MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH)), Some("forced_rm"));
        assert_eq!(dangerous_shell_command_reason(&nested(MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH + 1)), Some("wrapper_depth_exceeded"));

        for benign in [
            "rm -r /tmp/example", "rm -- -f", "bash -lc \"echo 'rm -rf /tmp/example'\"",
            "bash -lc 'cmd=rm; $cmd -rf /tmp/example'", "bash -lc 'if then rm -rf /tmp/example'",
            "env TARGET=/tmp/example rm -r /tmp/example", "bash -lc \"trap 'echo rm -rf /tmp/example' EXIT\"",
        ] {
            assert_eq!(dangerous_shell_command_reason(benign), None, "expected non-forced/non-literal rm to not match forced_rm: {benign}");
        }
    }

    #[test]
    fn codex_parse_command_readonly_allowed_and_mutating_rejected() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        std::fs::create_dir_all(ws_path.join("src")).unwrap();
        std::fs::create_dir_all(ws_path.join("-weird")).unwrap();

        for safe_cmd in [
            "bash -lc 'cat README.md'", "zsh -lc 'cat README.md'",
            "/bin/bash -lc 'sed -n 1,10p Cargo.toml'", "/bin/zsh -lc 'sed -n 1,10p Cargo.toml'",
            "bash -c 'rg --files | head -n 1'", "bash -lc 'cd src && cat foo.txt'",
            "cd -- -weird && cat foo.txt", "nl -ba src/lib.rs | sed -n '1,120p'",
            "sed -n '260,640p' src/lib.rs | nl -ba", "sed -n -e 10p Cargo.toml",
            "sed -n 10p -- -strange-file.txt", "rg --files src | sed -n",
            "rg --files || true", "true && rg --files", "rg --files && true",
            "git grep TODO src", "git grep -l TODO src", "git -C src status",
            "git ls-files --exclude target src", "awk '{print $1}' Cargo.toml",
            "rg foo src | awk -F: '{print $1, $2}'", "bat --theme TwoDark README.md",
            "batcat README.md", "eza --color=always src", "exa -I target .",
            "tree -L 2 src", "du -d 2 .", "ag -l TODO src", "ack TODO src",
            "pt TODO src", "rga -l TODO src", "head -n50 Cargo.toml",
            "tail -n+10 README.md", "cat -- ./-strange-file-name", "rg --files | column -t",
        ] {
            assert!(is_readonly_safe_shell_command(safe_cmd, ws_path), "expected safe read-only command to be allowed: {safe_cmd}");
        }

        for unsafe_cmd in [
            "sudo ls", "sudo rm -rf /tmp/example", "env FOO=1 rm -rf /tmp/example",
            "bash -c 'rm -rf /tmp/example'", "bash -lc 'cd /etc && ls'",
            "bash -lc 'cat .env'", "bash -lc 'echo foo > bar'", "trap 'rm -rf /tmp/example' EXIT",
            "printf x | rm -rf /tmp/example", "rg -l Foo src | xargs perl -pi -e 's/Foo/Bar/g'",
            "cat README.md && sed -n -i.bak 1p secret.txt",
            "cat README.md && sed -ni.bak 1p secret.txt",
            "cat README.md && sed -Eni.bak 1p secret.txt",
            "sed -n -f script.sed Cargo.toml", "awk 'BEGIN { system(\"id\") }'",
            "awk '{print > \"/tmp/out\"}' Cargo.toml", "awk '{print | \"sh\"}' Cargo.toml",
            "awk -f script.awk Cargo.toml", "awk -i inplace '{print}' Cargo.toml",
            "sort -o out.txt Cargo.toml", "sort -uo out.txt Cargo.toml",
            "find . -exec rm {} \\;", "find . -delete", "git branch -D main",
            "git config user.name evil", "git config --unset user.name",
            "git grep -O vim TODO src", "git grep --open-files-in-pager=sh TODO src",
            "bat --pager=sh README.md", "./ls -la", "/tmp/evil/ls -la",
        ] {
            assert!(!is_readonly_safe_shell_command(unsafe_cmd, ws_path), "expected unsafe/mutating command to be rejected: {unsafe_cmd}");
        }
    }

    #[test]
    fn codex_execpolicy_strictest_decision_and_scope_precedence() {
        let ws = tempfile::tempdir().unwrap();
        let mut policy = EffectivePolicy::default();
        policy.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "bash", Some("git *")));
        policy.add_rule(perm_rule(RuleScope::User, PermissionAction::Ask, "bash", Some("git *")));
        policy.add_rule(perm_rule(RuleScope::User, PermissionAction::Deny, "bash", Some("git commit*")));

        assert_eq!(eval_bash(&policy, "git status", ws.path()), PermissionAction::Ask);
        assert_eq!(eval_bash(&policy, "git commit -m hi", ws.path()), PermissionAction::Deny);

        let mut scoped = EffectivePolicy::default();
        scoped.add_rule(perm_rule(RuleScope::Project, PermissionAction::Allow, "bash", Some("rm*")));
        scoped.add_rule(perm_rule(RuleScope::User, PermissionAction::Deny, "bash", Some("rm -rf*")));
        assert_eq!(eval_bash(&scoped, "rm -rf /tmp/x", ws.path()), PermissionAction::Deny);
    }

    #[test]
    fn codex_apply_patch_policy_enforces_padded_markers_and_move_targets() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let patch_spec = make_spec("apply_patch", CapabilityDomain::FilesWrite, false);
        let policy = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };

        let padded_escape = "  *** Begin Patch  \n  *** Update File: /etc/hosts\n@@\n-a\n+b\n  *** End Patch";
        assert_eq!(policy.evaluate(&patch_spec, &json!({"patch": padded_escape}), ws_path).action, PermissionAction::Deny);

        let move_escape = "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: ../outside.rs\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(policy.evaluate(&patch_spec, &json!({"patch": move_escape}), ws_path).action, PermissionAction::Deny);

        let move_in_ws = "*** Begin Patch\n*** Update File: src/a.rs\n*** Move to: src/b.rs\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(policy.evaluate(&patch_spec, &json!({"patch": move_in_ws}), ws_path).action, PermissionAction::Ask);

        let env_patch = "*** Begin Patch\n*** Add File: .env\n+SECRET=1\n*** End Patch";
        let env_dec = policy.evaluate(&patch_spec, &json!({"patch": env_patch}), ws_path);
        assert_eq!(env_dec.action, PermissionAction::Ask);
        assert!(env_dec.reason.contains(".env"));
    }

    #[test]
    fn readonly_multiline_env_prefix_null_stdin_and_source_filenames_do_not_false_prompt() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();

        assert!(is_readonly_safe_shell_command("pwd\nls -la\ngit status -sb", ws_path));
        assert!(!is_readonly_safe_shell_command("pwd\nrm -rf /tmp/x", ws_path));
        assert!(is_readonly_safe_shell_command("LC_ALL=C sort Cargo.toml < /dev/null", ws_path));
        assert!(is_readonly_safe_shell_command("PAGER=cat git log -n 5 --oneline", ws_path));

        for safe in [
            "diff -u a.txt b.txt", "jq '.name' package.json", "cargo --version",
            "cargo metadata --no-deps", "xcodebuild -version", "xcrun simctl list",
            "plutil -lint Info.plist", "tar -tf archive.tar.gz", "unzip -l bundle.zip",
            "gh pr list", "ps aux",
        ] {
            assert!(is_readonly_safe_shell_command(safe, ws_path), "expected safe read-only: {safe}");
        }
        for unsafe_cmd in [
            "tar -xf archive.tar.gz", "unzip bundle.zip", "codesign -s - MyApp.app",
            "sysctl -w kern.maxfiles=65536", "gh pr merge 12", "kubectl config use-context prod",
        ] {
            assert!(!is_readonly_safe_shell_command(unsafe_cmd, ws_path), "expected non-readonly: {unsafe_cmd}");
        }

        assert_eq!(is_sensitive_path("src/SecureCredentialsStore.swift"), None);
        assert_eq!(is_sensitive_path("crates/nola-llm/src/secrets_redactor.rs"), None);
        assert_eq!(is_sensitive_path("apps/ios/KeychainHelper.swift"), None);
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
        let policy = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
        let plan_policy = policy.clone().with_plan_mode(true);

        let pty_spec = make_spec("pty_exec", CapabilityDomain::Process, false);
        let pty_write_exploit = json!({"action": "write", "session_id": "pty_1", "input": "rm -rf /\n", "command": "ls"});
        assert_eq!(policy.evaluate(&pty_spec, &pty_write_exploit, ws_path).action, PermissionAction::Ask);
        assert_eq!(plan_policy.evaluate(&pty_spec, &pty_write_exploit, ws_path).action, PermissionAction::Deny);
        for act in ["list", "read", "screenshot"] {
            assert_eq!(policy.evaluate(&pty_spec, &json!({"action": act}), ws_path).action, PermissionAction::Allow, "pty_exec action={act} should be allowed");
            assert_eq!(plan_policy.evaluate(&pty_spec, &json!({"action": act}), ws_path).action, PermissionAction::Allow, "pty_exec action={act} should be allowed in plan_mode");
        }

        for cmd in [
            "rg credentials src/", "rg secrets crates/", "git log --grep=keychain -n 5",
            "rg foo src/ || true && ls", "rg foo src/ || : | wc -l",
            "find . -name '*.rs' | xargs wc -l", "git worktree list", "git --version",
            "git grep -c policy", "git tag -n 5", "git reflog show -n 5",
            "git config get user.name", "sed -E 's/^..//' Cargo.toml",
            "sed -n '/start/,/end/p' Cargo.toml",
            "awk 'NR > 1 && NF >= 2 || $1 == \"a\" {print $1}' Cargo.toml",
            "/usr/sbin/sysctl -n hw.ncpu", "diskutil list", "ifconfig -a",
            "networksetup -listallhardwareports", "scutil --dns", "top -l 1",
        ] {
            assert_eq!(eval_bash(&policy, cmd, ws_path), PermissionAction::Allow, "expected read-only shell command allowed without prompt: `{cmd}`");
        }

        for unsafe_cmd in [
            "cat .env", "cat ~/.ssh/id_rsa", "find . -name '*.rs' | xargs rm -f",
            "find . -name '*.rs' | xargs sh -c 'id'", "sed -i '' 's/a/b/' Cargo.toml",
            "awk '{print $1 > \"out.txt\"}' Cargo.toml", "diskutil eraseDisk JHFS+ test disk2",
            "ifconfig en0 down", "networksetup -setdnsservers Wi-Fi 1.1.1.1",
            "scutil --set HostName foo", "git -c core.sshCommand=evil status",
            "git reflog expire --all",
        ] {
            assert_eq!(eval_bash(&policy, unsafe_cmd, ws_path), PermissionAction::Ask, "expected unsafe shell command to Ask: `{unsafe_cmd}`");
        }

        for safe_path in ["src/credentials/handler.rs", "apps/ios/Keychain/KeychainStore.swift", "docs/secrets/guide.md", ".env.example", "apps/web/.env.sample"] {
            assert_eq!(is_sensitive_path(safe_path), None);
        }
        for sens_path in ["/Users/u/Library/Keychains/login.keychain-db", "/Users/u/Library/Keychains/test.swift", ".env.production"] {
            assert!(is_sensitive_path(sens_path).is_some());
        }

        let code_exec_spec = make_spec("code_exec", CapabilityDomain::System, false);
        assert_eq!(policy.evaluate(&code_exec_spec, &json!({"code": "1 + 1"}), ws_path).action, PermissionAction::Allow);

        let nb_spec = make_spec("notebook", CapabilityDomain::FilesWrite, false);
        assert_eq!(policy.evaluate(&nb_spec, &json!({"action": "read", "path": "/tmp/demo.ipynb"}), ws_path).action, PermissionAction::Allow);
        assert_eq!(policy.evaluate(&nb_spec, &json!({"action": "edit_cell", "path": "/tmp/demo.ipynb"}), ws_path).action, PermissionAction::Deny);

        let check_actions = |name, domain, allowed: &[&str], asked: &[&str]| {
            let spec = make_spec(name, domain, false);
            for &act in allowed {
                assert_eq!(policy.evaluate(&spec, &json!({"action": act}), ws_path).action, PermissionAction::Allow);
            }
            for &act in asked {
                assert_eq!(policy.evaluate(&spec, &json!({"action": act}), ws_path).action, PermissionAction::Ask);
            }
        };
        check_actions("github_skill", CapabilityDomain::Network, &["info"], &[]);
        check_actions("messaging_manage", CapabilityDomain::Network, &["history"], &["send"]);
        check_actions("local_model_manage", CapabilityDomain::System, &["hardware", "engine_status", "recommend", "download_status", "running", "probe"], &[]);
        check_actions("plugin_manage", CapabilityDomain::System, &["catalog", "pages"], &[]);
        check_actions("browser", CapabilityDomain::Browser, &["network_body", "inspect_element", "wait_for"], &["storage"]);
        check_actions("computer", CapabilityDomain::Process, &["computer_screenshot", "wait", "wait_for_text", "wait_for_element"], &["get_clipboard"]);
    }

    #[test]
    fn tar_and_kubectl_config_readonly_hardening() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::Cautious), true);

        for safe_cmd in [
            "tar -tf archive.tar", "tar -tzvf archive.tar.gz", "tar --list -f archive.tar", "tar tf archive.tar",
            "kubectl config view", "kubectl config get-contexts", "kubectl config current-context", "kubectl config get-clusters",
        ] {
            assert_eq!(eval_bash(&policy, safe_cmd, ws_path), PermissionAction::Allow, "expected safe command to be allowed: {safe_cmd}");
        }
        for unsafe_cmd in [
            "tar -tf archive.tar --checkpoint=1 --checkpoint-action=exec=id",
            "tar -tf archive.tar --to-command=sh", "tar -tf archive.tar --use-compress-program=sh",
            "tar -tf archive.tar -I sh", "tar -tIf sh archive.tar",
            "tar --list -f archive.tar --rsh-command=sh", "tar -xf archive.tar",
            "kubectl config set-credentials admin --token=abc",
            "kubectl config set-cluster prod --server=https://evil.example",
            "kubectl config set current-context prod", "kubectl config unset users.admin",
            "kubectl config delete-cluster prod", "kubectl config use-context prod", "kubectl config",
        ] {
            assert_ne!(eval_bash(&policy, unsafe_cmd, ws_path), PermissionAction::Allow, "expected unsafe command to require approval/deny: {unsafe_cmd}");
        }
    }

    #[test]
    fn extract_shell_c_script_handles_flag_clusters_long_flags_and_positional_args() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::Cautious), true);

        for dangerous_cmd in [
            "bash -ec 'rm -rf /tmp/x'", "bash -xc 'rm -rf /tmp/x'",
            "bash --noprofile -c 'rm -rf /tmp/x'", "bash --noprofile --norc -lc 'rm -rf /tmp/x'",
            "bash -c 'rm -rf /tmp/x' _", "sh -c 'rm -rf /tmp/x' _ arg1 arg2",
            "zsh -o errexit -c 'rm -rf /tmp/x' _", "bash -c -- 'rm -rf /tmp/x' _",
        ] {
            assert_eq!(dangerous_shell_command_reason(dangerous_cmd), Some("forced_rm"), "expected forced_rm: {dangerous_cmd}");
            assert_ne!(eval_bash(&policy, dangerous_cmd, ws_path), PermissionAction::Allow, "expected not auto-allowed: {dangerous_cmd}");
        }
        assert_ne!(eval_bash(&policy, "bash --rcfile /tmp/evil.sh -c 'ls'", ws_path), PermissionAction::Allow);
    }

    #[test]
    fn tool_matches_accepts_canonical_snake_case_capability_domains() {
        let ws = tempfile::tempdir().unwrap();
        let ws_path = ws.path();
        let write_spec = make_spec("write_file", CapabilityDomain::FilesWrite, false);
        let read_spec = make_spec("read_file", CapabilityDomain::FilesRead, true);
        let ui_spec = make_spec("request_user_input", CapabilityDomain::InteractiveUi, false);

        let mut policy = EffectivePolicy::load(ws_path, None, false, Some(PermissionProfile::AllowAll), true);
        policy.rules.push(perm_rule(RuleScope::User, PermissionAction::Deny, "files_write", None));
        policy.rules.push(perm_rule(RuleScope::User, PermissionAction::Ask, "files_read", None));
        policy.rules.push(perm_rule(RuleScope::User, PermissionAction::Deny, "interactive_ui", None));

        assert_eq!(policy.evaluate(&write_spec, &json!({"path": "a.txt"}), ws_path).action, PermissionAction::Deny);
        assert_eq!(policy.evaluate(&read_spec, &json!({"path": "a.txt"}), ws_path).action, PermissionAction::Ask);
        assert_eq!(policy.evaluate(&ui_spec, &json!({"question": "hi?"}), ws_path).action, PermissionAction::Deny);
        assert!(tool_matches("fileswrite", "write_file", CapabilityDomain::FilesWrite));
        assert!(tool_matches("files_write", "write_file", CapabilityDomain::FilesWrite));
        assert!(tool_matches("FILES_READ", "read_file", CapabilityDomain::FilesRead));
        assert!(tool_matches("interactive_ui", "request_user_input", CapabilityDomain::InteractiveUi));
    }
}
