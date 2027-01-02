// SPDX-License-Identifier: AGPL-3.0-only
//! Everything a client can do with MCP servers: edit, connect, sign in and out.
//! The terminal, the web host and the native apps only show what happens here.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

use crate::json_args::{pick_str_non_empty, JsonValueExt, StorageErrExt};
use nola_mcp::{McpError, McpManager};
use nola_modules::{
    effective_mcp_servers,
    local_models_plugins::{bundle::resolve_server, parse_mcp_fields, plugin_mcp_servers},
    ModulesSuite,
};
use nola_store::{db::{mcp_status_key, McpRecord}, Store};
use nola_types::{new_id, ChangeTopic, McpServerConfig};
use serde_json::{json, Value};

type Fail = (&'static str, String);

/// A new server may download itself first.
const CHECK_TIMEOUT: Duration = Duration::from_secs(40);
/// Discovery of the sign-in asks up to four addresses.
pub(crate) const SIGN_IN_START: Duration = Duration::from_secs(60);
/// How long a command of a native app may wait.
pub(crate) const COMMAND_WAIT: Duration = Duration::from_millis(250);
/// What a contact with a server shows. A client sends these back with its edits; they are never saved as settings.
const STATE_FIELDS: [&str; 9] = ["availability", "checked_at_ms", "signed_in", "error", "protocol_version", "tools", "resources", "resource_templates", "prompts"];

/// One pool of connections for each database, shared by every turn and page of this process.
/// It closes with the last one that holds it.
pub(crate) fn manager(store: &Store) -> Arc<McpManager> { pool(store).0 }

type Pool = (Weak<McpManager>, Arc<AtomicBool>);

/// The Mac app opens its database more than once.
fn database(store: &Store) -> String {
    store.database_path().ok().flatten().map_or_else(|| store.instance_id().to_string(), |path| path.canonicalize().unwrap_or(path).display().to_string())
}

/// Also whether the pool follows the settings already.
fn pool(store: &Store) -> (Arc<McpManager>, Arc<AtomicBool>) {
    static POOLS: Mutex<BTreeMap<String, Pool>> = Mutex::new(BTreeMap::new());
    let key = database(store);
    let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((known, follows)) = pools.get(&key).and_then(|(pool, follows)| Some((pool.upgrade()?, Arc::clone(follows)))) { return (known, follows); }
    pools.retain(|_, (pool, _)| pool.strong_count() > 0);
    let pool = Arc::new(McpManager::new(crate::config::open_vault_for_store(store).ok(), Some(store.clone())));
    let follows = Arc::new(AtomicBool::new(false));
    pools.insert(key, (Arc::downgrade(&pool), Arc::clone(&follows)));
    (pool, follows)
}

/// The servers that are on, with the settings of their plugins filled in.
pub(crate) fn servers_to_run(store: &Store, workspace: &Path) -> Vec<McpServerConfig> {
    effective_mcp_servers(store, workspace).unwrap_or_default().into_iter().filter(|server| server.enabled)
        .filter_map(|mut server| {
            resolve_server(store, &mut server, || crate::config::open_vault_for_store(store)).ok()?;
            Some(server)
        }).collect()
}

/// As long as the pool lives, closes what was removed or changed anywhere, and looks at a server that nobody has met yet.
pub(crate) fn follow_store(store: &Store, suite: &ModulesSuite) {
    let (pool, follows) = pool(store);
    if follows.swap(true, Ordering::SeqCst) { return; }
    let (pool, store_c, workspace) = (Arc::downgrade(&pool), store.clone(), suite.workspace_root.clone());
    let gone = Weak::clone(&pool);
    crate::change_feed::on_change("nola-mcp-follow", store, ChangeTopic::Capabilities, move || gone.strong_count() == 0, move || {
        let Some(pool) = pool.upgrade() else { return };
        let servers = servers_to_run(&store_c, &workspace);
        pool.keep_only(&servers);
        for server in servers {
            if store_c.get_kv(&mcp_status_key(&server.id)).is_ok_and(|state| state.is_none()) { drop(pool.discover(server)); }
        }
    });
}

/// Adds what the last contact showed to a server that is sent to a client.
pub(crate) fn add_state(store: &Store, mut server: Value) -> Value {
    let id = server["id"].as_str().unwrap_or_default();
    if let Ok(Some(Value::Object(state))) = store.get_kv(&mcp_status_key(id)) {
        if let Some(fields) = server.as_object_mut() { fields.extend(state); }
    }
    server
}

fn find(store: &Store, suite: &ModulesSuite, id: &str) -> Result<McpServerConfig, Fail> {
    let mut server = effective_mcp_servers(store, &suite.workspace_root).storage_err()?.into_iter().find(|server| server.id == id)
        .ok_or_else(|| ("not_found", format!("MCP server '{id}' not found")))?;
    resolve_server(store, &mut server, || crate::config::open_vault_for_store(store)).map_err(|e| ("plugin_configuration_required", e))?;
    Ok(server)
}

/// Opens a new connection and waits until its state is written. Everyone learns that it was checked, also without a difference.
pub(crate) fn check(store: &Store, suite: &ModulesSuite, id: &str) -> Result<(), Fail> {
    let server = find(store, suite, id)?;
    if !server.enabled { return Err(("mcp_server_off", format!("MCP server '{id}' is switched off"))); }
    let pool = manager(store);
    pool.evict(id);
    let answer = pool.discover(server);
    // First the tools, then the end of the channel: the state is written.
    if answer.recv_timeout(CHECK_TIMEOUT).is_ok() { let _ = answer.recv_timeout(CHECK_TIMEOUT); }
    let key = mcp_status_key(id);
    store.with_write_tx(|tx| {
        let Some(mut state) = tx.get_kv(&key)? else { return Ok(()) };
        state["checked_at_ms"] = json!(nola_types::now_ms());
        tx.set_kv(&key, &state)
    }).storage_err()
}

/// Looks at every server that is on, all at the same time.
pub(crate) fn check_all(store: &Store, workspace: &Path) {
    let (pool, end) = (manager(store), std::time::Instant::now() + CHECK_TIMEOUT);
    let answers: Vec<_> = servers_to_run(store, workspace).into_iter().map(|server| { pool.evict(&server.id); pool.discover(server) }).collect();
    for answer in answers { while answer.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).is_ok() {} }
}

