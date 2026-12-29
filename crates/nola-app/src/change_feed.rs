// SPDX-License-Identifier: AGPL-3.0-only
//! One change feed for every transport. Durable changes come from the Store
//! triggers, process-only activity from the shared runtime.

use std::time::{Duration, Instant};

use nola_engine::ConversationRuntime;
use nola_store::{db::ChangeSet, Store, StoreError};
use nola_types::ChangeTopic;

use crate::json_args::JsonValueExt;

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
    store: &Store, runtime: &ConversationRuntime, cursor: Option<&str>, wait_ms: u64,
) -> Result<ChangeSet, StoreError> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let set = read(store, runtime, cursor)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if set.reset || !set.topics.is_empty() || left.is_zero() {
            return Ok(set);
        }
        std::thread::sleep(TICK.min(left));
    }
}

/// `changes_since` for the daemon socket and the embedded C ABI / JNI Core.
pub(crate) fn command(store: &Store, args: &serde_json::Value) -> Result<serde_json::Value, (&'static str, String)> {
    let wait_ms = args.u64_any(&["wait_ms"]).unwrap_or(0).min(MAX_COMMAND_WAIT_MS);
    let set = wait(store, &crate::shared_conversation_runtime(), args.str_any(&["cursor"]), wait_ms)
        .map_err(|error| ("storage_error", error.to_string()))?;
    serde_json::to_value(set).map_err(|error| ("internal", error.to_string()))
}
