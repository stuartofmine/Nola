// SPDX-License-Identifier: AGPL-3.0-only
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
    if nola_tools::workspace_isolation::enters_private_folder(&normalized) {
        return Some(".nola");
    }
    for comp in normalized.split('/').filter(|c| !c.is_empty()) {
        let reason = match comp {
            ".ssh" => Some(".ssh"),
            ".aws" => Some(".aws"),
            ".gnupg" => Some(".gnupg"),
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

/// The instructions, templates and examples of an installed Skill. They lie in private folders
/// but are there to be read. A link out of them resolves to its target and does not count.
fn is_skill_file(path: &str, workspace_root: &Path) -> bool {
    let path = resolve_canonical_path(workspace_root, path).to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    let inside = parts.iter().position(|part| part.ends_with(".skill-packages")).map(|at| at + 1).or_else(|| {
        let at = parts.windows(2).position(|pair| pair[0] == ".nola" && matches!(pair[1], "skills" | "plugins"))?;
        if parts[at + 1] == "skills" { return Some(at + 2); }
        parts[at + 2..].iter().position(|part| *part == "skills").map(|more| at + more + 3)
    });
    inside.and_then(|at| parts.get(at..)).is_some_and(|rest| !rest.is_empty() && is_sensitive_path(&rest.join("/")).is_none())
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
        (Some(first), _, _) if first.ends_with(".skill-packages") => Some("installed Skills"),
        (Some(".git"), Some("hooks"), _) => Some(".git/hooks"),
        (Some(".git"), Some("config"), _) => Some(".git/config"),
        (Some(".git"), Some("info"), Some("attributes")) => Some(".git/info/attributes"),
        _ => None,
    }
}

/// The folder of the Bot that works in this one: `.nola/bots/<name>`.
fn bot_folder(workspace_root: &Path) -> Option<PathBuf> {
    canonicalize_nearest_ancestor(workspace_root).ancestors().find(|folder| {
        let above = folder.parent();
        above.and_then(Path::file_name).is_some_and(|name| name == "bots")
            && above.and_then(Path::parent).and_then(Path::file_name).is_some_and(|name| name == ".nola")
    }).map(Path::to_path_buf)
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
    // A Bot works in a folder of its own inside the private one. What it keeps there is not private to it.
    let own = bot_folder(workspace_root).and_then(|home| {
        let path = resolve_canonical_path(workspace_root, path);
        Some(path.strip_prefix(home).ok()?.to_string_lossy().into_owned())
    });
    if let Some(reason) = is_hard_sensitive_path(own.as_deref().unwrap_or(path)) {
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

// The detection of dangerous commands below is derived from OpenAI Codex (https://github.com/openai/codex,
// codex-rs/shell-command), Copyright 2025 OpenAI, Apache-2.0. Modified for Nola. See LICENSES/THIRD_PARTY_NOTICES.md.
const MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH: usize = 8;
const MAX_READONLY_SHELL_DEPTH: usize = 4;

fn skip_leading_shell_keywords(tokens: &[String]) -> usize {
    let mut idx = 0usize;
    while let Some(tok) = tokens.get(idx) {
        if matches!(tok.as_str(), "then" | "do" | "else" | "!" | "{" | "time") || is_env_assignment(tok) {
            idx += 1;
        } else {
            break;
        }
    }
    if tokens.get(idx).map(String::as_str) == Some("if")
        && tokens.get(idx + 1).is_some_and(|next| !matches!(next.as_str(), "then" | "fi" | "else" | "elif"))
    {
        idx += 1;
    }
    idx
}

fn skip_sudo_flags(args: &[String]) -> &[String] {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == "--" { i += 1; break; }
        if matches!(a.as_str(), "-u" | "-g" | "-C" | "-h" | "-p" | "-r" | "-t" | "-T") { i += 2; }
        else if a.starts_with('-') { i += 1; }
        else { break; }
    }
    &args[i.min(args.len())..]
}

fn skip_env_flags(args: &[String]) -> &[String] {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == "--" { i += 1; break; }
        if matches!(a.as_str(), "-i" | "--ignore-environment" | "-0" | "--null") || is_env_assignment(a) { i += 1; }
        else if matches!(a.as_str(), "-u" | "--unset" | "-C" | "--chdir") { i += 2; }
        else { break; }
    }
    &args[i.min(args.len())..]
}

fn git_subcommand_index(args: &[String]) -> usize {
    let mut i = 0usize;
    while let Some(a) = args.get(i).map(String::as_str).filter(|a| a.starts_with('-')) {
        i += if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env") { 2 } else { 1 };
    }
    i
}

/// `script` without the text of its heredocs, which is data: `cat > setup.sh <<EOF` writes a file and runs nothing.
/// `None` when there is none, or when some of it may run after all.
fn without_heredocs(script: &str) -> Option<String> {
    const RUNS_ITS_INPUT: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish", "ssh", "sudo", "su", "doas", "eval", "source", "xargs", "parallel", "at", "batch", "done"];
    if !script.contains("<<") || script.contains("((") { return None; }
    let mut out = String::with_capacity(script.len());
    let mut open: Vec<(String, bool)> = Vec::new();
    let (mut rest, mut quote, mut removed) = (script, None::<char>, false);
    while let Some(c) = rest.chars().next() {
        let word_starts = out.chars().next_back().is_none_or(|before| before.is_whitespace() || matches!(before, ';' | '&' | '|' | '('));
        if quote.is_none() && c == '#' && word_starts {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if c == '\\' && quote != Some('\'') {
            let taken = rest.chars().take(2).map(char::len_utf8).sum();
            out.push_str(&rest[..taken]);
            rest = &rest[taken..];
        } else if quote.is_none() && rest.starts_with("<<<") {
            out.push_str("<<<");
            rest = &rest[3..];
        } else if quote.is_none() && rest.starts_with("<<") {
            let tabs = rest[2..].starts_with('-');
            let word = rest[2 + usize::from(tabs)..].trim_start_matches([' ', '\t']);
            let (end, fixed, after) = match word.chars().next()? {
                mark @ ('\'' | '"') => { let (end, after) = word[1..].split_once(mark)?; (end, true, after) }
                _ => { let len = word.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(word.len()); (&word[..len], false, &word[len..]) }
            };
            if end.is_empty() || !(after.is_empty() || after.starts_with(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '>' | ')'))) { return None; }
            // The shell fills in what an open text names, and may run something for it.
            open.push((end.to_owned(), fixed));
            rest = after;
        } else if quote.is_none() && c == '\n' && !open.is_empty() {
            rest = &rest[1..];
            for (end, fixed) in open.drain(..) {
                loop {
                    let (line, after) = rest.split_once('\n').map_or((rest, None), |(line, after)| (line, Some(after)));
                    rest = after.unwrap_or_default();
                    if line.trim_start_matches('\t') == end { break; }
                    if after.is_none() || (!fixed && (line.contains("$(") || line.contains('`'))) { return None; }
                }
            }
            removed = true;
            out.push('\n');
        } else {
            if quote == Some(c) { quote = None; } else if quote.is_none() && matches!(c, '\'' | '"') { quote = Some(c); }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    let runs = out.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))).any(|word| RUNS_ITS_INPUT.contains(&word));
    (removed && !runs).then_some(out)
}

fn inspect_shell_script<T>(
    script: &str,
    depth: usize,
    on_depth_exceeded: impl Fn() -> Option<T> + Copy,
    inspect_argv: &impl Fn(&[String], usize) -> Option<T>,
) -> Option<T> {
    if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH {
        return on_depth_exceeded();
    }
    let commands = without_heredocs(script);
    let script = commands.as_deref().unwrap_or(script);
    for sub in ShellLexer::extract_command_substitutions(script) {
        if let Some(hit) = inspect_shell_script(&sub, depth + 1, on_depth_exceeded, inspect_argv) {
            return Some(hit);
        }
    }
    for stmt in ShellLexer::split_statements(script) {
        let tokens = ShellLexer::tokenize(&stmt, ShellTokenMode::WordsSkipRedirects).unwrap_or_default();
        if !tokens.is_empty() {
            if let Some(hit) = inspect_argv(&tokens, depth) {
                return Some(hit);
            }
        }
    }
    None
}

/// Whether `cmd`, run without a sandbox, may change something outside `folder`: it works there, writes
/// there, or hands a path there to a program that does more than read. Temporary folders are open, as in
/// the sandbox. This reads the text of the command. It is a reason to ask and no wall.
pub fn shell_command_leaves_folder(cmd: &str, cwd: &Path, folder: &Path) -> bool {
    let outside = |raw: &str| path_outside_folder(raw, cwd, folder);
    let mut scripts = vec![(cmd.to_owned(), 0usize)];
    while let Some((script, depth)) = scripts.pop() {
        if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH { return true; }
        scripts.extend(ShellLexer::extract_command_substitutions(&script).into_iter().map(|inner| (inner, depth + 1)));
        for statement in ShellLexer::split_statements(&script) {
            let words = ShellLexer::tokenize(&statement, ShellTokenMode::WordsSkipRedirects).unwrap_or_default();
            let mut paths = ShellLexer::tokenize(&statement, ShellTokenMode::ResourcePaths).unwrap_or_default();
            // What remains are the files that the shell itself opens.
            paths.retain(|path| !words.iter().any(|word| word == path || word.ends_with(&format!("={path}"))));
            if paths.iter().any(|path| outside(path)) { return true; }
            let mut words = &words[skip_leading_shell_keywords(&words).min(words.len())..];
            while let Some((wrapper, rest)) = words.split_first().filter(|(word, _)| matches!(word.as_str(), "sudo" | "env" | "nohup" | "time" | "command")) {
                words = match wrapper.as_str() { "sudo" => skip_sudo_flags(rest), "env" => skip_env_flags(rest), _ => rest };
            }
            let Some((program, args)) = words.split_first() else { continue };
            let program = program.rsplit('/').next().unwrap_or(program);
            if matches!(program, "bash" | "sh" | "zsh") {
                if let Some(inner) = extract_shell_c_script(args) { scripts.push((inner.to_owned(), depth + 1)); continue; }
            }
            if ALWAYS_READONLY_CMDS.contains(&program) { continue; }
            let changes_its_paths = matches!(program, "rm" | "rmdir" | "mv" | "cp" | "ln" | "tee" | "touch" | "mkdir" | "install" | "chmod" | "chown" | "dd" | "rsync" | "truncate");
            let leaves = args.iter().flat_map(|arg| [Some(arg.as_str()), arg.split_once('=').map(|(_, value)| value)]).flatten().any(|arg| {
                outside(arg) && (changes_its_paths || !["/usr/", "/bin/", "/lib", "/opt/", "/nix/", "/System/", "/Library/"].iter().any(|system| arg.starts_with(system)))
            });
            if leaves { return true; }
        }
    }
    false
}

/// `raw` names an existing place, or a file in one, that is neither in `folder` nor temporary.
fn path_outside_folder(raw: &str, cwd: &Path, folder: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let in_home = ["~", "$HOME", "${HOME}"].iter().find_map(|name| raw.strip_prefix(name)).filter(|rest| rest.is_empty() || rest.starts_with('/'));
    let path = match in_home {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None if raw.starts_with('/') || raw == ".." || raw.starts_with("../") || raw.contains("/../") => cwd.join(raw),
        None => return false,
    };
    let path = nola_tools::canonicalize_nearest_ancestor(&path);
    // `/regex/` and the like are no paths.
    if path.components().nth(1).is_some_and(|first| !Path::new("/").join(first).exists()) { return false; }
    let open = [Path::new("/tmp"), Path::new("/private/tmp"), Path::new("/var/tmp"), Path::new("/private/var/tmp"), Path::new("/dev"), &std::env::temp_dir()]
        .iter().any(|place| path.starts_with(place));
    !open && !path_within_workspace(folder, &path)
}