/// A native app runs one Core command after the other, so it does not wait here. The state tells when it is done.
pub(crate) fn start_check(store: &Store, suite: &ModulesSuite, id: &str) -> Result<(), Fail> {
    find(store, suite, id)?;
    let (store, suite, id) = (store.clone(), suite.clone(), id.to_owned());
    std::thread::Builder::new().name("nola-mcp-check".into()).spawn(move || { let _ = check(&store, &suite, &id); }).map_err(|e| ("internal", e.to_string()))?;
    Ok(())
}

/// Where nothing follows the settings, as on a phone, a saved server is looked at right away.
pub(crate) fn look_at_saved(store: &Store, suite: &ModulesSuite, saved: &Value) {
    let Some(id) = saved["id"].as_str().filter(|_| saved["enabled"] == json!(true)) else { return };
    if pool(store).1.load(Ordering::SeqCst) || store.get_kv(&mcp_status_key(id)).is_ok_and(|state| state.is_some()) { return; }
    let _ = start_check(store, suite, id);
}

/// Signs in with the browser of this computer and stays until that is over. `open` gets the address.
pub(crate) fn sign_in(store: &Store, suite: &ModulesSuite, id: &str, stop: &AtomicBool, open: impl FnOnce(&str)) -> Result<(), Fail> {
    let server = find(store, suite, id)?;
    if server.url.is_none() { return Err(("mcp_no_address", format!("MCP server '{id}' has no web address to sign in to"))); }
    let vault = crate::config::open_vault_for_store(store).map_err(|e| ("storage_error", e))?;
    let page = |ok: bool| crate::signin_page::answer(if ok { 200 } else { 400 }, ok, None);
    nola_mcp::sign_in(nola_mcp::SignIn { server: &server, vault, stop, page: &page }, open)
        .map_err(|e| (if matches!(e, McpError::Cancelled(_)) { "cancelled" } else { "mcp_sign_in_failed" }, e.to_string()))?;
    if server.enabled { check(store, suite, id) } else { Ok(()) }
}

