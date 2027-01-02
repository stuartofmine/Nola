// SPDX-License-Identifier: AGPL-3.0-only
//! Shared presentation policy. Regenerate client bindings with generate_command_contract.py.
//! Only credential keys apply to structured review payloads. Broader diagnostic
//! filters must never hide the command or document being approved.

/// Presentation only. The runtime and ordered journal own all facts. A tool
/// can follow a preamble and an input request can interrupt a running tool.
/// The same ordered match is emitted for the native and web renderers.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReplyFacts {
    pub live: bool,
    pub input: bool,
    pub executing: bool,
    pub answer: bool,
    pub thinking: bool,
    pub history: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyActivity {
    Settled,
    Input,
    Executing,
    Answer,
    Thinking,
    Waiting,
}

/// Whether the steps of a reply are open below their title. They open on their
/// own until the first words arrive. Later steps only change the title, so the
/// words that someone is reading stay in place. A single call has its title
/// already. A reader's explicit choice lasts for the message.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReplyDetails {
    pub live: bool,
    /// Words of the reply are on screen, also from before the current step.
    pub answered: bool,
    pub reasoning: bool,
    pub calls: usize,
}

impl ReplyDetails {
    pub fn open(self, choice: Option<bool>) -> bool {
        let Self { live, answered, reasoning, calls } = self;
        choice.unwrap_or(live && !answered && (reasoning || calls > 1))
    }
}

impl ReplyFacts {
    pub const fn activity(self) -> ReplyActivity {
        match self {
            Self { live: false, .. } => ReplyActivity::Settled,
            Self { input: true, .. } => ReplyActivity::Input,
            Self {
                executing: true, ..
            } => ReplyActivity::Executing,
            Self { answer: true, .. } => ReplyActivity::Answer,
            Self { thinking: true, .. } => ReplyActivity::Thinking,
            // Between two steps the model decides what to do next.
            Self { history: true, .. } => ReplyActivity::Thinking,
            _ => ReplyActivity::Waiting,
        }
    }
}

/// Conversation directory preferences. Zero disables automatic archiving.
pub const DEFAULT_ARCHIVE_DAYS: u16 = 7;
pub const MAX_ARCHIVE_DAYS: u16 = 365;
pub const ARCHIVE_DAY_PRESETS: &[u16] = &[0, 3, 7, 14, 30, 90];
pub const ARCHIVE_DAY_MS: i64 = 86_400_000;

/// Where a conversation belongs in every list. Pinned and archived exclude each
/// other, and a message sent after archiving brings the conversation back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConversationShelf {
    pub pinned: bool,
    pub archived: bool,
    /// Automatic archiving counts from here: the last message, or the moment
    /// someone took the conversation out of the archive.
    pub idle_since_ms: i64,
}

impl ConversationShelf {
    pub fn read(meta: &serde_json::Value, last_user_ms: Option<i64>, created_ms: i64) -> Self {
        let flag = |names: [&str; 2]| names.iter().find_map(|name| meta[*name].as_bool()).unwrap_or(false);
        let changed = meta["archiveChangedAtMs"].as_i64();
        let pinned = flag(["isPinned", "is_pinned"]);
        let filed = !pinned && flag(["isArchived", "is_archived"]);
        let revived = matches!((last_user_ms, changed), (Some(sent), Some(at)) if sent > at);
        let spoken = last_user_ms.unwrap_or(created_ms);
        Self {
            pinned,
            archived: filed && !revived,
            idle_since_ms: if filed { spoken } else { spoken.max(changed.unwrap_or(0)) },
        }
    }

    /// Apply a client's choice to the stored conversation metadata.
    pub fn write(meta: &mut serde_json::Value, pinned: Option<bool>, archived: Option<bool>, now_ms: i64) {
        if let Some(pin) = pinned {
            meta["isPinned"] = pin.into();
        }
        let filed = meta["isArchived"].as_bool().or_else(|| meta["is_archived"].as_bool()).unwrap_or(false);
        let next = archived.or((pinned == Some(true) && filed).then_some(false));
        if let Some(archive) = next {
            if archive { meta["isPinned"] = false.into(); }
            meta["isArchived"] = archive.into();
            meta["archiveChangedAtMs"] = now_ms.into();
            if let Some(fields) = meta.as_object_mut() { fields.remove("is_archived"); }
        }
    }

