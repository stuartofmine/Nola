// SPDX-License-Identifier: AGPL-3.0-only
//! The same FIFO and admission rules apply to a standalone in-memory runtime
//! and to the transactional queue shared by the app's host and native runners.
use super::{now_ms, QueuedMessageItem};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const CAPACITY: usize = 20;
const ADMISSION_MS: i64 = 120_000;
const STALE: &str = "queued_message_stale";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageQueue {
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
    #[serde(skip)]
    Turn,
    Runner {
        submission_id: String,
        expires_at_ms: i64,
    },
}

impl MessageQueue {
    pub fn messages(&self) -> Vec<QueuedMessageItem> {
        self.items.iter().cloned().collect()
    }

    pub fn into_messages(self) -> Vec<QueuedMessageItem> {
        self.items.into()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn enqueue(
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
        };
        if steer {
            self.items.push_front(item.clone());
        } else {
            self.items.push_back(item.clone());
        }
        Ok(item)
    }

    pub fn steer(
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
        self.items.push_front(item.clone());
        Ok(item)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        if self.claimed_id() == Some(id) {
            return false;
        }
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    pub fn pop(&mut self) -> Option<QueuedMessageItem> {
        if self.claimed_id().is_some() {
            return None;
        }
        self.items.pop_front()
    }

    fn claimed_id(&mut self) -> Option<&str> {
        if let Some(QueueOwner::Runner { expires_at_ms, .. }) =
            self.admission.as_ref().map(|a| &a.owner)
        {
            let now = now_ms();
            if *expires_at_ms <= now || *expires_at_ms > now.saturating_add(ADMISSION_MS) {
                self.admission = None;
            }
        }
        self.admission.as_ref().map(|a| a.item_id.as_str())
    }

    pub fn matches_head(&mut self, item_id: &str, content: &str) -> bool {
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

    pub(super) fn reserve_turn(&mut self, id: &str, content: &str) -> bool {
        self.reserve(id, content, QueueOwner::Turn)
    }

    pub(super) fn settle_turn(&mut self, committed: bool) -> bool {
        if matches!(
            self.admission.as_ref().map(|a| &a.owner),
            Some(QueueOwner::Turn)
        ) {
            self.settle(committed);
            return true;
        }
        false
    }

    /// Split runners reserve before dispatch. An abandoned reservation must
    /// never delete a draft. Only the original submission can settle it.
    pub fn runner_admission(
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
                if !self.admission.as_ref().is_some_and(|a| a.item_id == item_id &&
                    matches!(&a.owner, QueueOwner::Runner { submission_id: owner, .. } if owner == submission_id))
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
