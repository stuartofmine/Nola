// SPDX-License-Identifier: AGPL-3.0-only
//! The messages waiting in one chat, as they are stored in its database.
use nola_engine::runtime::{HostSend, QueuedMessageItem};
use nola_types::{now_ms, CanonicalError};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const CAPACITY: usize = 20;
const ADMISSION_MS: i64 = 120_000;
const STALE: &str = "queued_message_stale";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MessageQueue {
    items: VecDeque<QueuedMessageItem>,
    admission: Option<QueueAdmission>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueAdmission {
    item_id: String,
    owner: QueueOwner,
}

#[derive(Serialize, Deserialize)]
enum QueueOwner {
    Runner {
        submission_id: String,
        expires_at_ms: i64,
    },
}

impl MessageQueue {
    pub(super) fn into_messages(self) -> Vec<QueuedMessageItem> {
        self.items.into()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn enqueue(
        &mut self,
        content: &str,
        steer: bool,
    ) -> Result<QueuedMessageItem, &'static str> {
        let content = content.trim();
        if content.is_empty() {
            return Err("empty_message");
        }
        if self.items.len() >= CAPACITY {
            return Err("queue_full");
        }
        let item = QueuedMessageItem {
            // Host and native processes can enqueue in the very same millisecond.
            id: format!("q-{}", nola_types::new_id()),
            content: content.to_owned(),
            mode: if steer { "steer" } else { "queue" }.to_owned(),
            created_at_ms: now_ms(),
            host_send: None,
            error: None,
        };
        if steer {
            self.items.push_front(item.clone());
        } else {
            self.items.push_back(item.clone());
        }
        Ok(item)
    }

    pub(super) fn steer(
        &mut self,
        id: &str,
        missing: &'static str,
    ) -> Result<QueuedMessageItem, &'static str> {
        if self.claimed_id() == Some(id) {
            return Err(STALE);
        }
        let index = self
            .items
            .iter()
            .position(|item| item.id == id)
            .ok_or(missing)?;
        let mut item = self.items.remove(index).ok_or(missing)?;
        item.mode = "steer".to_owned();
        // Whoever moves it to the front sends it, unless it goes to the host again.
        item.host_send = None;
        item.error = None;
        self.items.push_front(item.clone());
        Ok(item)
    }

    /// Leave a message to the host, which sends it when its turn comes.
    pub(super) fn hand_to_host(&mut self, id: &str, sender: HostSend) -> Option<QueuedMessageItem> {
        let item = self.items.iter_mut().find(|item| item.id == id)?;
        item.host_send = Some(sender);
        item.error = None;
        Some(item.clone())
    }

    /// The host sends nothing more on its own until the person asks again. A
    /// message that was moved ahead of a stopped reply is what they asked for.
    pub(super) fn hold(&mut self, keep_steered: bool, error: Option<CanonicalError>) {
        for (index, item) in self.items.iter_mut().enumerate() {
            if index == 0 {
                if keep_steered && item.mode == "steer" { continue; }
                if error.is_some() { item.error = error.clone(); }
            }
            item.host_send = None;
        }
    }

    pub(super) fn remove(&mut self, id: &str) -> bool {
        if self.claimed_id() == Some(id) {
            return false;
        }
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    pub(super) fn pop(&mut self) -> Option<QueuedMessageItem> {
        if self.claimed_id().is_some() {
            return None;
        }
        self.items.pop_front()
    }

    fn claimed_id(&mut self) -> Option<&str> {
        if let Some(QueueAdmission { owner: QueueOwner::Runner { expires_at_ms, .. }, .. }) = &self.admission {
            let now = now_ms();
            if *expires_at_ms <= now || *expires_at_ms > now.saturating_add(ADMISSION_MS) {
                self.admission = None;
            }
        }
        self.admission.as_ref().map(|a| a.item_id.as_str())
    }

    pub(super) fn matches_head(&mut self, item_id: &str, content: &str) -> bool {
        self.claimed_id().is_none()
            && self
                .items
                .front()
                .is_some_and(|item| item.id == item_id && item.content == content.trim())
    }

    fn reserve(&mut self, item_id: &str, content: &str, owner: QueueOwner) -> bool {
        if !self.matches_head(item_id, content) {
            return false;
        }
        self.admission = Some(QueueAdmission {
            item_id: item_id.to_owned(),
            owner,
        });
        true
    }

    fn settle(&mut self, committed: bool) {
        if let Some(claim) = self.admission.take().filter(|_| committed) {
            // An explicit steer can move a different message in front.
            self.items.retain(|item| item.id != claim.item_id);
        }
    }

    /// Split runners reserve before dispatch. An abandoned reservation must
    /// never delete a draft. Only the original submission can settle it.
    pub(super) fn runner_admission(
        &mut self,
        item_id: &str,
        submission_id: &str,
        action: &str,
        content: &str,
    ) -> Result<(), &'static str> {
        match action {
            "reserve" => {
                let owner = QueueOwner::Runner {
                    submission_id: submission_id.to_owned(),
                    expires_at_ms: now_ms().saturating_add(ADMISSION_MS),
                };
                if !self.reserve(item_id, content, owner) {
                    return Err(STALE);
                }
            }
            "commit" | "release" => {
                if !self.admission.as_ref().is_some_and(|a| {
                    let QueueOwner::Runner { submission_id: owner, .. } = &a.owner;
                    a.item_id == item_id && owner == submission_id
                })
                {
                    return Err(STALE);
                }
                self.settle(action == "commit");
            }
            _ => return Err("invalid_params"),
        }
        Ok(())
    }
}