/// Returns a concise reason if `cmd` invokes a dangerous destructive command (such as forced `rm`,
/// even when wrapped in `sudo`, `env`, `trap`, `bash -c`/`-lc`, pipelines, conditionals, loops, or
/// command substitutions). Fail-closed when wrapper nesting exceeds 8 levels.
pub fn dangerous_shell_command_reason(cmd: &str) -> Option<&'static str> {
    dangerous_shell_script_reason(cmd, 0)
}

fn dangerous_shell_script_reason(script: &str, depth: usize) -> Option<&'static str> {
    inspect_shell_script(script, depth, || Some("wrapper_depth_exceeded"), &dangerous_argv_reason)
}

fn dangerous_argv_reason(tokens: &[String], depth: usize) -> Option<&'static str> {
    if depth > MAX_DANGEROUS_COMMAND_WRAPPER_DEPTH {
        return Some("wrapper_depth_exceeded");
    }
    let idx = skip_leading_shell_keywords(tokens);
    let (raw_cmd, args) = tokens.get(idx..)?.split_first()?;
    match raw_cmd.rsplit('/').next().unwrap_or(raw_cmd) {
        "rm" if rm_args_include_force_option(args) => Some("forced_rm"),
        "git" => git_args_dangerous_reason(args),
        "sudo" => dangerous_argv_reason(skip_sudo_flags(args), depth + 1),
        "env" => dangerous_argv_reason(skip_env_flags(args), depth + 1),
        "trap" => {
            let i = usize::from(args.first().is_some_and(|a| a == "--"));
            dangerous_shell_script_reason(args.get(i).filter(|a| !a.starts_with('-'))?, depth + 1)
        }
        "bash" | "sh" | "zsh" => dangerous_shell_script_reason(extract_shell_c_script(args)?, depth + 1),
        _ => None,
    }
}

fn is_env_assignment(tok: &str) -> bool {
    tok.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn rm_args_include_force_option(args: &[String]) -> bool {
    args.iter().take_while(|a| a.as_str() != "--").any(|a| a == "--force" || has_short_flag(a, 'f'))
}

fn git_args_dangerous_reason(args: &[String]) -> Option<&'static str> {
    let i = git_subcommand_index(args);
    let subcmd = args.get(i)?.as_str();
    let mut pre_dash = args[i + 1..].iter().take_while(|a| a.as_str() != "--");
    match subcmd {
        "push" => {
            let push_args = &args[i + 1..];
            let has_destructive_flag = pre_dash.any(|a| {
                a == "--force"
                    || has_flag_or_eq(a, "--force-with-lease")
                    || a == "--force-if-includes"
                    || a == "--delete"
                    || a == "--mirror"
                    || a == "--prune"
                    || has_short_flag(a, 'f')
                    || has_short_flag(a, 'd')
            });
            if has_destructive_flag {
                return Some("git_force_push");
            }
            let has_destructive_refspec = push_args
                .iter()
                .filter(|a| !a.starts_with('-') && a.as_str() != "--")
                .skip(1)
                .any(|a| a.starts_with('+') || a.starts_with(':'));
            has_destructive_refspec.then_some("git_force_push")
        }
        "reset" => pre_dash.any(|a| a == "--hard").then_some("git_hard_reset"),
        "clean" => pre_dash.any(|a| a == "--force" || has_short_flag(a, 'f')).then_some("git_force_clean"),
        _ => None,
    }
}

/// What a command does beyond the workspace by its nature, as far as its text says. A script can hide it.
/// This is a reason to ask and no wall. The wall is the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandReach {
    /// Something leaves this computer. Holds the words that do it, such as `git push`.
    Sends(String),
    /// A service of this computer does the work, outside the sandbox.
    Service,
}

/// Programs that hand their work to a service of this computer, or take the rights of somebody else.
const SERVICE_CLIENTS: &[&str] = &[
    "sudo", "su", "doas", "pkexec", "docker", "docker-compose", "podman", "nerdctl", "systemctl", "systemd-run",
    "service", "launchctl", "crontab", "at", "batch", "osascript", "open", "xdg-open",
];

/// Programs that carry something out of this computer, and the words that make them do it. No words: always.
const SENDERS: &[(&str, &[&str])] = &[
    ("ssh", &[]), ("sftp", &[]), ("ftp", &[]), ("telnet", &[]), ("mail", &[]), ("sendmail", &[]),
    ("git", &["push", "send-email"]),
    ("npm", &["publish", "unpublish", "deprecate"]), ("pnpm", &["publish"]), ("yarn", &["publish"]), ("bun", &["publish"]),
    ("cargo", &["publish", "yank"]), ("gem", &["push", "yank"]), ("twine", &["upload"]), ("poetry", &["publish"]),
    ("uv", &["publish"]), ("hatch", &["publish"]), ("flit", &["publish"]), ("mvn", &["deploy"]), ("vsce", &["publish"]),
    ("kubectl", &["apply", "create", "delete", "replace", "patch", "scale", "edit", "exec", "cp", "rollout", "run"]),
    ("helm", &["install", "upgrade", "uninstall", "rollback", "push"]),
    ("terraform", &["apply", "destroy"]), ("tofu", &["apply", "destroy"]), ("pulumi", &["up", "destroy"]),
    ("aws", &["cp", "sync", "mv", "rm", "deploy", "publish"]), ("gsutil", &["cp", "mv", "rm", "rsync"]), ("gcloud", &["deploy"]),
    ("rclone", &["copy", "sync", "move"]), ("vercel", &["deploy"]), ("netlify", &["deploy"]), ("wrangler", &["deploy", "publish"]),
    ("fly", &["deploy"]), ("flyctl", &["deploy"]), ("firebase", &["deploy"]),
];

pub fn command_reach(cmd: &str) -> Option<CommandReach> {
    // What leaves cannot be taken back, so it is named first.
    find_program(cmd, 0, &|program, args| sends_out(program, args).map(CommandReach::Sends))
        .or_else(|| find_program(cmd, 0, &|program, _| SERVICE_CLIENTS.contains(&program).then_some(CommandReach::Service)))
}

fn sends_something(cmd: &str) -> bool { matches!(command_reach(cmd), Some(CommandReach::Sends(_))) }

/// Shows every program that `script` starts to `found`, also in `sh -c`, in substitutions and behind wrappers.
fn find_program<T>(script: &str, depth: usize, found: &impl Fn(&str, &[String]) -> Option<T>) -> Option<T> {
    inspect_shell_script(script, depth, || None, &|tokens, depth| {
        let mut words = &tokens[skip_leading_shell_keywords(tokens)..];
        loop {
            let (program, args) = words.split_first()?;
            let program = program.rsplit('/').next().unwrap_or(program);
            if let Some(hit) = found(program, args) { return Some(hit); }
            words = match program {
                "sudo" | "doas" => skip_sudo_flags(args),
                "env" => skip_env_flags(args),
                "nohup" | "time" | "command" | "exec" | "bunx" | "uvx" => skip_flags(args, &[]),
                "npx" => skip_flags(args, &["-p", "--package"]),
                "nice" => skip_flags(args, &["-n"]),
                "xargs" => skip_flags(args, &["-I", "-n", "-P", "-L", "-d", "-s", "-E", "-a"]),
                "timeout" => skip_flags(args, &["-k", "-s"]).get(1..)?,
                "bash" | "sh" | "zsh" => return extract_shell_c_script(args).and_then(|inner| boxed_find(inner, depth + 1, found)),
                _ => return None,
            };
        }
    })
}

/// `find_program` for a script inside a script. The type of `found` stays the same at every depth.
fn boxed_find<T>(script: &str, depth: usize, found: &dyn Fn(&str, &[String]) -> Option<T>) -> Option<T> {
    find_program(script, depth, &|program: &str, args: &[String]| found(program, args))
}

fn skip_flags<'a>(args: &'a [String], with_value: &[&str]) -> &'a [String] {
    let mut i = 0;
    while let Some(arg) = args.get(i).filter(|arg| arg.starts_with('-')) { i += if with_value.contains(&arg.as_str()) { 2 } else { 1 }; }
    &args[i.min(args.len())..]
}

/// The words that say what is sent, if `program` sends something with these arguments.
fn sends_out(program: &str, args: &[String]) -> Option<String> {
    let rehearses = args.iter().any(|arg| arg == "--dry-run" || arg.starts_with("--dry-run=") && !arg.ends_with("=none"));
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|arg| !arg.starts_with('-')).collect();
    let flagged = |letters: &str| args.iter().any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(|c| letters.contains(c)));
    match program {
        "git" => {
            let action = args.get(git_subcommand_index(args))?;
            (matches!(action.as_str(), "push" | "send-email") && !rehearses && !(action == "push" && flagged("n"))).then(|| format!("git {action}"))
        }
        "curl" | "wget" => (uploads(program, args) && !stays_here(&words)).then(|| program.to_owned()),
        "nc" | "ncat" | "netcat" => (!flagged("lz") && !stays_here(&words)).then(|| program.to_owned()),
        "scp" | "rsync" => {
            let target = words.last()?;
            let far = target.starts_with("rsync://") || target.split_once(':').is_some_and(|(host, _)| host.len() > 1 && !host.contains('/'));
            far.then(|| program.to_owned())
        }
        "gh" | "glab" => {
            let (noun, verb) = (*words.first()?, words.get(1).copied().unwrap_or_default());
            let sends = match noun {
                "api" => uploads(program, args),
                "auth" | "config" | "alias" | "extension" | "completion" | "search" | "browse" | "status" | "help" | "version" => false,
                _ => !matches!(verb, "" | "list" | "ls" | "view" | "show" | "status" | "diff" | "checks" | "checkout" | "clone" | "download" | "watch" | "verify"),
            };
            sends.then(|| [program, noun, verb].join(" ").trim_end().to_owned())
        }
        _ => {
            let (_, actions) = SENDERS.iter().find(|(name, _)| *name == program)?;
            if actions.is_empty() { return Some(program.to_owned()); }
            if rehearses { return None; }
            // `yarn npm publish`, `cargo +nightly publish`, `aws s3 cp`: the action is one of the first words.
            words.iter().take(3).find(|word| actions.contains(word)).map(|action| format!("{program} {action}"))
        }
    }
}

