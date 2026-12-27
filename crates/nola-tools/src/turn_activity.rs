// SPDX-License-Identifier: AGPL-3.0-only
//! Tool work owned by one live agent turn. Backends retain all authoritative
//! task state. The loop only sees opaque wake keys and trusted read instructions.
use nola_types::{RuntimeReminder, ToolModelPayload};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub enum Activity {
    Waiting,
    Ready {
        key: String,
        notice: RuntimeReminder,
    },
    Finished,
}

pub trait TurnActivity: Send + Sync {
    fn poll(&self) -> Activity;
    /// Settle only the exact admitted tool call that owns this notification.
    /// Worker output stays in its tool result, never in a trusted reminder.
    fn settle(
        &self, _key: &str, _tool: &str, _payload: &mut ToolModelPayload,
    ) -> Option<RuntimeReminder> {
        None
    }
    fn cancel(&self);
}

#[derive(Default)]
pub struct TurnActivities {
    watches: Mutex<BTreeMap<String, Arc<dyn TurnActivity>>>,
    wait_requested: AtomicBool,
}

impl TurnActivities {
    /// Only a task owned by this turn can defer its next provider request.
    /// Reading the status of someone else's task never blocks this loop.
    pub fn watch(&self, id: String, task: Arc<dyn TurnActivity>, wait_for_update: bool) {
        self.watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, task);
        if wait_for_update {
            self.wait_requested.store(true, Ordering::Release);
        }
    }

    pub fn take_wait_request(&self) -> bool {
        self.wait_requested.swap(false, Ordering::AcqRel)
    }

    pub fn is_empty(&self) -> bool {
        self.watches.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// Reading a receipt can advance a watch, but must never adopt an
    /// unrelated/background task (including its cancellation authority).
    pub fn refresh(&self, id: &str, task: Arc<dyn TurnActivity>) {
        self.refresh_owned(id, task, false);
    }

    pub fn refresh_owned(&self, id: &str, task: Arc<dyn TurnActivity>, wait_for_update: bool) {
        if let Some(entry) = self.watches.lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
            *entry = task;
            if wait_for_update {
                self.wait_requested.store(true, Ordering::Release);
            }
        }
    }

    pub fn finish(&self, id: &str) {
        self.watches.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }

    fn snapshot(&self) -> BTreeMap<String, Arc<dyn TurnActivity>> {
        self.watches.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // No task I/O under the map lock. A notified key must not force another
    // round if the model declined to act on the previous notice.
    pub fn poll(&self, notified: &mut std::collections::BTreeSet<String>) -> Activity {
        let mut status = Activity::Finished;
        for (id, task) in self.snapshot() {
            match task.poll() {
                Activity::Waiting => status = Activity::Waiting,
                Activity::Ready { key, notice } => {
                    if notified.insert(key.clone()) {
                        return Activity::Ready { key, notice };
                    }
                }
                Activity::Finished => self.finish(&id),
            }
        }
        status
    }

    pub fn settle(
        &self, key: &str, tool: &str, payload: &mut ToolModelPayload,
    ) -> Option<RuntimeReminder> {
        self.snapshot().values().find_map(|task| task.settle(key, tool, payload))
    }

    pub fn cancel(&self) {
        for task in self.snapshot().values() {
            task.cancel();
        }
    }
}
