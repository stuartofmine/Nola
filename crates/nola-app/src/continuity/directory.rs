// SPDX-License-Identifier: AGPL-3.0-only
//! Explicit, bounded view of the root conversation list. The existing full
//! directory is still used for normal chat, export and old paired clients.
use super::*;
use crate::bot_conversation::BotIdentity;
use nola_types::presentation::ConversationShelf;
use crate::web_api;
use std::collections::HashMap;

pub(crate) fn handoff_directory(store: &Store, query: &Value) -> Result<Value, Error> {
    let limit = query.u64_any(&["limit"]).unwrap_or(200).clamp(1, 500) as usize;
    let offset = query.u64_any(&["offset"]).unwrap_or(0).min(i64::MAX as u64) as usize;
    let live = crate::live_chats::list(store, &crate::shared_conversation_runtime(), locale(query.str_any(&["locale"])));
    let page = store
        .with_read_snapshot(|view| {
            // A directory read must never create an identity. Running hosts already
            // initialize both fields. An isolated local store may have neither.
            let host = view.get_kv("host_id")?;
            let epoch = view.get_kv("source_store_epoch")?;
            let settings = view.get_kv("agent_settings")?.unwrap_or_default();
            let mut rows = view.handoff_directory_page(limit + 1, offset)?;
            let more = rows.len() > limit;
            rows.truncate(limit);
            let now = now_ms();
            let mut bots = HashMap::new();
            let mut conversations = Vec::with_capacity(rows.len());
            for row in rows {
                let s = row.session;
                let mut lookup_error = None;
                let bot = BotIdentity::resolve_with(&row.meta, &row.settings, |id| {
                    bots.entry(id.to_owned())
                        .or_insert_with(|| match view.bot_without_avatar::<Value>(id) {
                            Ok(record) => record.map(|v| BotIdentity {
                                id: Some(id.to_owned()),
                                name: v.str_non_empty(&["name"]).map(str::to_owned),
                                enabled: v.bool_any(&["enabled"]).or(Some(true)),
                                ..BotIdentity::default()
                            }),
                            Err(err) => {
                                lookup_error = Some(err);
                                None
                            }
                        })
                        .clone()
                });
                if let Some(err) = lookup_error {
                    return Err(err);
                }
                let end = deadline(&json!({"expires_at_ms": row.expires_at_ms}), now);
                // Even the fallback topic must not reveal a message behind a lock.
                let title = web_api::session_display_title(&s, &row.meta, &bot, end == 0, || {
                    view.first_user_value(&s.id, |_, p| {
                        Some(nola_engine::conversation_title::message_title(p))
                    })
                    .ok()
                    .flatten()
                    .flatten()
                });
                let shelf = ConversationShelf::read(&row.meta, row.last_user_message_at_ms, s.created_at_ms);
                let mut entry = json!({
                    "conversationId": s.id, "id": s.id, "title": title,
                    "created_at_ms": s.created_at_ms, "updated_at_ms": s.updated_at_ms,
                    "workspace_display_name": web_api::workspace_display_name(&s.workspace_root),
                    "botName": bot.name, "bot_name": bot.name,
                    "isPinned": shelf.pinned, "isArchived": shelf.archived, "idleSinceMs": shelf.idle_since_ms,
                });
                if let Some(ref bot_id) = bot.id {
                    entry["botId"] = json!(bot_id);
                    if let Some(enabled) = bot.enabled {
                        entry["botEnabled"] = json!(enabled);
                    }
                }
                if end > 0 {
                    entry["handoff"] = json!({"active": true, "expires_at_ms": end});
                } else if let Some(live) = live.get(&s.id) {
                    entry["live"] = json!(live);
                }
                conversations.push(entry);
            }
            Ok(json!({
                "conversations": conversations, "has_more": more,
                "host_name": web_api::host_display_name(&settings),
                "source_host_id": host, "source_store_epoch": epoch,
            }))
        })
        .map_err(storage)?;
    if query
        .str_non_empty(&["expected_host_id"])
        .is_some_and(|id| page["source_host_id"] != id)
    {
        return Err(failure("host_identity_mismatch"));
    }
    if query
        .str_non_empty(&["expected_source_store_epoch"])
        .is_some_and(|epoch| page["source_store_epoch"] != epoch)
    {
        return Err(failure("source_store_epoch_mismatch"));
    }
    Ok(page)
}