/// Whether a request carries more than a question: a body, a file or a method that changes something.
fn uploads(program: &str, args: &[String]) -> bool {
    let changes = |method: &str| !matches!(method.trim_matches(['=', '"', '\'']).to_ascii_uppercase().as_str(), "GET" | "HEAD" | "OPTIONS" | "");
    let names = |arg: &str, long: &[&str]| long.iter().any(|name| has_flag_or_eq(arg, name));
    if program == "curl" && args.iter().any(|arg| arg == "-G" || arg == "--get") { return false; }
    args.iter().enumerate().any(|(at, arg)| {
        let next = args.get(at + 1).map_or("", String::as_str);
        if names(arg, &["--request", "--method"]) { return changes(arg.split_once('=').map_or(next, |(_, method)| method)); }
        match program {
            "wget" => names(arg, &["--post-data", "--post-file", "--body-data", "--body-file"]),
            "curl" if arg.starts_with("--") => names(arg, &["--data", "--data-raw", "--data-binary", "--data-urlencode", "--data-ascii", "--json", "--form", "--form-string", "--upload-file"]),
            "curl" => {
                // Short options can stand together: `-sXPOST`, `-fsSLd @file`. One that takes a value ends the row.
                let Some(row) = arg.strip_prefix('-') else { return false };
                let Some(end) = row.find(|c| "dFTXAbcCDeEhHKmoPQrtuUwxyYz".contains(c)) else { return false };
                match row.as_bytes()[end] {
                    b'd' | b'F' | b'T' => true,
                    b'X' => changes(if row.len() > end + 1 { &row[end + 1..] } else { next }),
                    _ => false,
                }
            }
            _ => match arg.as_str() {
                "-X" => changes(next),
                _ if arg.starts_with("-X") => changes(&arg[2..]),
                _ => names(arg, &["-f", "-F", "--field", "--raw-field", "--input"]),
            },
        }
    })
}

/// Whether the places in `words` are this computer.
fn stays_here(words: &[&str]) -> bool {
    let is_here = |word: &str| {
        let place = word.split_once("://").map_or(word, |(_, rest)| rest);
        let place = place.split(['/', '?', '#']).next().unwrap_or_default();
        let place = place.rsplit('@').next().unwrap_or_default();
        let host = place.strip_prefix('[').and_then(|rest| rest.split(']').next()).unwrap_or_else(|| place.split(':').next().unwrap_or_default());
        host == "localhost" || host.ends_with(".localhost") || host == "::1" || host == "0.0.0.0" || (host.starts_with("127.") && host.split('.').count() == 4)
    };
    let far = words.iter().any(|word| word.split_once("://").is_some_and(|(kind, _)| kind.chars().all(|c| c.is_ascii_alphanumeric())) && !is_here(word));
    !far && words.iter().any(|word| is_here(word))
}

/// Returns true when an approval request is specifically for running a shell/PTY command outside
/// the workspace OS sandbox (either proactively via `require_escalated`/`escalate` or reactively
/// after a sandbox failure).
pub fn is_sandbox_escalation_approval(tool_name: &str, args: &Value, reason: &str) -> bool {
    let tool_lc = tool_name.trim().to_ascii_lowercase();
    if !matches!(tool_lc.as_str(), "bash" | "pty_exec") {
        return false;
    }
    // What is allowed there is the sending, also when the command asked for both.
    if arg_str(args, "command").is_some_and(sends_something) { return false; }
    if arg_bool(args, "require_escalated") || arg_bool(args, "escalate") {
        return true;
    }
    let reason_lc = reason.to_ascii_lowercase();
    reason_lc.contains("outside workspace sandbox")
        || reason_lc.contains("run outside sandbox")
        || reason_lc.contains("failed inside workspace sandbox")
}

/// The arguments that a person reviews. When the reason says that a command leaves the sandbox, the
/// option that asked for it says nothing more. Returns whether something was redacted.
pub fn approval_review_args(tool_name: &str, args: &Value, reason: &str) -> (Value, bool) {
    let mut review = args.clone();
    let reason_lc = reason.to_ascii_lowercase();
    if is_sandbox_escalation_approval(tool_name, args, reason) && reason_lc.contains("outside") {
        if let Some(fields) = review.as_object_mut() {
            fields.retain(|name, _| !matches!(name.as_str(), "require_escalated" | "escalate"));
        }
    }
    let redacted = nola_llm::PrivacyRedactor::redact_json_value(&mut review);
    (review, redacted)
}

/// Canonical resource pattern for a workspace-scoped permanent sandbox escalation grant.
pub fn sandbox_escalate_resource_pattern(workspace_root: &Path) -> String {
    format!("sandbox_escalate:{}", canonical_ws_string(workspace_root))
}

/// What a person allows when they let `cmd` leave the sandbox for longer: commands of its kind, else just this one.
pub fn sandbox_escalate_command_pattern(cmd: &str, workspace_root: &Path) -> String {
    let kind = suggest_command_prefix(cmd).map_or_else(|| cmd.trim().to_owned(), |prefix| format!("bash_prefix:{prefix}"));
    format!("{}::{kind}", sandbox_escalate_resource_pattern(workspace_root))
}

/// What a saved pattern covers, so that no client has to know how patterns are written.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuleCoverage {
    /// A command, a path or an address. Without one, the rule covers everything the tool does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// The subject is only how a command starts.
    #[serde(default)]
    pub prefix: bool,
    #[serde(default)]
    pub outside_sandbox: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The rule belongs to one conversation.
    #[serde(default)]
    pub one_chat: bool,
    /// The rule belongs to the automation with this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<String>,
    /// The rule is for a whole type of tool, or for `any`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_domain: Option<String>,
}

pub fn describe_resource_pattern(pattern: Option<&str>) -> RuleCoverage {
    let mut covers = RuleCoverage::default();
    let mut rest = pattern.unwrap_or("");
    if let Some(scope) = rest.strip_prefix("sandbox_escalate:") {
        covers.outside_sandbox = true;
        // Earlier versions saved the whole workspace.
        let (workspace, kind) = scope.split_once("::").unwrap_or((scope, ""));
        covers.workspace = Some(workspace.to_owned()).filter(|path| !path.is_empty());
        rest = kind;
    }
    if let Some(prefix) = rest.strip_prefix("bash_prefix:") {
        covers.prefix = true;
        rest = prefix;
    }
    let subject = rest.strip_prefix("exact:").unwrap_or(rest);
    covers.subject = Some(subject.to_owned()).filter(|text| !matches!(text.as_str(), "" | "*" | "set_workspace:session"));
    covers
}

