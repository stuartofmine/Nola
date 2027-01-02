// SPDX-License-Identifier: AGPL-3.0-only
//! Joins a reply that the output limit cut with the answer that goes on with it.
//!
//! A model is asked to go on where the text stops. Many open the code block again, copy the
//! unfinished line or some lines before it, and change spaces while they do that. The reader
//! has this text already, so the copy is left out. New text stays as the model wrote it.

struct Block<'a> { mark: u8, len: usize, info: &'a str }

/// The fence that a line consists of: its character, length and language.
fn fence(line: &str) -> Option<Block<'_>> {
    let line = line.trim();
    let mark = *line.as_bytes().first().filter(|b| matches!(b, b'`' | b'~'))?;
    let len = line.bytes().take_while(|b| *b == mark).count();
    let info = line[len..].trim();
    (len >= 3 && !(mark == b'`' && info.contains('`'))).then_some(Block { mark, len, info })
}

/// The code block that is still open at the end of `text`.
fn open_block(text: &str) -> Option<Block<'_>> {
    text.lines().filter_map(fence).fold(None, |open: Option<Block>, line| match open {
        None => Some(line),
        Some(open) if line.mark == open.mark && line.len >= open.len && line.info.is_empty() => None,
        open => open,
    })
}

fn last_line(text: &str) -> &str { &text[text.rfind('\n').map_or(0, |i| i + 1)..] }
/// How much a text says. Digits, brackets and lines of a drawing repeat in real answers.
fn words(text: &str) -> usize { text.chars().filter(|c| c.is_alphabetic()).map(|c| if c.is_ascii() { 1 } else { 2 }).sum() }
fn blank_start(text: &str) -> &str { &text[..text.len() - text.trim_start().len()] }

/// The part of `text` that cannot change with what follows. The limit can cut a character in two,
/// and it can cut the spaces at the start of a line. Such a line starts again as a whole.
pub(crate) fn settled(text: &str, at_line_start: bool) -> usize {
    let whole = text.trim_end_matches(char::REPLACEMENT_CHARACTER);
    let line = last_line(whole);
    let begins = line.len() < whole.len() || at_line_start;
    if begins && line.bytes().all(|b| matches!(b, b' ' | b'\t')) { whole.len() - line.len() } else { whole.len() }
}

/// What to ask of the model after its reply was cut behind `before`.
///
/// Inside a code block the model opens the block again. Models that had to go on without it
/// did not close the block, and what they said about the code became a part of it.
pub(crate) fn reminder(before: &str) -> String {
    let line = last_line(before);
    let copies = !line.trim().is_empty() && line.len() <= 160;
    let how = match open_block(before).filter(|_| fence(line).is_none()) {
        Some(block) => {
            let marks = (block.mark as char).to_string().repeat(block.len);
            // A bare fence could also be the end of the block.
            let name = block.info.split_whitespace().next().unwrap_or("text");
            let line = if copies { "copy its last unfinished line from the start of that line (including indentation), finish it," } else { "go on with the next line (including indentation)," };
            format!("It stopped inside a {marks}{name} block. Go on with that same reply: write {marks}{name} again, {line} write the rest of the code, close the block with {marks}, and then write what follows the block. The repeated part is removed automatically. Do not start the code or the answer again. Do not add a preface.")
        }
        None if copies => "Resume that exact reply. Start by copying ONLY its last unfinished line verbatim from the start of the line (including indentation), then finish it and continue. The repeated prefix is removed automatically. Do not restart the answer, table or code block. Do not add any wrapper or preface.".into(),
        None => "Its text is already visible. Resume at the next missing character, including any necessary spaces or line breaks. Do not restart the answer, table or code block. Do not add any wrapper or preface.".into(),
    };
    format!("Your previous reply was cut off. {how} If a tool call was cut off, issue the complete call.")
}

enum Copied { No, Perhaps, Until(usize) }

/// Where a copy can start: a line, or a word of the unfinished line.
struct Start { at: usize, squeezed: usize, word: bool }

