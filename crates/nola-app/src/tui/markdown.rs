// SPDX-License-Identifier: AGPL-3.0-only
//! Markdown for the terminal.

use std::iter::Peekable;
use std::rc::Rc;

use nola_types::markdown::{live_markdown, readable_emphasis, EMPHASIS_JOINER};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::{char_display_width, consume_csi, sanitize_display_text, str_display_width, wrap_ansi_hard};

const RESET: &str = "\x1b[0m";
const BORDER: &str = "\x1b[38;5;240m";
const MARKER: &str = "\x1b[38;5;110m";
const CODE: &str = "\x1b[48;5;237m\x1b[38;5;253m";
const PANEL: &str = "\x1b[48;5;236m";
const MIN_COLUMN: usize = 8;
/// Columns between two columns of a table.
const GAP: usize = 3;

pub(super) type Lines = Rc<[String]>;

/// One block at the top level of a reply.
struct Block {
    /// Line in the source where the block starts.
    line: usize,
    gap: bool,
    heading: bool,
    lines: Vec<String>,
}

pub(super) fn render_markdown(source: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for block in blocks(source, "", false, width).into_iter().filter(|block| !block.lines.is_empty()) {
        if block.gap && !lines.is_empty() { lines.push(String::new()); }
        lines.extend(block.lines);
    }
    if lines.is_empty() { lines.push(String::new()); }
    lines
}

/// A reply that is still arriving. Only the last block is rendered again.
#[derive(Default)]
pub(super) struct LiveMarkdown {
    width: usize,
    /// Bytes of the reply that `settled` covers.
    start: usize,
    after_heading: bool,
    settled: Vec<Lines>,
    seen: usize,
    tail: Option<Lines>,
}

impl LiveMarkdown {
    /// `live` is false once the reply is complete.
    pub(super) fn update(&mut self, text: &str, width: usize, live: bool) -> impl Iterator<Item = Lines> + '_ {
        if self.width != width || text.len() < self.seen || !text.is_char_boundary(self.start) {
            *self = Self { width, ..Self::default() };
        }
        if self.tail.is_none() || self.seen != text.len() || !live {
            self.seen = text.len();
            self.render(text, live);
        }
        self.settled.iter().chain(&self.tail).cloned()
    }

    fn render(&mut self, text: &str, is_live: bool) {
        let source = &text[self.start..];
        let live = if is_live { live_markdown(source) } else { source.to_string() };
        let mut parsed = blocks(&live, &text[..self.start], self.after_heading, self.width);
        let last = parsed.pop();
        for block in parsed {
            self.after_heading = block.heading;
            self.settled.push(self.with_gap(block));
        }
        self.tail = Some(match last {
            Some(block) => {
                self.start += source.split_inclusive('\n').take(block.line).map(str::len).sum::<usize>();
                self.with_gap(block)
            }
            None => Rc::from([]),
        });
    }

    fn with_gap(&self, mut block: Block) -> Lines {
        if block.gap && !self.settled.is_empty() && !block.lines.is_empty() { block.lines.insert(0, String::new()); }
        Rc::from(block.lines)
    }
}

fn is_blank(line: &str) -> bool { line.trim_matches([' ', '\t', '\r', '\n', '>']).is_empty() }

/// `before` is the text in front of `source`. It decides the space above the first block.
fn blocks(source: &str, before: &str, after_heading: bool, width: usize) -> Vec<Block> {
    let source = &*readable_emphasis(source);
    let source = &*dollar_math(source);
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_MATH;
    let events = Parser::new_ext(source, options).into_offset_iter().map(|(event, range)| (event, range.start));
    let mut writer = Writer { events: events.peekable(), source };
    let mut out: Vec<Block> = Vec::new();
    let mut after_heading = after_heading;
    while let Some(&(ref event, start)) = writer.events.peek() {
        let heading = matches!(event, Event::Start(Tag::Heading { .. }));
        let first_line = !source[..start].contains('\n');
        let blank = if first_line { before.ends_with("\n\n") || is_blank(before.trim_end_matches('\n').rsplit('\n').next().unwrap_or("")) }
            else { writer.blank_above(start) };
        let lines = writer.block(width.max(20), "");
        out.push(Block { line: source[..start].matches('\n').count(), gap: !after_heading && (blank || heading), heading, lines });
        after_heading = heading;
    }
    out
}