fn sandbox_escalation_covers(pattern: &str, cmd: &str, workspace_root: &Path) -> bool {
    let Some(kind) = pattern.strip_prefix(&sandbox_escalate_resource_pattern(workspace_root)) else { return false };
    // Earlier versions saved the whole workspace.
    if kind.is_empty() { return true; }
    let Some(kind) = kind.strip_prefix("::") else { return false };
    kind.strip_prefix("bash_prefix:").map_or_else(|| kind == cmd.trim(), |prefix| bash_prefix_matches(prefix, cmd))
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
        // The kind of a push is where it goes, and `gh pr` covers reading as well as merging.
        if (bin == "git" && sub_lc == "push") || bin == "gh" {
            return tokens.get(2).filter(|word| is_safe_ident(word)).map(|word| format!("{bin} {subcmd} {word}"));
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

fn check_readonly_shell_segments(
    cmd: &str,
    mut check: impl FnMut(&str, &[String]) -> Option<bool>,
) -> bool {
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
        if segments.is_empty() {
            return false;
        }
        for seg in segments {
            let Some(argv) = ShellLexer::tokenize(&seg, ShellTokenMode::StrictReadonly) else {
                return false;
            };
            let idx = argv
                .iter()
                .take_while(|a| is_benign_readonly_env_assignment(a))
                .count();
            let Some((cmd_name, args)) = argv[idx..].split_first() else {
                return false;
            };
            if cmd_name.contains('=') || check(cmd_name, args) != Some(true) {
                return false;
            }
        }
    }
    saw_command_line
}

fn is_readonly_safe_shell_command_with_depth(
    cmd: &str,
    workspace_root: &Path,
    depth: usize,
) -> bool {
    depth <= MAX_READONLY_SHELL_DEPTH
        && check_readonly_shell_segments(cmd, |cmd_name, args| {
            Some(is_readonly_safe_segment(cmd_name, args, workspace_root, depth))
        })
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
    "true", ":", "false", "uname", "whoami", "id", "cut", "tr", "grep", "egrep", "fgrep",
    "ggrep", "dirname", "basename", "realpath", "readlink", "du", "df", "free", "cal", "sw_vers",
    "system_profiler", "arch", "nproc", "hostname", "nl", "column", "eza", "exa", "tree", "pt",
    "diff", "cmp", "comm", "paste", "fold", "rev", "tac", "od", "hexdump",
    "strings", "shasum", "sha256sum", "sha1sum", "md5", "md5sum", "cksum", "seq", "test",
    "[", "expr", "uptime", "ps", "vm_stat", "lsof", "mdls", "mdfind", "otool", "nm", "size",
    "zcat", "gzcat", "bzcat", "xzcat", "zipinfo", "printenv", "readelf", "objdump", "ldd",
    "pgrep", "pstree", "ss", "jq",
];

const READONLY_A0_ALLOW: &[(&str, &[&str])] = &[
    ("command", &["-v", "-V"]),
    ("plutil", &["-lint", "-p"]),
    ("defaults", &["read", "domains"]),
    ("cargo", &["--version", "-V", "metadata", "tree", "pkgid", "locate-project"]),
    ("npm", &["-v", "--version", "ls", "list", "view", "info", "outdated"]),
    ("pnpm", &["-v", "--version", "ls", "list", "view", "info", "outdated"]),
    ("yarn", &["-v", "--version", "ls", "list", "view", "info", "outdated"]),
    ("brew", &["--version", "-v", "list", "ls", "info", "leaves", "deps", "--prefix"]),
    ("xcodebuild", &["-version", "-list", "-showsdks"]),
    ("adb", &["devices", "version", "get-state", "get-serialno", "get-devpath"]),
    ("docker", &["--version", "version", "ps", "images", "info", "inspect"]),
];

const VERSION_ONLY_RUNTIMES: &[&str] = &[
    "rustc", "node", "python", "python3", "swift", "go", "java", "javac", "ruby", "perl", "php",
    "bun", "uv", "pip", "pip3",
];

const FORBIDDEN_EXACT_ARGS: &[(&str, &[&str])] = &[
    (
        "ifconfig",
        &[
            "up", "down", "inet", "inet6", "delete", "add", "alias", "-alias", "mtu", "ether",
            "lladdr", "create", "destroy", "media", "promisc", "-promisc",
        ],
    ),
    (
        "find",
        &["-exec", "-execdir", "-ok", "-okdir", "-delete", "-fls", "-fprint", "-fprint0", "-fprintf"],
    ),
    (
        "gfind",
        &["-exec", "-execdir", "-ok", "-okdir", "-delete", "-fls", "-fprint", "-fprint0", "-fprintf"],
    ),
];

const FORBIDDEN_FLAG_OR_EQ: &[(&str, &[&str])] = &[
    ("bat", &["--pager"]),
    ("batcat", &["--pager"]),
    ("ag", &["--pager"]),
    ("ack", &["--pager"]),
    ("date", &["-s", "--set"]),
    ("rg", &["--pre", "--pre-glob"]),
    ("rga", &["--pre", "--pre-glob"]),
    ("ripgrep-all", &["--pre", "--pre-glob"]),
    ("fd", &["-x", "-X", "--exec", "--exec-batch"]),
    ("fdfind", &["-x", "-X", "--exec", "--exec-batch"]),
];

// Read-only classification also requires local operands. A search that starts
// outside the project, or follows links out of it, must go through normal policy.
// Check the actual parsed arguments, never the user's prompt or a rendered preview.
fn local_search_operands(base: &str, args: &[String], workspace: &Path) -> bool {
    let find = matches!(base, "find" | "gfind");
    let recursive_search = matches!(base, "rg" | "rga" | "ripgrep-all" | "ag" | "fd" | "fdfind" | "tree" | "du");
    if !find && !recursive_search { return true; }
    if args.len() > 128 { return false; }
    let mut roots = find;
    for raw in args {
        let arg = raw.as_str();
        if (find && matches!(arg, "-H" | "-L" | "-follow" | "-files0-from"))
            || (recursive_search && (arg == "--follow" || has_short_flag(arg, if base == "tree" { 'l' } else { 'L' }))) {
            return false;
        }
        if find && ((arg.starts_with('-') && !matches!(arg, "-P" | "-s" | "-x" | "-d" | "--" | "-f" | "-E" | "-X" | "-depth"))
            || matches!(arg, "(" | "!")) {
            roots = false;
        }
        if find && !roots { continue; }
        let path = if arg.starts_with('-') {
            let Some((_, value)) = arg.split_once('=') else { continue };
            value
        } else { arg };
        if matches!(path, "" | "." | "./") { continue; }
        if path.starts_with('~') { return false; }
        let p = Path::new(path);
        if (roots || p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir)
            || p.components().count() > 1 || workspace.join(p).is_symlink()) && !is_within_ws(workspace, path) {
            return false;
        }
    }
    true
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
    if !local_search_operands(base, args, workspace_root) { return false; }
    if ALWAYS_READONLY_CMDS.contains(&base) {
        return true;
    }
    let a0 = args.first().map(String::as_str);
    let a1 = args.get(1).map(String::as_str);
    if let Some((_, allowed)) = READONLY_A0_ALLOW.iter().find(|(c, _)| *c == base) {
        return a0.is_some_and(|v| allowed.contains(&v));
    }
    if VERSION_ONLY_RUNTIMES.contains(&base) {
        return matches!(args, [f] if matches!(f.as_str(), "-v" | "-V" | "--version" | "version"));
    }
    if let Some((_, forbidden)) = FORBIDDEN_EXACT_ARGS.iter().find(|(c, _)| *c == base) {
        return !args.iter().any(|a| forbidden.contains(&a.as_str()));
    }
    if let Some((_, forbidden)) = FORBIDDEN_FLAG_OR_EQ.iter().find(|(c, _)| *c == base) {
        return !has_any_flag_or_eq(args, forbidden);
    }
    match base {
        "base64" => !args.iter().any(|a| has_flag_or_eq(a, "--output") || has_short_flag(a, 'o')),
        "top" => {
            args.iter().any(|a| a.starts_with("-l"))
                || (args.iter().any(|a| a == "-b") && args.iter().any(|a| a.starts_with("-n")))
        }
        "diskutil" => matches!((a0, a1), (Some("list" | "info"), _) | (Some("apfs" | "cs"), Some("list"))),
        "networksetup" => a0.is_some_and(|a| a.starts_with("-list") || a.starts_with("-get")),
        "scutil" => matches!(
            (a0, a1),
            (Some("--dns" | "--proxy" | "--nwi" | "--get"), _) | (Some("--nc"), Some("list"))
        ),
        "xargs" => is_readonly_safe_xargs_args(args, workspace_root, depth),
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
        "xcrun" => matches!(
            (a0, a1),
            (Some("--version" | "--find" | "--show-sdk-path"), _) | (Some("simctl"), Some("list"))
        ),
        "kubectl" => {
            if has_any_flag_or_eq(args, &["--kubeconfig"]) {
                return false;
            }
            match (a0, a1) {
                (Some("version" | "api-resources" | "cluster-info"), _) => true,
                (Some("get" | "describe"), _) => {
                    let touches_secret = args.iter().skip(1).any(|arg| {
                        arg.split(',').any(|part| {
                            let head = part.split('/').next().unwrap_or(part).trim().to_ascii_lowercase();
                            matches!(head.as_str(), "secret" | "secrets")
                        })
                    });
                    let dumps_all_structured = args.iter().skip(1).any(|arg| {
                        arg.split(',').any(|p| p.trim().eq_ignore_ascii_case("all"))
                    }) && has_any_flag_or_eq(args, &["-o", "--output"]);
                    !touches_secret && !dumps_all_structured
                }
                (Some("config"), Some("view")) => !has_any_flag_or_eq(args, &["--raw"]),
                (Some("config"), Some("get-contexts" | "current-context" | "get-clusters")) => true,
                _ => false,
            }
        }
        "gh" => matches!(
            (a0, a1),
            (Some("--version" | "version"), _)
                | (Some("auth"), Some("status"))
                | (Some("pr" | "issue" | "release" | "run"), Some("list" | "view" | "status" | "checks" | "diff"))
                | (Some("repo"), Some("view" | "list"))
        ),
        "bash" | "zsh" | "sh" => {
            !has_any_flag_or_eq(args, &["--rcfile", "--init-file"])
                && extract_shell_c_script(args).is_some_and(|script| {
                    is_readonly_safe_shell_command_with_depth(script, workspace_root, depth + 1)
                })
        }
        "cd" => is_readonly_safe_cd_args(args, workspace_root),
        "sed" | "gsed" => is_readonly_safe_sed_args(args),
        "awk" | "gawk" => is_readonly_safe_awk_args(args),
        "env" => is_readonly_safe_env_args(args, workspace_root, depth),
        "sort" => !args.iter().any(|a| {
            has_flag_or_eq(a, "--output")
                || has_flag_or_eq(a, "--compress-program")
                || has_short_flag(a, 'o')
        }),
        "uniq" => is_readonly_safe_single_input_args(args, &["-f", "-s", "-w", "--skip-fields", "--skip-chars", "--check-chars", "--group"]),
        "xxd" => {
            !args.iter().any(|a| {
                matches!(a.as_str(), "-r" | "-revert" | "--revert")
                    || has_short_flag(a, 'r')
            }) && is_readonly_safe_single_input_args(args, &["-c", "-g", "-l", "-o", "-s", "-cols", "-groupsize", "-len", "-seek"])
        }
        "git" => is_readonly_safe_git_args(args, workspace_root),
        _ => false,
    }
}

/// Returns true when a tool whose 2nd positional operand is an output file (e.g. `uniq`, `xxd`)
/// receives at most one positional operand (input file or stdin).
fn is_readonly_safe_single_input_args(args: &[String], value_flags: &[&str]) -> bool {
    let mut positionals = 0usize;
    let mut expects_val = false;
    let mut after_dd = false;
    for a in args {
        if expects_val {
            expects_val = false;
            continue;
        }
        if !after_dd {
            if a == "--" {
                after_dd = true;
                continue;
            }
            if value_flags.contains(&a.as_str()) {
                expects_val = true;
                continue;
            }
            if a.starts_with('-') && a != "-" {
                continue;
            }
        }
        positionals += 1;
        if positionals > 1 {
            return false;
        }
    }
    !expects_val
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
    let mut saw_expr = false;
    let mut i = 0;
    while let Some(a) = args.get(i).map(String::as_str) {
        if a == "--" {
            if !saw_expr {
                let Some(expr) = args.get(i + 1) else {
                    return false;
                };
                if !is_safe_sed_expr(expr) {
                    return false;
                }
                saw_expr = true;
            }
            break;
        }
        if matches!(a, "-n" | "--quiet" | "--silent" | "-En" | "-nE" | "-rn" | "-nr") {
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
    saw_expr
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
        let has_print = s
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|ident| matches!(ident, "print" | "printf"));
        has_print && has_top_level_gt_after_print(s)
    })
}

fn has_top_level_gt_after_print(stmt: &str) -> bool {
    // Reject any `>` outside parentheses once a `print`/`printf` keyword appears in the statement,
    // including compound forms like `if (1) print "x" > "evil.txt"`.
    let bytes = stmt.as_bytes();
    let mut paren_depth = 0usize;
    let mut saw_print = false;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            b'>' if paren_depth == 0 && saw_print => return true,
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if paren_depth == 0 && matches!(&stmt[start..i], "print" | "printf") {
                    saw_print = true;
                }
            }
            _ => {
                i += 1;
            }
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
    if matches!(tool_name, "generate_image" | "generate_video") {
        return false;
    }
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
    nola_tools::canonicalize_clean(workspace_root)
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
                && match g.session_id.as_deref() {
                    Some(sid) => sid == session_id,
                    None => g.workspace_root == canonical_ws,
                }
        })
        .collect()
}

/// Extract a deterministic exact resource pattern for persisting a user approval grant.
pub fn primary_resource_pattern(tool_name: &str, args: &Value, workspace_root: &Path) -> Option<String> {
    let resources = extract_resources(tool_name, args, workspace_root);
    (resources.len() == 1 && resources[0] != tool_name && resources[0] != "*")
        .then(|| escape_glob_literal(&resources[0]))
}

