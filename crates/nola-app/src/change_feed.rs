// SPDX-License-Identifier: AGPL-3.0-only
//! One change feed for every transport. Durable changes come from the Store
//! triggers, process-only activity from the shared runtime. Skills and hooks are
//! files that an editor or an agent can write, so those are looked at.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use nola_engine::ConversationRuntime;
use nola_modules::ModulesSuite;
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

const FILES_GAP: Duration = Duration::from_secs(1);

/// Changes with the name, size or time of a file. Nothing is read.
fn stamp(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    let mut hasher = DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut hasher);
    hasher.finish()
}

/// Skills, then hooks.
fn files(store: &Store, suite: &ModulesSuite) -> [String; 2] {
    static SEEN: LazyLock<Mutex<HashMap<(u64, PathBuf), (Instant, [u64; 2])>>> = LazyLock::new(Default::default);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let (at, marks) = seen.entry((store.instance_id(), suite.workspace_root.clone())).or_insert((Instant::now(), [0; 2]));
    if marks == &[0; 2] || at.elapsed() >= FILES_GAP {
        let home = suite.user_home.as_deref();
        // The order of a folder is not fixed, so the marks are added up.
        let skills = std::iter::once(suite.workspace_root.as_path()).chain(home)
            .filter_map(|root| std::fs::read_dir(root.join(".nola/skills")).ok()).flatten().flatten()
            .map(|entry| entry.path()).fold(1u64, |sum, path| sum.wrapping_add(stamp(&path))
                .wrapping_add(stamp(&path.join("SKILL.md"))).wrapping_add(stamp(&path.join("NOLA_MANIFEST.json"))));
        let workspace = crate::web_api::host_effective_default_workspace(store, suite);
        let hooks = std::iter::once(workspace.as_path()).chain(home)
            .fold(1u64, |sum, root| sum.wrapping_add(stamp(&root.join(".nola/hooks.json"))));
        let now = [skills, hooks];
        if *marks != [0; 2] && *marks != now { crate::web_api::invalidate_read_caches(store.instance_id()); }
        (*at, *marks) = (Instant::now(), now);
    }
    marks.map(|mark| format!("{mark:016x}"))
}

fn read(store: &Store, suite: &ModulesSuite, runtime: &ConversationRuntime, cursor: Option<&str>) -> Result<ChangeSet, StoreError> {
    let activity = format!("{:016x}", runtime.activity_fingerprint());
    let [skills, hooks] = files(store, suite);
    let mut seen = cursor.unwrap_or_default().split('~');
    let mut set = store.changes_since(seen.next().filter(|stored| !stored.is_empty()))?;
    for (mark, topic) in [(&activity, ChangeTopic::Activity), (&skills, ChangeTopic::Capabilities), (&hooks, ChangeTopic::Settings)] {
        if seen.next() != Some(mark.as_str()) && !set.reset && !set.topics.contains(&topic) { set.topics.push(topic); }
    }
    set.topics.sort_unstable();
    set.cursor = format!("{}~{activity}~{skills}~{hooks}", set.cursor);
    Ok(set)
}

/// Return as soon as something changed after `cursor`, or an empty set at the deadline.
pub(crate) fn wait(
    store: &Store, suite: &ModulesSuite, runtime: &ConversationRuntime, cursor: Option<&str>, wait_ms: u64, locale: TuiLocale,
) -> Result<Answer, StoreError> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let set = read(store, suite, runtime, cursor)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if set.reset || !set.topics.is_empty() || left.is_zero() {
            return Ok(Answer { set, live: crate::live_chats::list(store, runtime, locale) });
        }
        std::thread::sleep(TICK.min(left));
    }
}

const FOLLOW_STORE_GAP: Duration = Duration::from_secs(1);

/// Calls `act` when records of `topic` changed, also from a terminal or another program of this computer.
/// Nothing that changes after this call is missed.
pub(crate) fn on_change(name: &str, store: &Store, topic: ChangeTopic, closing: impl Fn() -> bool + Send + 'static, mut act: impl FnMut() + Send + 'static) {
    let store = store.clone();
    let mut cursor = store.changes_since(None).ok().map(|set| set.cursor);
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || while !closing() {
        std::thread::sleep(FOLLOW_STORE_GAP);
        let Ok(set) = store.changes_since(cursor.as_deref()) else { continue };
        cursor = Some(set.cursor);
        if (set.reset || set.topics.contains(&topic)) && !closing() { act(); }
    });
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
pub(crate) fn command(store: &Store, suite: &ModulesSuite, args: &serde_json::Value) -> Result<serde_json::Value, (&'static str, String)> {
    let wait_ms = args.u64_any(&["wait_ms"]).unwrap_or(0).min(MAX_COMMAND_WAIT_MS);
    let locale = crate::continuity::locale(args.str_any(&["locale"]));
    let answer = wait(store, suite, &crate::shared_conversation_runtime(), args.str_any(&["cursor"]), wait_ms, locale)
        .map_err(|error| ("storage_error", error.to_string()))?;
    serde_json::to_value(answer).map_err(|error| ("internal", error.to_string()))
}
