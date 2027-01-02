// SPDX-License-Identifier: AGPL-3.0-only
//! What the person is told when they look elsewhere: a chat waits for them, a turn
//! ended, or a task ran by itself. `nola_modules::notifications` decides whether
//! that interrupts them. A client only shows what `take` gives it.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use nola_engine::PendingInteractionView;
use nola_modules::{NotificationAlerts, NotificationCandidate, NotificationKind as Kind, NotificationRecord, NotificationTier, RenderedNotification};
use nola_store::{Store, StoreError, StoreTx};
use nola_types::SessionEvent;
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;

const WAITS: [Kind; 2] = [Kind::ApprovalRequired, Kind::QuestionPending];
/// How a turn ended, in each of its forms.
pub(crate) const ENDINGS: [&str; 3] = ["chat_assistant", "turn_failed", "run_error"];
const DETAIL_CHARS: usize = 240;

/// The chat that a terminal of this process shows to the person right now.
static IN_TERMINAL: Mutex<Option<String>> = Mutex::new(None);

/// A chat that is in front of the person needs no notice, and has answered the ones it had.
pub(crate) fn show_in_terminal(store: &Store, conversation: Option<&str>) {
    *IN_TERMINAL.lock().unwrap_or_else(|e| e.into_inner()) = conversation.map(str::to_owned);
    if conversation.is_some() { let _ = nola_modules::mark_notifications_read(store, None, conversation, false); }
}

fn is_in_terminal(conversation: &str) -> bool {
    IN_TERMINAL.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(conversation)
}

fn short(text: &str) -> String { nola_types::strip_markdown_preview(text, DETAIL_CHARS) }

fn about_chat(conversation: &str) -> String { format!("conv:{conversation}") }

fn title(tx: &StoreTx<'_>, conversation: &str) -> Result<String, StoreError> {
    let title = tx.get_session(conversation)?.map(|session| session.title).unwrap_or_default();
    if !title.trim().is_empty() { return Ok(title); }
    Ok(tx.first_user_value(conversation, nola_engine::conversation_title::first_caption)?.unwrap_or_default())
}

/// The turn of this chat goes on only when the person answers `request`.
pub(crate) fn waits(tx: &StoreTx<'_>, conversation: &str, request: &PendingInteractionView) -> Result<(), StoreError> {
    waits_no_more(tx, conversation)?;
    if is_in_terminal(conversation) { return Ok(()); }
    let mut params = BTreeMap::from([("title".to_owned(), title(tx, conversation)?)]);
    let kind = match request {
        PendingInteractionView::Approval { tool_name, target_preview, .. } => {
            params.insert("tool".into(), tool_name.clone());
            if let Some(line) = target_preview.iter().flat_map(|text| text.lines()).map(str::trim).find(|line| !line.is_empty()) {
                params.insert("target".into(), line.chars().take(DETAIL_CHARS / 2).collect());
            }
            Kind::ApprovalRequired
        }
        PendingInteractionView::UserQuestion { question, .. } => { params.insert("detail".into(), short(question)); Kind::QuestionPending }
        PendingInteractionView::DeviceTool { .. } => return Ok(()),
    };
    nola_modules::notifications::dispatch_in_tx(tx, NotificationCandidate {
        kind, dedupe_key: format!("wait:{}", request.request_id()), collapse_key: about_chat(conversation),
        conversation_id: Some(conversation.to_owned()), run_id: request.run_id().map(str::to_owned), params, duration_secs: None,
    })
}

pub(crate) fn waits_no_more(tx: &StoreTx<'_>, conversation: &str) -> Result<(), StoreError> {
    WAITS.into_iter().try_for_each(|kind| nola_modules::notifications::settle_in_tx(tx, kind, &about_chat(conversation), &[]))
}