struct Before<'a> {
    text: &'a str,
    /// The text without spaces and line breaks. Models change those when they copy.
    squeezed: String,
    starts: Vec<Start>,
    block: Option<Block<'a>>,
    in_table: bool,
    /// The last line, when it is not finished.
    line: &'a str,
}

/// How the next answer is attached: what it leaves out, and a line break that it forgot.
#[derive(Clone, Copy, Default)]
struct Join { line_break: bool, skip: usize }

impl<'a> Before<'a> {
    fn new(text: &'a str) -> Self {
        let line = Some(last_line(text)).filter(|line| !line.trim().is_empty()).unwrap_or("");
        let (mut squeezed, mut starts, mut word) = (String::with_capacity(text.len()), Vec::new(), false);
        let mut line_at = Some(0);
        for (at, c) in text.char_indices() {
            if c.is_whitespace() {
                if c == '\n' { line_at = Some(at + 1); }
                word = true;
                continue;
            }
            if let Some(at) = line_at.take() {
                starts.push(Start { at, squeezed: squeezed.len(), word: false });
            } else if at >= text.len() - line.len() && (word || !c.is_ascii()) {
                starts.push(Start { at, squeezed: squeezed.len(), word: true });
            }
            word = false;
            squeezed.push(c);
        }
        let block = open_block(text);
        let in_table = block.is_none() && last_line(text.trim_end()).trim_start().starts_with('|');
        Self { text, squeezed, starts, block, in_table, line }
    }

    /// Whether `next` starts with a copy of the end of the text. The longest copy counts.
    /// `reopened` says that the model opened the code block again, which it does before a copy.
    fn copied(&self, next: &str, reopened: bool, done: bool) -> Copied {
        let squeezed: String = next.chars().filter(|c| !c.is_whitespace()).collect();
        if squeezed.is_empty() { return if done { Copied::No } else { Copied::Perhaps }; }
        let apart = !reopened && blank_start(next).contains('\n');
        for start in &self.starts {
            let copy = &self.squeezed[start.squeezed..];
            let whole = squeezed.len() >= copy.len();
            if !(if whole { squeezed.starts_with(copy) } else { !done && copy.starts_with(&squeezed) }) { continue; }
            let original = self.text[start.at..].trim_end();
            let exact = next.starts_with(original) || !whole && original.starts_with(next);
            if !self.is_copy(start, original, words(copy), exact, apart) { continue; }
            if !whole { return Copied::Perhaps; }
            let mut left = copy.len();
            let end = next.char_indices().find_map(|(at, c)| {
                if !c.is_whitespace() { left -= c.len_utf8(); }
                (left == 0).then_some(at + c.len_utf8())
            }).unwrap_or(next.len());
            return match self.space_after(&next[end..], done) { Some(space) => Copied::Until(end + space), None => Copied::Perhaps };
        }
        Copied::No
    }

    /// Equal text can also be the real next text: brackets that close one after the other, or
    /// equal rows of a table. `apart` says that the answer begins with a new line.
    fn is_copy(&self, start: &Start, original: &str, words: usize, exact: bool, apart: bool) -> bool {
        if start.word { return !apart && words >= 8; }
        // The model was asked to copy the unfinished line.
        if original.len() == self.line.trim_end().len() { return !apart && (words >= 3 || exact); }
        let mut lines = original.lines().filter(|line| !line.trim().is_empty());
        let first = lines.next().unwrap_or_default();
        let several = lines.any(|line| line.trim() != first.trim());
        if self.in_table || apart { return several && words >= 6; }
        if self.block.is_none() { return words >= 6; }
        words >= 3 || exact && !original.contains(|c: char| c.is_ascii_digit())
    }

    /// How much of the space behind a copy the text has already.
    fn space_after(&self, rest: &str, done: bool) -> Option<usize> {
        let had = &self.text[self.text.trim_end().len()..];
        let space = blank_start(rest);
        if had.is_empty() { return Some(0); }
        if space.len() == rest.len() && !done { return None; }
        let breaks = had.matches('\n').count();
        if breaks > 0 { return Some(space.match_indices('\n').take(breaks).last().map_or(0, |(at, _)| at + 1)); }
        Some(if space.starts_with(had) { had.len() } else if had.starts_with(space) { space.len() } else { 0 })
    }

