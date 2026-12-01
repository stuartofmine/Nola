// SPDX-License-Identifier: Apache-2.0
//! Source eligibility shared by conversation projections, Host context, and model delivery.

use nola_store::conversation_access;
use nola_store::Store;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// Evaluate a conversation's source access before considering validation or freshness.
pub fn source_policy_gate(policy: &str, selection: Option<bool>) -> Result<(), &'static str> {
    let inherited = match policy.trim() {
        "default_enabled" | "defaultEnabled" | "DefaultEnabled" | "default" => Ok(()),
        "opt_in" | "optIn" | "conversation_opt_in" | "conversationOptIn" | "ConversationOptIn" => {
            Err("conversation_opt_in_required")
        }
        "ask_each_time" | "askEachTime" | "ask_when_relevant" | "askWhenRelevant"
        | "AskWhenRelevant" | "ask" => Err("consent_required"),
        _ => return Err("blocked"),
    };
    match selection {
        Some(true) => Ok(()),
        Some(false) => Err("disabled_for_conversation"),
        None => inherited,
    }
}

type Failure = (&'static str, String);

pub struct SourceAccess<'a> {
    store: &'a Store,
    scopes: Vec<(String, HashMap<String, bool>)>,
    groups: BTreeSet<String>,
    cloud: bool,
}

impl<'a> SourceAccess<'a> {
    pub fn load(
        store: &'a Store,
        conversation: Option<&str>,
        cloud: bool,
    ) -> Result<Self, Failure> {
        let mut access = Self {
            store,
            scopes: Vec::new(),
            groups: BTreeSet::new(),
            cloud,
        };
        if let Some(id) = conversation {
            access.groups = conversation_access::blocked(store, id)
                .map_err(|e| ("storage_error", e.to_string()))?;
            for owner in conversation_access::lineage(store, id)
                .map_err(|e| ("storage_error", e.to_string()))?
            {
                let mut selections = HashMap::new();
                if let Some(bindings) = store
                    .get_kv(&format!("conv_data_sources:{owner}"))
                    .map_err(|e| ("storage_error", e.to_string()))?
                {
                    Self::read_bindings(&mut selections, &bindings, true);
                    for key in [
                        "sources",
                        "enabled",
                        "enabledIds",
                        "enabledSourceIds",
                        "sourceIds",
                    ] {
                        Self::read_bindings(&mut selections, &bindings[key], true);
                    }
                    for key in ["disabled", "disabledIds", "blocked", "blockedIds"] {
                        Self::read_bindings(&mut selections, &bindings[key], false);
                    }
                }
                access.scopes.push((owner, selections));
            }
        }
        Ok(access)
    }

