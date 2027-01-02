// SPDX-License-Identifier: AGPL-3.0-only
//! The notes of a chat: its key points and its wiki. There is one text, and every client, every
//! list and every prompt reads it here.
use nola_store::{Store, StoreError, StoreTx};
use nola_types::{now_ms, FrozenSystemBlock};
use serde_json::{json, Map, Value};

const POINTS: &str = "keyPointsMarkdown";
const WIKI: &str = "wikiMarkdown";
/// Where native clients look for the notes: among the settings of the chat.
const FIELD: &str = "knowledge";
const SETTLED: &str = "conversation_knowledge_settled";

pub fn key(id: &str) -> String { format!("conv_knowledge:{id}") }

fn text<'a>(record: &'a Value, field: &str) -> &'a str { record[field].as_str().unwrap_or("") }

/// Always a complete document, so that no client has to handle a missing one.
pub(crate) fn document(raw: Option<&Value>) -> Value {
    let raw = raw.unwrap_or(&Value::Null);
    let points = text(raw, POINTS);
    json!({
        POINTS: points, WIKI: text(raw, WIKI), "summary": raw["summary"].as_str().unwrap_or(points),
        "entries": raw["entries"].as_array().cloned().unwrap_or_default(), "updatedAt": raw["updatedAt"].as_i64(),
    })
}

pub fn load(store: &Store, id: &str) -> Value { document(store.get_kv(&key(id)).ok().flatten().as_ref()) }

/// What the model reads. The same for the Web, a phone, the terminal and an external agent.
pub fn block(store: &Store, id: &str) -> Option<FrozenSystemBlock> {
    let notes = load(store, id);
    let (summary, points, wiki) = (text(&notes, "summary").trim(), text(&notes, POINTS).trim(), text(&notes, WIKI).trim());
    let parts: Vec<_> = [("Summary", summary), ("Key Points", if points == summary { "" } else { points }), ("Knowledge Notes", wiki)]
        .into_iter().filter(|(_, text)| !text.is_empty()).map(|(title, text)| format!("{title}:\n{text}")).collect();
    (!parts.is_empty()).then(|| FrozenSystemBlock {
        id: "conversation_knowledge".into(), text: format!("[Conversation Knowledge]\n{}", parts.join("\n\n")),
    })
}

/// A native client sends the notes with its settings. They are not stored there.
pub(crate) fn take(settings: &mut Map<String, Value>) -> Option<Value> {
    settings.remove(FIELD).filter(|sent| sent.is_string() || sent.is_object())
}

/// Show the notes to a native client, among the settings of the chat.
pub(crate) fn show(notes: Option<&Value>, settings: Option<String>) -> Option<String> {
    let Some(notes) = notes.filter(|notes| notes.is_object()) else { return settings };
    let Ok(Value::Object(mut fields)) = serde_json::from_str(settings.as_deref().unwrap_or("{}")) else { return settings };
    fields.insert(FIELD.into(), json!({POINTS: text(notes, POINTS), WIKI: text(notes, WIKI)}));
    Some(Value::Object(fields).to_string())
}

/// Save what a client sent. `base` is the text that its edit began from: what the person did not
/// edit stays as it is, and an edit of a text that changed elsewhere since is not saved unseen.
/// Returns false for that conflict.
pub(crate) fn write(tx: &StoreTx<'_>, id: &str, sent: &Value) -> Result<bool, StoreError> {
    let key = key(id);
    let held = tx.get_kv(&key)?;
    let mut record = held.clone().unwrap_or_else(|| json!({}));
    if !record.is_object() { return Err(StoreError::Other("invalid conversation knowledge".into())); }
    for field in [POINTS, WIKI] {
        let Some(next) = sent[field].as_str().or_else(|| sent.as_str().filter(|_| field == POINTS)) else { continue };
        let now = text(&record, field).to_owned();
        match sent["base"][field].as_str() {
            Some(base) if base == next => continue,
            Some(base) if now != base && now != next => return Ok(false),
            _ => {}
        }
        if now == next { continue; }
        record[field] = json!(next);
        if field == POINTS { record["summary"] = json!(next); }
    }
    for field in ["summary", "entries"] {
        let value = &sent[field];
        if value.is_string() && field == "summary" || value.is_array() && field == "entries" { record[field] = value.clone(); }
    }
    if record != held.unwrap_or_else(|| json!({})) {
        record["updatedAt"] = json!(now_ms());
        tx.set_kv(&key, &record)?;
    }
    Ok(true)
}

/// Earlier versions kept a second copy in the settings of native clients. The model and the Web
/// never saw it. Keep both texts where they differ.
pub(crate) fn join(tx: &StoreTx<'_>, id: &str, old: &Value) -> Result<(), StoreError> {
    let held = document(tx.get_kv(&key(id))?.as_ref());
    let points = {
        let now = text(&held, POINTS);
        let lines: Vec<_> = now.lines().map(str::trim).collect();
        let more: Vec<_> = text(old, POINTS).lines().filter(|line| !line.trim().is_empty() && !lines.contains(&line.trim())).collect();
        [now.trim_end(), &more.join("\n")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n")
    };
    let wiki = match (text(&held, WIKI), text(old, WIKI)) {
        (now, old) if now.contains(old.trim()) => now.to_owned(),
        (now, old) if old.contains(now.trim()) => old.to_owned(),
        (now, old) => format!("{}\n\n{}", now.trim_end(), old.trim_start()),
    };
    write(tx, id, &json!({POINTS: points, WIKI: wiki})).map(|_| ())
}

pub(crate) fn settle(store: &Store) -> Result<(), StoreError> {
    if store.get_kv(SETTLED)?.is_some() { return Ok(()); }
    let prefix = "conv_settings:";
    let rows = store.list_kv_prefix(prefix)?;
    let typed_prefix = "ctx_summary:";
    let typed = store.list_kv_prefix(typed_prefix)?;
    store.with_write_tx(|tx| {
        for (name, _) in &rows {
            let Some(raw) = tx.get_kv(name)? else { continue };
            let parsed = raw.as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or(raw);
            let Value::Object(mut settings) = parsed else { continue };
            let Some(old) = take(&mut settings) else { continue };
            join(tx, name.trim_start_matches(prefix), &old)?;
            tx.set_kv(name, &json!(Value::Object(settings).to_string()))?;
        }
        // What a person wrote as the memory of a chat on a phone was saved here, and nothing read it.
        for (name, saved) in &typed {
            let id = name.trim_start_matches(typed_prefix);
            let settings = tx.get_kv(&format!("{prefix}{id}"))?.unwrap_or_default();
            let settings = settings.as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or(settings);
            let summary = text(saved, "summary").trim();
            // The field also showed the summary that the phone wrote by itself.
            if !summary.is_empty() && summary != text(&settings, "sessionMemory").trim() { join(tx, id, &json!({POINTS: summary}))?; }
        }
        tx.set_kv(SETTLED, &json!(1))
    })
}