/// Models write `\(x\)` and `\[x\]`. The parser reads `$x$` and `$$x$$`.
fn dollar_math(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.contains("\\(") && !source.contains("\\[") { return source.into(); }
    let mut out = String::with_capacity(source.len());
    let mut fenced = false;
    for line in source.split_inclusive('\n') {
        let fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        fenced ^= fence;
        if fenced || fence { out.push_str(line); continue; }
        for (i, part) in line.split('`').enumerate() {
            if i > 0 { out.push('`'); }
            if i % 2 == 1 { out.push_str(part); continue; }
            let part = part.replace("\\[", "$$").replace("\\]", "$$");
            let mut rest = part.as_str();
            while let Some((text, math)) = rest.split_once("\\(") {
                let Some((math, after)) = math.split_once("\\)") else { break };
                out.push_str(text);
                out.push_str(&format!("${}$", math.trim()));
                rest = after;
            }
            out.push_str(rest);
        }
    }
    out.into()
}

struct Writer<'a, I: Iterator<Item = (Event<'a>, usize)>> { events: Peekable<I>, source: &'a str }

impl<'a, I: Iterator<Item = (Event<'a>, usize)>> Writer<'a, I> {
    fn blank_above(&self, start: usize) -> bool {
        let line = self.source[..start].rfind('\n').unwrap_or(0);
        is_blank(self.source[..line].rsplit('\n').next().unwrap_or("")) && line > 0
    }

    /// Reads one block. `base` is the style of the text around it.
    fn block(&mut self, width: usize, base: &str) -> Vec<String> {
        let Some((event, _)) = self.events.peek() else { return Vec::new() };
        match event {
            Event::Start(tag) if is_block(tag) => {}
            Event::Rule => {
                self.events.next();
                return vec![format!("\x1b[38;5;238m{}{RESET}", "─".repeat(width))];
            }
            Event::End(_) => { self.events.next(); return Vec::new(); }
            // A tight list item holds its text without a paragraph.
            _ => return wrap(&self.inline(base), width),
        }
        let Some((Event::Start(tag), _)) = self.events.next() else { return Vec::new() };
        match tag {
            Tag::Heading { level, .. } => {
                let style = match level { HeadingLevel::H1 => "\x1b[1;38;5;110m", HeadingLevel::H2 => "\x1b[1m", _ => "\x1b[1;38;5;250m" };
                let text = self.inline(style);
                self.events.next();
                wrap(&text, width)
            }
            Tag::CodeBlock(kind) => {
                let lang = match &kind { CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(), CodeBlockKind::Indented => String::new() };
                let mut code = String::new();
                for (event, _) in self.events.by_ref() {
                    match event { Event::Text(text) => code.push_str(&text), _ => break }
                }
                // A terminal has no controls. It shows what an interface says.
                if matches!(lang.to_ascii_lowercase().as_str(), "nola-ui" | "a2ui") {
                    let said = nola_modules::a2ui_text::source_as_markdown(&code);
                    return if said.is_empty() { Vec::new() } else { render_markdown(&said, width) };
                }
                code_panel(&lang, &code.replace(EMPHASIS_JOINER, ""), width)
            }
            Tag::BlockQuote(_) => {
                let lines = self.children(width.saturating_sub(2), "\x1b[38;5;248m");
                lines.into_iter().map(|line| format!("\x1b[38;5;245m▎{RESET} {line}")).collect()
            }
            Tag::List(first) => self.list(first, width, base),
            Tag::Table(aligns) => self.table(&aligns, width),
            Tag::HtmlBlock => {
                let mut html = String::new();
                for (event, _) in self.events.by_ref() {
                    match event { Event::Html(text) | Event::Text(text) => html.push_str(&text), _ => break }
                }
                html.trim_end().lines().flat_map(|line| wrap(&format!("\x1b[38;5;246m{line}{RESET}"), width)).collect()
            }
            _ => {
                let text = self.inline(base);
                self.events.next();
                let mut lines = wrap(&text, width);
                // A formula has its own lines. The space around the paragraph is enough.
                let blank = |line: &String| str_display_width(line) == 0;
                while lines.len() > 1 && lines.last().is_some_and(blank) { lines.pop(); }
                let lead = lines.iter().take_while(|line| blank(line)).count().min(lines.len() - 1);
                lines.drain(..lead);
                lines
            }
        }
    }

    /// Blocks up to the end of the container, spaced as they are in the source.
    fn children(&mut self, width: usize, base: &str) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        while let Some(&(ref event, start)) = self.events.peek() {
            if matches!(event, Event::End(_)) { self.events.next(); break; }
            if !lines.is_empty() && self.blank_above(start) { lines.push(String::new()); }
            lines.extend(self.block(width, base));
        }
        lines
    }

    fn list(&mut self, first: Option<u64>, width: usize, base: &str) -> Vec<String> {
        let (mut lines, mut number) = (Vec::new(), first);
        while let Some((event, start)) = self.events.next() {
            if !matches!(event, Event::Start(Tag::Item)) { break; }
            if !lines.is_empty() && self.blank_above(start) { lines.push(String::new()); }
            let mut marker = number.map_or_else(|| "•".to_string(), |n| format!("{n}."));
            number = number.map(|n| n + 1);
            if let Some((Event::TaskListMarker(done), _)) = self.events.peek() {
                marker = if *done { "☑" } else { "☐" }.to_string();
                self.events.next();
            }
            let indent = str_display_width(&marker) + 1;
            let content = self.children(width.saturating_sub(indent).max(8), base);
            lines.push(format!("{MARKER}{marker}{RESET} {}", content.first().map_or("", String::as_str)));
            lines.extend(content.iter().skip(1).map(|line| if line.is_empty() { String::new() } else { format!("{}{line}", " ".repeat(indent)) }));
        }
        lines
    }

    /// Text up to the next block. It leaves the event that ends it.
    fn inline(&mut self, base: &str) -> String {
        let mut out = String::from(base);
        let mut styles: Vec<String> = vec![base.to_string()];
        let mut links: Vec<(String, usize)> = Vec::new();
        while let Some((event, _)) = self.events.peek() {
            match event {
                Event::Start(tag) if is_block(tag) => break,
                Event::End(end) if !matches!(end, TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image | TagEnd::Superscript | TagEnd::Subscript) => break,
                Event::Rule => break,
                _ => {}
            }
            let Some((event, _)) = self.events.next() else { break };
            match event {
                Event::Text(text) => {
                    let mut drawn = false;
                    for c in text.chars().filter(|c| *c != EMPHASIS_JOINER) {
                        // The bars of a chart have the color of the app.
                        if matches!(c, '━' | '▁'..='█') != drawn {
                            drawn = !drawn;
                            if drawn { out.push_str(MARKER); } else { out.push_str(RESET); out.push_str(&styles.concat()); }
                        }
                        out.push(c);
                    }
                    if drawn { out.push_str(RESET); out.push_str(&styles.concat()); }
                }
                Event::Code(code) => out.push_str(&format!("{CODE}{}{RESET}{}", code.replace(EMPHASIS_JOINER, ""), styles.concat())),
                Event::InlineMath(tex) => out.push_str(&format!("\x1b[3m{}{RESET}{}", tex_text(&tex), styles.concat())),
                Event::DisplayMath(tex) => {
                    let lines: Vec<String> = tex_text(&tex).lines().map(|line| format!("  \x1b[3m{line}{RESET}")).collect();
                    out.push_str(&format!("{RESET}\n{}\n{}", lines.join("\n"), styles.concat()));
                }
                Event::SoftBreak | Event::HardBreak => out.push('\n'),
                Event::Html(html) | Event::InlineHtml(html) => {
                    let name = html.trim_matches(['<', '>', '/', ' ']);
                    if name.eq_ignore_ascii_case("br") { out.push('\n'); } else { out.push_str(&html); }
                }
                Event::TaskListMarker(done) => out.push_str(if done { "☑ " } else { "☐ " }),
                Event::Start(tag) => {
                    let style = match &tag {
                        Tag::Emphasis => "\x1b[3m",
                        Tag::Strong => "\x1b[1m",
                        Tag::Strikethrough => "\x1b[9m",
                        Tag::Link { .. } | Tag::Image { .. } => "\x1b[4;38;5;110m",
                        _ => "",
                    };
                    out.push_str(style);
                    styles.push(style.to_string());
                    if let Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } = tag { links.push((dest_url.to_string(), out.len())); }
                }
                Event::End(end) => {
                    if styles.len() > 1 { styles.pop(); }
                    out.push_str(RESET);
                    if matches!(end, TagEnd::Link | TagEnd::Image) {
                        if let Some((url, label)) = links.pop() {
                            let shown = url.trim_start_matches("mailto:");
                            if !url.is_empty() && !out[label..].contains(shown) { out.push_str(&format!(" \x1b[38;5;246m({url}){RESET}")); }
                        }
                    }
                    out.push_str(&styles.concat());
                }
                Event::Rule | Event::FootnoteReference(_) => {}
            }
        }
        if out.contains('\x1b') { out.push_str(RESET); }
        out
    }

    fn table(&mut self, aligns: &[Alignment], width: usize) -> Vec<String> {
        let mut rows: Vec<Vec<String>> = Vec::new();
        while let Some((event, _)) = self.events.next() {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    let head = rows.len() == 1;
                    let text = self.inline(if head { "\x1b[38;5;246m" } else { "" });
                    self.events.next();
                    if let Some(row) = rows.last_mut() { row.push(text); }
                }
                Event::End(TagEnd::Table) => break,
                _ => {}
            }
        }
        render_table(&rows, aligns, width)
    }
}

