// SPDX-License-Identifier: AGPL-3.0-only
//! Project a device's readers, then intersect that offer with the live
//! conversation scope at each dispatch. A transport cannot grant access.

mod catalog;

use std::collections::{BTreeMap, BTreeSet};

use nola_modules::source_access::{source_group_blocked, source_validation_ready, SourceAccess};
use nola_store::{conversation_access::scope, Store};
use nola_types::{conversation_access::DeviceRead, now_ms, ToolSpec};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::daemon::conversation_access::{allowed_system_sources, SYSTEM_SOURCES};
use crate::json_args::StorageErrExt;
use catalog::Platform;

type Failure = (&'static str, String);
type Ids = BTreeSet<String>;
pub(crate) const CAPABILITY: &str = "data_sources";
const INVALID: &str = "invalid_source_arguments";
const DENIED: &str = "source_unavailable";
const LIST_SCOPE: &str = "_nola_source_ids";

#[derive(Deserialize)]
struct ProjectionInput {
    conversation_id: String,
    platform: Platform,
    available: Ids,
    model: Option<String>,
    host_id: Option<String>,
    call: Option<Call>,
    /// What the phone can do besides reading its sources, for the chat on the computer `host_id`.
    #[serde(default)]
    capabilities: Ids,
}

#[derive(Deserialize)]
struct Call {
    name: String,
    arguments: Value,
}

fn invalid() -> Failure { ("invalid_argument", INVALID.into()) }
fn unavailable() -> Failure { ("permission_denied", DENIED.into()) }

fn custom_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 512 && !SYSTEM_SOURCES.contains(&id)
        && !id.starts_with("platform:") && !id.starts_with("system:")
}

fn available_record(access: &SourceAccess, record: &Value, platform: Platform) -> Result<bool, Failure> {
    // Mac providers read the live OS store or their Web cache. The phone
    // providers also require a current or refreshable canonical read state.
    if platform == Platform::Macos {
        return Ok(source_validation_ready(record) && access.disabled_reason(record)?.is_none());
    }
    let resolution = access.resolution(record, now_ms())?;
    Ok(resolution["usable"] == true || resolution["should_refresh"] == true)
}

/// Discovery, invocation and delivery all re-read the same policy snapshot.
/// A targeted call only loads the named record, even for a very large catalog.
fn local_records(
    store: &Store, owner: &str, cloud: bool, platform: Platform, available: &Ids, host_id: Option<&str>,
) -> Result<BTreeMap<String, Value>, Failure> {
    let snapshot = store.with_read_snapshot(|view| {
        if let Some(host) = host_id {
            if !view.conversation_source_owner(owner)?.allows_host(host) { return Ok(None); }
        }
        let scope = view.conversation_scope(owner)?;
        let mut records = BTreeMap::new();
        if platform != Platform::Macos && available.iter().any(|id| SYSTEM_SOURCES.contains(&id.as_str())) {
            for id in allowed_system_sources(view, owner, &scope)? {
                if available.contains(id) { records.insert(id.to_owned(), Value::Null); }
            }
        }
        let ids: Vec<_> = available.iter().map(String::as_str).filter(|id|
            custom_id(id) || (platform == Platform::Macos && id.starts_with("platform:"))).collect();
        if !ids.is_empty() {
            let access = SourceAccess::from_scope(view, scope, cloud)?;
            for (id, record) in view.module_records_by_ids("data_source", &ids)? {
                if record["id"] == id && available_record(&access, &record, platform)
                    .map_err(|(_, message)| nola_store::StoreError::Other(message))? {
                    records.insert(id, record);
                }
            }
        }
        Ok(Some(records))
    }).storage_err()?;
    snapshot.ok_or_else(unavailable)
}