    fn read_bindings(selections: &mut HashMap<String, bool>, value: &Value, enabled: bool) {
        let Some(items) = value.as_array() else {
            return;
        };
        for item in items {
            let Some(id) = item
                .as_str()
                .or_else(|| item["id"].as_str())
                .or_else(|| item["sourceId"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let allow = enabled
                && item.get("enabled").and_then(Value::as_bool) != Some(false)
                && item.get("blocked").and_then(Value::as_bool) != Some(true);
            selections
                .entry(id.to_owned())
                .and_modify(|stored| *stored &= allow)
                .or_insert(allow);
        }
    }

    pub fn disabled_reason(&self, record: &Value) -> Result<Option<&'static str>, Failure> {
        let Some(id) = record["id"].as_str().filter(|id| !id.is_empty()) else {
            return Ok(Some("blocked"));
        };
        if record.get("deleted_at_ms").is_some_and(|v| !v.is_null()) {
            return Ok(Some("blocked"));
        }
        if source_group_blocked(record, &self.groups) {
            return Ok(Some("conversation_access_denied"));
        }
        if self.cloud
            && (record["privacy"] == "local-only"
                || record["allowCloudContext"] == false
                || record["allow_cloud_context"] == false)
        {
            return Ok(Some("cloud_disclosure_denied"));
        }
        if record
            .get("authorization")
            .is_some_and(|a| !matches!(a["state"].as_str(), Some("authorized" | "not_required")))
        {
            return Ok(Some("authorization_unavailable"));
        }
        let policy = record
            .get("access_policy")
            .or_else(|| record.get("accessPolicy"))
            .map(|v| v.as_str().unwrap_or("blocked"))
            .unwrap_or("read_only");
        let policy = match policy {
            "read_only"
                if record
                    .get("default_enabled")
                    .or_else(|| record.get("enabled"))
                    .and_then(Value::as_bool)
                    == Some(true) =>
            {
                "defaultEnabled"
            }
            "read_only" => "conversationOptIn",
            p => p,
        };
        let mut current = source_policy_gate(policy, None).err();
        for (depth, (owner, bindings)) in self.scopes.iter().enumerate() {
            let raw = self
                .store
                .get_kv(&format!("ds_override:{owner}:{id}"))
                .map_err(|e| ("storage_error", e.to_string()))?;
            let explicit = match raw.as_ref() {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.eq_ignore_ascii_case("inherit") => None,
                Some(Value::String(s)) => Some(s.eq_ignore_ascii_case("enabled")),
                Some(Value::Bool(b)) => Some(*b),
                Some(other) => Some(other["enabled"].as_bool().unwrap_or(false)),
            };
            let bound = bindings.get(id).copied();
            let selection = if bound == Some(false) {
                bound
            } else {
                explicit.or(bound)
            };
            let reason = source_policy_gate(policy, selection).err();
            if depth == 0 {
                current = reason;
            } else if reason.is_some() {
                return Ok(Some("conversation_access_denied"));
            }
        }
        Ok(current)
    }
}

fn source_group_blocked(record: &Value, groups: &BTreeSet<String>) -> bool {
    if groups.is_empty() {
        return false;
    }
    let cfg = &record["configuration"];
    let kind = record["kind"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let kind = kind.as_str();
    let location_kind = cfg["location_kind"].as_str().unwrap_or("");
    let location = cfg["location"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| record["location"].as_str())
        .unwrap_or("");
    let scheme = location
        .split_once(':')
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default();
    let contract = record
        .pointer("/validation/contract")
        .filter(|v| !v.is_null())
        .or_else(|| record.get("validationContract"));
    let recipe = contract.and_then(|v| v.get("readRecipe"));
    let method = recipe.and_then(|v| v["method"].as_str()).unwrap_or("");
    if groups.contains("files")
        && (matches!(
            kind,
            "file"
                | "localfile"
                | "local_file"
                | "localfolder"
                | "local_folder"
                | "dir"
                | "directory"
                | "folder"
                | "uploadeddocument"
        ) || location_kind == "local_path"
            || matches!(scheme.as_str(), "file" | "content")
            || matches!(method, "localFileRead" | "directoryList"))
    {
        return true;
    }
    if groups.contains("web")
        && (matches!(
            kind,
            "http" | "web" | "url" | "api" | "website" | "calendarfeed" | "websearch" | "feed"
        ) || location_kind == "http_url"
            || matches!(scheme.as_str(), "http" | "https" | "webcal")
            || method == "httpGet")
    {
        return true;
    }
    if !groups.contains("calendar") {
        return false;
    }
    // Older Apple canonical HTTP records retain the concrete connector kind in metadataJSON.
    let metadata: Option<Value> = cfg
        .pointer("/parameters/metadataJSON")
        .and_then(Value::as_str)
        .and_then(|v| serde_json::from_str(v).ok());
    let is_calendar = |value: &str| {
        matches!(
            value,
            "calendar"
                | "calendars"
                | "calendarfeed"
                | "calendarFeed"
                | "icalendar"
                | "ics"
                | "text/calendar"
                | "reminder"
                | "reminders"
                | "localReminder"
        )
    };
    [
        Some(kind),
        cfg.pointer("/parameters/source_kind")
            .and_then(Value::as_str),
        record["format"].as_str(),
        recipe
            .and_then(|v| v.pointer("/outputSchema/x-nola-source-format"))
            .and_then(Value::as_str),
        metadata
            .as_ref()
            .and_then(|v| v.pointer("/source/kind"))
            .and_then(Value::as_str),
        metadata
            .as_ref()
            .and_then(|v| v.pointer("/source/format"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .any(is_calendar)
        || scheme == "webcal"
        || location.starts_with("content://com.android.calendar/")
        || location.starts_with("system://calendars")
        || location.starts_with("system://reminders")
}

pub fn source_validation_ready(record: &Value) -> bool {
    record.get("lifecycle").is_none_or(|s| s == "ready")
        && record
            .get("validation")
            .is_none_or(|v| matches!(v["status"].as_str(), Some("verified" | "verified_empty")))
}

pub fn conversation_source_allowed(
    store: &Store,
    conversation: &str,
    source_id: &str,
    discloses_to_cloud: bool,
) -> Result<bool, Failure> {
    let Some(record) = store
        .get_module_record::<Value>("data_source", source_id)
        .map_err(|e| ("storage_error", e.to_string()))?
    else {
        return Ok(false);
    };
    Ok(source_validation_ready(&record)
        && SourceAccess::load(store, Some(conversation), discloses_to_cloud)?
            .disabled_reason(&record)?
            .is_none())
}
