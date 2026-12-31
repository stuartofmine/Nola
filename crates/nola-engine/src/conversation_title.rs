// SPDX-License-Identifier: AGPL-3.0-only
//! Conversation titles come from visible user text, before model context expansion.
use nola_store::{StoreError, StoreTx};
use nola_types::data_tier::{mobile_attachment_caption, prompt_without_attachments};
use serde_json::{json, Value};

pub fn user_display_text(payload: &Value) -> &str {
    let original = payload
        .get("content")
        .or_else(|| payload.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    payload["display_text"]
        .as_str()
        .or_else(|| mobile_attachment_caption(original))
        .unwrap_or(original)
}

pub fn read_settings(
    tx: &nola_store::StoreTx<'_>,
    key: &str,
) -> Result<Value, nola_store::StoreError> {
    match tx.get_kv(key)? {
        Some(Value::String(raw)) if !raw.trim().is_empty() => Ok(serde_json::from_str(&raw)?),
        Some(Value::Object(fields)) => Ok(Value::Object(fields)),
        None | Some(Value::Null | Value::String(_)) => Ok(json!({})),
        _ => Err(nola_store::StoreError::Other(
            "invalid conversation settings".into(),
        )),
    }
}

fn normalized(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let title = words
        .next()?
        .chars()
        .chain(words.flat_map(|word| std::iter::once(' ').chain(word.chars())))
        .take(80)
        .collect::<String>();
    Some(title.trim_end().to_owned())
}

pub fn message_title(payload: &Value) -> Option<String> {
    normalized(user_display_text(payload)).or_else(|| {
        let file = payload["attachments"].as_array()?.first()?;
        normalized(
            file.get("name")
                .or_else(|| file.get("filename"))?
                .as_str()?,
        )
    })
}

pub fn first_title(seq: i64, payload: &Value) -> Option<(String, String)> {
    let title = message_title(payload)?;
    let owner = payload
        .get("id")
        .or_else(|| payload.get("message_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("msg-{seq}"));
    Some((title, owner))
}

pub const NEW_CONVERSATION: [&str; 14] = [
    "New conversation",
    "新会话",
    "新對話",
    "新しい会話",
    "새 대화",
    "Neue Unterhaltung",
    "Nueva conversación",
    "Nouvelle conversation",
    "Новый диалог", "Nova conversa", "محادثة جديدة", "Nuova conversazione", "नई बातचीत", "Percakapan baru",
];

fn placeholder(title: &str) -> bool {
    let title = title.trim();
    title.is_empty() || NEW_CONVERSATION.contains(&title)
        || matches!(title, "New Conversation" | "New Chat" | "New chat" | "新对话")
}

/// Stop at the first user event even when its caption is empty. A later
/// message or the expanded document prompt must never supply that caption.
pub fn first_caption(_: i64, payload: &Value) -> Option<String> {
    Some(message_title(payload).unwrap_or_default())
}

pub fn manual_title(settings: &Value, meta: &Value) -> bool {
    [settings, meta]
        .iter()
        .any(|v| matches!(v["titleSource"].as_str(), Some("user" | "manual")))
}

/// Only a validated edit may retire the automatic name. A deliberate rename
/// can have exactly the same spelling as the first question.
pub fn prepare_title_for_edit(tx: &StoreTx<'_>, id: &str, from: i64) -> Result<(), StoreError> {
    let Some((seq, title)) = tx.first_user_value(id, |seq, payload| {
        message_title(payload).map(|title| (seq, title))
    })?
    else {
        return Ok(());
    };
    if seq < from {
        return Ok(());
    }
    let Some(mut session) = tx.get_session(id)?.filter(|s| s.title == title) else {
        return Ok(());
    };
    let key = format!("conv_settings:{id}");
    let mut settings = read_settings(tx, &key)?;
    let meta = read_settings(tx, &format!("conv_meta:{id}"))?;
    if manual_title(&settings, &meta) {
        return Ok(());
    }
    if let Some(fields) = settings.as_object_mut() {
        if fields.remove("titleOwnerMessageId").is_some() {
            fields.insert("titleSource".into(), json!("automatic"));
            tx.set_kv(&key, &json!(settings.to_string()))?;
        }
    }
    session.title.clear();
    tx.upsert_session(&session)
}

/// Return a replacement for an automatic placeholder or the Bot's default name.
pub fn auto_title_if_placeholder(
    tx: &StoreTx<'_>,
    id: &str,
    current: Option<&str>,
    prompt: &str,
) -> Result<Option<String>, StoreError> {
    if let Some(title) = current {
        let settings = read_settings(tx, &format!("conv_settings:{id}"))?;
        let meta = read_settings(tx, &format!("conv_meta:{id}"))?;
        if manual_title(&settings, &meta) {
            return Ok(None);
        }
        let bot_name = settings["botName"]
            .as_str()
            .or_else(|| settings["bot_name"].as_str())
            .or_else(|| meta["botName"].as_str())
            .or_else(|| meta["bot_name"].as_str());
        if !placeholder(title)
            && !bot_name.is_some_and(|n| title.trim().eq_ignore_ascii_case(n.trim()))
        {
            return Ok(None);
        }
    }
    if let Some(caption) = tx.first_user_value(id, first_caption)? {
        return Ok((!caption.is_empty()).then_some(caption));
    }
    Ok(normalized(prompt_without_attachments(prompt)))
}

pub(crate) fn run_title(
    tx: &StoreTx<'_>,
    id: &str,
    current: Option<&str>,
    prompt: &str,
) -> Result<String, StoreError> {
    Ok(auto_title_if_placeholder(tx, id, current, prompt)?
        .unwrap_or_else(|| current.unwrap_or_default().to_owned()))
}
