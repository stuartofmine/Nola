// SPDX-License-Identifier: Apache-2.0
//! Conversation-scoped restrictions on the built-in mobile tool catalog.

use nola_store::StoreError;
use nola_store::{conversation_access::inherited, Store};
use serde_json::{json, Value};
use std::collections::BTreeSet;

type Failure = (&'static str, String);
pub(super) use nola_types::conversation_access::tool_blocked;
use nola_types::conversation_access::GROUPS;

fn storage_error(error: impl ToString) -> Failure {
    ("storage_error", error.to_string())
}

pub(super) fn bind_child(store: &Store, child: &str, parent: &str) -> Result<(), Failure> {
    if child == parent || parent.is_empty() || child.is_empty() {
        return Err((
            "invalid_argument",
            "A delegated task needs a separate child session".into(),
        ));
    }
    nola_store::conversation_access::bind_child(store, child, parent).map_err(storage_error)
}

pub(super) fn blocked(store: &Store, id: &str) -> Result<BTreeSet<String>, Failure> {
    let canonical = super::resolve_canonical_session_id(store, id);
    nola_store::conversation_access::blocked(store, &canonical).map_err(storage_error)
}

pub(crate) fn command(store: &Store, args: &Value, write: bool) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let raw_id = input["conversation_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "A conversation ID is required".into()))?;
    let id_owned = super::resolve_canonical_session_id(store, raw_id);
    let id = id_owned.as_str();
    let key = format!("conversation_access:{id}");
    let snapshot = |get: &dyn Fn(&str) -> Result<Option<Value>, StoreError>| {
        let local: BTreeSet<String> = get(&key)?
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let parent = inherited(&|k| if k == key { Ok(None) } else { get(k) }, id)?;
        Ok::<_, StoreError>((local, parent))
    };
    let (local, parent) = if write {
        let invalid = ("invalid_argument", "Invalid conversation access change".to_string());
        let valid_group = |v: &Value| {
            v.as_str()
                .filter(|g| GROUPS.iter().any(|entry| entry.id == *g))
                .map(str::to_owned)
                .ok_or_else(|| invalid.clone())
        };
        // A replacement and a single toggle are mutually exclusive. Validate
        // the complete patch before touching the conversation's local setting.
        let replacement = match (input.get("blocked"), input.get("reset")) {
            (Some(Value::Array(items)), None) => {
                Some(items.iter().map(valid_group).collect::<Result<BTreeSet<_>, _>>()?)
            }
            (None, Some(Value::Bool(true))) => Some(BTreeSet::new()),
            (None, None) => None,
            _ => return Err(invalid),
        };
        let toggle = if replacement.is_none() {
            Some((valid_group(&input["group"])?, input["allowed"].as_bool().ok_or(invalid)?))
        } else if input.get("group").is_some() || input.get("allowed").is_some() {
            return Err(invalid);
        } else {
            None
        };
        store
            .with_write_tx(|tx| {
                let (current, parent) = snapshot(&|k| tx.get_kv(k))?;
                let mut groups = replacement.unwrap_or(current);
                if let Some((group, allowed)) = toggle {
                    if allowed {
                        groups.remove(&group);
                        if group == "memory" {
                            // Explicitly enabling long-term memory permission in a conversation
                            // should also enable per-conversation memory recall so the model
                            // actually perceives long-term memory even when the global default is off.
                            let settings_key = format!("conv_settings:{id}");
                            let existing_raw = tx.get_kv(&settings_key)?;
                            let was_string = matches!(existing_raw, Some(Value::String(_)));
                            let mut obj = match existing_raw {
                                Some(Value::Object(map)) => map,
                                Some(Value::String(ref s)) => serde_json::from_str::<serde_json::Map<String, Value>>(s).unwrap_or_default(),
                                _ => serde_json::Map::new(),
                            };
                            if obj.get("memoryEnabledOverride").and_then(Value::as_bool) != Some(true) {
                                obj.insert("memoryEnabledOverride".into(), json!(true));
                                let updated = if was_string {
                                    Value::String(serde_json::to_string(&obj).unwrap_or_else(|_| "{}".into()))
                                } else {
                                    Value::Object(obj)
                                };
                                tx.set_kv(&settings_key, &updated)?;
                            }
                        }
                    } else {
                        groups.insert(group);
                    }
                }
                if groups.is_empty() {
                    tx.delete_kv(&key)?;
                } else {
                    tx.set_kv(&key, &json!(groups))?;
                }
                Ok((groups, parent))
            })
            .map_err(storage_error)?
    } else {
        store.with_kv_snapshot(snapshot).map_err(storage_error)?
    };
    let blocked: BTreeSet<_> = local.union(&parent).cloned().collect();
    let restricted: Vec<_> = GROUPS
        .iter()
        .filter(|group| blocked.contains(group.id))
        .collect();
    let blocked_tools: Vec<_> = restricted
        .iter()
        .flat_map(|group| group.tools.iter())
        .collect();
    let blocked_context_kinds: Vec<_> = restricted
        .iter()
        .flat_map(|group| group.context_kinds.iter())
        .collect();
    Ok(
        json!({
            "conversation_id": id,
            "blocked": blocked,
            "inherited_blocked": parent,
            "is_overridden": !local.is_empty(),
            "blocked_tools": blocked_tools,
            "blocked_context_kinds": blocked_context_kinds,
        }),
    )
}

pub(crate) const SYSTEM_SOURCES: &[&str] = &[
    "system:contacts",
    "system:calendars",
    "system:reminders",
    "system:health",
    "health:android",
];

type ReadSetting<'a> = dyn Fn(&str) -> Result<Option<Value>, StoreError> + 'a;

fn decode_settings(value: Option<Value>) -> Result<Value, StoreError> {
    let value = match value {
        Some(Value::String(raw)) => serde_json::from_str(&raw)?,
        Some(value) => value,
        None => json!({}),
    };
    if !value.is_object() {
        return Err(StoreError::Other("Invalid conversation settings".into()));
    }
    Ok(value)
}

fn set_selection(settings: &mut Value, source: &str, allowed: bool) -> Result<(), StoreError> {
    let fields = settings
        .as_object_mut()
        .ok_or_else(|| StoreError::Other("Invalid conversation settings".into()))?;
    if source == "health:android" {
        let ids = fields
            .entry("dataSourceIds")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| StoreError::Other("Invalid data source list".into()))?;
        ids.retain(|id| id != source);
        if allowed {
            ids.push(json!(source));
        }
    } else {
        fields
            .entry("dataSourceOverrides")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| StoreError::Other("Invalid data source overrides".into()))?
            .insert(source.into(), json!(allowed));
    }
    Ok(())
}