fn is_block(tag: &Tag<'_>) -> bool {
    !matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. } | Tag::Superscript | Tag::Subscript)
}

fn render_table(rows: &[Vec<String>], aligns: &[Alignment], width: usize) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 { return Vec::new(); }
    let cell = |row: &[String], at: usize| row.get(at).cloned().unwrap_or_default();
    let mut widths: Vec<usize> = (0..columns)
        .map(|at| rows.iter().flat_map(|row| cell(row, at).lines().map(str_display_width).max()).max().unwrap_or(0).max(1))
        .collect();
    let gaps = GAP * (columns - 1);
    while widths.iter().sum::<usize>() + gaps > width {
        let Some((at, widest)) = widths.iter().copied().enumerate().max_by_key(|(_, w)| *w) else { break };
        if widest <= MIN_COLUMN { return render_records(rows, width); }
        widths[at] -= 1;
    }

    let rule = format!("{BORDER}{}{RESET}", "─".repeat(widths.iter().sum::<usize>() + gaps));
    let body: Vec<Vec<Vec<String>>> = rows.iter()
        .map(|row| widths.iter().enumerate().map(|(at, w)| wrap(&cell(row, at), *w)).collect())
        .collect();
    let tall = body.iter().skip(1).any(|row| row.iter().any(|cell| cell.len() > 1));
    // A table without names for its columns starts with its first row.
    let first = usize::from(rows[0].iter().all(|cell| str_display_width(cell) == 0));
    let mut out = Vec::new();
    for (index, row) in body.iter().enumerate().skip(first) {
        if index > first && (index == 1 || tall) { out.push(rule.clone()); }
        for line in 0..row.iter().map(Vec::len).max().unwrap_or(1) {
            let mut text = String::new();
            for (at, cell) in row.iter().enumerate() {
                let content = cell.get(line).map_or("", String::as_str);
                let space = widths[at].saturating_sub(str_display_width(content));
                let before = match aligns.get(at) { Some(Alignment::Right) => space, Some(Alignment::Center) => space / 2, _ => 0 };
                if at > 0 { text.push_str(&" ".repeat(GAP)); }
                text.push_str(&format!("{}{content}", " ".repeat(before)));
                if at + 1 < columns { text.push_str(&" ".repeat(space - before)); }
            }
            out.push(text);
        }
    }
    out
}