/// Called from the native runtime both during discovery and on the device
/// immediately before and after a read. Never export paths, contents or secrets.
pub(crate) fn project(store: &Store, input: &Value) -> Result<Value, Failure> {
    let ProjectionInput { conversation_id, platform, available, model, host_id, mut call, capabilities } =
        serde_json::from_value(input.clone()).map_err(|_| invalid())?;
    if conversation_id.trim().is_empty() { return Err(invalid()); }
    let owner = crate::runtime_state::resolve_canonical_session_id(store, &conversation_id);
    let cloud = host_id.is_some() || crate::conversation_model::discloses_to_cloud(store, Some(&owner), model.as_deref());
    let requested = call.as_ref().map(|c| DeviceRead::named(&c.name).ok_or_else(invalid)).transpose()?;
    let mut available = available;
    if let (Some(tool), Some(c)) = (requested, &mut call) {
        // A restriction added by the dispatching Core can only narrow the
        // offer. Intersect before filtering and paging, then discard it.
        if tool == DeviceRead::Custom && selected(&c.arguments).is_none() {
            if let Some(raw) = c.arguments.as_object_mut().and_then(|args| args.remove(LIST_SCOPE)) {
                let ids: Ids = serde_json::from_value(raw).map_err(|_| invalid())?;
                available.retain(|key| ids.contains(key));
            }
        }
        if !platform.valid(tool, &c.arguments) { return Err(invalid()); }
        if let Some(id) = platform.source(tool).or_else(|| selected(&c.arguments)) {
            available.retain(|key| key == id);
        }
    }
    let mut enabled = local_records(store, &owner, cloud, platform, &available, host_id.as_deref())?;
    let mut tools = Vec::new();
    let mut response = json!({});
    for tool in DeviceRead::ALL {
        if requested.is_some_and(|wanted| tool != wanted) { continue; }
        let records = if let Some(id) = platform.source(tool) {
            let Some(record) = enabled.remove(id) else { continue };
            BTreeMap::from([(id.to_string(), record)])
        } else {
            enabled.retain(|id, _| custom_id(id));
            std::mem::take(&mut enabled)
        };
        if records.is_empty() { continue; }
        if let Some(Call { arguments, .. }) = &call {
            if tool == DeviceRead::Custom {
                match selected(arguments) {
                    Some(id) if !records.contains_key(id) => return Err(unavailable()),
                    None => response["output"] = listing(&records, arguments),
                    _ => {}
                }
            }
            response["arguments"] = arguments.clone();
        }
        let schema = platform.spec(tool).schema;
        let groups: BTreeMap<_, Vec<_>> = records.iter().map(|(id, record)| {
            let groups = ["web", "files", "calendar"].into_iter().filter(|group|
                source_group_blocked(record, &BTreeSet::from([group.to_string()]))).collect();
            (id, groups)
        }).collect();
        tools.push(json!({
            "name":tool.name(), "description":schema.description,"parameters":schema.parameters,
            "read_only":true,"domain":"system","tier":"core","capability":CAPABILITY,
            "platform":platform, "source_ids":records.keys().collect::<Vec<_>>(), "source_groups":groups
        }));
    }
    if call.is_some() && tools.is_empty() { return Err(unavailable()); }
    if call.is_none() && host_id.is_some() {
        tools.extend(crate::device_bridge::Declaration::actions(&capabilities, true).iter().map(|action| action.offer()));
    }
    response["tools"] = Value::Array(tools);
    Ok(response)
}

fn selected(args: &Value) -> Option<&str> {
    args["source_id"].as_str().filter(|id| !id.is_empty())
}

fn listing(records: &BTreeMap<String, Value>, args: &Value) -> Value {
    let text = args["query"].as_str().unwrap_or_default().trim().to_lowercase();
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let limit = args["limit"].as_u64().unwrap_or(10) as usize;
    let mut items: Vec<_> = records.iter().filter_map(|(id, record)| {
        let name = record["name"].as_str().or_else(|| record["title"].as_str()).unwrap_or(id);
        name.to_lowercase().contains(&text).then(|| json!({
            "source_id":id, "name":name.chars().take(160).collect::<String>()
        }))
    }).skip(offset).take(limit + 1).collect();
    let more = items.len() > limit;
    items.truncate(limit);
    let mut out = json!({"items":items, "truncated":more});
    if more { out["next_offset"] = json!(offset + limit); }
    out
}

/// The wire declaration is an upper bound, never a substitute for the
/// conversation's own grant. Never evaluate a caller-supplied source schema.
pub(crate) struct Offer {
    tool: DeviceRead,
    platform: Platform,
    ids: Ids,
    groups: BTreeMap<String, Ids>,
    paired: bool,
}