    pub fn auto_archived(self, days: u16, now_ms: i64) -> bool {
        days > 0 && !self.pinned && self.idle_since_ms > 0
            && now_ms.saturating_sub(self.idle_since_ms) >= i64::from(days) * ARCHIVE_DAY_MS
    }
}

pub const EXTERNAL_WEB_SCHEMES: &[&str] = &["http", "https"];
/// Compact captions can appear on a shared screen. Never quote a shell
/// expression, arbitrary program name, path, description or positional argument.
/// This table has no bearing on execution or approval.
pub const COMMAND_PREVIEW_PROGRAMS: &[&str] = &[
    "bash", "sh", "zsh", "fish", "pwsh", "powershell", "cmd", "git", "rg", "grep", "find",
    "sed", "awk", "sort", "head", "tail", "cat", "pwd", "ls", "echo", "printf", "sleep",
    "make", "cmake", "xcrun", "xcodebuild", "swift", "swiftc", "gradle", "gradlew", "adb",
    "java", "javac", "go", "cargo", "rustc", "rustup", "node", "npm", "npx", "bun", "pnpm",
    "yarn", "deno", "python", "python3", "pip", "pip3", "ruby", "dotnet", "docker", "curl",
    "tar", "zip", "unzip",
];

pub fn command_program_preview(args: &serde_json::Value) -> Option<String> {
    if args.get("sensitive").and_then(serde_json::Value::as_bool) == Some(true) {
        return None;
    }
    let command = args.get("command").or_else(|| args.get("cmd"))?.as_str()?;
    if command.len() > 8192 {
        return None;
    }
    let mut words = command.split_whitespace();
    let name = words.next()?.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let program = name.strip_suffix(".exe").unwrap_or(&name);
    if !COMMAND_PREVIEW_PROGRAMS.contains(&program) {
        return None;
    }
    Some(if words.next().is_some() { format!("{program} …") } else { program.to_owned() })
}

pub const CREDENTIAL_KEYS: &[&str] = &[
    "password",
    "passwd",
    "token",
    "authorization",
    "cookie",
    "apikey",
    "privatekey",
    "xapikey",
    "accesstoken",
    "refreshtoken",
    "clientsecret",
    "setcookie",
];
pub const SENSITIVE_LOG_KEYS: &[&str] = &[
    "passphrase",
    "secret",
    "accesskey",
    "credential",
    "key",
    "prompt",
    "response",
    "thinking",
    "content",
    "input",
    "output",
    "preview",
    "delta",
    "payload",
    "body",
    "text",
];
pub const LOG_COUNT_KEYS: &[&str] = &[
    "inputlength",
    "outputlength",
    "messagelength",
    "contentlength",
    "responselength",
    "inputtokens",
    "outputtokens",
    "totaltokens",
    "prompttokens",
    "completiontokens",
    "tokencount",
    "inputcount",
    "outputcount",
    "deltacount",
    "textlength",
];
pub const GENERIC_LINK_LABELS: &[&str] = &[
    "source",
    "sources",
    "link",
    "ref",
    "reference",
    "citation",
    "here",
    "original",
    "原文",
    "来源",
    "來源",
    "链接",
    "連結",
    "参考",
    "參考",
    "出处",
    "出處",
    "这里",
    "這裡",
    "出典",
    "リンク",
    "출처",
    "원문",
    "링크",
    "quelle",
    "fuente",
    "enlace",
    "lien",
    "источник",
    "ссылка",
];

/// Presentation only. Each row starts with its stage. Match a complete, normalized
/// capability first, then its identifier segments in row priority order.
/// Never apply this vocabulary to user messages, tool routing or permissions.
pub const TOOL_STAGES: &[&str] = &[
    "compacting compact compacted compaction",
    "toolLookup tool_search find_tools",
    "savingMemory memory_save save_memory",
    "web browser cdp url http https playwright crawl fetch find_github_skill",
    "memory recall knowledge wiki preference remember note rag retrieve data_source document_search calendar contacts health clipboard location",
    "skill",
    "delegating agent subagent delegate spawn swarm workflow task room expert goal send_message",
    "git diff commit branch merge rebase stash cherry status workspace_review",
    "command bash shell exec execute terminal pty run quickjs code_mode command_status",
    "desktop computer screen screenshot",
    "testing test tests run_tests",
    "building build",
    "editing write edit patch replace apply create delete remove mkdir rename move modify insert format_file",
    "searching grep ripgrep rg glob find search list",
    "reading read ls inspect view cat stat tree outline file dir directory lsp symbol symbols definition reference read_skill_file",
    "analyzing think plan analyze analyse reason review evaluate summarize verify",
];

