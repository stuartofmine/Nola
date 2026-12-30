// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Markdown-to-channel renderer and code-fence-aware message
//! chunker shared across all Nola messaging adapters (Telegram, Feishu/Lark,
//! WeChat Personal, WeCom, DingTalk, Slack, Discord, WhatsApp, Email).

/// Split Markdown text into chunks of at most `max_chars` Unicode scalar values
/// without breaking UTF-8 boundaries, words/lines unnecessarily, or fenced code blocks.
/// When a chunk boundary falls inside a ``` code fence, the chunk closes it with `\n``` `
/// and the next chunk reopens it with the original opening fence line (e.g. ```` ```rust ````).
pub fn split_markdown_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(64);
    if text.chars().count() <= limit {
        return vec![text.to_string()];
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut open_fence: Option<String> = None;

    for raw_line in text.split_inclusive('\n') {
        let line_trimmed = raw_line.trim_start();
        let is_fence = line_trimmed.starts_with("```");

        // Reserve room if we need to close an active code fence before flushing.
        let closing_reserve = if open_fence.is_some() { 5 } else { 0 };
        let line_chars = raw_line.chars().count();

        if current_chars > 0 && current_chars + line_chars + closing_reserve > limit {
            if open_fence.is_some() {
                if !current.ends_with('\n') {
                    current.push('\n');
                }
                current.push_str("```");
            }
            chunks.push(current.trim_end_matches('\n').to_string());
            current = String::new();
            current_chars = 0;
            if let Some(ref fence_hdr) = open_fence {
                current.push_str(fence_hdr);
                if !current.ends_with('\n') {
                    current.push('\n');
                }
                current_chars = current.chars().count();
            }
        }

        // Handle an individual line longer than the chunk limit safely by slicing on char boundaries.
        let effective_limit = limit.saturating_sub(if open_fence.is_some() { 5 } else { 0 }).max(32);
        if line_chars > effective_limit {
            let mut rem = raw_line;
            while !rem.is_empty() {
                let avail = effective_limit.saturating_sub(current_chars).max(16);
                let take_bytes = char_prefix_byte_len(rem, avail);
                current.push_str(&rem[..take_bytes]);
                current_chars = current.chars().count();
                rem = &rem[take_bytes..];
                if !rem.is_empty() {
                    if open_fence.is_some() {
                        if !current.ends_with('\n') { current.push('\n'); }
                        current.push_str("```");
                    }
                    chunks.push(current);
                    current = String::new();
                    current_chars = 0;
                    if let Some(ref fence_hdr) = open_fence {
                        current.push_str(fence_hdr);
                        if !current.ends_with('\n') { current.push('\n'); }
                        current_chars = current.chars().count();
                    }
                }
            }
        } else {
            current.push_str(raw_line);
            current_chars += line_chars;
        }

        if is_fence {
            if open_fence.is_some() {
                open_fence = None;
            } else {
                open_fence = Some(line_trimmed.trim_end_matches(['\r', '\n']).to_string());
            }
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    if chunks.is_empty() {
        chunks.push(String::new());
    }
    chunks
}

fn char_prefix_byte_len(s: &str, max_chars: usize) -> usize {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => idx,
        None => s.len(),
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Convert standard Markdown into Telegram Bot API HTML (`parse_mode = "HTML"`).
/// Supports headings, bold, italic, strikethrough, inline code, fenced code blocks,
/// links, blockquotes, and bullet lists while escaping raw HTML safely.
pub fn markdown_to_telegram_html(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 64);
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_buf = String::new();

    for line in md.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if in_code {
                if code_lang.is_empty() {
                    out.push_str("<pre>");
                    out.push_str(&escape_html(code_buf.trim_end_matches('\n')));
                    out.push_str("</pre>\n");
                } else {
                    out.push_str("<pre><code class=\"language-");
                    out.push_str(&escape_html(&code_lang));
                    out.push_str("\">");
                    out.push_str(&escape_html(code_buf.trim_end_matches('\n')));
                    out.push_str("</code></pre>\n");
                }
                code_buf.clear();
                code_lang.clear();
                in_code = false;
            } else {
                in_code = true;
                code_lang = rest.split_whitespace().next().unwrap_or("").to_string();
            }
            continue;
        }
        if in_code {
            code_buf.push_str(line);
            code_buf.push('\n');
            continue;
        }

        if let Some(heading) = strip_markdown_heading(trimmed) {
            out.push_str("<b>");
            out.push_str(&render_inline_html(heading));
            out.push_str("</b>\n");
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            out.push_str("<blockquote>");
            out.push_str(&render_inline_html(quote));
            out.push_str("</blockquote>\n");
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            out.push_str("• ");
            out.push_str(&render_inline_html(item));
            out.push('\n');
        } else {
            out.push_str(&render_inline_html(line));
            out.push('\n');
        }
    }

    if in_code && !code_buf.is_empty() {
        out.push_str("<pre>");
        out.push_str(&escape_html(code_buf.trim_end_matches('\n')));
        out.push_str("</pre>");
    }

    out.trim_end_matches('\n').to_string()
}