fn source_selection(settings: &Value, source: &str) -> Option<bool> {
    if source == "health:android" {
        settings["dataSourceIds"]
            .as_array()
            .map(|ids| ids.iter().any(|id| id == source))
    } else {
        settings["dataSourceOverrides"]
            .get(source)
            .map(|v| v.as_bool().unwrap_or(false))
    }
}

// Android can choose sources before the first message creates the session.
pub(super) fn initialize_settings(
    store: &Store,
    owner: &str,
    initial: &Value,
) -> Result<(), Failure> {
    let canonical = super::resolve_canonical_session_id(store, owner);
    let key = format!("conv_settings:{canonical}");
    store
        .with_write_tx(|tx| {
            let mut settings = decode_settings(Some(initial.clone()))?;
            if let Some(existing) = tx.get_kv(&key)? {
                let draft = decode_settings(Some(existing))?;
                for &source in SYSTEM_SOURCES {
                    if let Some(allowed) = source_selection(&draft, source) {
                        set_selection(&mut settings, source, allowed)?;
                    }
                }
            }
            tx.set_kv(&key, &json!(settings.to_string()))
        })
        .map_err(storage_error)
}

struct SystemSources {
    configuration_revision: i64,
    allowed: Vec<&'static str>,
    selectable: Vec<&'static str>,
}

