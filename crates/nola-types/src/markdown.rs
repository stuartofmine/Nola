// SPDX-License-Identifier: AGPL-3.0-only
//! Markdown rules shared by every client.
//!
//! [`live_markdown`] is the text to render for a reply that is still arriving.
//! Markdown changes meaning as it grows: "text\n-" is a heading until the list item
//! arrives, a table header is a row of pipes and "**bold" is plain text. Showing
//! those states makes finished lines jump. So the end of the text is held back until
//! its meaning is known, and open spans are closed.
//!
//! [`readable_emphasis`] applies to live and finished text.
//!
//! The terminal calls this directly and the mobile and desktop apps call it
//! through the C ABI. The web client renders without a round trip, so
//! `apps/web/frontend/src/lib/markdown.ts` carries a copy. Keep both the same.

use std::borrow::Cow;

/// Only syntax this close to the end can still be open. It bounds the work per frame.
const INLINE_WINDOW: usize = 1200;
const MAX_LABEL: usize = 240;
const MAX_INLINE_MATH: usize = 160;

fn char_count(bytes: &[u8]) -> usize { bytes.iter().filter(|b| **b & 0xC0 != 0x80).count() }

struct Fence<'a> { marker: &'a str, indent: &'a str }

struct Settled<'a> {
    /// The part of the text that can be shown.
    shown: &'a str,
    /// A code block that is still open.
    fence: Option<Fence<'a>>,
    /// End of the last closed code block.
    body_start: usize,
}

pub fn live_markdown(text: &str) -> String {
    let Settled { shown, fence, body_start } = settle(text);
    if let Some(Fence { marker, indent }) = fence {
        // A closing fence at the margin would end a list and open a second, empty block.
        let newline = if shown.ends_with('\n') { "" } else { "\n" };
        return format!("{shown}{newline}{indent}{marker}");
    }
    let start = shown.rfind("\n\n").map_or(body_start, |blank| body_start.max(blank + 2)).min(shown.len());
    let (head, tail) = shown.split_at(start);
    let mut tail = tail.to_owned();
    if let Some((at, label)) = open_link_address(&tail) { tail = format!("{}{label}", &tail[..at]); }
    close_open_spans(&mut tail);
    format!("{head}{tail}")
}

fn settle(text: &str) -> Settled<'_> {
    let mut fence: Option<Fence<'_>> = None;
    let (mut body_start, mut last_line, mut pos) = (0, 0, 0);
    for line in text.split_inclusive('\n') {
        last_line = pos;
        // A fence can sit inside a list item, so any indent counts.
        let content = line.trim_matches([' ', '\t', '\r', '\n']);
        let marker = content.bytes().next().filter(|b| matches!(b, b'`' | b'~'));
        let run = marker.map_or(0, |m| content.bytes().take_while(|b| *b == m).count());
        match (&fence, marker) {
            (None, Some(m)) if run >= 3 && (m == b'~' || !content[run..].contains('`')) => {
                if !line.ends_with('\n') {
                    // The language is still arriving.
                    let shown = &text[..end_of_line_before(text, last_line)];
                    return Settled { shown, fence: None, body_start: body_start.min(shown.len()) };
                }
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                fence = Some(Fence { marker: &content[..run], indent: &line[..indent] });
            }
            (Some(open), Some(_)) if run >= open.marker.len() && run == content.len() && content.starts_with(open.marker) => {
                fence = None;
                body_start = pos + line.len();
            }
            _ => {}
        }
        pos += line.len();
    }
    if let Some(open) = &fence {
        // The closing fence may be arriving. Part of it is not code.
        let tail = text[last_line..].trim_matches([' ', '\t']);
        let closing = !tail.is_empty() && tail.bytes().all(|b| b == open.marker.as_bytes()[0]);
        let shown = if closing { &text[..last_line] } else { text };
        return Settled { shown, fence, body_start };
    }

    let mut end = text.len();
    loop {
        let body = &text[body_start..end];
        let mut next = unformed_line_start(body);
        next = body[..next].trim_end_matches(['*', '_', '~', '`']).len();
        next = unformed_inline_start(&body[..next]);
        if body_start + next == end { return Settled { shown: &text[..end], fence: None, body_start }; }
        end = body_start + next;
    }
}

/// The last `[label](address` whose address is still arriving, without its image mark.
fn open_link_address(text: &str) -> Option<(usize, &str)> {
    let bytes = text.as_bytes();
    let (mut i, mut found) = (0, None);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'`' => {
                let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
                let Some(end) = closing_backticks(bytes, i + run, run) else { break };
                i = end;
                continue;
            }
            b'[' => if let Some((label, address)) = text[i + 1..].split_once("](") {
                if !label.is_empty() && !label.contains([']', '\n']) && !address.contains([')', '\n']) {
                    found = Some((if i > 0 && bytes[i - 1] == b'!' { i - 1 } else { i }, label));
                }
            },
            _ => {}
        }
        i += 1;
    }
    found
}