/// Explicit backend stages have a separate vocabulary from tool identifiers.
pub const BACKEND_STAGES: &[&str] = &[
    "reading file_read inspecting view outline lsp",
    "searching exploring exploring_codebase explore code_search grep glob find",
    "editing edit editing_files writing patching modifying file_write file_edit",
    "git diff commit git_status git_diff reviewing_diff",
    "command running run running_command shell executing",
    "building build compiling",
    "testing test verifying",
    "inspectingDevice inspecting_device device emulator simulator adb",
    "desktop computer controlling_desktop gui screen",
    "web web_search searching_web browsing fetching browser search_web",
    "memory recall knowledge context consulting_memory recalling",
    "savingMemory saving_memory",
    "skill",
    "delegating delegate subagent subtask swarm delegating_subtask",
    "compacting compact context_compacted context_compaction",
    "analyzing thinking planning reasoning synthesizing",
    "working tool processing",
];

/// Count of completed tool actions grouped under a canonical execution stage.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompletedStageCount {
    pub stage: String,
    pub count: usize,
}

/// Strip Markdown formatting into a clean, bounded single-line preview string.
///
/// - Strips fenced code blocks/delimiters cleanly (keeping a concise single-line preview
///   from code content if the message contains ONLY fenced code blocks, otherwise omitting
///   fenced code blocks and fence markers).
/// - Removes GFM table divider lines (`|---|---|`).
/// - Replaces Markdown links `[label](url)` and images `![alt](url)` with `label`/`alt`
///   using a bounded linear scan (no regex / ReDoS).
/// - Writes formulas as readable text.
/// - Strips leading heading `#`, blockquote `>`, list bullets (`-`, `*`, `+`, `1.`, `1)`),
///   and emphasis/backtick markers (`**`, `__`, `` ` ``, `~~`).
/// - Collapses whitespace to single spaces and truncates safely on a char boundary with `…`
///   when longer than `max_chars`.
pub fn strip_markdown_preview(raw: &str, max_chars: usize) -> String {
    if max_chars == 0 || raw.trim().is_empty() {
        return String::new();
    }

    let raw = &*crate::tex::formulas_as_text(raw);
    let mut prose_lines: Vec<String> = Vec::new();
    let mut code_lines: Vec<String> = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if let Some((fence_char, fence_len)) = active_fence {
            if is_closing_fence(trimmed, fence_char, fence_len) {
                active_fence = None;
            } else if !trimmed.is_empty() {
                code_lines.push(trimmed.to_string());
            }
            continue;
        }
        if let Some((fence_char, fence_len)) = parse_opening_fence(trimmed) {
            active_fence = Some((fence_char, fence_len));
            continue;
        }
        if trimmed.is_empty() || is_gfm_table_divider(trimmed) {
            continue;
        }
        let cleaned = clean_markdown_line(trimmed);
        if !cleaned.is_empty() {
            prose_lines.push(cleaned);
        }
    }

    let source = if !prose_lines.is_empty() {
        prose_lines
    } else {
        code_lines
    };
    if source.is_empty() {
        return String::new();
    }

    let mut collapsed = String::new();
    for line in source {
        for word in line.split_whitespace() {
            if !collapsed.is_empty() {
                collapsed.push(' ');
            }
            collapsed.push_str(word);
        }
    }
    if collapsed.is_empty() {
        return String::new();
    }

    truncate_preview_chars(&collapsed, max_chars)
}

fn parse_opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    // Backtick info strings cannot contain backticks in CommonMark (prevents inline ````code```` false positives).
    if first == '`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(trimmed: &str, fence_char: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn is_gfm_table_divider(trimmed: &str) -> bool {
    let mut has_dash = false;
    let mut has_pipe = false;
    for ch in trimmed.chars() {
        match ch {
            '-' => has_dash = true,
            '|' => has_pipe = true,
            ':' | ' ' | '\t' => {}
            _ => return false,
        }
    }
    has_dash && (has_pipe || trimmed.chars().filter(|&c| c == '-').count() >= 3)
}

