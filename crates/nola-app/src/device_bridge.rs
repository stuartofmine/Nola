// SPDX-License-Identifier: AGPL-3.0-only
//! One turn-scoped device dispatch path for embedded, desktop stdin and paired
//! HTTP turns. A child gets only approved source readers. It never changes the
//! conversation/run to which the client must return the response.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc, Weak};
use std::time::{Duration, Instant};

use nola_engine::InteractionHub;
use nola_store::Store;
use nola_tools::{SourceReader, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{conversation_access::DeviceRead, new_id, now_ms, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use crate::device_sources::{Offer, CAPABILITY};
use crate::json_args::JsonValueExt;

pub(crate) struct Channel {
    pub owner: String,
    pub run: Option<String>,
    pub pending: Arc<InteractionHub>,
    pub cancel: Arc<AtomicBool>,
    pub timeout: Duration,
    pub peer: Option<(String, String)>,
    pub handoff: Option<nola_modules::handoff::ToolClaim>,
    pub send: Box<dyn Fn(Value) -> bool + Send + Sync>,
}

/// The schema of a tool that an app offers, with or without the `function` around it.
fn tool_schema(raw: &Value) -> Option<ToolSchema> {
    let function = raw.get("function").filter(|function| function.is_object()).unwrap_or(raw);
    Some(ToolSchema {
        name: function.str_non_empty(&["name"])?.to_owned(),
        description: function.str_or(&["description"], "").to_owned(),
        parameters: function.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    })
}

pub(crate) struct Declaration {
    spec: ToolSpec,
    capability: String,
    source: Option<Offer>,
}

impl Declaration {
    pub(crate) fn local(store: &Store, raw: &Value) -> Option<Self> {
        let schema = tool_schema(raw)?;
        if let Some(tool) = DeviceRead::named(&schema.name) {
            return Self::source(store, tool, raw, false);
        }
        let read_only = raw["read_only"] == true;
        let tier = match raw["tier"].as_str() {
            Some("deferred") => ToolTier::Deferred,
            Some("interactive_only") => ToolTier::InteractiveOnly,
            _ => ToolTier::Core,
        };
        let domain = match raw["domain"].as_str() {
            Some("files_read") => CapabilityDomain::FilesRead,
            Some("files_write") => CapabilityDomain::FilesWrite,
            Some("network") => CapabilityDomain::Network,
            Some("memory") => CapabilityDomain::Memory,
            Some("interactive_ui") => CapabilityDomain::InteractiveUi,
            _ if read_only => CapabilityDomain::System,
            _ => CapabilityDomain::Process,
        };
        Some(Self { capability: format!("{domain:?}").to_ascii_lowercase(),
            spec: ToolSpec { schema, tier, domain, read_only }, source: None })
    }

    /// Which permission of the phone a tool needs, by the name of the tool.
    pub(crate) fn needs(tools: &[Self]) -> BTreeMap<String, String> {
        tools.iter().map(|tool| (tool.spec.schema.name.clone(), tool.capability.clone())).collect()
    }

    /// What a phone can do for a chat. The phone says which of these it offers now; what they are
    /// called, what they take and that the person is asked first is decided here. A chat on a computer
    /// can also ask for a file, which the person then picks. On the phone they attach it.
    pub(crate) fn actions(offered: &BTreeSet<String>, paired: bool) -> Vec<Self> {
        let text = |about: &str| json!({"type": "string", "description": about});
        let mut actions = vec![
            ("clipboard", "device_clipboard_read", "Read the text in this device's clipboard.", json!({}), &[][..]),
            ("clipboard", "device_clipboard_write", "Put text on this device's clipboard, replacing what is there.",
                json!({"content": text("Text to put there")}), &["content"]),
            ("location", "device_get_location", "Get the current approximate location of this device.", json!({}), &[]),
            ("calendar", "device_create_calendar_event", "Add an event to the calendar on this device.",
                json!({"title": text("Title"), "start_iso": text("Start as ISO 8601 with time zone"),
                    "end_iso": text("End as ISO 8601 with time zone, at most 31 days after the start"), "notes": text("Notes, if any")}),
                &["title", "start_iso", "end_iso"]),
        ];
        if paired {
            let path = || text("Name of the file, so that the person knows which one to pick");
            actions.push(("files_read", "device_read_file", "Read a text file that the person picks on this device.",
                json!({"path": path()}), &["path"]));
            actions.push(("files_write", "device_write_file", "Write text to a file that the person picks on this device, replacing what is in it.",
                json!({"path": path(), "content": text("The whole new text of the file")}), &["path", "content"]));
            // Reading the calendar belongs to the data sources. Without them it is part of the calendar, as in earlier versions.
            if !offered.contains(CAPABILITY) {
                actions.push(("calendar", DeviceRead::Calendar.name(), "Find events in the calendar on this device, by default those of the next 24 hours.",
                    json!({"start_iso": text("Start as ISO 8601 with time zone"), "end_iso": text("End as ISO 8601 with time zone, at most 31 days after the start")}), &[]));
            }
        }
        actions.into_iter().filter(|(capability, ..)| offered.contains(*capability)).map(|(capability, name, description, fields, required)| Self {
            capability: capability.into(), source: None,
            spec: ToolSpec {
                schema: ToolSchema { name: name.into(), description: description.into(),
                    parameters: json!({"type": "object", "properties": fields, "required": required, "additionalProperties": false}) },
                // Reading is not free of charge here either: what somebody copied or where they are is theirs to share.
                tier: ToolTier::Core, domain: CapabilityDomain::System, read_only: false,
            },
        }).collect()
    }

    /// How a phone describes one of its actions to the computer that runs the chat.
    pub(crate) fn offer(&self) -> Value {
        let schema = &self.spec.schema;
        json!({"name": schema.name, "description": schema.description, "parameters": schema.parameters,
            "read_only": self.spec.read_only, "domain": "system", "tier": "core", "capability": self.capability})
    }

    fn source(store: &Store, tool: DeviceRead, raw: &Value, paired: bool) -> Option<Self> {
        let source = Offer::read(store, tool, raw, paired)?;
        Some(Self { spec: source.spec(), source: Some(source), capability: CAPABILITY.into() })
    }

    pub(crate) fn paired(store: &Store, body: &Value, host: &str, client: &str, owner: &str) -> Vec<Self> {
        let bridge = &body["device_bridge"];
        let bound = bridge["protocol_version"] == 1 && bridge["allow_result_egress"] == true
            && bridge["host_id"] == host && !client.is_empty() && bridge["client_id"] == client
            && bridge["session_id"].as_str().is_some_and(|id| nola_types::same_session_id(id, owner));
        let mut out = Vec::new();
        let entries = [
            (bridge["tools"].as_array(), bound), (body.pointer("/deviceBridge/tools").and_then(Value::as_array), false),
            (body["deviceTools"].as_array(), false), (body["device_tools"].as_array(), false),
        ];
        for (raw, trusted_source) in entries.into_iter().flat_map(|(tools, bound)| tools.into_iter().flatten().map(move |raw| (raw, bound))) {
            let Some(mut schema) = tool_schema(raw.get("schema").unwrap_or(raw))
                .or_else(|| tool_schema(&json!({"name":raw["tool_id"],
                    "parameters":raw["parameters"],"description":raw["description"]}))) else { continue };
            let capability = raw.str_non_empty(&["capability"]).unwrap_or("none");
            if let Some(tool) = DeviceRead::named(&schema.name) {
                if trusted_source && capability == CAPABILITY {
                    if let Some(decl) = Self::source(store, tool, raw, true) { out.push(decl); }
                    continue;
                }
                // Earlier v2 clients expose a separately approved calendar action.
                if tool != DeviceRead::Calendar || capability != "calendar" || raw["allow_result_egress"] != true { continue; }
            } else if capability == CAPABILITY { continue; }
            if schema.description.is_empty() { schema.description = "Client-executed hybrid device tool".into(); }
            if !schema.parameters.is_object() { schema.parameters = json!({"type":"object","properties":{}}); }
            out.push(Self { spec: ToolSpec { schema, tier: ToolTier::Core, domain: CapabilityDomain::InteractiveUi,
                read_only: raw["read_only"] == true }, capability: capability.into(), source: None });
        }
        out
    }
}

impl Channel {
    pub(crate) fn register(self: &Arc<Self>, store: &Store, registry: &mut ToolRegistry,
        mut tools: Vec<Declaration>, sources_only: bool) {
        let mut seen = BTreeSet::new();
        tools.sort_by_key(|d| d.source.is_none());
        for declaration in tools {
            let name = &declaration.spec.schema.name;
            if sources_only && declaration.source.is_none() || !seen.insert(name.clone())
                || matches!(name.as_str(), "document_search" | "data_source_manage" | "spawn_agent" | "delegate_expert" | "task_control")
                || self.peer.is_some() && registry.get(name).is_some() { continue; }
            if self.peer.is_none() && declaration.source.is_some() {
                // Prefer the application-authorized adapter over a second
                // headless EventKit entry point for the same OS resource.
                for alias in ["search_calendar_events", "search_reminders"] {
                    if DeviceRead::eventkit_reader(alias).is_some_and(|read| read.name() == name) {
                        registry.unregister(alias);
                    }
                }
            }
            registry.register(Arc::new(Proxy { store: store.clone(), channel: Arc::downgrade(self), declaration }));
        }
    }

    fn request(&self, store: &Store, ctx: &ToolContext, tool: &Declaration, args: &Value) -> Result<Value, &'static str> {
        let cancelled = || self.cancel.load(Ordering::Acquire)
            || ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire));
        if cancelled() { return Err("cancelled"); }
        let id = new_id();
        let name = &tool.spec.schema.name;
        let expires = now_ms().saturating_add(self.timeout.as_millis().min(i64::MAX as u128) as i64);
        let mut frame = json!({
            "type":"device_tool_request","kind":"device_tool_request","request_id":id,
            "conversation_id":self.owner,"session_id":self.owner,"run_id":self.run,
            "tool_name":name,"arguments":args,"capability":tool.capability,
            "read_only":tool.spec.read_only,"expires_at_ms":expires,
        });
        // The phone shows this when it asks its person.
        if let Some(asked) = nola_engine::spoken_arguments(name, args) { frame["target_preview"] = json!(asked); }
        if let Some((host, client)) = &self.peer {
            let paired = json!({
                "id":id,"call_id":id,"host_id":host,"client_id":client,
                "tool":name,"args":args,"nonce":crate::web_server::auth::generate_hex_token_32(),
                "expires_at":expires,"expires_at_iso":crate::web_api::ms_to_rfc3339(expires),"protocol_version":1,
                "trace":{"type":"device_tool_request","id":id,"request_id":id,"tool_name":name,"session_id":self.owner}
            });
            frame.as_object_mut().unwrap().extend(paired.as_object().unwrap().clone());
        }
        let challenge = (self.peer.is_some() && tool.source.is_some()).then(|| Box::new(frame.clone()));
        let lease = self.handoff.as_ref().filter(|_| DeviceRead::named(name).is_some());
        let current = || lease.is_none_or(|claim| claim.is_current(store));
        let rx = self.pending.register_device_request_in_lease(id.clone(), self.owner.clone(), self.run.clone(),
            name.clone(), tool.capability.clone(), args.clone(), self.peer.as_ref().map(|(_, c)| c.clone()),
            Some(expires), challenge, lease.map(|c| c.generation().to_owned()));
        // Check after registration as the device could have handed back
        // the chat while the model was deciding which tool to call.
        let result = if !current() { Err("source_revoked") }
        else if !(self.send)(frame) { Err("device_tool_disconnected") } else {
            let deadline = Instant::now() + self.timeout;
            let mut checked = Instant::now();
            loop {
                if cancelled() { break Err("cancelled"); }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() { break Err("device_tool_timeout"); }
                // A lease can also expire or be released by another process.
                if lease.is_some() && checked.elapsed() >= Duration::from_secs(1) {
                    if !current() { break Err("source_revoked"); }
                    checked = Instant::now();
                }
                match rx.recv_timeout(left.min(Duration::from_millis(50))) {
                    Ok(reply) => break Ok(reply),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break Err("device_tool_disconnected"),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        };
        self.pending.remove_interaction(&self.owner, &id);
        if cancelled() { return Err("cancelled"); }
        if !current() { return Err("source_revoked"); }
        result
    }
}

struct Proxy {
    store: Store,
    channel: Weak<Channel>,
    declaration: Declaration,
}

impl SourceReader for Proxy {
    fn permits(&self, session: &str, cloud: bool, result: Option<(&Value, &Value)>) -> bool {
        let Some(ch) = self.channel.upgrade() else { return false };
        if ch.cancel.load(Ordering::Acquire) || ch.handoff.as_ref().is_some_and(|lease| !lease.is_current(&self.store)) {
            return false;
        }
        if let Some(s) = &self.declaration.source {
            return s.permits(&self.store, session, cloud, result);
        }
        // An older v2 calendar action belongs only to its requesting turn.
        ch.peer.is_some() && session == ch.owner && self.declaration.capability == "calendar"
            && nola_store::conversation_access::scope(&self.store, session).is_ok_and(|scope|
                scope.bot.data_sources.is_none() && !scope.groups.contains("calendar"))
    }

    fn delegable(&self) -> bool {
        self.declaration.source.is_some()
    }
}

impl ToolHandler for Proxy {
    fn spec(&self) -> ToolSpec { self.declaration.spec.clone() }
    fn source_reader(&self) -> Option<&dyn SourceReader> {
        DeviceRead::named(&self.declaration.spec.schema.name).map(|_| self as &dyn SourceReader)
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let failed = |code: &str| ToolExecutionResult::err_structured(code, code, None);
        let Some(ch) = self.channel.upgrade() else { return failed("device_tool_disconnected") };
        let tool = &self.declaration;
        let dispatch_args = if let Some(source) = &tool.source {
            if let Some(error) = source.argument_error(&args) { return error; }
            let Some(scoped) = source.dispatch_args(&self.store, &ctx.session_id, ctx.model_discloses_externally(), &args)
                else { return failed("source_unavailable"); };
            scoped
        } else {
            if self.source_reader().is_some() && !self.permits(&ctx.session_id, true, None) {
                return failed("source_unavailable");
            }
            std::borrow::Cow::Borrowed(&args)
        };
        let reply = match ch.request(&self.store, ctx, tool, &dispatch_args) {
            Ok(value) => value,
            Err(code) => return failed(code),
        };
        if reply["is_error"] == true || reply["ok"] == false || reply["error"] == true
            || reply.str_non_empty(&["error"]).is_some() {
            let code = reply.str_non_empty(&["error_code"]).unwrap_or("device_tool_failed");
            // A native provider may include a file path or private sample in its
            // error detail. Return only a bounded diagnostic code to the model.
            if tool.source.is_some() {
                return failed(if code.len() <= 64 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    code
                } else { "device_tool_failed" });
            }
            let msg = reply.str_non_empty(&["error", "output"]).or_else(|| reply["output"].str_non_empty(&["error"])).unwrap_or(code);
            return ToolExecutionResult::err_structured(code, msg, None);
        }
        let output = reply.val_any(&["result","output","payload"]).unwrap_or(&reply);
        if let Some(source) = &tool.source {
            let cloud = ctx.model_discloses_externally();
            if !output.is_object() || !source.permits(&self.store, &ctx.session_id, cloud, Some((&args, output))) {
                return failed("source_revoked");
            }
            if output.to_string().len() > nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES {
                return ToolExecutionResult::err_structured("source_result_too_large",
                    "Use fewer records, metrics or days per call, then continue with the remaining range.", None);
            }
            if source.record_use(&self.store, &ch.owner, cloud, &args).is_err() {
                return failed("storage_error");
            }
            return ToolExecutionResult::ok_structured(output.clone(),
                reply.str_non_empty(&["summary"]).unwrap_or(&tool.spec.schema.name));
        }
        let media = crate::turn_attachments::parse_media_array(reply.get("media"));
        if ch.peer.is_none() {
            if let Some(text) = output.as_str() { return ToolExecutionResult::ok_text(text).with_media(media); }
            if reply.get("output").is_none_or(Value::is_null) {
                return ToolExecutionResult::ok_text("ok").with_media(media);
            }
        }
        let summary = reply.str_any(&["summary"]).map(str::to_owned)
            .or_else(|| output.as_str().map(|text| text.chars().take(240).collect()))
            .unwrap_or_else(|| format!("Device tool '{}' completed", tool.spec.schema.name));
        ToolExecutionResult::ok_structured(output.clone(), summary).with_media(media)
    }
}