/// Closes code, bold, italic and strikethrough that have content, and drops a
/// marker that has none.
fn close_open_spans(text: &mut String) {
    let bytes = text.as_bytes();
    let word = |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let space = |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n'));
    let mut open: Vec<(&'static str, usize)> = Vec::new();
    let mut code: Option<(usize, usize)> = None;
    let (mut i, mut line_start) = (0, true);
    while i < bytes.len() {
        let (b, twice) = (bytes[i], bytes.get(i + 1) == Some(&bytes[i]));
        if b == b'\n' { line_start = true; i += 1; continue; }
        if line_start && matches!(b, b' ' | b'\t') { i += 1; continue; }
        let bullet = std::mem::take(&mut line_start) && b == b'*' && matches!(bytes.get(i + 1), Some(b' ' | b'\t'));
        let marker = match b {
            b'\\' if i + 1 < bytes.len() => { i += 2; continue; }
            b'`' => {
                let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
                match closing_backticks(bytes, i + run, run) {
                    Some(end) => { i = end; continue; }
                    None => { code = Some((i, run)); break; }
                }
            }
            b'*' if twice => "**",
            b'~' if twice => "~~",
            b'_' if twice => {
                if word(i.checked_sub(1)) && word(Some(i + 2)) { i += 2; continue; }
                "__"
            }
            b'*' if !bullet => "*",
            _ => { i += 1; continue; }
        };
        match open.iter().rposition(|(kind, _)| *kind == marker) {
            Some(at) => if marker != "*" || !space(i.checked_sub(1)) { open.truncate(at); },
            None => if marker != "*" || !space(Some(i + 1)) { open.push((marker, i)); },
        }
        i += marker.len();
    }
    if let Some((start, run)) = code {
        if start + run == text.len() { text.truncate(start); } else { text.push_str(&"`".repeat(run)); }
    }
    while let Some(&(marker, start)) = open.last() {
        if !text[start + marker.len()..].trim().is_empty() { break; }
        text.truncate(start);
        open.pop();
    }
    if !open.is_empty() {
        text.truncate(text.trim_end_matches([' ', '\t']).len());
        for (marker, _) in open.iter().rev() { text.push_str(marker); }
    }
}

fn end_of_line_before(text: &str, line_start: usize) -> usize { line_start.saturating_sub(1).min(text.len()) }

/// A line without its indent and quote markers.
fn line_body(line: &str) -> &str { line.trim_start_matches([' ', '\t', '>']) }

/// Drops a last line whose block type is still open.
fn unformed_line_start(text: &str) -> usize {
    let line_start = text.rfind('\n').map_or(0, |i| i + 1);
    let dropped = end_of_line_before(text, line_start);
    let line = line_body(&text[line_start..]);
    let bare = line.trim_end_matches([' ', '\t']);
    if is_unformed_marker(line) || is_definition(line) { return dropped; }
    // "3" on its own line is most often the start of "3. ".
    if line_start > 0 && !bare.is_empty() && bare.len() == line.len() && line.len() <= 3 && line.bytes().all(|b| b.is_ascii_digit()) {
        return dropped;
    }
    if line_start == 0 { return if line.starts_with('|') { 0 } else { text.len() }; }

    let above_start = text[..dropped].rfind('\n').map_or(0, |i| i + 1);
    let above = line_body(&text[above_start..dropped]);
    if line.starts_with('|') && !above.starts_with('|') { return dropped; }
    if above.starts_with('|') && line.bytes().all(|b| matches!(b, b'|' | b':' | b'-' | b' ' | b'\t')) {
        // Only the header and part of the delimiter row have arrived.
        let header_end = end_of_line_before(text, above_start);
        let before_start = text[..header_end].rfind('\n').map_or(0, |i| i + 1);
        if above_start == 0 || !line_body(&text[before_start..header_end]).starts_with('|') { return header_end; }
    }
    // A row appears whole. Its columns would move with every word.
    if line.starts_with('|') { return line_start; }
    text.len()
}

/// A bare list, task, rule, heading or underline marker.
fn is_unformed_marker(line: &str) -> bool {
    let line = line.trim_end_matches([' ', '\t']);
    let Some(first) = line.bytes().next() else { return false };
    if matches!(first, b'=' | b'#') {
        let run = line.bytes().take_while(|b| *b == first).count();
        return run == line.len() && (first == b'=' || run <= 6);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let marker = if (1..=9).contains(&digits) && matches!(line.as_bytes().get(digits), Some(b'.' | b')')) { digits + 1 }
        else { line.bytes().take_while(|b| matches!(b, b'-' | b'+' | b'*')).count() };
    if marker == 0 { return false; }
    let rest = line[marker..].trim_start_matches([' ', '\t']);
    rest.is_empty() || matches!(rest, "[" | "[ " | "[ ]" | "[x" | "[x]" | "[X" | "[X]")
}

/// `[id]: address` is never shown.
fn is_definition(line: &str) -> bool {
    line.strip_prefix('[').and_then(|rest| rest.split_once(']'))
        .is_some_and(|(label, rest)| !label.is_empty() && rest.starts_with(':'))
}

/// Start of trailing inline syntax that can still turn into something else.
fn unformed_inline_start(text: &str) -> usize {
    // A blank line ends every inline span.
    let base = text.rfind("\n\n").map_or(0, |i| i + 2);
    let bytes = text.as_bytes();
    let mut i = base;
    while i < bytes.len() {
        let near_end = bytes.len() - i <= INLINE_WINDOW;
        let rest = &bytes[i..];
        match bytes[i] {
            b'`' => {
                let run = rest.iter().take_while(|b| **b == b'`').count();
                let Some(end) = closing_backticks(bytes, i + run, run) else { return text.len() };
                i = end;
                continue;
            }
            b'\\' => {
                let Some(next) = bytes.get(i + 1) else { return i };
                if matches!(next, b'(' | b'[') {
                    let close = if *next == b'(' { "\\)" } else { "\\]" };
                    match text[i + 2..].find(close) {
                        Some(at) => { i += at + 4; continue; }
                        None if *next == b'[' || (near_end && !rest.contains(&b'\n')) => return i,
                        None => {}
                    }
                }
                i += 2;
                while i < bytes.len() && !text.is_char_boundary(i) { i += 1; }
                continue;
            }
            b'$' => {
                if bytes.get(i + 1) == Some(&b'$') {
                    match text[i + 2..].find("$$") {
                        Some(at) => { i += at + 4; continue; }
                        None => return i,
                    }
                }
                if let Some(end) = inline_math_end(bytes, i) { i = end; continue; }
                if near_end && opens_math(bytes, i) { return i; }
            }
            b'!' if near_end && open_link(&rest[1..], false) => return i,
            b'[' if near_end && open_link(rest, true) => return i,
            b'<' if near_end && open_angle(rest) => return i,
            b'&' if rest.len() <= 10 && rest[1..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'#') => return i,
            _ => {}
        }
        i += 1;
    }
    text.len()
}

fn closing_backticks(bytes: &[u8], mut at: usize, run: usize) -> Option<usize> {
    while at < bytes.len() {
        if bytes[at] != b'`' { at += 1; continue; }
        let len = bytes[at..].iter().take_while(|b| **b == b'`').count();
        at += len;
        if len == run { return Some(at); }
    }
    None
}

/// End of a complete `$x$` on one line. Prices such as "$5 and $6" are not math.
fn inline_math_end(bytes: &[u8], start: usize) -> Option<usize> {
    if !starts_math(bytes, start) { return None; }
    let mut at = start + 1;
    while at < bytes.len() && bytes[at] != b'\n' {
        match bytes[at] {
            b'\\' => at += 1,
            b'$' => {
                let spaced = matches!(bytes[at - 1], b' ' | b'\t');
                let followed = bytes.get(at + 1).is_some_and(|b| b.is_ascii_digit() || *b == b'$');
                return (!spaced && !followed && at > start + 1).then_some(at + 1);
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// End of a complete formula in any of its notations.
fn formula_end(bytes: &[u8], start: usize) -> Option<usize> {
    let close = match (bytes[start], bytes.get(start + 1)) {
        (b'$', Some(b'$')) => b"$$",
        (b'\\', Some(b'(')) => b"\\)",
        (b'\\', Some(b'[')) => b"\\]",
        (b'$', _) => return inline_math_end(bytes, start),
        _ => return None,
    };
    bytes[start + 2..].windows(2).position(|pair| pair == close).map(|at| start + at + 4)
}

fn starts_math(bytes: &[u8], start: usize) -> bool {
    (start == 0 || !(bytes[start - 1].is_ascii_alphanumeric()))
        && bytes.get(start + 1).is_some_and(|b| !b.is_ascii_whitespace() && *b != b'$')
}

fn opens_math(bytes: &[u8], start: usize) -> bool {
    let rest = &bytes[start + 1..];
    if rest.is_empty() { return true; }
    if !starts_math(bytes, start) || char_count(rest) > MAX_INLINE_MATH || rest[0].is_ascii_digit() || rest[0] == b'{' { return false; }
    if rest.iter().any(|b| matches!(b, b'\n' | b'$')) { return false; }
    // $HOME and other shell variables are ordinary text.
    let name = rest.iter().take_while(|b| b.is_ascii_uppercase() || **b == b'_').count();
    name < 2 || rest.get(name).is_some_and(|b| b.is_ascii_alphanumeric())
}

/// `[label`, `[label]` or `[label](address` at the end of the text.
fn open_link(rest: &[u8], shows_label: bool) -> bool {
    if rest.is_empty() { return true; }
    if rest[0] != b'[' || rest.contains(&b'\n') { return false; }
    let Some(close) = rest.iter().position(|b| *b == b']') else { return char_count(&rest[1..]) <= MAX_LABEL };
    match rest.get(close + 1) {
        None => char_count(&rest[1..close]) <= MAX_LABEL,
        Some(b'(') => !shows_label && !rest[close + 2..].contains(&b')'),
        Some(_) => false,
    }
}

/// `<br` or an address in angle brackets. "a < b" is ordinary text.
fn open_angle(rest: &[u8]) -> bool {
    if rest.len() == 1 { return true; }
    if !(rest[1].is_ascii_alphabetic() || rest[1] == b'/') { return false; }
    let name = rest[1..].iter().take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'<' | b'>')).count();
    let tail = &rest[1 + name..];
    tail.is_empty() || (rest[1..=name].eq_ignore_ascii_case(b"br") && tail.iter().all(|b| matches!(b, b' ' | b'/')))
}

/// Marks a side of an emphasis run as text. It has no width and is not punctuation.
pub const EMPHASIS_JOINER: char = '\u{200B}';

/// CommonMark leaves the asterisks in `这是**“重点”**内容`, because its rules expect
/// spaces next to punctuation. Chinese and Japanese have none. A joiner inside the
/// run makes every parser read it as emphasis. Renderers drop the joiner.
pub fn readable_emphasis(text: &str) -> Cow<'_, str> {
    if !text.contains('*') && !text.contains("~~") { return Cow::Borrowed(text); }
    let mut joiners: Vec<usize> = Vec::new();
    let mut pos = 0;
    let mut fence: Option<&str> = None;
    let mut paragraph = 0;
    for line in text.split_inclusive('\n') {
        let content = line.trim_matches([' ', '\t', '\r', '\n']);
        let run = content.len() - content.trim_start_matches(['`', '~']).len();
        let boundary = content.is_empty() || run >= 3 || fence.is_some();
        if boundary {
            if fence.is_none() { emphasis_joiners(text, paragraph, pos, &mut joiners); }
            match fence {
                None if run >= 3 => fence = Some(&content[..run]),
                Some(open) if content == open || (run == content.len() && content.starts_with(open)) => fence = None,
                _ => {}
            }
            paragraph = pos + line.len();
        }
        pos += line.len();
    }
    if fence.is_none() { emphasis_joiners(text, paragraph, text.len(), &mut joiners); }
    if joiners.is_empty() { return Cow::Borrowed(text); }
    joiners.sort_unstable();
    let mut out = String::with_capacity(text.len() + joiners.len() * EMPHASIS_JOINER.len_utf8());
    let mut from = 0;
    for at in joiners {
        out.push_str(&text[from..at]);
        out.push(EMPHASIS_JOINER);
        from = at;
    }
    out.push_str(&text[from..]);
    Cow::Owned(out)
}

fn emphasis_joiners(text: &str, start: usize, end: usize, joiners: &mut Vec<usize>) {
    let bytes = &text.as_bytes()[..end];
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let punctuation = |c: Option<char>| c.is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace() && c != EMPHASIS_JOINER);
    // Open runs: the marker, its length and the end of the run.
    let mut open: Vec<(u8, usize, usize, bool)> = Vec::new();
    let mut i = start;
    while i < end {
        let marker = bytes[i];
        if let Some(end) = formula_end(bytes, i) { i = end; continue; }
        if marker == b'\\' { i += 2; continue; }
        if !matches!(marker, b'*' | b'~' | b'`') { i += 1; continue; }
        let run = bytes[i..].iter().take_while(|b| **b == marker).count();
        if marker == b'`' {
            i = closing_backticks(bytes, i + run, run).unwrap_or(i + run);
            continue;
        }
        let (before, after) = (text[start..i].chars().next_back(), text[i + run..end].chars().next());
        let after_run = i + run;
        if run <= 3 && (marker == b'*' || run == 2) {
            let opened = open.iter().rposition(|(m, len, ..)| *m == marker && *len == run);
            match opened {
                Some(at) if !space(before) => {
                    let (_, _, opener_end, opener_blocked) = open[at];
                    open.truncate(at);
                    if opener_blocked { joiners.push(opener_end); }
                    if punctuation(before) && !space(after) && !punctuation(after) { joiners.push(i); }
                }
                None if !space(after) => {
                    let blocked = punctuation(after) && !space(before) && !punctuation(before);
                    open.push((marker, run, after_run, blocked));
                }
                _ => {}
            }
        }
        i = after_run;
    }
}
