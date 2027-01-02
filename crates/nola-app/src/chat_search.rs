// SPDX-License-Identifier: AGPL-3.0-only
//! Finds messages of one chat, also those that a client has not loaded.

use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;
use nola_store::Store;
use nola_types::strip_markdown_preview;
use serde_json::{json, Value};

const BEFORE: usize = 40;
const SHOWN: usize = 240;

/// Messages with every word of `query`, the newest first.
pub(crate) fn messages(store: &Store, conversation: &str, query: &str, most: usize, locale: TuiLocale) -> Value {
    let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() { return json!([]); }
    let id = crate::runtime_state::resolve_canonical_session_id(store, conversation);
    let all = crate::web_api::reconstruct_v2_messages_only(store, &id);
    all.iter().enumerate().rev().filter_map(|(ordinal, message)| {
        let role = message["role"].as_str().filter(|role| matches!(*role, "user" | "assistant"))?;
        let text = said(message);
        let small = text.to_lowercase();
        let at = words.iter().map(|word| small.find(word.as_str())).collect::<Option<Vec<_>>>()?.into_iter().min()?;
        let start = small[..at].chars().count();
        let from = start.saturating_sub(BEFORE);
        let part: String = text.chars().skip(from).take(SHOWN).collect();
        // Without marks, unless the words are in code or in a link.
        let clean = Some(strip_markdown_preview(&part, SHOWN)).filter(|clean| {
            let clean = clean.to_lowercase();
            words.iter().any(|word| clean.contains(word.as_str()))
        }).unwrap_or_else(|| part.lines().filter(|line| !line.trim_start().starts_with("```")).flat_map(str::split_whitespace).collect::<Vec<_>>().join(" "));
        let more = |yes: bool| if yes { "…" } else { "" };
        let snippet = format!("{}{}{}", more(from > 0), clean.trim_end_matches('…'), more(text.chars().count() > from + SHOWN));
        let message_id = message.str_or(&["id"], "");
        Some(json!({
            "conversation_id": id, "message_id": message_id, "part_id": format!("{message_id}:text:0"),
            "message_ordinal": ordinal, "seq": message["seq"], "role": role,
            "name": crate::continuity::transcript::label(locale, role), "snippet": snippet, "start_character": start,
        }))
    }).take(most).collect()
}

/// What a reader sees of a message: its text and the words of its interfaces.
fn said(message: &Value) -> String {
    let mut text = message.str_or(&["content"], "").to_owned();
    for surface in message["uiSurfaces"].as_array().into_iter().flatten() {
        if let Ok(surface) = serde_json::from_value(surface.clone()) {
            text.push_str("\n\n");
            text.push_str(&nola_modules::a2ui_text::as_markdown(&surface).replace("\\\n", "\n"));
        }
    }
    text
}