fn strip_markdown_heading(trimmed: &str) -> Option<&str> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        trimmed[hashes..].strip_prefix(' ').map(str::trim)
    } else {
        None
    }
}

fn render_inline_html(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len() + 16);
    let mut i = 0;
    while i < chars.len() {
        // Inline code `...`
        if chars[i] == '`' {
            if let Some(end) = find_char(&chars, i + 1, '`') {
                let inner: String = chars[i + 1..end].iter().collect();
                out.push_str("<code>");
                out.push_str(&escape_html(&inner));
                out.push_str("</code>");
                i = end + 1;
                continue;
            }
        }
        // Markdown image ![alt](url) -> link or alt
        if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some((label, url, next)) = parse_md_link(&chars, i + 1) {
                if url.starts_with("http://") || url.starts_with("https://") {
                    let display = if label.is_empty() { "image" } else { &label };
                    out.push_str(&format!("<a href=\"{}\">{}</a>", escape_html(&url), escape_html(display)));
                } else if !label.is_empty() {
                    out.push_str(&escape_html(&label));
                }
                i = next;
                continue;
            }
        }
        // Link [label](url)
        if chars[i] == '[' {
            if let Some((label, url, next)) = parse_md_link(&chars, i) {
                if url.starts_with("http://") || url.starts_with("https://") {
                    out.push_str(&format!("<a href=\"{}\">{}</a>", escape_html(&url), render_inline_html(&label)));
                } else {
                    out.push_str(&render_inline_html(&label));
                }
                i = next;
                continue;
            }
        }
        // Bold **...**
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if let Some(end) = find_pair(&chars, i + 2, '*', '*') {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str("<b>");
                out.push_str(&render_inline_html(&inner));
                out.push_str("</b>");
                i = end + 2;
                continue;
            }
        }
        // Strikethrough ~~...~~
        if i + 1 < chars.len() && chars[i] == '~' && chars[i + 1] == '~' {
            if let Some(end) = find_pair(&chars, i + 2, '~', '~') {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str("<s>");
                out.push_str(&render_inline_html(&inner));
                out.push_str("</s>");
                i = end + 2;
                continue;
            }
        }
        // Italic *...* (not followed by space)
        if chars[i] == '*' && i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            if let Some(end) = find_char(&chars, i + 1, '*') {
                if end > i + 1 && !chars[end - 1].is_whitespace() {
                    let inner: String = chars[i + 1..end].iter().collect();
                    out.push_str("<i>");
                    out.push_str(&render_inline_html(&inner));
                    out.push_str("</i>");
                    i = end + 1;
                    continue;
                }
            }
        }
        out.push_str(&escape_html(&chars[i].to_string()));
        i += 1;
    }
    out
}

fn find_char(chars: &[char], from: usize, needle: char) -> Option<usize> {
    (from..chars.len()).find(|&idx| chars[idx] == needle)
}

fn find_pair(chars: &[char], from: usize, a: char, b: char) -> Option<usize> {
    (from..chars.len().saturating_sub(1)).find(|&idx| chars[idx] == a && chars[idx + 1] == b)
}

fn parse_md_link(chars: &[char], open_bracket: usize) -> Option<(String, String, usize)> {
    let close_bracket = find_char(chars, open_bracket + 1, ']')?;
    if close_bracket + 1 >= chars.len() || chars[close_bracket + 1] != '(' {
        return None;
    }
    let close_paren = find_char(chars, close_bracket + 2, ')')?;
    let label: String = chars[open_bracket + 1..close_bracket].iter().collect();
    let url: String = chars[close_bracket + 2..close_paren].iter().collect();
    Some((label, url.trim().to_string(), close_paren + 1))
}