fn clean_markdown_line(line: &str) -> String {
    let mut s = line.trim();
    loop {
        let prev = s;
        // Strip blockquote prefix (`>`)
        if let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
            continue;
        }
        // Strip ATX heading prefix (`#`..`######` followed by whitespace or end)
        let hash_count = s.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) {
            let after = &s[hash_count..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                s = after.trim_start().trim_end_matches('#').trim_end();
                continue;
            }
        }
        // Strip unordered list bullets (`- `, `* `, `+ `) and optional task checkboxes
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = strip_task_checkbox(rest.trim_start());
            continue;
        }
        // Strip ordered list markers (`1. `, `2) `)
        let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
        if (1..=9).contains(&digits) {
            let after = &s[digits..];
            if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
                s = strip_task_checkbox(rest.trim_start());
                continue;
            }
        }
        if s == prev {
            break;
        }
    }

    // Trim outer table pipes on GFM table rows.
    if s.starts_with('|') && s.ends_with('|') && s.len() >= 2 {
        s = s[1..s.len() - 1].trim();
    }

    let unlinked = replace_markdown_links(s);
    unlinked
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "")
}

fn strip_task_checkbox(s: &str) -> &str {
    s.strip_prefix("[ ] ")
        .or_else(|| s.strip_prefix("[x] "))
        .or_else(|| s.strip_prefix("[X] "))
        .map(str::trim_start)
        .unwrap_or(s)
}

