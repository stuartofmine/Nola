// SPDX-License-Identifier: AGPL-3.0-only
//! One change feed for every transport. Durable changes come from the Store
//! triggers, process-only activity from the shared runtime.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use nola_engine::ConversationRuntime;
use nola_store::{db::ChangeSet, Store, StoreError};
use nola_types::ChangeTopic;

use crate::json_args::JsonValueExt;
use crate::live_chats::LiveChat;
use crate::tui::i18n::TuiLocale;

/// What changed, and what every conversation list marks on its rows meanwhile.
#[derive(Debug, serde::Serialize)]
pub(crate) struct Answer {
    #[serde(flatten)]
    set: ChangeSet,
    live: HashMap<String, LiveChat>,
}

/// Below common proxy and mobile idle limits.
pub(crate) const MAX_HTTP_WAIT_MS: u64 = 25_000;
/// Native commands share a serial lane and must return promptly.
const MAX_COMMAND_WAIT_MS: u64 = 250;
const TICK: Duration = Duration::from_millis(120);

fn read(store: &Store, runtime: &ConversationRuntime, cursor: Option<&str>) -> Result<ChangeSet, StoreError> {
    let activity = format!("{:016x}", runtime.activity_fingerprint());
    let (stored, seen) = match cursor.and_then(|raw| raw.rsplit_once('~')) {
        Some((stored, seen)) => (Some(stored), Some(seen)),
        None => (None, None),
    };
    let mut set = store.changes_since(stored)?;
    if !set.reset && seen != Some(activity.as_str()) && !set.topics.contains(&ChangeTopic::Activity) {
        set.topics.push(ChangeTopic::Activity);
        set.topics.sort_unstable();
    }
    set.cursor = format!("{}~{activity}", set.cursor);
    Ok(set)
}

/// Return as soon as something changed after `cursor`, or an empty set at the deadline.
pub(crate) fn wait(
    store: &Store, runtime: &ConversationRuntime, cursor: Option<&str>, wait_ms: u64, locale: TuiLocale,
) -> Result<Answer, StoreError> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let set = read(store, runtime, cursor)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if set.reset || !set.topics.is_empty() || left.is_zero() {
            return Ok(Answer { set, live: crate::live_chats::list(store, runtime, locale) });
        }
        std::thread::sleep(TICK.min(left));
    }
}

/// A reply that is followed from another screen moves about as often as the eye can tell.
const FOLLOW_GAP: Duration = Duration::from_millis(80);
const FOLLOW_TICK: Duration = Duration::from_millis(20);
/// Every answer holds the whole reply. A long one is sent less often, so following costs about 100 KB a second at most.
const FOLLOW_BYTES_PER_MS: u64 = 100;
const FOLLOW_MAX_GAP_MS: u64 = 900;

/// Wait until the live state of a conversation is no longer the one a client has `seen`.
/// Returns what to pass as `seen` next time. Without `seen` it answers at once.
pub(crate) fn follow(runtime: &ConversationRuntime, conversation: &str, seen: Option<&str>, wait_ms: u64) -> String {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(wait_ms.min(MAX_HTTP_WAIT_MS));
    let (state, revision) = seen.and_then(|raw| raw.split_once('.')).unwrap_or_default();
    loop {
        let now = runtime.live_position(conversation);
        let same_state = format!("{:016x}", now.state) == state;
        let gap = FOLLOW_GAP.max(Duration::from_millis((now.bytes as u64 / FOLLOW_BYTES_PER_MS).min(FOLLOW_MAX_GAP_MS)));
        let moved = now.revision.to_string() != revision && start.elapsed() >= gap;
        let left = deadline.saturating_duration_since(Instant::now());
        if seen.is_none() || !same_state || moved || left.is_zero() {
            return format!("{:016x}.{}", now.state, now.revision);
        }
        std::thread::sleep(FOLLOW_TICK.min(left));
    }
}

/// `changes_since` for the daemon socket and the embedded C ABI / JNI Core.
pub(crate) fn command(store: &Store, args: &serde_json::Value) -> Result<serde_json::Value, (&'static str, String)> {
    let wait_ms = args.u64_any(&["wait_ms"]).unwrap_or(0).min(MAX_COMMAND_WAIT_MS);
    let locale = crate::continuity::locale(args.str_any(&["locale"]));
    let answer = wait(store, &crate::shared_conversation_runtime(), args.str_any(&["cursor"]), wait_ms, locale)
        .map_err(|error| ("storage_error", error.to_string()))?;
    serde_json::to_value(answer).map_err(|error| ("internal", error.to_string()))
}
