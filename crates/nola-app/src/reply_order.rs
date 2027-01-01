// SPDX-License-Identifier: AGPL-3.0-only
//! The order in which a saved reply was written. A reply is stored as its whole
//! text, its whole reasoning, its calls and its interfaces; each call and each
//! interface holds how much came before it.
use serde_json::Value;

pub(crate) enum ReplyPiece<'a> {
    /// Its number among the reply's pieces of reasoning, then the words.
    Reasoning(usize, &'a str),
    Text(usize, &'a str),
    Tool(&'a Value),
    Interface(&'a Value),
}

pub(crate) fn reply_pieces<'a>(
    reasoning: &'a str, text: &'a str, calls: &'a [Value], interfaces: &'a [Value],
) -> Vec<ReplyPiece<'a>> {
    let (mut thoughts, mut prose) = (Unread::new(reasoning), Unread::new(text));
    let mut pieces = Vec::with_capacity((calls.len() + interfaces.len()) * 2 + 2);
    // Replies saved before calls had positions: all reasoning came first.
    let undated = calls.first().is_some_and(|call| call["reasoning_end_utf16"].is_null());
    if undated { pieces.extend(thoughts.until(usize::MAX).map(|(n, words)| ReplyPiece::Reasoning(n, words))); }
    let end = |at: &Value| at.as_u64().unwrap_or(u64::MAX) as usize;
    let (mut waiting, mut done) = (interfaces.iter().peekable(), 0);
    for call in calls {
        // A notice in the list is no call of the model.
        if call["name"] != "context.compacted" {
            while let Some(shown) = waiting.next_if(|shown| end(&shown["place"]["calls_before"]) <= done) {
                pieces.extend(prose.until(end(&shown["place"]["text_end_utf16"])).map(|(n, words)| ReplyPiece::Text(n, words)));
                pieces.push(ReplyPiece::Interface(shown));
            }
            done += 1;
        }
        pieces.extend(thoughts.until(call["reasoning_end_utf16"].as_u64().unwrap_or(0) as usize).map(|(n, words)| ReplyPiece::Reasoning(n, words)));
        pieces.extend(prose.until(call["text_end_utf16"].as_u64().unwrap_or(0) as usize).map(|(n, words)| ReplyPiece::Text(n, words)));
        pieces.push(ReplyPiece::Tool(call));
    }
    pieces.extend(thoughts.until(usize::MAX).map(|(n, words)| ReplyPiece::Reasoning(n, words)));
    // One that was saved without a place comes last.
    for shown in waiting {
        pieces.extend(prose.until(end(&shown["place"]["text_end_utf16"])).map(|(n, words)| ReplyPiece::Text(n, words)));
        pieces.push(ReplyPiece::Interface(shown));
    }
    pieces.extend(prose.until(usize::MAX).map(|(n, words)| ReplyPiece::Text(n, words)));
    pieces
}

struct Unread<'a> { rest: &'a str, at_utf16: usize, count: usize }

impl<'a> Unread<'a> {
    fn new(text: &'a str) -> Self { Self { rest: text, at_utf16: 0, count: 0 } }

    /// What was written before `end`. White space alone waits for the next piece.
    fn until(&mut self, end: usize) -> Option<(usize, &'a str)> {
        let mut at = self.at_utf16;
        let cut = self.rest.char_indices().find(|(_, c)| {
            if at >= end { return true; }
            at += c.len_utf16();
            false
        }).map_or(self.rest.len(), |(byte, _)| byte);
        let (piece, rest) = self.rest.split_at(cut);
        if piece.trim().is_empty() { return None; }
        (self.rest, self.at_utf16) = (rest, at);
        self.count += 1;
        Some((self.count - 1, piece))
    }
}