impl SystemSources {
    fn load(get: &ReadSetting<'_>, owner: &str, scope: nola_store::conversation_access::Scope) -> Result<Self, StoreError> {
        let groups = scope.groups;
        let scopes = scope.owners
            .iter()
            .map(|id| decode_settings(get(&format!("conv_settings:{id}"))?))
            .collect::<Result<Vec<_>, _>>()?;
        let mut allowed = Vec::new();
        let mut selectable = Vec::new();
        for &source in SYSTEM_SOURCES {
            if scope.bot.data_sources.as_ref().is_some_and(|ids| !ids.contains(source)) {
                continue;
            }
            if matches!(source, "system:calendars" | "system:reminders")
                && groups.contains("calendar")
            {
                continue;
            }
            let entry = match source.strip_prefix("system:") {
                Some(kind) => get(&format!(
                    "product_setting:data-source.system-policy.ios.{kind}"
                ))?
                .and_then(super::decode_product_setting_entry),
                None => None,
            };
            let policy = match &entry {
                None => "conversationOptIn",
                Some((setting, _, _, _)) if setting["schemaVersion"] == 1 => {
                    setting["policy"].as_str().unwrap_or("blocked")
                }
                _ => continue,
            };
            let permits = |s: &Value| nola_modules::source_access::source_policy_with_bot(
                policy, source_selection(s, source), scope.bot.data_sources.is_some()
            ).is_ok();
            if crate::source_policy_gate(policy, Some(true)).is_err()
                || !scopes.iter().skip(1).all(permits)
            {
                continue;
            }
            selectable.push(source);
            if scopes.first().is_some_and(permits) {
                allowed.push(source);
            }
        }
        let meta = get(&crate::web_api::session_meta_key(owner))?.unwrap_or(Value::Null);
        let configuration_revision = meta["configurationRevision"]
            .as_i64()
            .or_else(|| meta["configuration_revision"].as_i64())
            .unwrap_or(1)
            .max(1);
        Ok(Self {
            configuration_revision,
            allowed,
            selectable,
        })
    }

    fn projection(self, owner: &str) -> Value {
        json!({"conversation_id": owner, "allowed": self.allowed, "selectable": self.selectable, "configuration_revision": self.configuration_revision})
    }
}

pub(crate) fn conversation_system_source_allowed(
    store: &Store,
    owner: &str,
    source: &str,
) -> Result<bool, Failure> {
    store
        .with_read_snapshot(|view| Ok(SystemSources::load(&|k| view.get_kv(k), owner, view.conversation_scope(owner)?)?.allowed.contains(&source)))
        .map_err(storage_error)
}

pub(super) fn system_sources(store: &Store, args: &Value, write: bool) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let owner = input["conversation_id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "A conversation ID is required".into()))?;
    let canonical = super::resolve_canonical_session_id(store, owner);
    let owner = canonical.as_str();
    if !write {
        return store
            .with_read_snapshot(|view| Ok(SystemSources::load(&|k| view.get_kv(k), owner, view.conversation_scope(owner)?)?.projection(owner)))
            .map_err(storage_error);
    }
    let source = input["source"]
        .as_str()
        .filter(|s| SYSTEM_SOURCES.contains(s))
        .ok_or(("invalid_argument", "Unknown system source".into()))?;
    let allowed = input["allowed"]
        .as_bool()
        .ok_or(("invalid_argument", "allowed must be a boolean".into()))?;
    let key = format!("conv_settings:{owner}");
    let meta_key = crate::web_api::session_meta_key(owner);
    let result = store
        .with_write_tx(|tx| {
            let get = |key: &str| tx.get_kv(key);
            let before = SystemSources::load(&get, owner, tx.conversation_scope(owner)?)?;
            if allowed && !before.selectable.contains(&source) {
                return Ok(None);
            }
            let mut settings = decode_settings(get(&key)?)?;
            if source_selection(&settings, source) == Some(allowed) {
                return Ok(Some((before.projection(owner), None)));
            }
            set_selection(&mut settings, source, allowed)?;
            tx.set_kv(&key, &json!(settings.to_string()))?;
            let mut meta = get(&meta_key)?.unwrap_or_else(|| json!({}));
            let revision = before
                .configuration_revision
                .checked_add(1)
                .ok_or_else(|| StoreError::Other("Configuration revision overflow".into()))?;
            meta.as_object_mut()
                .ok_or_else(|| StoreError::Other("Invalid conversation metadata".into()))?
                .insert("configurationRevision".into(), json!(revision));
            tx.set_kv(&meta_key, &meta)?;
            Ok(Some((
                SystemSources::load(&get, owner, tx.conversation_scope(owner)?)?.projection(owner),
                Some(revision),
            )))
        })
        .map_err(storage_error)?;
    let (projection, revision) = result.ok_or((
        "permission_denied",
        "System source is restricted for this conversation".into(),
    ))?;
    if let Some(revision) = revision {
        super::append_projection_event(
            store,
            owner,
            json!({"type":"invalidate_projection", "revision": revision}),
        );
    }
    Ok(projection)
}

