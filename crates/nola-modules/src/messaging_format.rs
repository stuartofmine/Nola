// SPDX-License-Identifier: AGPL-3.0-only
//! Turns the Markdown of a reply into what each messaging channel can show, and cuts it
//! into messages of the length the channel takes.

/// Follows the code blocks of a text, line by line.
#[derive(Default)]
struct Fences { open: Option<usize> }

enum Line<'a> { Opens(&'a str), Closes, Code, Text }

impl Fences {
    fn next<'a>(&mut self, line: &'a str) -> Line<'a> {
        let line = line.trim();
        let ticks = line.bytes().take_while(|byte| *byte == b'`').count();
        let info = line[ticks..].trim();
        match self.open {
            Some(open) if ticks >= open && info.is_empty() => { self.open = None; Line::Closes }
            Some(_) => Line::Code,
            None if ticks >= 3 && !info.contains('`') => { self.open = Some(ticks); Line::Opens(info.split_whitespace().next().unwrap_or_default()) }
            None => Line::Text,
        }
    }
}

/// Cut a text into messages of at most `max_chars` characters. A code block that goes on in the
/// next message is closed in this one and opened again there.
pub fn split_markdown_chunks(text: &str, max_chars: usize) -> Vec<String> { split(text, max_chars, |text| text.chars().count()) }

/// The same for a channel that counts the bytes of UTF-8.
pub fn split_markdown_bytes(text: &str, max_bytes: usize) -> Vec<String> { split(text, max_bytes, str::len) }

fn split(text: &str, limit: usize, size: fn(&str) -> usize) -> Vec<String> {
    let limit = limit.max(64);
    if size(text) <= limit { return vec![text.to_owned()]; }
    let (mut chunks, mut chunk) = (Vec::new(), String::new());
    let mut fences = Fences::default();
    // How to close the block we are in, and how to open it again.
    let mut block: Option<(String, String)> = None;
    // Where a block begins that has no line in this message yet.
    let mut bare: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let kind = fences.next(line);
        if chunk.is_empty() && !chunks.is_empty() && line.trim().is_empty() { continue; }
        let mut rest = line;
        loop {
            let closing = block.as_ref().filter(|_| !matches!(kind, Line::Closes)).map_or(0, |(close, _)| size(close) + 1);
            let used = size(&chunk);
            if used + size(rest) + closing <= limit {
                bare = matches!(kind, Line::Opens(_)).then_some(chunk.len());
                chunk.push_str(rest);
                break;
            }
            if let (Line::Closes, Some((close, _))) = (&kind, &block) { chunk.push_str(close); break; }
            // The line is too long for a message of its own.
            if chunk.is_empty() || bare == Some(0) {
                let cut = cut_at(rest, limit.saturating_sub(used + closing), size);
                chunk.push_str(&rest[..cut]);
                (rest, bare) = (&rest[cut..], None);
            }
            if let Some(start) = bare.take() { chunk.truncate(start); } else if let Some((close, _)) = &block {
                if !chunk.ends_with('\n') { chunk.push('\n'); }
                chunk.push_str(close);
            }
            chunks.push(chunk.trim_end().to_owned());
            chunk.clear();
            if let Some((_, open)) = &block { chunk = format!("{open}\n"); bare = Some(0); }
        }
        match kind {
            Line::Opens(language) => {
                let ticks = "`".repeat(fences.open.unwrap_or(3));
                let open = if size(language) <= 24 { format!("{ticks}{language}") } else { ticks.clone() };
                block = Some((ticks, open));
            }
            Line::Closes => block = None,
            _ => {}
        }
    }
    if !chunk.trim().is_empty() && !(bare == Some(0) && !chunks.is_empty()) { chunks.push(chunk); }
    chunks
}

/// Where to cut a line, at the end of a word or a sentence if there is one near.
fn cut_at(line: &str, limit: usize, size: fn(&str) -> usize) -> usize {
    let mut used = 0;
    let end = line.char_indices().find_map(|(at, ch)| {
        used += size(ch.encode_utf8(&mut [0; 4]));
        (used > limit && at > 0).then_some(at)
    }).unwrap_or(line.len());
    line[..end].char_indices().rev().find(|(_, ch)| ch.is_whitespace() || "，。！？；、".contains(*ch))
        .map(|(at, ch)| at + ch.len_utf8()).filter(|at| *at > end / 2).unwrap_or(end)
}