/// A table that is too wide for the window becomes one list per row.
fn render_records(rows: &[Vec<String>], width: usize) -> Vec<String> {
    let Some((head, body)) = rows.split_first() else { return Vec::new() };
    let mut out = Vec::new();
    for (index, row) in body.iter().enumerate() {
        if index > 0 { out.push(format!("\x1b[38;5;238m{}{RESET}", "─".repeat(width.min(24)))); }
        for (at, cell) in row.iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            out.extend(wrap(&format!("{}: {cell}", head.get(at).map_or("", String::as_str)), width));
        }
    }
    if body.is_empty() { out.extend(wrap(&head.join(" · "), width)); }
    out
}

/// Code stands on its own background. Without a frame it can be copied as it is.
fn code_panel(lang: &str, code: &str, width: usize) -> Vec<String> {
    let mut state = CodeState::Plain;
    let code = code.trim_end_matches('\n').split('\n').flat_map(|line| wrap_ansi_hard(&highlight(lang, line, &mut state), width.saturating_sub(4).max(16)));
    let name = (!lang.is_empty()).then(|| format!("\x1b[38;5;245m{}", sanitize_display_text(lang)));
    name.into_iter().chain(code).map(|line| {
        let room = width.saturating_sub(2 + str_display_width(&line));
        format!("{PANEL}  {}{}{RESET}", line.replace(RESET, &format!("{RESET}{PANEL}")), " ".repeat(room))
    }).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum CodeState { Plain, Comment }

const KEYWORDS: &str = " abstract and as assert async await bool break case catch class const continue crate def default defer del delete do done dyn echo elif else end enum esac except export extends extension extern false fi final finally fn for from func function fun global goto guard if impl implements import in inline instanceof interface internal is lambda let local loop match mod module move mut namespace new nil nonlocal not null None or override package pass private protected protocol pub public raise readonly ref return self Self sealed select static struct super switch template then this throw throws trait true True False try type typeof undefined union unsafe until use using val var virtual void when where while with yield ";

/// Colors for comments, strings, numbers and keywords. It is not a parser.
fn highlight(lang: &str, line: &str, state: &mut CodeState) -> String {
    const PLAIN: &str = "\x1b[38;5;252m";
    const COMMENT: &str = "\x1b[38;5;246m";
    let line = sanitize_display_text(line);
    let lang = lang.to_ascii_lowercase();
    if matches!(lang.as_str(), "diff" | "patch") {
        let style = if line.starts_with("+++") || line.starts_with("---") { "\x1b[1;38;5;110m" }
            else if line.starts_with("@@") { "\x1b[38;5;141m" }
            else if line.starts_with('+') { "\x1b[38;5;114m" }
            else if line.starts_with('-') { "\x1b[38;5;203m" }
            else { "\x1b[38;5;248m" };
        return format!("{style}{line}{RESET}");
    }
    if matches!(lang.as_str(), "" | "text" | "txt" | "plain" | "plaintext" | "code" | "markdown" | "md" | "output" | "console" | "log") {
        return format!("{PLAIN}{line}{RESET}");
    }
    let hash = matches!(lang.as_str(), "python" | "py" | "ruby" | "rb" | "sh" | "bash" | "zsh" | "shell" | "fish" | "yaml" | "yml" | "toml" | "dockerfile" | "makefile" | "make" | "perl" | "r" | "elixir" | "ini" | "conf" | "nix" | "powershell" | "ps1");
    let dashes = matches!(lang.as_str(), "sql" | "lua" | "haskell" | "hs");
    let mut out = String::with_capacity(line.len() * 2);
    let mut rest: &str = &line;
    let mut previous = ' ';
    while let Some(c) = rest.chars().next() {
        let (style, len) = if *state == CodeState::Comment || rest.starts_with("/*") && !hash {
            let end = rest.find("*/").map(|at| at + 2);
            *state = if end.is_some() { CodeState::Plain } else { CodeState::Comment };
            (COMMENT, end.unwrap_or(rest.len()))
        } else if (hash && c == '#' && previous.is_whitespace()) || (dashes && rest.starts_with("--")) || (!hash && !dashes && rest.starts_with("//") && previous != ':') {
            (COMMENT, rest.len())
        } else if matches!(c, '"' | '\'' | '`') {
            match string_end(rest, c) {
                // A quote without a partner is a lifetime or an apostrophe.
                Some(end) if c != '\'' || lang != "rust" && lang != "rs" || end <= 6 => ("\x1b[38;5;114m", end),
                _ => (PLAIN, 1),
            }
        } else if c.is_ascii_digit() {
            ("\x1b[38;5;215m", rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '_').unwrap_or(rest.len()))
        } else if c.is_alphabetic() || c == '_' {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            let word = &rest[..end];
            let keyword = previous != '.' && KEYWORDS.contains(&format!(" {word} "))
                || lang == "sql" && KEYWORDS_SQL.contains(&format!(" {} ", word.to_ascii_lowercase()));
            (if keyword { "\x1b[38;5;141m" } else if rest[end..].starts_with('(') { "\x1b[38;5;110m" } else { PLAIN }, end)
        } else {
            (PLAIN, c.len_utf8())
        };
        let (token, tail) = rest.split_at(len);
        if !out.ends_with(style) { out.push_str(style); }
        out.push_str(token);
        previous = token.chars().next_back().unwrap_or(' ');
        rest = tail;
    }
    if !out.is_empty() { out.push_str(RESET); }
    out
}