/// The status of an ended turn, and what tells more about it.
pub(crate) fn ending(event: &SessionEvent) -> (&str, &'static str, String) {
    let said = |keys: &[&str]| event.payload.str_any(keys).unwrap_or_default();
    match event.payload.str_any(&["status"]).unwrap_or(if event.kind == "chat_assistant" { "completed" } else { "failed" }) {
        "incomplete" => ("incomplete", "reason", said(&["stop_reason"]).to_owned()),
        "failed" => ("failed", "detail", short(said(&["error", "message"]))),
        status => (status, "detail", String::new()),
    }
}

/// Tell of the end of a turn that wrote its result after `seq`. A short one is seen where it was asked, and one that
/// the person stopped is no news.
pub(crate) fn turn_ended(store: &Store, conversation: &str, seq: i64, took: Duration) -> Result<(), StoreError> {
    if is_in_terminal(conversation) || !store.is_user_conversation_session(conversation)? { return Ok(()); }
    let Some(end) = store.last_event(conversation, &ENDINGS)?.filter(|event| event.seq > seq) else { return Ok(()) };
    let (status, field, detail) = ending(&end);
    store.with_write_tx(|tx| tell_ended(tx, conversation, end.payload.str_any(&["run_id"]), &end.seq.to_string(), status, (field, detail), took))
}

/// Tell of the end of a turn that another computer ran for this device. That computer keeps what went wrong.
pub(crate) fn turn_received(tx: &StoreTx<'_>, conversation: &str, run: &str, status: &str, took: Duration) -> Result<(), StoreError> {
    tell_ended(tx, conversation, Some(run), run, status, ("reason", "other".to_owned()), took)
}

fn tell_ended(
    tx: &StoreTx<'_>, conversation: &str, run: Option<&str>, turn: &str, status: &str, (field, detail): (&str, String), took: Duration,
) -> Result<(), StoreError> {
    let kind = match status {
        "completed" => Kind::LongTurnCompleted,
        "failed" => Kind::RunFailed,
        "incomplete" => Kind::RunBlocked,
        _ => return Ok(()),
    };
    nola_modules::notifications::dispatch_in_tx(tx, NotificationCandidate {
        kind, dedupe_key: format!("turn:{conversation}:{turn}"), collapse_key: about_chat(conversation),
        conversation_id: Some(conversation.to_owned()), run_id: run.map(str::to_owned),
        params: BTreeMap::from([("title".into(), title(tx, conversation)?), (field.into(), detail)]),
        duration_secs: (kind == Kind::LongTurnCompleted).then_some(took.as_secs() as u32),
    })
}

/// A record names a tool or a reason. The reader sees it in their language.
fn words(record: &NotificationRecord, locale: &str) -> Option<String> {
    let locale = TuiLocale::from_lang_str(locale);
    if let Some(tool) = record.params.get("tool") {
        let label = locale.tool_label(tool);
        return Some(record.params.get("target").map_or_else(|| label.to_owned(), |target| format!("{label} · {target}")));
    }
    if let Some(reason) = record.params.get("reason") { return Some(locale.reply_ending(reason).to_owned()); }
    let failed = matches!(record.kind, Kind::AutomationFailed | Kind::RunFailed);
    record.params.get("detail").filter(|_| failed).map(|why| crate::reasons::explain(why, locale))
}

pub(crate) fn list(store: &Store, locale: Option<&str>, unread_only: bool, tier: Option<NotificationTier>, limit: usize) -> Result<(Vec<RenderedNotification>, usize), StoreError> {
    nola_modules::list_notifications(store, locale, unread_only, tier, limit, words)
}

/// `take_alerts` for the daemon socket, the embedded Core and the Web.
pub(crate) fn take(store: &Store, args: &Value) -> Result<Value, StoreError> {
    let showing: Vec<&str> = args["showing"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let taken: NotificationAlerts = nola_modules::notifications::take_alerts(
        store, args.i64_any(&["since_ms"]), args.str_non_empty(&["shown_conversation_id"]), &showing, args.str_non_empty(&["locale"]), words,
    )?;
    Ok(json!(taken))
}