/// How a channel writes what Markdown can say. The pairs stand before and after the text.
struct Dialect {
    heading: [&'static str; 2],
    bold: [&'static str; 2],
    italic: [&'static str; 2],
    strike: [&'static str; 2],
    code: [&'static str; 2],
    bullet: Option<&'static str>,
    /// Before the quote, before each of its lines, and after it.
    quote: [&'static str; 3],
    line_end: &'static str,
    plain: fn(&str) -> String,
    /// The text of the link is written in the dialect already.
    link: fn(&str, &str) -> String,
    /// The language and the text of a code block.
    block: fn(&str, &str) -> String,
}

const TELEGRAM: Dialect = Dialect {
    heading: ["<b>", "</b>"], bold: ["<b>", "</b>"], italic: ["<i>", "</i>"], strike: ["<s>", "</s>"], code: ["<code>", "</code>"],
    bullet: Some("• "), quote: ["<blockquote>", "", "</blockquote>"], line_end: "\n", plain: escape_html,
    link: |label, url| format!("<a href=\"{}\">{label}</a>", escape_html(url)),
    block: |language, text| if language.is_empty() { format!("<pre>{}</pre>", escape_html(text)) } else {
        format!("<pre><code class=\"language-{}\">{}</code></pre>", escape_html(language), escape_html(text))
    },
};

const EMAIL: Dialect = Dialect { line_end: "<br/>\n", ..TELEGRAM };

const SLACK: Dialect = Dialect {
    heading: ["*", "*"], bold: ["*", "*"], italic: ["_", "_"], strike: ["~", "~"], code: ["`", "`"],
    bullet: Some("• "), quote: ["", "> ", ""], line_end: "\n",
    // Also keeps a reply from calling everybody with `<!channel>`.
    plain: |text| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"),
    link: |label, url| format!("<{}|{label}>", (SLACK.plain)(&url.replace('|', "%7C"))),
    block: |_, text| format!("```\n{}\n```", (SLACK.plain)(text)),
};

const WHATSAPP: Dialect = Dialect {
    bullet: None, plain: str::to_owned, link: link_as_text, block: |_, text| format!("```\n{text}\n```"), ..SLACK
};

const PLAIN: Dialect = Dialect {
    heading: ["【", "】"], bold: ["", ""], italic: ["", ""], strike: ["", ""], bullet: Some("• "),
    block: |language, text| {
        let text = text.lines().map(|line| format!("  {line}")).collect::<Vec<_>>().join("\n");
        if language.is_empty() { text } else { format!("[{language}]\n{text}") }
    },
    ..WHATSAPP
};

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn link_as_text(label: &str, url: &str) -> String { if label == url { url.to_owned() } else { format!("{label} ({url})") } }

fn heading(line: &str) -> Option<&str> {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    line[level..].strip_prefix(' ').filter(|_| (1..=6).contains(&level)).map(str::trim)
}

fn render(markdown: &str, to: &Dialect) -> String {
    let mut out = String::with_capacity(markdown.len() + 64);
    let mut fences = Fences::default();
    let (mut language, mut code, mut quoted) = (String::new(), None::<Vec<&str>>, Vec::<String>::new());
    let end_quote = |out: &mut String, quoted: &mut Vec<String>| {
        if quoted.is_empty() { return; }
        let lines = quoted.drain(..).map(|line| format!("{}{line}", to.quote[1])).collect::<Vec<_>>().join(to.line_end);
        out.push_str(&format!("{}{lines}{}\n", to.quote[0], to.quote[2]));
    };
    for line in markdown.lines() {
        let kind = fences.next(line);
        let text = line.trim_start();
        if let (Line::Text, Some(quote)) = (&kind, text.strip_prefix('>')) { quoted.push(inline(quote.trim(), to)); continue; }
        end_quote(&mut out, &mut quoted);
        match kind {
            Line::Opens(name) => (language, code) = (name.to_owned(), Some(Vec::new())),
            Line::Code => { if let Some(code) = &mut code { code.push(line); } }
            Line::Closes => { if let Some(code) = code.take() { out.push_str(&(to.block)(&language, &code.join("\n"))); out.push('\n'); } }
            Line::Text => {
                let indent = &line[..line.len() - text.len()];
                let item = ["- ", "* ", "+ "].iter().find_map(|mark| text.strip_prefix(mark));
                if let Some(heading) = heading(text) {
                    // A heading is bold as a whole.
                    let within = Dialect { bold: if to.heading == to.bold { ["", ""] } else { to.bold }, ..*to };
                    out.push_str(&format!("{}{}{}", to.heading[0], inline(heading, &within), to.heading[1]));
                } else if let (Some(item), Some(bullet)) = (item, to.bullet) {
                    out.push_str(&format!("{indent}{bullet}{}", inline(item, to)));
                } else {
                    out.push_str(&inline(line, to));
                }
                out.push_str(to.line_end);
            }
        }
    }
    end_quote(&mut out, &mut quoted);
    // The reply is still being written.
    if let Some(code) = code.filter(|code| !code.is_empty()) { out.push_str(&(to.block)(&language, &code.join("\n"))); }
    let out = out.trim_end();
    out.strip_suffix(to.line_end.trim_end()).unwrap_or(out).trim_end().to_owned()
}

fn inline(text: &str, to: &Dialect) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    let wrap = |[before, after]: [&str; 2], text: &str| format!("{before}{text}{after}");
    while let Some(first) = rest.chars().next() {
        let run = rest.chars().take_while(|ch| *ch == first).count() * first.len_utf8();
        if first == '`' {
            if let Some(end) = rest[run..].find(&rest[..run]) {
                out.push_str(&wrap(to.code, &(to.plain)(&rest[run..run + end])));
                rest = &rest[run + end + run..];
                continue;
            }
        }
        if let Some((label, address, after)) = link(rest.strip_prefix('!').unwrap_or(rest)) {
            let label = if label.is_empty() { (to.plain)(address) } else { inline(label, to) };
            // The place of a file on this computer says nothing to somebody in a chat.
            let leads_there = ["http://", "https://"].iter().any(|scheme| address.starts_with(scheme));
            out.push_str(&if leads_there { (to.link)(&label, address) } else { label });
            rest = after;
            continue;
        }
        let emphasis = match first {
            '*' => marked(rest, "***").map(|(inner, after)| (wrap(to.bold, &wrap(to.italic, &inline(inner, to))), after))
                .or_else(|| marked(rest, "**").map(|(inner, after)| (wrap(to.bold, &inline(inner, to)), after)))
                .or_else(|| marked(rest, "*").filter(|_| run == 1).map(|(inner, after)| (wrap(to.italic, &inline(inner, to)), after))),
            '~' => marked(rest, "~~").map(|(inner, after)| (wrap(to.strike, &inline(inner, to)), after)),
            _ => None,
        };
        if let Some((written, after)) = emphasis { out.push_str(&written); rest = after; continue; }
        let end = rest[run..].find(['`', '!', '[', '*', '~']).map_or(rest.len(), |at| run + at);
        out.push_str(&(to.plain)(&rest[..end]));
        rest = &rest[end..];
    }
    out
}

/// The text between two `mark`s at the start of `text`, and what follows.
fn marked<'a>(text: &'a str, mark: &str) -> Option<(&'a str, &'a str)> {
    let inner = text.strip_prefix(mark).filter(|inner| !inner.starts_with(char::is_whitespace))?;
    let mut at = 0;
    while let Some(start) = inner[at..].find(mark).map(|found| at + found) {
        let run = inner[start..].bytes().take_while(|byte| *byte == mark.as_bytes()[0]).count();
        let end = start + run - mark.len();
        // Two stars within a single pair belong to bold text.
        let ends = end > 0 && (mark.len() > 1 || run % 2 == 1) && !inner[..end].ends_with(char::is_whitespace);
        if ends { return Some((&inner[..end], &inner[end + mark.len()..])); }
        at = start + run;
    }
    None
}

/// `[label](address)` at the start of `text`, and what follows.
pub(crate) fn link(text: &str) -> Option<(&str, &str, &str)> {
    let closing = |text: &str, open: char, close: char| {
        let mut depth = 0usize;
        text.char_indices().find_map(|(at, ch)| {
            if ch == open { depth += 1; } else if ch == close { depth = depth.saturating_sub(1); }
            (ch == close && depth == 0).then_some(at)
        })
    };
    if !text.starts_with('[') { return None; }
    let label_end = closing(text, '[', ']')?;
    let target = text[label_end + 1..].strip_prefix('(').map(|_| &text[label_end + 1..])?;
    let target_end = closing(target, '(', ')')?;
    let address = target[1..target_end].trim();
    let address = match address.strip_prefix('<') {
        Some(inner) => inner.split('>').next().unwrap_or_default(),
        // A title may follow.
        None => address.split(" \"").next().unwrap_or_default(),
    };
    Some((&text[1..label_end], address.trim(), &target[target_end + 1..]))
}

/// Telegram Bot API, `parse_mode = "HTML"`.
pub fn markdown_to_telegram_html(markdown: &str) -> String { render(markdown, &TELEGRAM) }

/// Slack `mrkdwn`.
pub fn markdown_to_slack_mrkdwn(markdown: &str) -> String { render(markdown, &SLACK) }

pub fn markdown_to_whatsapp(markdown: &str) -> String { render(markdown, &WHATSAPP) }

/// Text without any marks, for WeChat Personal.
pub fn markdown_to_wechat_plain(markdown: &str) -> String { render(markdown, &PLAIN) }

pub fn markdown_to_email_html(markdown: &str) -> String {
    let body = render(markdown, &EMAIL);
    format!("<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;line-height:1.6;color:#111827;\">{body}</div>")
}

/// Feishu CardKit v2 shows Markdown, with three levels of headings.
pub fn markdown_to_feishu_card_md(markdown: &str) -> String {
    let mut fences = Fences::default();
    let lines: Vec<String> = markdown.lines().map(|line| match (fences.next(line), heading(line.trim_start())) {
        (Line::Text, Some(heading)) if line.trim_start().starts_with("####") => format!("**{heading}**"),
        _ => line.to_owned(),
    }).collect();
    lines.join("\n").trim_end().to_owned()
}

/// DingTalk shows Markdown, and the title in its list of chats.
pub fn markdown_to_dingtalk(markdown: &str) -> (String, String) {
    let first = markdown.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with("```"))
        .map(|line| render(heading(line).unwrap_or(line), &PLAIN)).filter(|title| !title.is_empty());
    (first.map_or_else(|| "Nola".to_owned(), |title| title.chars().take(48).collect()), markdown.to_owned())
}
