// SPDX-License-Identifier: AGPL-3.0-only
//! Which conversations work right now, and which wait for the person. Every
//! conversation list marks its rows with these words, so a chat that needs an
//! answer is seen from any other chat.
//!
//! A turn can run in another process: the terminal, a worker of the Mac app, or
//! the Host. Each turn writes a row here while it holds its `TurnPermit`, and
//! what it waits for. The row is only shown. The permit alone decides who may
//! run, so a row that outlives a crash blocks nothing and is not read.

use std::collections::HashMap;
use std::sync::{mpsc, LazyLock, Mutex};
use std::time::Instant;

use nola_engine::{ConversationRuntime, InteractionHub, PersonNeeded};
use nola_store::{Store, StoreError, StoreTx};
use nola_types::new_id;
use serde::Serialize;
use serde_json::{json, Value};

use crate::daemon::{host_worker_alive, host_worker_birth};
use crate::orchestrator::WorkItemStatus;
use crate::tui::i18n::TuiLocale;

const PREFIX: &str = "live_turn:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LiveChat {
    /// The person is needed. Everything else goes on by itself.
    pub waiting: bool,
    pub text: String,
}

/// By conversation. A conversation that rests is not in it.
pub(crate) fn list(store: &Store, runtime: &ConversationRuntime, locale: TuiLocale) -> HashMap<String, LiveChat> {
    let running = crate::orchestrator::view::item_status(WorkItemStatus::Running, locale);
    // Dispatched work goes on after the reply that started it.
    let mut chats: HashMap<String, LiveChat> = crate::orchestrator::work_in_progress(store).into_iter().map(|(id, (done, total))| {
        let text = if total > 1 { format!("{running} {done}/{total}") } else { running.to_owned() };
        (id, LiveChat { waiting: false, text })
    }).collect();
    let mut needed = Vec::new();
    for (key, turn) in store.list_kv_prefix(PREFIX).unwrap_or_default() {
        if host_worker_alive(&turn) == Some(false) { continue; }
        let id = key[PREFIX.len()..].to_owned();
        // The hub knows it sooner for a turn of this process.
        if turn["host_worker_pid"] != std::process::id() {
            needed.extend(serde_json::from_value::<PersonNeeded>(turn["needs"].clone()).ok().map(|need| (id.clone(), need)));
        }
        chats.entry(id).or_insert_with(|| LiveChat { waiting: false, text: running.to_owned() });
    }
    // The oldest request comes last, because it is the one on the screen.
    needed.extend(runtime.interactions().all_pending().iter().rev()
        .filter_map(|pending| Some((pending.conversation_id().to_owned(), pending.person_needed()?))));
    for (id, need) in needed {
        chats.insert(id, LiveChat { waiting: true, text: words(need, locale).to_owned() });
    }
    chats
}

fn words(need: PersonNeeded, locale: TuiLocale) -> &'static str {
    locale.pick(match need {
        PersonNeeded::Approval => [
            "Waiting for your approval", "等待你的确认", "等待你的確認", "承認待ち", "승인 대기 중",
            "Wartet auf deine Freigabe", "Esperando tu aprobación", "En attente de votre accord", "Ждёт вашего разрешения", "Aguardando sua aprovação", "في انتظار موافقتك", "In attesa della tua approvazione", "आपके अनुमोदन की प्रतीक्षा है", "Menunggu persetujuan Anda",
        ],
        PersonNeeded::Answer => [
            "Waiting for your answer", "等待你的回答", "等待你的回答", "回答待ち", "답변 대기 중",
            "Wartet auf deine Antwort", "Esperando tu respuesta", "En attente de votre réponse", "Ждёт вашего ответа", "Aguardando sua resposta", "في انتظار إجابتك", "In attesa della tua risposta", "आपके उत्तर की प्रतीक्षा है", "Menunggu jawaban Anda",
        ],
    })
}

/// The turns of this process: their store and the token of their row.
static TURNS: LazyLock<Mutex<HashMap<String, (Store, String)>>> = LazyLock::new(Mutex::default);