/// Persist an explicitly approved session target only when the policy can match it exactly.
/// Sensitive-info approvals ARE allowed to persist for the current session (`session_id` scoped)
/// so "Allow in this conversation" survives turn boundaries/restarts; destructive commands and
/// protected workspace metadata (`.git/hooks`, `.nola/policy`) remain single-use.
pub fn persist_session_target_approval(
    store: &Store,
    session_id: &str,
    workspace: &Path,
    tool: &str,
    args: &Value,
    reason: &str,
) -> Result<(), StoreError> {
    if matches!(tool, "bash" | "pty_exec")
        && args["command"].as_str().is_some_and(|cmd| {
            dangerous_shell_command_reason(cmd).is_some()
        })
    {
        return Ok(());
    }
    if extract_file_paths(tool, args, workspace).iter().any(|p| {
        is_protected_workspace_meta_path(Path::new(p), workspace).is_some()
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
    let shell_cmd = arg_str(args, "command").filter(|_| matches!(tool, "bash" | "pty_exec"));
    let escalates = is_sandbox_escalation_approval(tool, args, reason);
    if tool == "set_workspace" {
        persist_one("*".to_string())?;
    } else if let Some(cmd) = shell_cmd.filter(|_| escalates) {
        persist_one(sandbox_escalate_command_pattern(cmd, workspace))?;
    } else if let Some(prefix) = shell_cmd.filter(|cmd| sends_something(cmd)).and_then(suggest_command_prefix) {
        persist_one(format!("bash_prefix:{prefix}"))?;
    } else if let Some(resource) = primary_resource_pattern(tool, args, workspace) {
        persist_one(resource)?;
    } else {
        let mut seen = std::collections::HashSet::new();
        let mut persisted = 0usize;
        for res in extract_resources(tool, args, workspace) {
            if !res.is_empty() && res != tool && res != "*" && seen.insert(res.clone()) {
                persist_one(escape_glob_literal(&res))?;
                persisted += 1;
            }
        }
        if persisted == 0 {
            let target_key = approval_target_key_for_workspace(tool, args, workspace);
            let fallback = if !target_key.is_empty() && target_key != "*" {
                escape_glob_literal(&target_key)
            } else {
                "*".to_string()
            };
            persist_one(fallback)?;
        }
    }
    Ok(())
}

fn escape_glob_literal(raw: &str) -> String {
    let needs_exact = raw.len() > MAX_GLOB_PATTERN_BYTES
        || raw.starts_with("exact:")
        || raw.starts_with("bash_prefix:")
        || raw.starts_with("sandbox_escalate:")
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
    /// The task only reads, as in a review. No approval can lift this.
    #[serde(default)]
    pub read_only: bool,
    /// Tool patterns from `SecurityPolicy.tool_policy.domain_policies` set to `Ask`
    /// Evaluated AFTER read-only / reversible-internal exemptions so mutating actions require
    /// approval without spamming read-only tools. Web tools have no such exemption.
    #[serde(default)]
    pub domain_ask_patterns: Vec<String>,
}

impl Default for EffectivePolicy {
    fn default() -> Self {
        Self {
            profile: PermissionProfile::WorkspaceAuto,
            workspace_trusted: false,
            network_allowed: true,
            rules: Vec::new(),
            plan_mode: false,
            read_only: false,
            domain_ask_patterns: Vec::new(),
        }
    }
}

fn rule_beats(candidate: &PermissionRule, prev: &PermissionRule) -> bool {
    candidate.scope > prev.scope
        || (candidate.scope == prev.scope && action_strictness(candidate.action) > action_strictness(prev.action))
}

const WRITE_PATH_KEYS: &[&str] = &["path", "file_path", "target_path", "output_path", "source", "destination", "target", "worktree_path"];
const ALL_PATH_KEYS: &[&str] = &["path", "file_path", "target_path", "output_path", "reference_paths", "reference_image_path", "last_frame_path", "source", "destination", "target", "cwd", "worktree_path"];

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
                read_only: false,
                domain_ask_patterns: Vec::new(),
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

    /// Hydrate user-level persisted permission rules from SQLite KV (`agent_settings.bash_prefixes`
    /// and `permission_rules`) into this policy at `RuleScope::User`.
    pub fn apply_stored_user_rules(&mut self, store: &Store) {
        if let Some(arr) = store.get_kv("agent_settings").ok().flatten().and_then(|s| s.get("bash_prefixes").and_then(Value::as_array).cloned()) {
            for item in arr {
                let Some(prefix) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
                if prefix.contains(['\n', '\r', ';', '|', '&', '>', '<', '`'])
                    || prefix.contains("$(")
                    || bash_command_sensitive_reason(prefix).is_some()
                    || dangerous_shell_command_reason(prefix).is_some()
                {
                    continue;
                }
                let rule = PermissionRule {
                    scope: RuleScope::User, action: PermissionAction::Allow,
                    tool_pattern: "bash".into(), resource_pattern: Some(format!("bash_prefix:{prefix}")),
                };
                if !self.rules.contains(&rule) { self.rules.push(rule); }
            }
        }
        if let Some(raw_rules) = store.get_kv("permission_rules").ok().flatten() {
            let items = raw_rules.as_array().or_else(|| raw_rules.get("rules").and_then(Value::as_array));
            for item in items.into_iter().flatten() {
                if item.get("enabled").and_then(Value::as_bool) == Some(false) { continue; }
                let Some(tool_pat) = ["tool_pattern", "tool", "tool_name", "capability_pattern", "capability_id", "matcher"]
                    .iter().find_map(|k| arg_str(item, k))
                else { continue };
                let action_raw = ["action", "decision"].iter().find_map(|k| arg_str(item, k)).unwrap_or("allow").to_ascii_lowercase();
                let action = match action_raw.as_str() {
                    "allow" | "allow_once" | "allow_session" | "allow_conversation"
                    | "allow_always" | "approve" | "approved" => PermissionAction::Allow,
                    "ask" | "prompt" | "confirm" => PermissionAction::Ask,
                    "deny" | "block" | "reject" | "rejected" => PermissionAction::Deny,
                    _ => continue,
                };
                let resource_pattern = ["resource_pattern", "resource", "pattern"]
                    .iter().find_map(|k| arg_str(item, k)).filter(|s| *s != "*").map(ToString::to_string);
                let rule = PermissionRule { scope: RuleScope::User, action, tool_pattern: tool_pat.to_string(), resource_pattern };
                if !self.rules.contains(&rule) { self.rules.push(rule); }
            }
        }
    }

    /// Returns true when `workspace_auto` allows a read-only remote git command
    /// (e.g. `git fetch` / `git ls-remote`) to run outside the network-blocked OS sandbox.
    pub fn allows_readonly_remote_git_escalation(&self, args: &Value, workspace_root: &Path) -> bool {
        if self.profile != PermissionProfile::WorkspaceAuto || !self.network_allowed {
            return false;
        }
        let Some(cmd) = args.get("command").and_then(Value::as_str) else {
            return false;
        };
        is_readonly_remote_git_command(cmd, workspace_root)
    }

    /// Whether the person already allowed this command to leave the sandbox, for its kind or for the whole workspace.
    /// `Cautious` asks every time.
    pub fn allows_sandbox_escalation(&self, args: &Value, workspace_root: &Path) -> bool {
        match self.profile {
            PermissionProfile::AllowAll => true,
            PermissionProfile::Cautious => false,
            PermissionProfile::WorkspaceAuto => {
                let cmd = arg_str(args, "command").unwrap_or_default();
                let mut matched: Option<&PermissionRule> = None;
                for rule in &self.rules {
                    if !matches!(rule.scope, RuleScope::User | RuleScope::CliOverride)
                        || !tool_matches(&rule.tool_pattern, "bash", CapabilityDomain::Process)
                        || !rule.resource_pattern.as_deref().is_some_and(|pattern| sandbox_escalation_covers(pattern, cmd, workspace_root))
                    {
                        continue;
                    }
                    if matched.is_none_or(|prev| rule_beats(rule, prev)) { matched = Some(rule); }
                }
                matched.is_some_and(|r| r.action == PermissionAction::Allow)
            }
        }
    }

    /// Evaluate whether a tool call is Allowed, Ask, or Denied.
    pub fn evaluate(&self, spec: &ToolSpec, args: &Value, workspace_root: &Path) -> PermissionDecision {
        self.evaluate_with_store(spec, args, workspace_root, None)
    }

    /// Evaluate whether a tool call is Allowed, Ask, or Denied, resolving saved expert
    /// external-backend bindings from `store` so `delegate_expert` / `spawn_agent` calls
    /// targeting external-bound experts cannot bypass Plan Mode, network policy, or Cautious approval.
    pub fn evaluate_with_store(
        &self,
        spec: &ToolSpec,
        args: &Value,
        workspace_root: &Path,
        store: Option<&Store>,
    ) -> PermissionDecision {
        let tool_name = spec.schema.name.as_str();
        let domain = spec.domain;
        let decide = |action: PermissionAction, reason: String| PermissionDecision { action, reason, domain };

        if domain == CapabilityDomain::Network && !self.network_allowed {
            return decide(PermissionAction::Deny, "network policy forbids outbound network tools".into());
        }

        let raw_action_lc = arg_action_lc(args);
        let is_shell_tool = matches!(tool_name, "bash" | "pty_exec");
        let shell_cmd = is_shell_tool.then(|| args.get("command").and_then(Value::as_str)).flatten();
        let reach = shell_cmd.and_then(command_reach);
        let sends = match &reach {
            Some(CommandReach::Sends(what)) => Some(what.as_str()),
            _ if tool_name == "git" && raw_action_lc == "push" => Some("git push"),
            _ => None,
        };
        if let Some(what) = sends.filter(|_| !self.network_allowed) {
            return decide(PermissionAction::Deny, format!("network policy forbids outbound {what}"));
        }
        let is_git_worktree_write = tool_name == "git" && matches!(raw_action_lc.as_str(), "worktree_create" | "worktree_remove" | "worktree_integrate");
        let is_external_backend_arg = resolve_external_backend_policy_flag(tool_name, args, store);
        if is_external_backend_arg && !self.network_allowed {
            return decide(
                PermissionAction::Deny,
                "network policy forbids outbound external agent delegation".into(),
            );
        }
        let is_safe_subagent_delegation = matches!(tool_name, "spawn_agent" | "delegate_expert")
            && !arg_bool(args, "worktree")
            && arg_str(args, "isolation").is_none()
            && !is_external_backend_arg;
        let is_read_only_action = is_read_only_multi_action_tool(tool_name, args);
        let is_git_read_only = tool_name == "git" && is_read_only_action;
        let is_reversible_coordination = is_reversible_internal_action(tool_name, args);
        let is_dry_run_preview = matches!(tool_name, "write_file" | "edit_file") && arg_bool(args, "dry_run");

        let resources = extract_resources(tool_name, args, workspace_root);
        let file_paths = extract_file_paths(tool_name, args, workspace_root);
        let sensitive_reason = file_paths.iter()
            .filter(|p| !(spec.read_only && domain == CapabilityDomain::FilesRead && is_skill_file(p, workspace_root)))
            .find_map(|p| is_sensitive_path_in_workspace(p, workspace_root, tool_name))
            .or_else(|| shell_cmd.and_then(bash_command_sensitive_reason));
        let cwd_within_workspace = arg_str(args, "cwd").is_none_or(|cwd| is_within_ws(workspace_root, cwd));
        let is_pty_exec_action = tool_name == "bash"
            || (tool_name == "pty_exec" && arg_str(args, "action").unwrap_or("exec").eq_ignore_ascii_case("exec"));
        let asks_to_escalate = is_shell_tool && (arg_bool(args, "require_escalated") || arg_bool(args, "escalate"));
        let dangerous_shell_reason = shell_cmd.and_then(dangerous_shell_command_reason);
        let is_readonly_safe_shell = is_pty_exec_action
            && !asks_to_escalate && sensitive_reason.is_none() && dangerous_shell_reason.is_none() && cwd_within_workspace
            && shell_cmd.is_some_and(|cmd| is_readonly_safe_shell_command(cmd, workspace_root));
        let require_escalated = asks_to_escalate || (reach.is_some() && !is_readonly_safe_shell);

        let is_builtin_safe_tool = matches!(
            tool_name,
            "code_exec" | "propose_agent_plan" | "update_agent_todos" | "request_user_input"
        );
        let is_plan_mode_allowed = spec.read_only || is_read_only_action
            || is_dry_run_preview || is_readonly_safe_shell || is_safe_subagent_delegation || is_builtin_safe_tool;
        let external_send = is_external_send(spec, args);

        if self.read_only && (!is_plan_mode_allowed || external_send) {
            return decide(PermissionAction::Deny, format!("this task is read-only, so '{tool_name}' is blocked. Report what you found instead"));
        }
        if self.plan_mode && (!is_plan_mode_allowed || external_send) {
            return decide(PermissionAction::Deny, format!("Plan Mode is active: mutating/execution tool '{tool_name}' is blocked until the plan is approved (approve_agent_plan) or Plan Mode is disabled"));
        }

        let base_write_boundary = (domain == CapabilityDomain::FilesWrite && !is_read_only_action) || is_git_worktree_write;
        let is_media_gen = matches!(tool_name, "generate_image" | "generate_video");
        let write_paths = if base_write_boundary || is_media_gen {
            extract_write_target_paths(tool_name, args, workspace_root)
        } else {
            Vec::new()
        };
        let requires_write_boundary = base_write_boundary || (is_media_gen && !write_paths.is_empty());
        let protected_meta_reason = write_paths.iter().find_map(|p| is_protected_workspace_meta_path(p, workspace_root));

        if tool_name == "set_workspace" {
            let raw = ["path", "workspace_root", "directory"].iter().find_map(|k| args.get(*k).and_then(Value::as_str)).unwrap_or("");
            return match nola_tools::resolve_and_validate_workspace_path(raw, workspace_root) {
                Ok(target) => {
                    let td_str = target.display().to_string();
                    let mut matched_rule: Option<&PermissionRule> = None;
                    for rule in &self.rules {
                        if !tool_matches(&rule.tool_pattern, tool_name, domain) {
                            continue;
                        }
                        if let Some(rp) = &rule.resource_pattern {
                            if rp.starts_with("sandbox_escalate:") || rp.starts_with("bash_prefix:") {
                                continue;
                            }
                            let matches_res = rp == "*"
                                || rp == "set_workspace:session"
                                || glob_matches(rp, &td_str)
                                || glob_matches(rp, "set_workspace:session");
                            if !matches_res {
                                continue;
                            }
                        }
                        if matched_rule.is_none_or(|prev| rule_beats(rule, prev)) {
                            matched_rule = Some(rule);
                        }
                    }
                    if let Some(rule) = matched_rule {
                        if rule.action == PermissionAction::Deny {
                            return decide(
                                PermissionAction::Deny,
                                format!("denied by {:?} rule for '{}'", rule.scope, rule.tool_pattern),
                            );
                        }
                    }
                    if path_within_workspace(workspace_root, &target) {
                        decide(PermissionAction::Allow, format!("target workspace '{td_str}' is already within the active workspace"))
                    } else if self.profile == PermissionProfile::AllowAll {
                        decide(PermissionAction::Allow, format!("allow_all profile allows switching workspace to '{td_str}'"))
                    } else if self.profile == PermissionProfile::WorkspaceAuto && is_enclosing_git_root(workspace_root, &target) {
                        decide(PermissionAction::Allow, format!("target workspace '{td_str}' is the enclosing git repository root of the active workspace"))
                    } else if let Some(rule) = matched_rule.filter(|r| r.action == PermissionAction::Allow) {
                        decide(PermissionAction::Allow, format!("matched {:?} rule for '{}'", rule.scope, rule.tool_pattern))
                    } else {
                        decide(PermissionAction::Ask, format!("Switch active workspace to '{td_str}' (grants read/write access inside this directory)"))
                    }
                }
                Err(err) => decide(PermissionAction::Deny, err),
            };
        }

        let rule_matches_resource = |rule: &PermissionRule, rp: &str, res: &str| -> bool {
            if rp.starts_with("sandbox_escalate:") {
                false
            } else if let Some(prefix) = rp.strip_prefix("bash_prefix:") {
                rule.action == PermissionAction::Allow && is_pty_exec_action && sensitive_reason.is_none()
                    && cwd_within_workspace && bash_prefix_matches(prefix, res)
            } else {
                glob_matches(rp, res)
            }
        };
        let mut matched: Option<&PermissionRule> = None;
        for rule in &self.rules {
            if !tool_matches(&rule.tool_pattern, tool_name, domain) { continue; }
            if let Some(rp) = &rule.resource_pattern {
                let res_matches = match rule.action {
                    PermissionAction::Allow => !resources.is_empty() && resources.iter().all(|res| rule_matches_resource(rule, rp, res)),
                    PermissionAction::Ask | PermissionAction::Deny => resources.iter().any(|res| rule_matches_resource(rule, rp, res)),
                };
                if !res_matches { continue; }
            }
            if matched.is_none_or(|prev| rule_beats(rule, prev)) { matched = Some(rule); }
        }
        let mut multi_resource_allow: Option<(RuleScope, &str, bool)> = None;
        if resources.len() > 1 {
            let (mut min_scope, mut sample_pat, mut all_scoped_resource) = (None::<RuleScope>, tool_name, true);
            let covered_all = resources.iter().all(|res| {
                let Some(r) = self.rules.iter().filter(|r| {
                    r.action == PermissionAction::Allow
                        && tool_matches(&r.tool_pattern, tool_name, domain)
                        && r.resource_pattern.as_deref().is_none_or(|rp| rule_matches_resource(r, rp, res))
                }).max_by_key(|r| r.scope) else { return false };
                sample_pat = r.tool_pattern.as_str();
                all_scoped_resource &= r.resource_pattern.is_some();
                min_scope = Some(min_scope.map_or(r.scope, |prev| prev.min(r.scope)));
                true
            });
            if covered_all {
                if let Some(scope) = min_scope {
                    let dominated = matched.is_some_and(|prev| {
                        prev.scope > scope || (prev.scope == scope && action_strictness(prev.action) >= action_strictness(PermissionAction::Allow))
                    });
                    if !dominated { multi_resource_allow = Some((scope, sample_pat, all_scoped_resource)); }
                }
            }
        }

        if requires_write_boundary {
            if write_paths.is_empty() && tool_name != "workspace_checkpoint" {
                return decide(PermissionAction::Deny, format!("unable to determine target path(s) for write tool '{tool_name}'"));
            }
            if !matched.is_some_and(|r| r.action == PermissionAction::Deny) {
                let explicit_user_override = matched.is_some_and(|r| {
                    r.action == PermissionAction::Allow
                        && matches!(r.scope, RuleScope::User | RuleScope::CliOverride)
                        && r.resource_pattern.is_some()
                }) || multi_resource_allow.is_some_and(|(s, _, has_res_pat)| {
                    matches!(s, RuleScope::User | RuleScope::CliOverride) && has_res_pat
                });
                if !explicit_user_override && self.profile != PermissionProfile::AllowAll {
                    if let Some(target) = write_paths.iter().find(|t| {
                        !path_within_workspace(workspace_root, t)
                            && !(is_git_worktree_write && nola_tools::is_safe_temp_worktree_path(t))
                    }) {
                        return decide(PermissionAction::Deny, format!("write target '{}' escapes workspace boundary", target.display()));
                    }
                }
            }
        }

        let has_high_risk_guard = sensitive_reason.is_some() || protected_meta_reason.is_some()
            || dangerous_shell_reason.is_some() || require_escalated || external_send;
        let has_strict_high_risk_guard = sensitive_reason.is_some() || protected_meta_reason.is_some()
            || dangerous_shell_reason.is_some() || require_escalated;
        let is_allow_blocked_by_guard = |scope: RuleScope, action: PermissionAction, has_resource_pattern: bool| {
            if action != PermissionAction::Allow || self.profile == PermissionProfile::AllowAll || !has_high_risk_guard {
                return false;
            }
            if !matches!(scope, RuleScope::User | RuleScope::CliOverride) {
                return true;
            }
            !has_resource_pattern && has_strict_high_risk_guard
        };
        if let Some((scope, pat, _)) = multi_resource_allow.filter(|(s, _, has_rp)| !is_allow_blocked_by_guard(*s, PermissionAction::Allow, *has_rp)) {
            return decide(PermissionAction::Allow, format!("matched {:?} rule for '{}'", scope, pat));
        }
        if let Some(rule) = matched.filter(|r| !is_allow_blocked_by_guard(r.scope, r.action, r.resource_pattern.is_some())) {
            return decide(rule.action, format!("matched {:?} rule for '{}'", rule.scope, rule.tool_pattern));
        }

        if self.profile != PermissionProfile::AllowAll {
            if nola_types::conversation_access::history_target(tool_name, args).is_some() {
                return decide(PermissionAction::Ask, "reading another conversation requires confirmation".into());
            }
            if let Some(reason) = protected_meta_reason {
                return decide(PermissionAction::Ask, format!("modifying protected workspace metadata '{reason}' requires approval"));
            }
            if let Some(reason) = sensitive_reason {
                let kind = if spec.read_only || is_git_read_only || domain == CapabilityDomain::FilesRead { "read" } else { "access" };
                return decide(PermissionAction::Ask, format!("sensitive file {kind} requires confirmation: {reason}"));
            }
            if external_send {
                return decide(PermissionAction::Ask, format!("outbound external send via '{tool_name}' requires confirmation"));
            }
            if let Some(reason) = dangerous_shell_reason {
                return decide(PermissionAction::Ask, format!("dangerous shell command ({reason}) requires approval"));
            }
            if let Some(what) = sends {
                return decide(PermissionAction::Ask, format!("outbound external send via '{what}' requires confirmation"));
            }
            if require_escalated {
                if cwd_within_workspace && self.allows_sandbox_escalation(args, workspace_root) {
                    return decide(PermissionAction::Allow, "matched User rule for 'sandbox_escalate'".into());
                }
                if self.profile == PermissionProfile::WorkspaceAuto
                    && self.network_allowed
                    && cwd_within_workspace
                    && shell_cmd.is_some_and(|cmd| is_readonly_remote_git_command(cmd, workspace_root))
                {
                    return decide(PermissionAction::Allow, "workspace_auto profile allows read-only remote git inspection (fetch/ls-remote)".into());
                }
                return decide(PermissionAction::Ask, "command requested execution outside workspace sandbox".into());
            }
        }

        let asks_first = self.profile != PermissionProfile::AllowAll
            && self.domain_ask_patterns.iter().any(|pat| tool_matches(pat, tool_name, domain));
        // Web access and browser/desktop observation reach outside the workspace or capture the screen,
        // so setting those domains to "ask" must prompt even for read-only actions.
        let asks_on_reads = domain == CapabilityDomain::Network || matches!(tool_name, "browser" | "computer");
        let reads_without_asking = !asks_first || !asks_on_reads;
        if (is_plan_mode_allowed || is_reversible_coordination) && reads_without_asking {
            return decide(PermissionAction::Allow, "read-only or reversible non-destructive tool allowed".into());
        }
        if asks_first {
            return decide(PermissionAction::Ask, format!("tool type set to ask first: '{tool_name}'"));
        }

        let is_pure_new_file_write = match tool_name {
            "write_file" | "append_file" => true,
            "apply_patch" => args.get("patch").and_then(Value::as_str).is_some_and(is_apply_patch_pure_creation),
            _ => false,
        };
        if is_pure_new_file_write && !write_paths.is_empty() && write_paths.iter().all(|t| t.symlink_metadata().is_err()) {
            return decide(PermissionAction::Allow, format!("creating new non-sensitive file within workspace via {tool_name} allowed under cautious profile"));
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
                if tool_name == "computer" {
                    return decide(PermissionAction::Ask, "workspace_auto profile requires approval for desktop control via computer".into());
                }
                // Without a sandbox on this computer, what the command says is all there is to go by.
                let leaves = || shell_cmd.is_some_and(|cmd| {
                    let cwd = arg_str(args, "cwd").map_or_else(|| workspace_root.to_path_buf(), |cwd| workspace_root.join(cwd));
                    !nola_tools::sandbox::os_sandbox_would_apply(nola_tools::SandboxMode::Auto, self.profile)
                        && shell_command_leaves_folder(cmd, &cwd, workspace_root)
                });
                if is_shell_tool && (!cwd_within_workspace || leaves()) {
                    return decide(PermissionAction::Ask, format!("workspace_auto profile requires approval for {tool_name} outside workspace"));
                }
                if domain == CapabilityDomain::Mcp || tool_name.starts_with("mcp__") || tool_name.starts_with("mcp_") {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows enabled MCP tool {tool_name}"));
                }
                if matches!(tool_name, "generate_image" | "generate_video") {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows media generation via {tool_name}"));
                }
                if domain == CapabilityDomain::Network {
                    return decide(PermissionAction::Ask, format!("workspace_auto profile requires approval for network tool {tool_name}"));
                }
                if matches!(
                    tool_name,
                    "write_file"
                        | "edit_file"
                        | "multi_edit_file"
                        | "apply_patch"
                        | "append_file"
                        | "move_file"
                        | "delete_file"
                        | "notebook"
                        | "workspace_checkpoint"
                ) {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows in-workspace edit via {tool_name}"));
                }
                if matches!(
                    tool_name,
                    "spawn_agent" | "delegate_expert" | "send_external_followup" | "merge_or_discard_work"
                ) {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows agent coordination via {tool_name}"));
                }
                if tool_name == "browser" {
                    let action = arg_action_lc(args);
                    if action == "upload_file" {
                        return decide(PermissionAction::Ask, "workspace_auto profile requires approval for browser upload_file".into());
                    }
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows browser interaction '{action}'"));
                }
                if is_workspace_auto_local_management_action(tool_name, args) {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows non-destructive local management via {tool_name}"));
                }
                if is_shell_tool {
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows sandboxed shell execution via {tool_name}"));
                }
                if tool_name == "git" {
                    let action = arg_action_lc(args);
                    if arg_bool(args, "force")
                        || arg_bool(args, "hard")
                        || arg_bool(args, "delete")
                        || arg_bool(args, "mirror")
                        || matches!(action.as_str(), "reset" | "clean")
                    {
                        return decide(PermissionAction::Ask, format!("workspace_auto profile requires approval for destructive git action '{action}'"));
                    }
                    return decide(PermissionAction::Allow, format!("workspace_auto profile allows in-workspace git action '{action}'"));
                }
                decide(PermissionAction::Ask, format!("workspace_auto profile requires approval for {tool_name}"))
            }
        }
    }
}