const KEYWORDS_SQL: &str = " add all alter and as asc between by case create delete desc distinct drop else end exists from group having in index inner insert into is join key left like limit not null on or order outer primary references right select set table then union unique update values view when where with ";

fn string_end(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    text.char_indices().skip(1).find_map(|(at, c)| {
        let end = c == quote && !escaped;
        escaped = c == '\\' && !escaped;
        end.then_some(at + 1)
    })
}

/// Readable text for common TeX. Unknown commands keep their name.
fn tex_text(tex: &str) -> String {
    let tex = tex.trim();
    let mut out = String::with_capacity(tex.len());
    let mut chars = tex.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut name = String::new();
                while let Some(c) = chars.next_if(char::is_ascii_alphabetic) { name.push(c); }
                if name.is_empty() {
                    match chars.next() { Some('\\') => out.push('\n'), Some(',' | ';' | ':' | ' ' | '!') => out.push(' '), Some(c) => out.push(c), None => {} }
                    continue;
                }
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let (top, bottom) = (tex_group(&mut chars), tex_group(&mut chars));
                        out.push_str(&format!("{}/{}", tex_wrapped(&top), tex_wrapped(&bottom)));
                    }
                    "sqrt" => out.push_str(&format!("√{}", tex_wrapped(&tex_group(&mut chars)))),
                    "text" | "mathrm" | "mathbf" | "mathit" | "mathbb" | "mathcal" | "operatorname" | "textbf" | "boxed" => out.push_str(&tex_group(&mut chars)),
                    "begin" | "end" => { tex_group(&mut chars); }
                    "left" | "right" | "big" | "Big" | "bigl" | "bigr" | "displaystyle" | "limits" => {}
                    "quad" | "qquad" => out.push_str("  "),
                    _ => match TEX.iter().find(|(command, _)| *command == name) { Some((_, symbol)) => out.push_str(symbol), None => out.push_str(&name) },
                }
            }
            '^' | '_' => {
                let group = tex_group(&mut chars);
                let table = if c == '^' { SUPERSCRIPT } else { SUBSCRIPT };
                let small: Option<String> = group.chars().map(|c| table.iter().find(|(from, _)| *from == c).map(|(_, to)| *to)).collect();
                match small { Some(small) => out.push_str(&small), None => { out.push(c); out.push_str(&tex_wrapped(&group)); } }
            }
            '{' | '}' | '&' => {}
            _ => out.push(c),
        }
    }
    out.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