struct OpenSignIn { stop: AtomicBool, address: Mutex<Option<Result<String, Fail>>>, known: Condvar }
static OPEN_SIGN_INS: Mutex<BTreeMap<(String, String), Arc<OpenSignIn>>> = Mutex::new(BTreeMap::new());

/// Starts a sign-in in the background. `sign_in_address` gives the address, the state of the server tells how it ended.
pub(crate) fn start_sign_in(store: &Store, suite: &ModulesSuite, id: &str) -> Result<(), Fail> {
    let open = Arc::new(OpenSignIn { stop: AtomicBool::new(false), address: Mutex::new(None), known: Condvar::new() });
    // The person closed the first browser page and asks again.
    if let Some(earlier) = OPEN_SIGN_INS.lock().unwrap_or_else(|e| e.into_inner()).insert((database(store), id.to_owned()), Arc::clone(&open)) {
        earlier.stop.store(true, Ordering::SeqCst);
    }
    let (store, suite, id) = (store.clone(), suite.clone(), id.to_owned());
    std::thread::Builder::new().name("nola-mcp-sign-in".into()).spawn(move || {
        let tell = |answer| {
            open.address.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(answer);
            open.known.notify_all();
        };
        let Err((code, message)) = sign_in(&store, &suite, &id, &open.stop, |address| tell(Ok(address.to_owned()))) else { return };
        if let Ok(server) = find(&store, &suite, &id) {
            if code != "cancelled" { manager(&store).record(&server, Some(&McpError::SignInNeeded(message.clone()))); }
        }
        tell(Err((code, message)));
    }).map_err(|e| ("internal", e.to_string()))?;
    Ok(())
}

/// The address for the browser once the server has told it, `None` while that still takes longer than `wait`.
pub(crate) fn sign_in_address(store: &Store, id: &str, wait: Duration) -> Result<Option<String>, Fail> {
    let open = OPEN_SIGN_INS.lock().unwrap_or_else(|e| e.into_inner()).get(&(database(store), id.to_owned())).cloned()
        .ok_or_else(|| ("not_found", "no sign-in is open".to_owned()))?;
    let address = open.address.lock().unwrap_or_else(|e| e.into_inner());
    let (address, _) = open.known.wait_timeout_while(address, wait, |address| address.is_none()).unwrap_or_else(|e| e.into_inner());
    address.clone().transpose()
}

/// The tokens of a removed server are of no use to anyone here.
pub(crate) fn forget_sign_ins(store: &Store, removed: &[String]) {
    if let Some(oauth) = manager(store).oauth().filter(|_| !removed.is_empty()) { for id in removed { let _ = oauth.sign_out(id); } }
}

pub(crate) fn sign_out(store: &Store, suite: &ModulesSuite, id: &str) -> Result<(), Fail> {
    let server = find(store, suite, id)?;
    let pool = manager(store);
    if let Some(oauth) = pool.oauth() { oauth.sign_out(id).map_err(|e| ("storage_error", e.to_string()))?; }
    pool.evict(id);
    // Known without asking the server.
    pool.record(&server, Some(&McpError::SignInNeeded("signed out".into())));
    Ok(())
}

pub(crate) fn parse_mcp_record(
    payload: &Value,
    path_id: Option<&str>,
) -> Result<McpRecord, (&'static str, String)> {
    let input = payload
        .val_any(&["input", "server", "config", "record"])
        .unwrap_or(payload);
    let invalid = ("invalid_argument", "invalid MCP configuration".to_string());
    let mut merged = match input
        .get("configuration_json")
        .or_else(|| payload.get("configuration_json"))
    {
        Some(Value::String(raw)) => serde_json::from_str::<serde_json::Map<String, Value>>(raw)
            .map_err(|_| invalid.clone())?,
        Some(Value::Object(obj)) => obj.clone(),
        None => Default::default(),
        _ => return Err(invalid),
    };
    merged.extend(input.as_object().ok_or(invalid)?.clone());
    let id = path_id
        .or_else(|| pick_str_non_empty(&[input, payload], &["id", "server_id"]))
        .or_else(|| merged.str_non_empty(&["id", "server_id"]))
        .map(str::to_owned)
        .unwrap_or_else(new_id);
    let name = merged
        .str_non_empty(&["display_name", "name"])
        .unwrap_or(&id)
        .to_owned();
    for key in [
        "server_id",
        "display_name",
        "configuration_json",
        "type",
        "revision",
        "expected_revision",
        "created_at_ms",
        "updated_at_ms",
        "deleted_at_ms",
    ].into_iter().chain(STATE_FIELDS) {
        merged.remove(key);
    }
    let row = parse_mcp_fields(merged, id, name).map_err(|e| ("invalid_argument", e))?;
    let given = |field: &Option<String>| field.as_deref().is_some_and(|text| !text.trim().is_empty());
    if !given(&row.config.command) && !given(&row.config.url) {
        return Err(("invalid_argument", "an MCP server needs a command or an address".into()));
    }
    Ok(row)
}