impl Offer {
    pub(crate) fn read(store: &Store, tool: DeviceRead, raw: &Value, paired: bool) -> Option<Self> {
        let legacy = !paired && raw.get("platform").is_none() && raw.get("source_ids").is_none();
        let platform: Platform = if legacy {
            if cfg!(target_os = "android") { Platform::Android } else { Platform::Ios }
        } else {
            if raw["capability"] != CAPABILITY || raw["read_only"] != true { return None; }
            serde_json::from_value(raw["platform"].clone()).ok()?
        };
        let ids: Ids = if legacy {
            // Already released v2 mobile builds supply only the name and schema.
            match platform.source(tool) {
                Some(id) => Ids::from([id.to_owned()]),
                None => store.list_module_records::<Value>("data_source").ok()?.iter()
                    .filter(|r| r["deleted_at_ms"].is_null())
                    .filter_map(|r| r["id"].as_str().filter(|id| custom_id(id)).map(String::from)).collect(),
            }
        } else {
            serde_json::from_value(raw["source_ids"].clone()).ok()?
        };
        if ids.is_empty() { return None; }
        match platform.source(tool) {
            Some(id) if ids.len() != 1 || !ids.contains(id) => return None,
            None if !ids.iter().all(|id| custom_id(id)) => return None,
            _ => {}
        }
        let groups: BTreeMap<String, Ids> = if paired {
            if raw["allow_result_egress"] != true { return None; }
            let declared: BTreeMap<String, Ids> = serde_json::from_value(raw["source_groups"].clone()).ok()?;
            if !declared.keys().eq(ids.iter()) { return None; }
            declared
        } else { BTreeMap::new() };
        Some(Self { tool, platform, ids, groups, paired })
    }

    pub(crate) fn spec(&self) -> ToolSpec { self.platform.spec(self.tool) }

    pub(crate) fn argument_error(&self, args: &Value) -> Option<nola_types::ToolExecutionResult> {
        (!self.platform.valid(self.tool, args)).then(|| nola_types::ToolExecutionResult::err_structured(
            INVALID, self.platform.argument_hint(self.tool, args), None,
        ))
    }

    fn allowed(&self, store: &Store, session: &str, cloud: bool, target: Option<&str>) -> Result<Ids, Failure> {
        if self.paired {
            let scope = scope(store, session).storage_err()?;
            if nola_types::conversation_access::tool_blocked(&scope.groups, self.tool.name()) { return Ok(Ids::new()); }
            // The device enforces its own current OS permissions and opt-ins.
            // The Host intersects its own Bot and group limits independently.
            return Ok(self.ids.iter().filter(|id|
                scope.bot.data_sources.as_ref().is_none_or(|set| set.contains(*id))
                && self.groups[*id].is_disjoint(&scope.groups)
            ).cloned().collect());
        }
        let one;
        let ids = if let Some(id) = target {
            if !self.ids.contains(id) { return Ok(Ids::new()); }
            one = Ids::from([id.to_owned()]);
            &one
        } else { &self.ids };
        Ok(local_records(store, session, cloud, self.platform, ids, None)?.into_keys().collect())
    }

    pub(crate) fn dispatch_args<'a>(&self, store: &Store, session: &str, cloud: bool, args: &'a Value) -> Option<std::borrow::Cow<'a, Value>> {
        let target = selected(args);
        let ids = self.allowed(store, session, cloud, target).ok()?;
        if ids.is_empty() || target.is_some_and(|id| !ids.contains(id)) { return None; }
        if self.tool == DeviceRead::Custom && target.is_none() && ids != self.ids {
            let mut scoped = args.clone();
            scoped[LIST_SCOPE] = json!(ids);
            return Some(std::borrow::Cow::Owned(scoped));
        }
        Some(std::borrow::Cow::Borrowed(args))
    }

    pub(crate) fn permits(&self, store: &Store, session: &str, cloud: bool, call: Option<(&Value, &Value)>) -> bool {
        let Ok(ids) = self.allowed(store, session, cloud, call.and_then(|(args, _)| selected(args))) else { return false };
        if ids.is_empty() { return false; }
        let Some((args, result)) = call else { return true };
        if !self.platform.valid(self.tool, args) { return false; }
        if self.tool != DeviceRead::Custom { return true; }
        if let Some(id) = selected(args) {
            return ids.contains(id) && result.get("source_id").is_none_or(|returned| returned == id);
        }
        result["items"].as_array().is_some_and(|items|
            items.iter().all(|item| item["source_id"].as_str().is_some_and(|id| ids.contains(id))))
    }

    pub(crate) fn record_use(&self, store: &Store, owner: &str, cloud: bool, args: &Value) -> Result<(), nola_store::StoreError> {
        if let Some(id) = self.platform.source(self.tool).or_else(|| selected(args)) {
            nola_modules::data_sources::record_data_source_usage(store, id, None, Some(owner), cloud || self.paired)?;
        }
        Ok(())
    }
}
