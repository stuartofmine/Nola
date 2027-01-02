// SPDX-License-Identifier: AGPL-3.0-only
//! The experts that a question names. It keeps them as `[{id, name, revision}]`, whichever app asked,
//! so that every app can show them and an edited question still reaches them.

use std::cmp::Reverse;

use nola_store::Store;
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;

/// Reads what an app sends with its question: the chosen experts, and the pieces of the text that name them.
pub(crate) fn named(store: &Store, request: &Value, locale: Option<&str>) -> Vec<Value> {
    let mut experts: Vec<Value> = Vec::new();
    for chosen in request.arr_any(&["selected_experts", "selectedExperts"]).into_iter().flatten() {
        let Some(id) = chosen.as_str().or_else(|| chosen.str_non_empty(&["agent_id", "agentId", "expert_id", "id"])) else { continue };
        if experts.iter().any(|expert| expert["id"] == id) { continue; }
        let record = store.get_module_record::<Value>("expert_peer", id).ok().flatten().unwrap_or_default();
        // A shipped expert has a name in every language. The one in the text is the one that was seen.
        let written = request.pointer("/expert_mentions/segments").and_then(Value::as_array).into_iter().flatten()
            .find(|piece| piece["agent_id"] == id).and_then(|piece| piece["text"].as_str()?.strip_prefix('@'));
        let name = written.or_else(|| record["localized"]["name"][locale?].as_str()).or_else(|| record.str_non_empty(&["name"]));
        let Some(name) = name else { continue };
        let revision = chosen.i64_any(&["agent_revision"]).or_else(|| record.i64_any(&["revision"])).unwrap_or(0).max(1);
        experts.push(json!({"id": id, "name": name, "revision": revision}));
    }
    experts
}

/// The question in pieces, the way the editors of the phone and the Mac hold it. `None` when the text names nobody.
pub(crate) fn in_text(text: &str, experts: &[Value]) -> Option<Value> {
    let mut experts: Vec<_> = experts.iter().filter(|expert| !expert.str_or(&["name"], "").is_empty() && expert["id"].is_string()).collect();
    experts.sort_by_key(|expert| Reverse(expert.str_or(&["name"], "").len()));
    let (mut pieces, mut met) = (Vec::new(), Vec::new());
    let (mut done, mut from) = (0, 0);
    while let Some(at) = text[from..].find('@').map(|found| from + found) {
        from = at + 1;
        let Some((expert, end)) = experts.iter().find_map(|expert| {
            let name = expert.str_or(&["name"], "");
            let end = from + name.len();
            // "@Ann" does not stand in "@Annabel".
            let goes_on = name.ends_with(|c: char| c.is_ascii_alphanumeric()) && text[from..].get(name.len()..).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
            (text[from..].starts_with(name) && !goes_on).then_some((*expert, end))
        }) else { continue };
        if done < at { pieces.push(json!({"text": &text[done..at]})); }
        pieces.push(json!({"text": &text[at..end], "agent_id": expert["id"]}));
        if !met.contains(&expert) { met.push(expert); }
        (done, from) = (end, end);
    }
    if met.is_empty() { return None; }
    if done < text.len() { pieces.push(json!({"text": &text[done..]})); }
    let chosen: Vec<_> = met.iter().map(|expert| json!({"agent_id": expert["id"], "agent_revision": expert.i64_any(&["revision"]).unwrap_or(1)})).collect();
    Some(json!({"version": 1, "segments": pieces, "selected_experts": chosen}))
}