pub(crate) fn mcp_snapshot(store: &Store, row: &McpRecord) -> Value {
    let cfg = &row.config;
    let mut snapshot = json!(cfg);
    let mut editor = row.extras.clone();
    editor.extend(snapshot.as_object().expect("MCP config object").clone());
    editor.insert("endpoint".into(), json!(cfg.url));
    editor.entry("description").or_insert(json!(""));
    snapshot["configuration_json"] = json!(Value::Object(editor).to_string());
    snapshot["display_name"] = json!(cfg.name);
    snapshot["revision"] = json!(row.revision);
    snapshot["updated_at_ms"] = json!(row.revision);
    snapshot["created_at_ms"] = json!(row.created_at_ms);
    snapshot["deleted_at_ms"] = Value::Null;
    add_state(store, snapshot)
}

pub(crate) fn mutate(
    store: &Store,
    suite: &ModulesSuite,
    op: &str,
    payload: &Value,
    path_id: Option<&str>,
    expected: Option<u64>,
) -> Result<Value, (&'static str, String)> {
    let mut row = if matches!(op, "delete" | "delete_checked") {
        None
    } else {
        Some(parse_mcp_record(payload, path_id)?)
    };
    let id = row
        .as_ref()
        .map(|r| r.config.id.as_str())
        .or(path_id)
        .ok_or(("invalid_argument", "missing 'id'".into()))?
        .to_owned();
    if let Some((owner, _)) = id.strip_prefix("plugin:").and_then(|s| s.split_once(':')) {
        if nola_modules::local_models_plugins::bundle::Bundle::load(store, owner).is_ok() {
            return Err(("mcp_identity_conflict", format!("plugin:{owner}")));
        }
    }
    let plugin = plugin_mcp_servers(store, &suite.workspace_root)
        .storage_err()?
        .any(|cfg| cfg.id == id);
    let result = store
        .with_write_tx(|tx| {
            let current = tx.mcp_record(&id)?;
            let exists = current.is_some() || plugin;
            let deleted = current.is_none() && tx.mcp_deleted(&id)?;
            if (op == "create" && exists) || (deleted && row.is_some()) {
                return Ok(Err((
                    "mcp_identity_conflict",
                    format!("MCP server '{id}' exists or was deleted"),
                )));
            }
            if !exists && !matches!(op, "create" | "upsert") {
                return Ok(if op == "delete" {
                    Ok(json!(false))
                } else {
                    Err(("not_found", format!("MCP server '{id}' not found")))
                });
            }
            let revision = current
                .as_ref()
                .map_or(u64::from(plugin), |r| r.revision as u64);
            if expected.is_some_and(|v| v != revision) {
                return Ok(Err((
                    "mcp_revision_conflict",
                    format!("MCP server '{id}' has revision {revision}"),
                )));
            }
            let Some(next) = row.as_mut() else {
                return Ok(Ok(json!(tx.delete_mcp_server(&id)?)));
            };
            if let Some(old) = current {
                next.created_at_ms = old.created_at_ms;
            }
            tx.save_mcp(next)?;
            let mut result = mcp_snapshot(store, next);
            result["server"] = result.clone();
            result["ok"] = json!(true);
            result["__committed_revision"] = json!(next.revision);
            Ok(Ok(result))
        })
        .storage_err()?;
    if result.as_ref().is_ok_and(|deleted| *deleted == json!(true)) { forget_sign_ins(store, &[id]); }
    result
}
