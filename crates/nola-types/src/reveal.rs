// SPDX-License-Identifier: AGPL-3.0-only
//! How fast a reply that is still arriving appears on screen.
//!
//! Models send text in bursts. Every client shows it at a steady pace that speeds
//! up with the amount of waiting text. The terminal calls this directly and the
//! mobile and desktop apps call it through the C ABI. The web client has a copy in
//! `apps/web/frontend/src/lib/streamingText.ts`. Keep both the same.

use unicode_segmentation::UnicodeSegmentation;

const MIN_CHARS_PER_SECOND: f64 = 60.0;
/// Waiting text is shown within about this fraction of a second.
const CATCH_UP: f64 = 7.5;
/// How much faster the rest of a complete text appears. Something is waiting to follow it.
const END_PACE: f64 = 3.0;
const MAX_FRAME_SECONDS: f64 = 0.1;
/// Half a word at the end of a line would jump to the next line once it is complete.
const MAX_WORD: usize = 32;
/// A word that is not followed by anything counts as complete after this time.
const WORD_WAIT_SECONDS: f64 = 0.12;

/// Returns how many bytes of `waiting` to show in this frame.
///
/// `elapsed` is the time since the last frame and `quiet` the time since text last
/// arrived, both in seconds. It is infinite once the text is complete: at the end of a
/// reply, or before a tool or a question appears below it. The caller shows what comes
/// next when nothing is waiting any more. `carry` keeps the unused part of the pace
/// between frames.
pub fn reveal_step(waiting: &str, elapsed: f64, quiet: f64, carry: &mut f64) -> usize {
    if waiting.is_empty() { *carry = 0.0; return 0; }
    let pace = (waiting.chars().count() as f64 * CATCH_UP).max(MIN_CHARS_PER_SECOND) * if quiet == f64::INFINITY { END_PACE } else { 1.0 };
    let budget = pace * elapsed.clamp(0.0, MAX_FRAME_SECONDS) + *carry;
    if budget < 1.0 { *carry = budget; return 0; }
    let count = budget as usize;
    let cut = waiting.grapheme_indices(true).nth(count).map_or(waiting.len(), |(at, _)| at);
    let cut = whole_word(waiting, cut, quiet);
    // A long word is paid back by the next frames. A held one must not build up a burst.
    *carry = if cut > 0 { budget - waiting[..cut].chars().count() as f64 } else { budget.min(count as f64) };
    cut
}

fn whole_word(text: &str, cut: usize, quiet: f64) -> usize {
    let (before, after) = text.split_at(cut);
    // A space appears together with the word behind it.
    if before.bytes().all(|b| b == b' ') && quiet < WORD_WAIT_SECONDS { return 0; }
    if !before.ends_with(is_word) || !(after.is_empty() || after.starts_with(is_word)) { return cut; }
    if let Some(rest) = after.char_indices().take(MAX_WORD).find(|(_, c)| !is_word(*c)) { return cut + rest.0; }
    let shown = before.chars().rev().take_while(|c| is_word(*c)).count();
    if after.chars().count() >= MAX_WORD || shown >= MAX_WORD { return cut; }
    if quiet >= WORD_WAIT_SECONDS { return text.len(); }
    before.char_indices().rev().take(shown).last().map_or(cut, |(at, _)| at)
}

/// Letters of scripts that separate words with spaces. Chinese and Japanese lines break anywhere.
fn is_word(c: char) -> bool {
    matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '\u{C0}'..='\u{24F}' | '\u{400}'..='\u{4FF}' | '\'' | '’' | '_' | '-')
}