fn turns() -> std::sync::MutexGuard<'static, HashMap<String, (Store, String)>> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Shown while it lives. Who looks elsewhere hears how it ended.
pub(crate) struct Turn { store: Store, conversation: String, token: String, after: i64, since: Instant }

impl Turn {
    pub(crate) fn begin(store: &Store, conversation: &str) -> Self {
        let (pid, token) = (std::process::id(), new_id());
        let row = json!({"host_worker_pid": pid, "host_worker_birth": host_worker_birth(pid), "token": token});
        if let Err(error) = store.set_kv(&format!("{PREFIX}{conversation}"), &row) {
            eprintln!("nola: the lists do not show that a chat runs: {error}");
        }
        turns().insert(conversation.to_owned(), (store.clone(), token.clone()));
        // Who sends the next message has seen how the last one ended.
        let _ = nola_modules::mark_notifications_read(store, None, Some(conversation), false);
        let after = store.latest_event_sequence(conversation).unwrap_or(i64::MAX);
        Self { store: store.clone(), conversation: conversation.to_owned(), token, after, since: Instant::now() }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        {
            let mut turns = turns();
            if turns.get(&self.conversation).is_some_and(|(_, token)| *token == self.token) { turns.remove(&self.conversation); }
        }
        let _ = change(&self.store, &self.conversation, &self.token, |tx, _| {
            crate::notices::waits_no_more(tx, &self.conversation)?;
            Ok(None)
        });
        if let Err(error) = crate::notices::turn_ended(&self.store, &self.conversation, self.after, self.since.elapsed()) {
            eprintln!("nola: the end of a turn was not announced: {error}");
        }
    }
}

/// Change the row, or remove it, unless it belongs to a later turn.
fn change(
    store: &Store, conversation: &str, token: &str, edit: impl FnOnce(&StoreTx<'_>, Value) -> Result<Option<Value>, StoreError>,
) -> Result<(), StoreError> {
    let key = format!("{PREFIX}{conversation}");
    store.with_write_tx(|tx| {
        let Some(row) = tx.get_kv(&key)?.filter(|row| row["token"] == token) else { return Ok(()) };
        match edit(tx, row)? {
            Some(row) => tx.set_kv(&key, &row),
            None => tx.delete_kv(&key).map(|_| ()),
        }
    })
}

/// Write down for other processes when a turn of this one needs the person, and tell the person.
pub(crate) fn follow(hub: &InteractionHub) {
    let (changes, inbox) = mpsc::channel::<(String, Option<PersonNeeded>)>();
    // The hub reports under its own lock, possibly inside a write to the store.
    let writer = std::thread::Builder::new().name("nola-live-chats".into()).spawn(move || {
        for (conversation, need) in inbox {
            let Some((store, token)) = turns().get(&conversation).cloned() else { continue };
            let asked = crate::shared_conversation_runtime().interactions().pending_for_conversation(&conversation)
                .into_iter().find(|request| request.person_needed().is_some());
            let _ = change(&store, &conversation, &token, |tx, mut row| {
                row["needs"] = json!(need);
                match &asked {
                    Some(request) => crate::notices::waits(tx, &conversation, request)?,
                    None => crate::notices::waits_no_more(tx, &conversation)?,
                }
                Ok(Some(row))
            });
        }
    });
    if writer.is_ok() {
        hub.observe_person_needed(move |conversation, need| { let _ = changes.send((conversation.to_owned(), need)); });
    }
}

/// A process that was killed cannot take its rows away.
pub(crate) fn forget_stopped_processes(store: &Store) {
    for (key, turn) in store.list_kv_prefix(PREFIX).unwrap_or_default() {
        if host_worker_alive(&turn) != Some(false) { continue; }
        let _ = store.delete_kv_if_unchanged(&key, &turn);
        let _ = store.with_write_tx(|tx| crate::notices::waits_no_more(tx, &key[PREFIX.len()..]));
    }
}