fn tex_group(chars: &mut Peekable<std::str::Chars<'_>>) -> String {
    while chars.next_if(|c| *c == ' ').is_some() {}
    match chars.next() {
        Some('{') => {
            let (mut depth, mut group) = (1, String::new());
            for c in chars.by_ref() {
                match c { '{' => depth += 1, '}' => depth -= 1, _ => {} }
                if depth == 0 { break; }
                group.push(c);
            }
            tex_text(&group)
        }
        Some('\\') => {
            let mut name = String::from("\\");
            while let Some(c) = chars.next_if(char::is_ascii_alphabetic) { name.push(c); }
            tex_text(&name)
        }
        Some(c) => c.to_string(),
        None => String::new(),
    }
}

fn tex_wrapped(group: &str) -> String {
    if group.chars().all(char::is_alphanumeric) { group.to_string() } else { format!("({group})") }
}

const TEX: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("varepsilon", "ε"), ("zeta", "ζ"), ("eta", "η"),
    ("theta", "θ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"), ("xi", "ξ"), ("pi", "π"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"),
    ("phi", "φ"), ("varphi", "φ"), ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"),
    ("Lambda", "Λ"), ("Sigma", "Σ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"), ("Pi", "Π"), ("sum", "∑"), ("prod", "∏"), ("int", "∫"),
    ("partial", "∂"), ("nabla", "∇"), ("infty", "∞"), ("times", "×"), ("cdot", "·"), ("div", "÷"), ("pm", "±"), ("mp", "∓"),
    ("le", "≤"), ("leq", "≤"), ("ge", "≥"), ("geq", "≥"), ("neq", "≠"), ("ne", "≠"), ("approx", "≈"), ("equiv", "≡"), ("sim", "∼"),
    ("propto", "∝"), ("in", "∈"), ("notin", "∉"), ("subset", "⊂"), ("subseteq", "⊆"), ("cup", "∪"), ("cap", "∩"), ("emptyset", "∅"),
    ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("land", "∧"), ("lor", "∨"), ("to", "→"), ("rightarrow", "→"), ("leftarrow", "←"),
    ("Rightarrow", "⇒"), ("Leftrightarrow", "⇔"), ("implies", "⇒"), ("iff", "⇔"), ("mapsto", "↦"), ("ldots", "…"), ("cdots", "⋯"),
    ("dots", "…"), ("langle", "⟨"), ("rangle", "⟩"), ("mid", "|"), ("circ", "∘"), ("star", "⋆"), ("angle", "∠"), ("perp", "⊥"),
];
const SUPERSCRIPT: &[(char, char)] = &[
    ('0', '⁰'), ('1', '¹'), ('2', '²'), ('3', '³'), ('4', '⁴'), ('5', '⁵'), ('6', '⁶'), ('7', '⁷'), ('8', '⁸'), ('9', '⁹'),
    ('+', '⁺'), ('-', '⁻'), ('=', '⁼'), ('(', '⁽'), (')', '⁾'), ('n', 'ⁿ'), ('i', 'ⁱ'), ('T', 'ᵀ'), ('x', 'ˣ'), ('k', 'ᵏ'),
];
const SUBSCRIPT: &[(char, char)] = &[
    ('0', '₀'), ('1', '₁'), ('2', '₂'), ('3', '₃'), ('4', '₄'), ('5', '₅'), ('6', '₆'), ('7', '₇'), ('8', '₈'), ('9', '₉'),
    ('+', '₊'), ('-', '₋'), ('=', '₌'), ('(', '₍'), (')', '₎'), ('i', 'ᵢ'), ('j', 'ⱼ'), ('n', 'ₙ'), ('k', 'ₖ'), ('t', 'ₜ'), ('x', 'ₓ'),
];