fn replace_markdown_links(input: &str) -> String {
    const MAX_LINK_SCAN_BYTES: usize = 2048;
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        let is_image = bytes[i] == b'!' && i + 1 < len && bytes[i + 1] == b'[';
        let is_link = bytes[i] == b'[';
        if is_image || is_link {
            let bracket_open = if is_image { i + 1 } else { i };
            let scan_end = (bracket_open + 1 + MAX_LINK_SCAN_BYTES).min(len);
            if let Some(rel_close) = bytes[bracket_open + 1..scan_end]
                .iter()
                .position(|&b| b == b']' || b == b'\n' || b == b'\r')
            {
                let bracket_close = bracket_open + 1 + rel_close;
                if bytes[bracket_close] == b']'
                    && bracket_close + 1 < len
                    && bytes[bracket_close + 1] == b'('
                {
                    let url_start = bracket_close + 2;
                    let url_scan_end = (url_start + MAX_LINK_SCAN_BYTES).min(len);
                    let mut depth = 1usize;
                    let mut j = url_start;
                    let mut matched_close = None;
                    while j < url_scan_end {
                        match bytes[j] {
                            b'\n' | b'\r' => break,
                            b'(' => depth += 1,
                            b')' => {
                                depth -= 1;
                                if depth == 0 {
                                    matched_close = Some(j);
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    if let Some(paren_close) = matched_close {
                        out.push_str(&input[bracket_open + 1..bracket_close]);
                        i = paren_close + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn truncate_preview_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let head: String = text.chars().take(max_chars - 1).collect();
    let trimmed = head.trim_end();
    if trimmed.is_empty() {
        format!("{head}…")
    } else {
        format!("{trimmed}…")
    }
}

/// Classify a concrete tool invocation into a canonical execution stage string
/// strictly from `TOOL_STAGES` + structured `args.command` shell refinement.
/// Never inspects user prompt text.
pub fn classify_tool_execution_stage(name: &str, args: &serde_json::Value) -> &'static str {
    let base = lookup_tool_stage_from_table(name).unwrap_or("working");
    if base != "command" {
        return base;
    }
    let Some(cmd) = args.get("command").and_then(serde_json::Value::as_str) else {
        return base;
    };
    let lower = cmd.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return base;
    }
    if lower == "git" || lower.starts_with("git ") {
        return "git";
    }
    if lower.contains("adb ")
        || lower.contains("/adb")
        || lower.contains("uiautomator")
        || lower.contains("screencap")
        || lower.contains("xcrun simctl")
        || lower.contains("simctl ")
    {
        return "inspecting_device";
    }
    if lower.contains("cargo test")
        || lower.contains("xcodebuild test")
        || lower.contains("node --test")
        || lower.contains("pytest")
        || lower.contains("vitest")
        || lower.contains("jest")
        || (lower.contains("gradlew") && lower.contains("test"))
        || lower.contains("npm test")
    {
        return "testing";
    }
    if lower.contains("gradlew")
        || lower.contains("xcodebuild")
        || lower.contains("cargo build")
        || lower.contains("cargo check")
        || lower.contains("vite build")
        || lower.contains("npm run build")
        || (lower.contains("npm --prefix") && lower.contains("run build"))
    {
        return "building";
    }
    if lower.contains("&& git ")
        || lower.contains("; git ")
        || lower.contains("| git ")
        || lower.contains("\ngit ")
    {
        return "git";
    }
    base
}

fn lookup_tool_stage_from_table(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<String> = trimmed
        .split(|c: char| matches!(c, '_' | '.' | ':' | '/' | '-' | ' ' | '\t' | '\r' | '\n'))
        .filter(|seg| !seg.is_empty())
        .map(|seg| seg.to_ascii_lowercase())
        .collect();
    if parts.is_empty() {
        return None;
    }

    let find_alias_rank = |needle: &str| -> Option<usize> {
        TOOL_STAGES.iter().position(|row| {
            row.split_ascii_whitespace()
                .any(|alias| alias.eq_ignore_ascii_case(needle))
        })
    };

    let full = parts.join("_");
    let rank = find_alias_rank(&full)
        .or_else(|| {
            if parts.len() > 2 {
                let tail = format!("{}_{}", parts[parts.len() - 2], parts[parts.len() - 1]);
                find_alias_rank(&tail)
            } else {
                None
            }
        })
        .or_else(|| {
            parts
                .iter()
                .filter_map(|seg| find_alias_rank(seg))
                .min()
        })?;

    let stage = TOOL_STAGES[rank].split_ascii_whitespace().next()?;
    Some(match stage {
        "toolLookup" => "searching",
        other => other,
    })
}

/// Summarize completed execution stages in deterministic first-appearance order,
/// capping to `max_stages` while preserving `"compacting"` if it appeared.
pub fn summarize_completed_stages(stages: &[&str], max_stages: usize) -> Vec<CompletedStageCount> {
    if max_stages == 0 || stages.is_empty() {
        return Vec::new();
    }
    let mut ordered: Vec<CompletedStageCount> = Vec::new();
    for &raw in stages {
        let stage = raw.trim();
        if stage.is_empty() {
            continue;
        }
        if let Some(existing) = ordered.iter_mut().find(|item| item.stage == stage) {
            existing.count += 1;
        } else {
            ordered.push(CompletedStageCount {
                stage: stage.to_string(),
                count: 1,
            });
        }
    }
    if ordered.len() <= max_stages {
        return ordered;
    }
    let compacting = ordered
        .iter()
        .skip(max_stages)
        .find(|item| item.stage == "compacting")
        .cloned();
    ordered.truncate(max_stages);
    if let Some(comp) = compacting {
        if let Some(last) = ordered.last_mut() {
            *last = comp;
        }
    }
    ordered
}

/// How every client writes the size of a context window: 200000 is 200K, 131072 is 128K, 1048576 is 1M.
pub fn context_size(tokens: usize) -> String { token_count(tokens, tokens) }

/// How every client writes a count of tokens: 1234 is 1.2K, 12345 is 12K, 1250000 is 1.3M.
/// The window says how much a K is, so that a part compares with the whole: 65536 of 131072 is 64K of 128K.
/// Windows of round thousands count in thousands, other multiples of 1024 in 1024s. The apps follow the same rule.
pub fn token_count(tokens: usize, window: usize) -> String {
    let (tokens, window) = (tokens as u64, window as u64);
    let base: u64 = if window % 1000 != 0 && window % 1024 == 0 { 1024 } else { 1000 };
    if tokens < base { return tokens.to_string(); }
    let (unit, letter) = if (tokens + base / 2) / base < base { (base, 'K') } else { (base * base, 'M') };
    let tenths = (tokens * 10 + unit / 2) / unit;
    if tenths < 100 && tenths % 10 != 0 { format!("{}.{}{letter}", tenths / 10, tenths % 10) } else { format!("{}{letter}", (tokens + unit / 2) / unit) }
}
