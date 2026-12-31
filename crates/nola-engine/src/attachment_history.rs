// SPDX-License-Identifier: AGPL-3.0-only
//! Private checkpoint data. Never serialize extracted bodies into provider history.
use nola_tools::ToolContext;
use nola_types::{sha256_hex, DocumentMedia, HistoryMessage};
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

// A long PDF keeps its preview with the original, so a later route can
// choose the file or the preview. Never treat image captions as handles.
fn sources(message: &HistoryMessage) -> impl Iterator<Item = (&str, String)> {
    let (prompt, files) = match message {
        HistoryMessage::User { content, media } => (content.as_str(), media.as_slice()),
        _ => ("", &[][..]),
    };
    std::iter::once(prompt)
        .filter(|text| text.contains("attachment://"))
        .map(|text| (text, sha256_hex(text.as_bytes())))
        .chain(files.iter().filter_map(move |file| {
            let DocumentMedia::TextFallback(text) = file.document.as_ref()? else {
                return None;
            };
            text.contains("attachment://").then(|| {
                let owner = format!(
                    "pdf:{}:{}",
                    sha256_hex(prompt.as_bytes()),
                    sha256_hex(text.as_bytes())
                );
                (text.as_str(), owner)
            })
        }))
}

impl SavedDocument {
    // Only accept bindings created by the current input adapter, never handles
    // mentioned by a user, a tool result, or an assistant message.
    pub fn capture(ctx: &ToolContext, message: &HistoryMessage, index: usize) -> Vec<Self> {
        let mut remaining = MAX_RETAINED_BYTES;
        let sources: Vec<_> = sources(message).collect();
        ctx.attached_documents()
            .filter_map(|(path, text)| {
                let (_, owner) = sources.iter().find(|(source, _)| source.contains(path))?;
                remaining = remaining.checked_sub(text.len())?;
                Some(Self {
                    history_index: index,
                    owner: owner.clone(),
                    path: path.to_owned(),
                    text: text.to_owned(),
                })
            })
            .take(MAX_RETAINED_FILES)
            .collect()
    }

    pub fn restore(&self, ctx: &mut ToolContext, history: &[HistoryMessage]) {
        if history.get(self.history_index).is_some_and(|message| {
            sources(message).any(|(text, owner)| owner == self.owner && text.contains(&self.path))
        }) {
            ctx.restore_document(&self.path, &self.text);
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
            .flat_map(|(i, message)| sources(message).map(move |(_, owner)| (owner, i)))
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