// Characters that cannot start or end a line of Chinese or Japanese text.
const NO_LINE_START: &str = "，。、；：？！）」』】》〉”’…—～·％,.;:?!)]}%";
const NO_LINE_END: &str = "（「『【《〈“‘([{";

/// Wraps styled text between words. Lines never start with closing punctuation.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') { wrap_line(&sanitize_display_text(line), width.max(1), &mut out); }
    // The style of one line continues on the next.
    let mut style = String::new();
    for line in &mut out {
        let carried = style.clone();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\x1b' || chars.peek() != Some(&'[') { continue; }
            let code = consume_csi(&mut chars);
            if code == RESET { style.clear(); } else if code.ends_with('m') { style.push_str(&code); }
        }
        if !carried.is_empty() { line.insert_str(0, &carried); }
        if !style.is_empty() { line.push_str(RESET); }
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let (mut current, mut used) = (String::new(), 0);
    // The last place where the line can end: bytes and columns before it.
    let mut stop: Option<(usize, usize)> = None;
    let mut previous: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') { current.push_str(&consume_csi(&mut chars)); continue; }
        let columns = char_display_width(c);
        let can_break = previous.is_some_and(|p| {
            p == ' ' && c != ' ' || (columns == 2 || char_display_width(p) == 2) && c != ' ' && !NO_LINE_START.contains(c) && !NO_LINE_END.contains(p)
                || p == '-' && c.is_alphabetic()
        });
        if can_break { stop = Some((current.len(), used)); }
        if used + columns > width && used > 0 {
            if c == ' ' { previous = Some(c); continue; }
            let (at, before) = stop.take().filter(|(_, columns)| *columns > 0).unwrap_or((current.len(), used));
            let rest = current.split_off(at);
            out.push(std::mem::replace(&mut current, rest));
            used -= before;
        }
        current.push(c);
        used += columns;
        previous = Some(c);
    }
    out.push(current);
}