/// Determine whether an orchestration or delegation tool call targets a non-`"nola"` external
/// execution backend — either via explicit `execution_backend`/`backend` arguments, via a saved
/// `expert_peer` bound to an external backend in `store`, or via external orchestration followups.
fn resolve_external_backend_policy_flag(
    tool_name: &str,
    args: &Value,
    store: Option<&Store>,
) -> bool {
    if tool_name == "send_external_followup" {
        // Followups resume previously dispatched orchestration work items; fail closed unless
        // a known local-only `"nola"` backend is guaranteed.
        return true;
    }
    if tool_name == "dispatch_external_work" {
        let Some(items) = args.get("items").and_then(Value::as_array) else {
            return false;
        };
        return items.iter().any(|item| {
            let explicit_backend = arg_str(item, "backend")
                .or_else(|| arg_str(item, "execution_backend"));
            // Omitted backend defaults to "auto", which may route to an external CLI agent.
            let targets_non_nola_backend = match explicit_backend {
                Some(b) => !b.eq_ignore_ascii_case("nola"),
                None => true,
            };
            if targets_non_nola_backend {
                return true;
            }
            let expert_ref = ["expert_id", "expert", "expert_name"]
                .iter()
                .find_map(|k| arg_str(item, k));
            if let Some(eref) = expert_ref {
                return match store {
                    Some(s) => crate::subagents::lookup_expert_backend(s, eref).is_some(),
                    None => true,
                };
            }
            let is_expert_role = arg_str(item, "role")
                .or_else(|| arg_str(item, "role_kind"))
                .is_some_and(|r| r.eq_ignore_ascii_case("expert"));
            is_expert_role && store.is_none()
        });
    }
    if !matches!(tool_name, "spawn_agent" | "delegate_expert") {
        return false;
    }
    let explicit_backend = arg_str(args, "execution_backend");
    if explicit_backend.is_some_and(|b| !b.eq_ignore_ascii_case("inherit") && !b.eq_ignore_ascii_case("nola")) {
        return true;
    }
    let Some(store) = store else {
        return false;
    };
    if tool_name == "spawn_agent" {
        if explicit_backend.is_some_and(|b| b.eq_ignore_ascii_case("nola")) {
            return false;
        }
        let expert_ref = ["expert", "expert_id", "expert_name"]
            .iter()
            .find_map(|k| arg_str(args, k))
            .or_else(|| ["role", "name", "agent"].iter().find_map(|k| arg_str(args, k)));
        return expert_ref
            .is_some_and(|r| crate::subagents::lookup_expert_backend(store, r).is_some());
    }
    // `delegate_expert` always executes via the saved expert's configured backend (even if a
    // caller passes a spurious `execution_backend: "nola"` argument).
    let expert_ref = ["expert_name", "expert_id", "expert", "name", "role"]
        .iter()
        .find_map(|k| arg_str(args, k));
    expert_ref.is_some_and(|r| crate::subagents::lookup_expert_backend(store, r).is_some())
}