pub(super) fn prepare_delivery(
    request: &mut Value,
    groups: &BTreeSet<String>,
    store: &Store,
    conversation: &str,
    cloud: bool,
) -> Result<(), Failure> {
    match request["payload"]["type"].as_str() {
        Some("execute_tool") => {
            // The grant profile may have changed since this request was queued.
            let profile = store
                .with_kv_snapshot(|get| crate::runtime_state::stored_permission(get, conversation))
                .map_err(storage_error)?
                .unwrap_or_else(|| crate::web_api::global_default_permission_profile(store));
            {
                let queued = request["payload"]["permission_profile"]
                    .as_str()
                    .and_then(|s| nola_types::PermissionProfile::parse_strict(s).ok())
                    .unwrap_or(nola_types::PermissionProfile::WorkspaceAuto);
                let rank = |p: nola_types::PermissionProfile| match p {
                    nola_types::PermissionProfile::Cautious => 0u8,
                    nola_types::PermissionProfile::WorkspaceAuto => 1u8,
                    nola_types::PermissionProfile::AllowAll => 2u8,
                };
                if rank(profile) < rank(queued) {
                    request["payload"]["permission_profile"] = json!(profile.as_canonical_str());
                }
            }
            return Ok(());
        }
        Some("model_stream") => {}
        _ => return Ok(()),
    }
    // A result can be queued after device execution but before model delivery.
    // Keep the call/result pair valid without forwarding newly restricted data.
    if let Some(messages) = request
        .pointer_mut("/payload/messages")
        .and_then(Value::as_array_mut)
    {
        let mut selected_sources = std::collections::BTreeMap::new();
        let mut accepted = Vec::with_capacity(messages.len());
        for mut message in messages.drain(..) {
            if message["context_kind"].as_str().is_some_and(|kind| {
                GROUPS
                    .iter()
                    .any(|g| groups.contains(g.id) && g.context_kinds.contains(&kind))
            }) {
                continue;
            }
            if let Some(source) = message.get("context_system_source") {
                if !super::conversation_system_source_allowed(
                    store,
                    conversation,
                    source.as_str().unwrap_or_default(),
                )? {
                    continue;
                }
            }
            if let Some(source) = message.get("context_source_id") {
                let Some(id) = source.as_str().filter(|id| !id.is_empty()) else {
                    continue;
                };
                let allowed = match selected_sources.get(id) {
                    Some(&allowed) => allowed,
                    None => {
                        let allowed =
                            super::conversation_source_allowed(store, conversation, id, cloud)?;
                        selected_sources.insert(id.to_owned(), allowed);
                        allowed
                    }
                };
                if !allowed {
                    continue;
                }
            }

            if message["type"] == "tool_result"
                && tool_blocked(groups, message["name"].as_str().unwrap_or(""))
            {
                message["output"] = json!({"error": "conversation_access_denied"});
                message["is_error"] = json!(true);
            }
            accepted.push(message);
        }
        if groups.contains("web") {
            let guidance = nola_types::conversation_access::WEB_DISABLED_GUIDANCE;
            let index = accepted.iter().take_while(|m| m["role"] == "system").count();
            if !accepted[..index].iter().any(|m| m["content"] == guidance) {
                accepted.insert(index, json!({
                    "type": "message", "role": "system", "content": guidance
                }));
            }
        }
        *messages = accepted;
    }
    if let Some(tools) = request
        .pointer_mut("/payload/tools")
        .and_then(Value::as_array_mut)
    {
        tools.retain(|schema| {
            let name = schema
                .pointer("/function/name")
                .or_else(|| schema.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            !tool_blocked(groups, name)
        });
    }
    Ok(())
}