    /// `None` as long as more text can change the answer.
    fn join(&self, next: &str, done: bool) -> Option<Join> {
        let space = blank_start(next);
        let text = &next[space.len()..];
        if text.is_empty() { return done.then(Join::default); }
        let new_line = space.contains('\n');
        let last_fence = fence(self.line);
        let mut from = 0;
        if let Some(block) = self.block.as_ref().filter(|_| last_fence.is_none()) {
            let marks = text.bytes().take_while(|b| *b == block.mark).count();
            if marks == text.len() && !done { return None; }
            if marks >= block.len {
                let Some((first, after)) = text.split_once('\n').or(done.then_some((text, ""))) else { return (text.len() > 200).then(Join::default) };
                let reopened = match fence(first) {
                    None => false,
                    Some(line) if !line.info.is_empty() => true,
                    // A bare fence ends the block, or a model opens it again with the code that follows.
                    Some(_) => {
                        let line = after.split('\n').next().unwrap_or_default();
                        if line.trim().is_empty() {
                            if line.len() == after.len() && !done { return None; }
                            false
                        } else {
                            line.starts_with([' ', '\t']) || match self.copied(after, true, done) { Copied::Perhaps => return None, Copied::Until(_) => true, Copied::No => false }
                        }
                    }
                };
                if !reopened { return Some(Join { line_break: !self.line.is_empty() && !new_line, skip: 0 }); }
                from = next.len() - after.len();
            }
        }
        let (body, reopened) = (&next[from..], from > 0);
        match self.copied(body, reopened, done) {
            Copied::Perhaps => return None,
            Copied::Until(end) => return Some(Join { line_break: false, skip: from + end }),
            Copied::No => {}
        }
        let space = blank_start(body);
        let line_break = if self.line.is_empty() || space.contains('\n') {
            false
        } else if last_fence.is_some() {
            // Only the name of the language can follow on the line of a fence.
            let name = body.bytes().take_while(|b| b.is_ascii_alphanumeric() || b"+#.-_".contains(b)).count();
            if name == body.len() && !done { return None; }
            self.block.is_none() || !matches!(body.as_bytes().get(name), None | Some(b'\n' | b'\r'))
        } else {
            self.block.is_some() && (space.len() >= 2 || space.contains('\t')
                || reopened && space.is_empty() && self.text.ends_with(|c: char| c.is_alphanumeric() || ")]}\"';".contains(c)) && body.starts_with(char::is_alphanumeric))
        };
        Some(Join { line_break, skip: from })
    }
}

/// Passes on the text of a streamed answer, without what the reader has already.
pub(crate) struct Resume<'a> {
    before: Option<Before<'a>>,
    joined: bool,
    at_line_start: bool,
    /// Text that the next piece can still change.
    pub pending: String,
}

impl<'a> Resume<'a> {
    pub fn new(before: Option<&'a str>) -> Self {
        Self { at_line_start: before.is_none_or(|text| text.ends_with('\n')), joined: before.is_none(), before: before.map(Before::new), pending: String::new() }
    }

    pub fn next(&mut self, text: &str) -> Option<String> {
        self.pending.push_str(text);
        if let Some(before) = self.before.as_ref().filter(|_| !self.joined) {
            let join = before.join(&self.pending, false)?;
            self.pending.replace_range(..join.skip, if join.line_break { "\n" } else { "" });
            self.joined = true;
        }
        let rest = self.pending.split_off(settled(&self.pending, self.at_line_start));
        let ready = std::mem::replace(&mut self.pending, rest);
        if !ready.is_empty() { self.at_line_start = ready.ends_with('\n'); }
        (!ready.is_empty()).then_some(ready)
    }

    /// The new text of the whole answer. It is the text that `next` passed on.
    pub fn whole(&self, answer: &mut String) {
        if let Some(join) = self.before.as_ref().and_then(|before| before.join(answer, true)) {
            answer.replace_range(..join.skip, if join.line_break { "\n" } else { "" });
        }
    }
}