/// Convert standard Markdown into Slack `mrkdwn` format.
pub fn markdown_to_slack_mrkdwn(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 32);
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            out.push_str("```\n");
            continue;
        }
        if in_code {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if let Some(heading) = strip_markdown_heading(trimmed) {
            out.push('*');
            out.push_str(&convert_inline_tokens(heading, "*", "~", |l, u| format!("<{u}|{l}>")));
            out.push_str("*\n");
        } else {
            out.push_str(&convert_inline_tokens(line, "*", "~", |l, u| format!("<{u}|{l}>")));
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Convert standard Markdown into WhatsApp formatting (`*bold*`, `~strike~`, `_italic_`, ```` ```code``` ````).
pub fn markdown_to_whatsapp(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 16);
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            out.push_str("```\n");
            continue;
        }
        if in_code {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if let Some(heading) = strip_markdown_heading(trimmed) {
            out.push('*');
            out.push_str(&convert_inline_tokens(heading, "*", "~", |l, u| format!("{l} ({u})")));
            out.push_str("*\n");
        } else {
            out.push_str(&convert_inline_tokens(line, "*", "~", |l, u| format!("{l} ({u})")));
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Convert standard Markdown into clean structured plain text for WeChat Personal (strips raw `**`/`###` clutter).
pub fn markdown_to_wechat_plain(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if let Some(lang) = trimmed.strip_prefix("```") {
            in_code = !in_code;
            if in_code {
                let l = lang.trim();
                if !l.is_empty() {
                    out.push_str(&format!("[{l}]\n"));
                }
            }
            continue;
        }
        if in_code {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if let Some(heading) = strip_markdown_heading(trimmed) {
            out.push_str("【");
            out.push_str(&convert_inline_tokens(heading, "", "", |l, u| if u.starts_with("http") { format!("{l} ({u})") } else { l.to_string() }));
            out.push_str("】\n");
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            out.push_str("• ");
            out.push_str(&convert_inline_tokens(item, "", "", |l, u| if u.starts_with("http") { format!("{l} ({u})") } else { l.to_string() }));
            out.push('\n');
        } else {
            out.push_str(&convert_inline_tokens(line, "", "", |l, u| if u.starts_with("http") { format!("{l} ({u})") } else { l.to_string() }));
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Normalize Markdown for Feishu CardKit v2 `markdown` elements.
pub fn markdown_to_feishu_card_md(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 16);
    let mut in_code = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_code {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        // Feishu card markdown renders h1-h3 cleanly; normalize deeper headings h4-h6 to bold lines.
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if hashes >= 4 && trimmed[hashes..].starts_with(' ') {
            out.push_str("**");
            out.push_str(trimmed[hashes..].trim());
            out.push_str("**\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Extract a DingTalk markdown title (first non-empty line) and normalized body.
pub fn markdown_to_dingtalk(md: &str) -> (String, String) {
    let first = md
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))
        .map(|l| l.trim_start_matches('#').trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Nola");
    let title: String = first.chars().take(48).collect();
    (title, md.to_string())
}

/// Convert standard Markdown into clean inline-styled HTML for Email delivery.
pub fn markdown_to_email_html(md: &str) -> String {
    let body = markdown_to_telegram_html(md).replace('\n', "<br/>\n");
    format!(
        "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;line-height:1.6;color:#111827;\">{body}</div>"
    )
}

fn convert_inline_tokens<F>(line: &str, bold_wrap: &str, strike_wrap: &str, link_fmt: F) -> String
where
    F: Fn(&str, &str) -> String,
{
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            if let Some(end) = find_char(&chars, i + 1, '`') {
                for &c in &chars[i..=end] { out.push(c); }
                i = end + 1;
                continue;
            }
        }
        if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            if let Some((label, url, next)) = parse_md_link(&chars, i + 1) {
                if url.starts_with("http://") || url.starts_with("https://") {
                    out.push_str(&link_fmt(if label.is_empty() { "image" } else { &label }, &url));
                } else if !label.is_empty() {
                    out.push_str(&label);
                }
                i = next;
                continue;
            }
        }
        if chars[i] == '[' {
            if let Some((label, url, next)) = parse_md_link(&chars, i) {
                out.push_str(&link_fmt(&label, &url));
                i = next;
                continue;
            }
        }
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if let Some(end) = find_pair(&chars, i + 2, '*', '*') {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str(bold_wrap);
                out.push_str(&inner);
                out.push_str(bold_wrap);
                i = end + 2;
                continue;
            }
        }
        if i + 1 < chars.len() && chars[i] == '~' && chars[i + 1] == '~' {
            if let Some(end) = find_pair(&chars, i + 2, '~', '~') {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str(strike_wrap);
                out.push_str(&inner);
                out.push_str(strike_wrap);
                i = end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