/// Returns true for read-only actions on multi-action tools (list/read/search/inspect/diagnostics)
/// that do not mutate files, system state, or external services.
fn is_read_only_multi_action_tool(tool_name: &str, args: &Value) -> bool {
    const TABLE: &[(&str, &[&str])] = &[
        ("git", &["status", "diff", "log", "show", "blame", "worktree_list"]),
        ("notebook", &["", "read", "list", "get", "inspect", "cells"]),
        ("pty_exec", &["list", "read", "screenshot", "resize", "status", "wait", "poll", "get"]),
        ("workspace_checkpoint", &["", "list", "diff", "status", "show", "get"]),
        ("task_control", &["", "list", "read", "status", "get", "wait"]),
        ("verify_work", &["nodes", "status", "wait"]),
        ("agent_message", &["inbox", "wait"]),
        ("cluster_blackboard", &["get", "list"]),
        ("bot_memory_write", &["read"]),
        ("bash_control", &["", "status", "wait", "wait_any", "list", "read", "output", "tail", "logs"]),
        (
            "data_source_manage",
            &[
                "list", "get", "search", "usage", "touch", "status", "test", "read", "query",
                "inspect", "list_tables", "schema", "preview",
            ],
        ),
        (
            "room_manage",
            &[
                "list", "list_experts", "list_templates", "list_rooms", "list_peers",
                "list_messages", "get", "get_room", "get_expert", "status", "history", "read",
            ],
        ),
        ("github_skill", &["find", "search", "list", "info"]),
        ("skill_manage", &["list", "get", "read", "search", "status", "inspect"]),
        (
            "local_model_manage",
            &[
                "list", "status", "get", "inspect", "info", "search", "search_hub", "hardware",
                "engine_status", "recommend", "download_status", "downloads", "list_downloads",
                "engine_setup_status", "running", "probe",
            ],
        ),
        (
            "plugin_manage",
            &[
                "list", "status", "get", "inspect", "info", "search", "catalog", "pages", "test",
                "reconcile", "storage_get", "providers",
            ],
        ),
        (
            "browser",
            &[
                "", "status", "snapshot", "accessibility_snapshot", "console_logs",
                "network_events", "inspect_element", "wait_for", "screenshot",
                "tabs", "navigate", "go_back", "go_forward", "reload", "scroll", "switch_page",
                "new_tab", "hover", "start", "emulate",
            ],
        ),
        (
            "custom_tool_manage",
            &["list", "get", "status", "inspect", "search", "export"],
        ),
        (
            "toolset_manage",
            &["list", "get", "status", "inspect", "search", "export"],
        ),
        (
            "mcp_manage",
            &["list", "get", "status", "inspect", "search"],
        ),
    ];
    const COMPUTER_RO: &[&str] = &[
        "status", "observe", "screenshot", "screenshot_window", "screenshot_element", "zoom",
        "list_displays", "list_windows", "list_apps", "list_menus", "accessibility_snapshot",
        "read_text", "find_text", "element_at", "get_position", "assert_text", "assert_element",
        "assert_app", "assert_window", "wait", "wait_for_element", "wait_for_text",
        "wait_for_window", "wait_for_app",
    ];
    if tool_name == "lsp" {
        return true;
    }
    if tool_name == "browser" && arg_bool(args, "clear") {
        return false;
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
        "data_source_manage" => action == "index",
        "bash_control" => action == "stop" && has_non_empty(&["job_id"]),
        "pty_exec" => action == "close" && has_non_empty(&["session_id", "id"]),
        "browser" => matches!(action.as_str(), "close_tab" | "stop"),
        "local_model_manage" => action == "download_cancel" && has_non_empty(&["download_id", "id"]),
        "verify_work" => action == "cancel" && has_non_empty(&["run_id", "job_id", "id"]),
        "task_control" => {
            matches!(action.as_str(), "stop" | "cancel" | "kill" | "send_message" | "send" | "message")
                && has_non_empty(&["task_id", "id"])
        }
        "agent_message" => matches!(action.as_str(), "send" | "broadcast"),
        "cluster_blackboard" => matches!(action.as_str(), "set" | "claim_paths" | "release_paths"),
        "goal_manage" => {
            matches!(action.as_str(), "create" | "add" | "new" | "update" | "edit" | "resume")
        }
        "sop_manage" => matches!(action.as_str(), "create" | "add" | "new"),
        _ => false,
    }
}

