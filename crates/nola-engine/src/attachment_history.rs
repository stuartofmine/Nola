// SPDX-License-Identifier: AGPL-3.0-only
//! Private checkpoint data. Never serialize extracted bodies into provider history.
use nola_tools::ToolContext;
use nola_types::{sha256_hex, HistoryMessage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Bound the cost of rewriting the session checkpoint on each tool step.
const MAX_RETAINED_BYTES: usize = 2 * 1024 * 1024;
const MAX_RETAINED_FILES: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SavedDocument {
    history_index: usize,
    owner: String,
    path: String,
    text: String,
}

impl SavedDocument {
    // Only accept bindings created by the current input adapter, never handles
    // mentioned by a user, a tool result, or an assistant message.
    pub fn capture(ctx: &ToolContext, prompt: &str, index: usize) -> Vec<Self> {
        let mut remaining = MAX_RETAINED_BYTES;
        ctx.attached_documents()
            .filter(|(path, text)| text.len() <= MAX_RETAINED_BYTES && prompt.contains(path))
            .take(MAX_RETAINED_FILES)
            .filter_map(|(path, text)| {
                remaining = remaining.checked_sub(text.len())?;
                Some(Self {
                    history_index: index,
                    owner: sha256_hex(prompt.as_bytes()),
                    path: path.to_owned(),
                    text: text.to_owned(),
                })
            })
            .collect()
    }

    pub fn restore(&self, ctx: &mut ToolContext, history: &[HistoryMessage]) {
        if let Some(HistoryMessage::User { content, .. }) = history.get(self.history_index) {
            if content.contains(&self.path) && sha256_hex(content.as_bytes()) == self.owner {
                ctx.restore_document(&self.path, &self.text);
            }
        }
    }

    // Compaction may remove or renumber user messages. Rebind only unchanged
    // owners, preferring recent uploads when the checkpoint budget is full.
    pub fn reconcile(docs: &mut Vec<Self>, history: &[HistoryMessage]) {
        if docs.is_empty() {
            return;
        }
        let owners: BTreeMap<_, _> = history
            .iter()
            .enumerate()
            .filter_map(|(i, message)| match message {
                HistoryMessage::User { content, .. } if content.contains("attachment://") => {
                    Some((sha256_hex(content.as_bytes()), i))
                }
                _ => None,
            })
            .collect();
        let mut remaining = MAX_RETAINED_BYTES;
        let mut count = 0;
        docs.sort_by_key(|doc| std::cmp::Reverse(doc.history_index));
        docs.retain_mut(|doc| {
            let Some(&index) = owners.get(&doc.owner) else {
                return false;
            };
            if count >= MAX_RETAINED_FILES || doc.text.len() > remaining {
                return false;
            }
            doc.history_index = index;
            count += 1;
            remaining -= doc.text.len();
            true
        });
    }
}
