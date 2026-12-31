// SPDX-License-Identifier: AGPL-3.0-only
//! Sends the messages that wait in a conversation, one after another.
//!
//! A client only leaves a message here. One thread per conversation sends it,
//! so the next one goes on while the page is closed, reloaded or out of reach.
//! Whether it may go is read from the stored reply before it. That reply can
//! have run in another process, such as the terminal or the Mac app.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use nola_engine::runtime::HostSend;
use nola_types::CanonicalError;
use serde_json::json;

use super::chat_sse::{start_chat_turn, TurnCaller};
use super::WebServerState;
use crate::runtime_state::queue::{self, Queue};
use crate::tui::i18n::TuiLocale;

/// A reply of this process. Reading that it still runs costs no disk access.
const WHILE_IT_RUNS: Duration = Duration::from_millis(40);
/// A reply of another process, or another client that sends its own message.
const WHILE_ANOTHER_RUNS: Duration = Duration::from_millis(500);

/// A store and a conversation in it.
type Key = (u64, String);

/// The conversations with a thread. The value is a call that came meanwhile:
/// whether nothing ran then, so that the person expects the message to go now.
static RUNNERS: LazyLock<Mutex<HashMap<Key, Option<bool>>>> = LazyLock::new(Mutex::default);

fn runners() -> MutexGuard<'static, HashMap<Key, Option<bool>>> {
    RUNNERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Call this after a message was left to the host.
pub(super) fn wake(state: &Arc<WebServerState>, id: &str) {
    let rests = !state.conversation_runtime.is_conversation_active(id);
    let key = (state.store.instance_id(), id.to_owned());
    {
        let mut runners = runners();
        if let Some(call) = runners.get_mut(&key) {
            *call = Some(rests || *call == Some(true));
            return;
        }
        runners.insert(key.clone(), None);
    }
    let slot = Slot { key, state: Arc::clone(state), left: false };
    if let Err(error) = std::thread::Builder::new().name("nola-queue".into()).spawn(move || slot.run(rests)) {
        eprintln!("nola: a queued message cannot be sent: {error}");
    }
}

/// What waited when this host was closed stays where it is until the person
/// asks for it. Only where another process still answers, the queue goes on.
pub(super) fn take_over(state: &Arc<WebServerState>) {
    for id in queue::conversations(&state.store) {
        if crate::continuity::TurnPermit::is_taken(&state.store, &id) {
            wake(state, &id);
        } else {
            let _ = Queue::new(&state.store, &state.conversation_runtime, &id).hold(false, None);
        }
    }
}

struct Slot { key: Key, state: Arc<WebServerState>, left: bool }

impl Drop for Slot {
    /// After a panic, or without a thread. Otherwise the queue would stand for good.
    fn drop(&mut self) { if !self.left { runners().remove(&self.key); } }
}

impl Slot {
    fn run(mut self, mut asked: bool) {
        loop {
            let pause = self.step(&mut asked);
            let mut runners = runners();
            // A call that came during the step may be about a message that it did not see.
            if let Some(call) = runners.get_mut(&self.key).and_then(Option::take) {
                asked |= call;
                continue;
            }
            let Some(pause) = pause else {
                runners.remove(&self.key);
                drop(runners);
                self.left = true;
                return;
            };
            drop(runners);
            std::thread::sleep(pause);
        }
    }

    /// Sends the next message, or says how long to wait. `None` when nothing is left for the host.
    fn step(&self, asked: &mut bool) -> Option<Duration> {
        let (store, runtime, id) = (&self.state.store, &self.state.conversation_runtime, self.key.1.as_str());
        if runtime.is_conversation_active(id) {
            *asked = false;
            return Some(WHILE_IT_RUNS);
        }
        let Ok(items) = queue::list(store, id) else { return Some(WHILE_ANOTHER_RUNS) };
        if !items.iter().any(|item| item.host_send.is_some()) { return None; }
        let head = &items[0];
        // It belongs to a client that sends it by itself. The others wait behind it.
        let Some(sender) = &head.host_send else { return Some(WHILE_ANOTHER_RUNS) };
        if crate::continuity::TurnPermit::is_taken(store, id) {
            *asked = false;
            return Some(WHILE_ANOTHER_RUNS);
        }
        let waiting = Queue::new(store, runtime, id);
        if !std::mem::take(asked) {
            let Ok(status) = queue::last_reply_status(store, id) else { return Some(WHILE_ANOTHER_RUNS) };
            match status.as_deref() {
                Some("completed") => {}
                // An interruption lets only the message through that it was made for.
                Some("cancelled") if head.mode == "steer" => {
                    if items[1..].iter().any(|item| item.host_send.is_some()) { let _ = waiting.hold(true, None); }
                }
                _ => {
                    let _ = waiting.hold(false, None);
                    return None;
                }
            }
        }
        let HostSend { locale, paired_mobile, local_trust, via_handoff, execution_backend } = sender.clone();
        let _host = crate::continuity::host_scope();
        let body = json!({
            "content": head.content, "queued_message_id": head.id,
            "keep_running_on_disconnect": true, "expert_dispatch": "main_agent",
            "execution_backend": execution_backend,
        });
        let caller = TurnCaller {
            crypto_tok: None, paired_mobile, local_trust, via_handoff,
            locale: TuiLocale::from_lang_str(&locale),
        };
        // Every client follows the reply through the conversation, so nobody reads this stream.
        let Err((_, refusal)) = start_chat_turn(&self.state, id, body, caller) else { return Some(WHILE_IT_RUNS) };
        let error = serde_json::from_value::<CanonicalError>(refusal["error_detail"].clone()).ok();
        match error.as_ref().map(|error| error.code.as_str()).unwrap_or_default() {
            // Another process was faster, or another client took this very message.
            "conversation_busy" | "queued_message_stale" => return Some(WHILE_ANOTHER_RUNS),
            "conversation_not_found" => return None,
            _ => {}
        }
        let _ = waiting.hold(false, error);
        None
    }
}
