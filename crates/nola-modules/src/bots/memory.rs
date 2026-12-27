// SPDX-License-Identifier: AGPL-3.0-only
//! Read-only Bot document projections. No model calls or persistent search index.
use nola_types::estimate_text_tokens as tokens;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

pub const BUDGET: usize = CORE + RECENT + HISTORY;
const CORE: usize = 300;
const RECENT: usize = 300;
const HISTORY: usize = 800;

// Retain only a few immutable projections. Compare actual contents (not mtime)
// so same-size edits, external edits and restored backups invalidate immediately.
pub(super) struct Cache<T>(Mutex<VecDeque<(String, Arc<T>)>>);

impl<T> Cache<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    pub fn get(&self, source: &str, build: impl FnOnce(&str) -> T) -> Arc<T> {
        let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = cache.iter().position(|(s, _)| s == source) {
            let entry = cache.remove(i).unwrap();
            let value = entry.1.clone();
            cache.push_front(entry);
            return value;
        }
        drop(cache);
        let value = Arc::new(build(source));
        if source.len() <= super::MAX_BOT_DOC_BYTES {
            let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
            cache.truncate(7);
            cache.push_front((source.to_owned(), value.clone()));
        }
        value
    }
}

fn split_at_budget(text: &str, limit: usize) -> (&str, &str) {
    let mut units = 0;
    let end = text
        .char_indices()
        .find_map(|(offset, ch)| {
            units += if ch.is_ascii() { 1 } else { 4 };
            (units > limit * 4).then_some(offset)
        })
        .unwrap_or(text.len());
    text.split_at(end)
}

// Prefer complete lines from across the document to a blind prefix cut.
// Preserve both ends for a single oversized paragraph.
pub(super) fn digest(text: &str, limit: usize) -> String {
    let text = text.trim();
    if tokens(text) <= limit {
        return text.to_owned();
    }
    let mut unique = HashSet::new();
    let rows: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && unique.insert(*s))
        .collect();
    if rows.len() == 1 {
        return ends(rows[0], limit);
    }
    let mut chosen = Vec::new();
    let mut remaining = limit - 2;
    for i in 0..rows.len() {
        let index = if i % 2 == 0 {
            i / 2
        } else {
            rows.len() - 1 - i / 2
        };
        let line = rows[index];
        let clipped = ends(line, limit / 2);
        let cost = tokens(&clipped) + 1;
        if cost <= remaining {
            chosen.push((index, clipped));
            remaining -= cost;
        }
    }
    chosen.sort_unstable_by_key(|r| r.0);
    chosen
        .into_iter()
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n…"
}

fn ends(text: &str, limit: usize) -> String {
    if tokens(text) <= limit {
        return text.to_owned();
    }
    let first = split_at_budget(text, limit / 2 - 2).0;
    let tail: String = text.chars().rev().take(limit * 2).collect();
    let last: String = split_at_budget(&tail, limit / 2 - 2)
        .0
        .chars()
        .rev()
        .collect();
    format!("{first}…{last}")
}

fn normalized(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// Match whole words and overlapping CJK pairs without routing by keywords.
fn terms(text: &str) -> HashSet<String> {
    let mut result = HashSet::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        let word = word.to_lowercase();
        let mut previous = None;
        for c in word.chars() {
            if matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
            {
                if let Some(p) = previous {
                    result.insert(format!("{p}{c}"));
                }
                previous = Some(c);
            } else {
                previous = None;
            }
        }
        if word.chars().count() >= 2 && word.len() <= 96 {
            result.insert(word);
        }
    }
    result
}

struct Note {
    text: String,
    key: String,
    rank: usize,
}

#[derive(Default)]
struct Index {
    core: String,
    condensed: bool,
    notes: Vec<Note>,
    postings: HashMap<String, Vec<usize>>,
}

fn index(source: &str) -> Index {
    let mut result = Index::default();
    let mut pinned = false;
    let mut core = Vec::new();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for mut line in source.lines().map(str::trim) {
        if let Some(title) = line.strip_prefix("## ") {
            pinned = title.trim().eq_ignore_ascii_case("core");
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with("<!--") {
            continue;
        }
        if let Some((_, body)) = line
            .strip_prefix("- [")
            .and_then(|s| s.split_once(" UTC] "))
        {
            pinned = false;
            line = body;
        }
        let body = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line)
            .trim();
        if body.is_empty() {
            continue;
        }
        if pinned {
            if seen.insert(normalized(body)) {
                core.push(body);
            }
        } else {
            rows.push(body);
        }
    }
    let original = core.join("\n");
    result.core = digest(&original, CORE);
    result.condensed = result.core != original;
    for (rank, row) in rows.into_iter().rev().enumerate() {
        let mut rest = row;
        while !rest.is_empty() {
            let (part, next) = split_at_budget(rest, 192);
            rest = next;
            let key = normalized(part);
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            let id = result.notes.len();
            for term in terms(&key) {
                result.postings.entry(term).or_default().push(id);
            }
            result.notes.push(Note {
                text: part.to_string(),
                key,
                rank,
            });
        }
    }
    result
}

pub(super) fn select<'a>(
    source: &str,
    prompt: &str,
    visible: impl Iterator<Item = &'a str>,
) -> (String, String, bool) {
    static CACHE: Cache<Index> = Cache::new();
    let idx = CACHE.get(source, index);
    if idx.notes.is_empty() {
        return (idx.core.clone(), String::new(), idx.condensed);
    }
    let mut scores = HashMap::<usize, (u64, usize, bool)>::new();
    for term in terms(&prompt.chars().take(4096).collect::<String>()) {
        let Some(ids) = idx.postings.get(&term) else {
            continue;
        };
        // Discount common vocabulary, especially in large repetitive logs.
        if ids.len() > 3 && ids.len() * 3 > idx.notes.len() {
            continue;
        }
        for &id in ids {
            let score = scores.entry(id).or_default();
            score.0 += 1_000_000 / ids.len() as u64;
            score.1 += 1;
            score.2 |= term.chars().count() >= 4 || term.chars().all(|c| !c.is_ascii());
        }
    }
    let mut ranked: Vec<_> = scores
        .into_iter()
        .filter(|(_, (_, hits, strong))| *strong || *hits >= 2)
        .collect();
    ranked.sort_unstable_by_key(|(i, (score, ..))| (std::cmp::Reverse(*score), *i));
    if ranked.is_empty() {
        return (idx.core.clone(), String::new(), true);
    }
    let visible = std::iter::once(normalized(prompt))
        .chain(visible.map(normalized))
        .collect::<Vec<_>>()
        .join("\n");
    let mut recent = String::new();
    let mut history = String::new();
    let mut count = 0;
    for (id, _) in ranked.into_iter().take(128) {
        let note = &idx.notes[id];
        if visible.contains(&note.key) {
            continue;
        }
        let (out, limit) = if note.rank < 8 {
            (&mut recent, RECENT)
        } else {
            (&mut history, HISTORY)
        };
        if tokens(out) + tokens(&note.text) + 8 > limit {
            continue;
        }
        out.push_str("\n- ");
        out.push_str(&note.text);
        count += 1;
    }
    let mut recall = String::new();
    if !recent.is_empty() {
        recall.push_str(&format!("Recent:{recent}"));
    }
    if !history.is_empty() {
        recall.push_str(&format!("\nHistory:{history}"));
    }
    (
        idx.core.clone(),
        recall.trim().to_owned(),
        idx.condensed || count < idx.notes.len(),
    )
}
