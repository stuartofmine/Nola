// SPDX-License-Identifier: AGPL-3.0-only
//! Stable Bot system blocks and transient recall have different cache and
//! permission lifetimes. Keep their wire tags private to the engine.
use nola_store::Store;
use nola_types::{FrozenSystemBlock, HistoryMessage, RuntimeReminder};

const IDENTITY: &str = "bot_context:";
const CORE: &str = "bot_core:";
const RECALL: &str = "bot_recall";

pub type BotContextResolver = fn(&Store, &str, &str, &[HistoryMessage]) -> Option<BotPrompt>;

pub struct BotPrompt {
    pub bot_id: String,
    pub prefix: String,
    pub core: String,
    pub recall: String,
}

impl BotPrompt {
    /// Flat representation for external CLIs and the context inspector.
    pub fn text(&self) -> String {
        [
            self.prefix.as_str(),
            self.core.as_str(),
            self.recall.as_str(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
    }

    pub fn combined(&self) -> FrozenSystemBlock {
        FrozenSystemBlock {
            id: format!("{IDENTITY}{}", self.bot_id),
            text: self.text(),
        }
    }

    pub(crate) fn replace(
        prefix: &mut Vec<FrozenSystemBlock>,
        tail: &mut Vec<RuntimeReminder>,
        resolved: Option<Self>,
    ) {
        // Also remove stale caller-provided blocks if the binding disappeared.
        prefix.retain(|b| !b.id.starts_with(IDENTITY) && !b.id.starts_with(CORE));
        tail.retain(|r| r.tag != RECALL);
        let Some(bot) = resolved else { return };
        prefix.push(FrozenSystemBlock {
            id: format!("{IDENTITY}{}", bot.bot_id),
            text: bot.prefix,
        });
        if !bot.core.is_empty() {
            prefix.push(FrozenSystemBlock {
                id: format!("{CORE}{}", bot.bot_id),
                text: bot.core,
            });
        }
        if !bot.recall.is_empty() {
            tail.push(RuntimeReminder {
                tag: RECALL.into(),
                text: bot.recall,
            });
        }
    }

    pub(crate) fn remove_memory(
        prefix: &mut Vec<FrozenSystemBlock>,
        tail: &mut Vec<RuntimeReminder>,
    ) {
        prefix.retain(|b| !b.id.starts_with(CORE));
        tail.retain(|r| r.tag != RECALL);
    }
}