/// Non-destructive local Nola state management actions allowed automatically under
/// `workspace_auto` (destructive deletes, external installs/downloads, automations,
/// outbound messaging, and mutating MCP/Network calls remain approval-gated).
fn is_workspace_auto_local_management_action(tool_name: &str, args: &Value) -> bool {
    let action = arg_action_lc(args);
    let act = action.as_str();
    match tool_name {
        "local_model_manage" => matches!(act, "start" | "stop" | "select" | "unload" | "refresh"),
        "memory_manage" | "memory" => matches!(act, "save" | "add" | "create" | "update" | "upsert" | "supersede" | "pin" | "unpin"),
        "room_manage" => matches!(act, "create" | "create_room" | "update" | "attach_conversation" | "join" | "rejoin" | "deactivate" | "add_member" | "remove_member" | "create_expert" | "update_expert" | "post_message"),
        "skill_manage" => matches!(act, "create" | "update" | "enable" | "disable" | "activate"),
        "plugin_manage" => matches!(act, "enable" | "disable" | "storage_set" | "storage_get" | "storage_delete"),
        "toolset_manage" => matches!(act, "create" | "update" | "enable" | "disable" | "activate" | "deactivate"),
        "custom_tool_manage" => matches!(act, "disable" | "deactivate"),
        "data_source_manage" => matches!(act, "refresh" | "sync" | "enable" | "disable"),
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
        } else if let Some(arr) = args.get(key).and_then(Value::as_array) {
            for item in arr {
                if let Some(p) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    out.push((key, p));
                }
            }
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

fn is_enclosing_git_root(workspace_root: &Path, target: &Path) -> bool {
    let ws = nola_tools::canonicalize_clean(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let tgt = nola_tools::canonicalize_clean(target).unwrap_or_else(|_| target.to_path_buf());
    ws != tgt && ws.starts_with(&tgt) && tgt.join(".git").exists()
}

fn is_readonly_remote_git_segment(cmd_name: &str, args: &[String]) -> bool {
    if normalize_readonly_executable(cmd_name) != Some("git") {
        return false;
    }
    let Some(sub) = args.get(git_subcommand_index(args)).map(String::as_str) else {
        return false;
    };
    if !matches!(sub, "fetch" | "ls-remote") {
        return false;
    }
    for tok in args {
        let lower = tok.to_ascii_lowercase();
        if tok == "-c"
            || (tok.starts_with("-c") && tok.len() > 2)
            || lower == "--config-env"
            || lower.starts_with("--config-env=")
            || lower == "--upload-pack"
            || lower.starts_with("--upload-pack=")
            || lower == "--exec"
            || lower.starts_with("--exec=")
            || lower == "--receive-pack"
            || lower.starts_with("--receive-pack=")
        {
            return false;
        }
    }
    true
}

fn is_readonly_remote_git_command(cmd: &str, workspace_root: &Path) -> bool {
    let mut saw_remote_git = false;
    check_readonly_shell_segments(cmd, |cmd_name, args| {
        if is_readonly_remote_git_segment(cmd_name, args) {
            saw_remote_git = true;
            Some(true)
        } else {
            Some(is_readonly_safe_segment(cmd_name, args, workspace_root, 0))
        }
    }) && saw_remote_git
}

fn extract_write_target_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<PathBuf> {
    if tool_name == "apply_patch" {
        return args.get("patch").and_then(Value::as_str).map(|p| extract_patch_target_paths(p, workspace_root)).unwrap_or_default();
    }
    if tool_name == "git" {
        if let Some(wt) = args.get("worktree_path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return vec![resolve_canonical_path(workspace_root, wt)];
        }
    }
    iter_arg_paths(args, WRITE_PATH_KEYS).into_iter().map(|(_, p)| resolve_canonical_path(workspace_root, p)).collect()
}

fn extract_file_paths(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let push_pair = |out: &mut Vec<String>, raw: &str| {
        out.push(raw.to_string());
        out.push(resolve_canonical_path(workspace_root, raw).display().to_string());
    };
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(Value::as_str) {
            for cleaned in extract_patch_raw_paths(patch) { push_pair(&mut out, &cleaned); }
        }
    }
    if matches!(tool_name, "bash" | "pty_exec") {
        if let Some(cmd) = args.get("command").and_then(Value::as_str) {
            for tok in ShellLexer::tokenize(cmd, ShellTokenMode::ResourcePaths).unwrap_or_default() {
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
    if let Some(key) = match tool_name { "glob" => Some("pattern"), "grep" => Some("include"), _ => None } {
        if let Some(val) = arg_str(args, key) { out.push(val.to_string()); }
    }
    for (_, p) in iter_arg_paths(args, ALL_PATH_KEYS) { push_pair(&mut out, p); }
    out
}

fn extract_resources(tool_name: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let has_command = arg_str(args, "command").is_some();
    if let Some(cmd) = args.get("command").and_then(Value::as_str) { out.push(cmd.trim().to_string()); }
    for key in ["url", "endpoint"] {
        if let Some(u) = arg_str(args, key) { out.push(u.to_string()); }
    }
    if tool_name == "apply_patch" {
        if let Some(patch) = args.get("patch").and_then(Value::as_str) {
            out.extend(extract_patch_target_paths(patch, workspace_root).into_iter().map(|p| p.display().to_string()));
        }
    }
    for (key, p) in iter_arg_paths(args, ALL_PATH_KEYS) {
        let resolved = resolve_canonical_path(workspace_root, p);
        if key == "cwd" && matches!(tool_name, "bash" | "pty_exec") && has_command && path_within_workspace(workspace_root, &resolved) {
            continue;
        }
        out.push(resolved.display().to_string());
    }
    if out.is_empty() {
        let fallback = approval_target_key_for_workspace(tool_name, args, workspace_root);
        out.push(if !fallback.is_empty() && fallback != "*" { fallback } else { tool_name.to_string() });
    }
    out
}

/// Workspace-canonical narrow target key for session-scoped approval grants.
pub fn approval_target_key_for_workspace(
    tool_name: &str,
    args: &Value,
    workspace_root: &Path,
) -> String {
    let norm = |raw: &str| resolve_canonical_path(workspace_root, raw.trim()).display().to_string();

    // Each dispatch or answer is a distinct disclosure. A grant for one
    // question must never approve a different reply, recipient or bundle.
    if let Some(id) = nola_types::conversation_access::history_target(tool_name, args) {
        return format!("{tool_name}:{}", sha256_hex(id.as_bytes()));
    }
    if tool_name == "verify_work" {
        let payload = serde_json::to_vec(args).unwrap_or_default();
        return format!("verify_work:{}", sha256_hex(&payload));
    }
    if tool_name == "set_workspace" {
        let _ = ["path", "workspace_root", "directory"]
            .into_iter()
            .find_map(|k| arg_str(args, k).map(&norm));
        return "set_workspace:session".to_string();
    }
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
    if let Some(action) = arg_str(args, "action") {
        return format!("action:{}", action.to_ascii_lowercase());
    }
    "tool:session".to_string()
}

/// Authoritative approval presentation & risk metadata computed once in Rust Core
/// so all 5 clients (Web/Windows, macOS, iOS, Android, CLI/TUI) render consistent
/// risk badges, target previews, and session-grant availability without duplicating heuristics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalMetadata {
    /// `"normal"` | `"high"`
    pub risk_level: String,
    /// Whether "Allow in this conversation" is permitted (scoped strictly to `(conversation_id, tool_name, target_key)`).
    pub allow_session_grant: bool,
    /// Concise scannable target preview (command, path, URL, or endpoint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_preview: Option<String>,
    /// Safe non-chaining command prefix suggested for an "Always allow `<prefix>`" rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_prefix: Option<String>,
}

/// The tasks a call hands to other agents, as people read them: who gets which task and
/// what runs afterwards. `full` adds what each agent is told.
pub fn dispatched_work_text(tool_name: &str, args: &Value, full: bool) -> Option<String> {
    match tool_name {
        "send_external_followup" => arg_str(args, "prompt").map(ToOwned::to_owned),
        "dispatch_external_work" => {
            let items = args.get("items")?.as_array()?;
            let mut lines: Vec<String> = arg_str(args, "title").map(ToOwned::to_owned).into_iter().collect();
            for (index, item) in items.iter().enumerate() {
                let prompt = arg_str(item, "prompt").unwrap_or_default();
                let title = arg_str(item, "title").or_else(|| prompt.lines().next()).unwrap_or_default();
                let agent = match arg_str(item, "backend").filter(|backend| !backend.eq_ignore_ascii_case("auto")) {
                    Some(backend) => nola_types::display_execution_backend_name(backend),
                    None => arg_str(item, "expert_id").unwrap_or("Nola").to_owned(),
                };
                lines.push(format!("{}. {title} · {agent}", index + 1));
                if full { lines.extend(prompt.lines().map(|line| format!("   {line}"))); }
                lines.extend(arg_str(item, "verify_cmd").map(|command| format!("   $ {command}")));
            }
            lines.extend(arg_str(args, "merge_policy").filter(|policy| *policy != "cautious").map(|policy| format!("merge_policy: {policy}")));
            (!items.is_empty()).then(|| lines.join("\n"))
        }
        _ => None,
    }
}

/// The arguments of a call as people read them, one on each line.
pub fn spoken_arguments(tool_name: &str, args: &Value) -> Option<String> {
    let clock = |key: &str| {
        let text = arg_str(args, key)?;
        Some(chrono::DateTime::parse_from_rfc3339(text).map(|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|_| text.to_owned()))
    };
    let lines: Vec<String> = match tool_name {
        "device_clipboard_write" => arg_str(args, "content").map(ToOwned::to_owned).into_iter().collect(),
        "device_create_calendar_event" | "device_search_calendar_events" => {
            let (start, end) = (clock("start_iso"), clock("end_iso"));
            // The day is said once when both times are on it.
            let end = end.map(|end| match start.as_deref().and_then(|start| start.split_once(' ')) {
                Some((day, _)) => end.strip_prefix(day).map_or(end.clone(), |hour| hour.trim().to_owned()),
                None => end,
            });
            let when: Vec<String> = [start, end].into_iter().flatten().collect();
            arg_str(args, "title").map(ToOwned::to_owned).into_iter()
                .chain((!when.is_empty()).then(|| when.join(" – ")))
                .chain(arg_str(args, "notes").map(ToOwned::to_owned)).collect()
        }
        _ => args.as_object()?.iter().filter_map(|(name, value)| match value {
            Value::Null => None,
            Value::String(text) => (!text.trim().is_empty()).then(|| format!("{name}: {text}")),
            other => Some(format!("{name}: {other}")),
        }).collect(),
    };
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// What a paired device shows for review: work for other agents in words, any other call as the
/// tool and its arguments.
pub fn approval_review_text(tool_name: &str, args: &Value) -> String {
    dispatched_work_text(tool_name, args, true).unwrap_or_else(|| format!("{tool_name} {args}"))
}

/// Classify an approval request's risk level, session-grant eligibility, and primary target preview.
pub fn classify_approval_metadata(
    tool_name: &str,
    args: &Value,
    reason: &str,
) -> ApprovalMetadata {
    classify_approval_metadata_for_profile(tool_name, args, reason, PermissionProfile::WorkspaceAuto)
}

/// Profile-aware classification of an approval request:
/// - Under `PermissionProfile::Cautious`, sandbox escalation is high-risk and cannot be granted
///   permanently (`allow_session_grant = false`).
/// - Under `PermissionProfile::WorkspaceAuto` / `AllowAll`, sandbox escalation for non-sensitive,
///   non-dangerous commands can be permanently allowed at the workspace scope.
pub fn classify_approval_metadata_for_profile(
    tool_name: &str,
    args: &Value,
    reason: &str,
    profile: PermissionProfile,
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

    let is_sandbox_escalation = is_sandbox_escalation_approval(tool_name, args, reason);
    let cautious_blocks_escalation_grant =
        is_sandbox_escalation && profile == PermissionProfile::Cautious;

    let is_sensitive = target_is_sensitive || reason_is_sensitive;
    let is_destructive_or_outbound = is_dangerous_shell
        || is_protected_meta
        || cautious_blocks_escalation_grant
        || matches!(tool_lc.as_str(), "delete_file" | "messaging_manage")
        || reason_lc.contains("outbound external send")
        || reason_lc.contains("destructive git action")
        || reason_lc.contains("dangerous shell command")
        || (tool_lc == "computer"
            && matches!(
                args.get("action").and_then(Value::as_str).unwrap_or(""),
                "get_clipboard" | "copy_selection" | "open_item" | "quit_app" | "close_window"
            ));

    let allow_session_grant =
        !is_dangerous_shell && !is_protected_meta && !cautious_blocks_escalation_grant;
    // Describe the operation without echoing typed text or script bodies.
    let target_preview = if tool_lc == "browser" {
        let mut parts = vec![arg_str(args, "action").unwrap_or("browser").to_owned()];
        for key in ["target", "ref", "selector", "x", "y", "key", "submit", "tab_index"] {
            if let Some(v) = args.get(key).filter(|v| v.is_string() || v.is_number() || v.is_boolean()) {
                parts.push(format!("{key}={v}"));
            }
        }
        parts.extend(target_preview);
        Some(parts.join(" · ").chars().take(240).collect::<String>())
    } else {
        dispatched_work_text(&tool_lc, args, false).or(target_preview).or_else(|| spoken_arguments(&tool_lc, args))
            .map(|text| text.chars().take(2_000).collect())
    };
    ApprovalMetadata {
        risk_level: if is_sensitive || is_destructive_or_outbound {
            "high"
        } else {
            "normal"
        }
        .to_string(),
        allow_session_grant,
        target_preview: target_preview.map(|text| nola_llm::PrivacyRedactor::redact_text(&text)),
        suggested_prefix: (allow_session_grant && !is_sensitive)
            .then(|| shell_cmd.and_then(suggest_command_prefix))
            .flatten(),
    }
}
