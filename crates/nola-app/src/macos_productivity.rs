// SPDX-License-Identifier: AGPL-3.0-only
//! Native macOS productivity tools (Calendar, Reminders via headless EventKit JXA,
//! and Apple Notes via JXA) exposed consistently to `nola mcp-serve`, `nola web`,
//! CLI/scheduler runs, and FFI turns when host `device_tools` are not supplied.
//!
//! Security: All user arguments are passed strictly through the `NOLA_OSA_ARGS`
//! environment variable as JSON — never interpolated into JavaScript source.

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use nola_tools::process_util::{configure_process_group, kill_process_group};
    use nola_store::Store;
    use nola_tools::{SourceReader, ToolContext, ToolHandler, ToolRegistry};
    use nola_types::conversation_access::DeviceRead;
    use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
    use serde_json::{json, Value};

    const OSA_TIMEOUT: Duration = Duration::from_secs(15);

    fn osascript_bin() -> PathBuf {
        std::env::var_os("NOLA_OSASCRIPT_BIN")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/bin/osascript"))
    }

    fn run_jxa(op: &str, args: &Value, script: &str) -> ToolExecutionResult {
        let payload = json!({ "op": op, "args": args });
        let Ok(payload_str) = serde_json::to_string(&payload) else {
            return ToolExecutionResult::err_structured(
                "serialization_error",
                "failed to serialize tool arguments",
                None,
            );
        };
        let mut cmd = Command::new(osascript_bin());
        cmd.args(["-l", "JavaScript", "-e", script])
            .env("NOLA_OSA_ARGS", &payload_str)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_process_group(&mut cmd);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "osascript_spawn_failed",
                    format!("failed to start osascript: {e}"),
                    None,
                );
            }
        };
        let stdout_handle = child.stdout.take().map(|mut out| {
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = std::io::Read::read_to_string(&mut out, &mut s);
                s
            })
        });
        let stderr_handle = child.stderr.take().map(|mut err| {
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = std::io::Read::read_to_string(&mut err, &mut s);
                s
            })
        });

        let deadline = Instant::now() + OSA_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        kill_process_group(&mut child, Duration::from_millis(200));
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break None,
            }
        };
        let stdout = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        let Some(status) = status else {
            return ToolExecutionResult::err_structured(
                "osascript_timeout",
                format!("macOS productivity tool '{op}' timed out after 15s"),
                None,
            );
        };
        let trimmed = stdout.trim();
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if val.get("ok").and_then(Value::as_bool) == Some(false) {
                let err_msg = val
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("macOS productivity action failed")
                    .to_string();
                return ToolExecutionResult::err_structured("macos_productivity_error", err_msg, Some(val));
            }
            let display = val
                .get("display")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Completed {op}"));
            let output = val.get("output").cloned().unwrap_or(val);
            return ToolExecutionResult::ok_structured(output, display);
        }
        if !status.success() {
            let detail = stderr.trim();
            return ToolExecutionResult::err_structured(
                "macos_productivity_error",
                if detail.is_empty() {
                    format!("osascript exited with status {status}")
                } else {
                    detail.chars().take(400).collect()
                },
                None,
            );
        }
        ToolExecutionResult::ok_structured(json!({ "output": trimmed }), format!("Completed {op}"))
    }

    const EVENTKIT_JXA: &str = r#"
ObjC.import("Foundation");
ObjC.import("EventKit");

function run() {
    var raw = $.NSProcessInfo.processInfo.environment.objectForKey("NOLA_OSA_ARGS");
    if (!raw || raw.isNil()) return JSON.stringify({ ok: false, error: "missing NOLA_OSA_ARGS" });
    var req = JSON.parse(ObjC.unwrap(raw));
    var op = req.op || "";
    var a = req.args || {};

    var store = $.EKEventStore.alloc.init;
    function ensureAccess(entityType) {
        var st = Number($.EKEventStore.authorizationStatusForEntityType(entityType));
        if (st === 3 || st === 4) return true; // Authorized / FullAccess
        if (st === 1 || st === 2) return false; // Restricted / Denied
        var done = false, granted = false;
        if (entityType === 0 && store.respondsToSelector("requestFullAccessToEventsWithCompletion:")) {
            store.requestFullAccessToEventsWithCompletion(function(ok, _err) { granted = !!ok; done = true; });
        } else if (entityType === 1 && store.respondsToSelector("requestFullAccessToRemindersWithCompletion:")) {
            store.requestFullAccessToRemindersWithCompletion(function(ok, _err) { granted = !!ok; done = true; });
        } else {
            store.requestAccessToEntityTypeCompletion(entityType, function(ok, _err) { granted = !!ok; done = true; });
        }
        var until = Date.now() + 10000;
        while (!done && Date.now() < until) {
            $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));
        }
        return granted;
    }

    var iso = $.NSISO8601DateFormatter.alloc.init;
    function parseDate(s) {
        if (!s || typeof s !== "string") return null;
        var t = s.trim();
        if (!t) return null;
        var d = iso.dateFromString(t);
        if (d && !d.isNil()) return { date: d, dateOnly: false };
        var jsDate = new Date(t);
        if (!isNaN(jsDate.getTime())) {
            return {
                date: $.NSDate.dateWithTimeIntervalSince1970(jsDate.getTime() / 1000.0),
                dateOnly: /^\d{4}-\d{2}-\d{2}$/.test(t)
            };
        }
        return null;
    }
    function fmtDate(nsDate) {
        if (!nsDate || nsDate.isNil()) return "";
        return ObjC.unwrap(iso.stringFromDate(nsDate)) || "";
    }
    function strVal(v) { return (v && !v.isNil()) ? (ObjC.unwrap(v) || "") : ""; }
    function clip(s, n) { return s.length > n ? s.slice(0, n) + "…" : s; }
    function findCalendar(name, entityType) {
        if (name && typeof name === "string" && name.trim()) {
            var target = name.trim().toLowerCase();
            var cals = store.calendarsForEntityType(entityType);
            var cnt = cals ? Number(cals.count) : 0;
            for (var i = 0; i < cnt; i++) {
                var c = cals.objectAtIndex(i);
                if (strVal(c.title).toLowerCase() === target) return c;
            }
        }
        return entityType === 0 ? store.defaultCalendarForNewEvents : store.defaultCalendarForNewReminders;
    }

    if (op === "search_calendar_events") {
        if (!ensureAccess(0)) return JSON.stringify({ ok: false, error: "Calendar access is not authorized for Nola." });
        var startP = parseDate(a.start_date);
        var start = startP ? startP.date : $.NSDate.date;
        var endP = parseDate(a.end_date);
        var end = endP ? endP.date : start.dateByAddingTimeInterval(30 * 86400);
        if (end.timeIntervalSinceDate(start) <= 0) return JSON.stringify({ ok: false, error: "end_date must be after start_date" });
        var limit = Math.max(1, Math.min(50, Number(a.limit) || 20));
        var q = (typeof a.query === "string" ? a.query.trim().toLowerCase() : "");
        var pred = store.predicateForEventsWithStartDateEndDateCalendars(start, end, $());
        var evs = store.eventsMatchingPredicate(pred);
        var out = [];
        var n = evs ? Number(evs.count) : 0;
        for (var i = 0; i < n && out.length < limit; i++) {
            var ev = evs.objectAtIndex(i);
            var title = strVal(ev.title), loc = strVal(ev.location), notes = strVal(ev.notes);
            if (q && (title + " " + loc + " " + notes).toLowerCase().indexOf(q) === -1) continue;
            out.push({
                identifier: strVal(ev.eventIdentifier),
                title: title,
                start_date: fmtDate(ev.startDate),
                end_date: fmtDate(ev.endDate),
                all_day: !!ev.allDay,
                location: loc,
                notes: clip(notes, 400),
                calendar: strVal(ev.calendar ? ev.calendar.title : null)
            });
        }
        return JSON.stringify({ ok: true, output: { events: out, count: out.length }, display: "Found " + out.length + " calendar events" });
    }

    if (op === "create_calendar_event") {
        if (!ensureAccess(0)) return JSON.stringify({ ok: false, error: "Calendar access is not authorized for Nola." });
        var title = (typeof a.title === "string" ? a.title.trim() : "");
        if (!title) return JSON.stringify({ ok: false, error: "title is required" });
        var startP = parseDate(a.start_date);
        if (!startP) return JSON.stringify({ ok: false, error: "start_date must be a valid ISO-8601 date" });
        var durMin = Math.max(1, Math.min(10080, Number(a.duration_minutes) || 60));
        var endP = parseDate(a.end_date);
        var endDate = endP ? endP.date : startP.date.dateByAddingTimeInterval(durMin * 60);
        if (endDate.timeIntervalSinceDate(startP.date) <= 0) return JSON.stringify({ ok: false, error: "end_date must be after start_date" });
        var cal = findCalendar(a.calendar, 0);
        if (!cal || cal.isNil()) return JSON.stringify({ ok: false, error: "No writable Calendar is available" });
        var ev = $.EKEvent.eventWithEventStore(store);
        ev.title = title;
        ev.startDate = startP.date;
        ev.endDate = endDate;
        ev.allDay = !!a.all_day;
        if (typeof a.location === "string" && a.location.trim()) ev.location = a.location.trim();
        if (typeof a.notes === "string" && a.notes.trim()) ev.notes = a.notes.trim();
        ev.calendar = cal;
        var err = Ref();
        var saved = store.saveEventSpanCommitError(ev, 0, true, err);
        if (!saved) return JSON.stringify({ ok: false, error: "Failed to save calendar event" });
        return JSON.stringify({
            ok: true,
            output: {
                identifier: strVal(ev.eventIdentifier),
                title: title,
                start_date: fmtDate(ev.startDate),
                end_date: fmtDate(ev.endDate),
                calendar: strVal(cal.title)
            },
            display: "Created calendar event " + title
        });
    }

    function reminderObj(r) {
        var o = {
            identifier: strVal(r.calendarItemIdentifier),
            title: strVal(r.title),
            notes: clip(strVal(r.notes), 400),
            completed: !!r.completed,
            priority: Number(r.priority) || 0,
            list: strVal(r.calendar ? r.calendar.title : null)
        };
        var comps = r.dueDateComponents;
        if (comps && !comps.isNil()) {
            var d = $.NSCalendar.currentCalendar.dateFromComponents(comps);
            if (d && !d.isNil()) o.due_date = fmtDate(d);
        }
        return o;
    }

    if (op === "search_reminders") {
        if (!ensureAccess(1)) return JSON.stringify({ ok: false, error: "Reminders access is not authorized for Nola." });
        var includeCompleted = !!a.include_completed;
        var limit = Math.max(1, Math.min(50, Number(a.limit) || 20));
        var q = (typeof a.query === "string" ? a.query.trim().toLowerCase() : "");
        var pred = includeCompleted
            ? store.predicateForRemindersInCalendars($())
            : store.predicateForIncompleteRemindersWithDueDateStartingEndingCalendars($(), $(), $());
        var fetched = null, done = false;
        store.fetchRemindersMatchingPredicateCompletion(pred, function(items) { fetched = items; done = true; });
        var until = Date.now() + 10000;
        while (!done && Date.now() < until) {
            $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));
        }
        var out = [];
        var n = fetched && !fetched.isNil() ? Number(fetched.count) : 0;
        for (var i = 0; i < n && out.length < limit; i++) {
            var r = fetched.objectAtIndex(i);
            var t = strVal(r.title), no = strVal(r.notes);
            if (q && (t + " " + no).toLowerCase().indexOf(q) === -1) continue;
            out.push(reminderObj(r));
        }
        return JSON.stringify({ ok: true, output: { reminders: out, count: out.length }, display: "Found " + out.length + " reminders" });
    }

    if (op === "create_reminder") {
        if (!ensureAccess(1)) return JSON.stringify({ ok: false, error: "Reminders access is not authorized for Nola." });
        var title = (typeof a.title === "string" ? a.title.trim() : "");
        if (!title) return JSON.stringify({ ok: false, error: "title is required" });
        var cal = findCalendar(a.list, 1);
        if (!cal || cal.isNil()) return JSON.stringify({ ok: false, error: "No writable Reminders list is available" });
        var r = $.EKReminder.reminderWithEventStore(store);
        r.title = title;
        if (typeof a.notes === "string" && a.notes.trim()) r.notes = a.notes.trim();
        r.priority = Math.max(0, Math.min(9, Number(a.priority) || 0));
        r.calendar = cal;
        if (typeof a.due_date === "string" && a.due_date.trim()) {
            var dueP = parseDate(a.due_date);
            if (!dueP) return JSON.stringify({ ok: false, error: "due_date must be a valid ISO-8601 date" });
            var flags = dueP.dateOnly ? (4 | 8 | 16) : (4 | 8 | 16 | 32 | 64 | 128);
            r.dueDateComponents = $.NSCalendar.currentCalendar.componentsFromDate(flags, dueP.date);
            if (!dueP.dateOnly) r.addAlarm($.EKAlarm.alarmWithAbsoluteDate(dueP.date));
        }
        var err = Ref();
        if (!store.saveReminderCommitError(r, true, err)) return JSON.stringify({ ok: false, error: "Failed to save reminder" });
        return JSON.stringify({ ok: true, output: reminderObj(r), display: "Created reminder " + title });
    }

    if (op === "update_reminder") {
        if (!ensureAccess(1)) return JSON.stringify({ ok: false, error: "Reminders access is not authorized for Nola." });
        var ident = (typeof a.identifier === "string" ? a.identifier.trim() : "");
        if (!ident) return JSON.stringify({ ok: false, error: "identifier is required" });
        var r = store.calendarItemWithIdentifier(ident);
        if (!r || r.isNil()) return JSON.stringify({ ok: false, error: "No reminder exists for identifier " + ident });
        if (typeof a.title === "string" && a.title.trim()) r.title = a.title.trim();
        if (typeof a.notes === "string") r.notes = a.notes;
        if (typeof a.completed === "boolean") r.completed = a.completed;
        if (a.priority !== undefined) r.priority = Math.max(0, Math.min(9, Number(a.priority) || 0));
        if (a.due_date !== undefined) {
            if (!a.due_date || !String(a.due_date).trim()) {
                r.dueDateComponents = $();
            } else {
                var dueP = parseDate(String(a.due_date));
                if (!dueP) return JSON.stringify({ ok: false, error: "due_date must be a valid ISO-8601 date" });
                var flags = dueP.dateOnly ? (4 | 8 | 16) : (4 | 8 | 16 | 32 | 64 | 128);
                r.dueDateComponents = $.NSCalendar.currentCalendar.componentsFromDate(flags, dueP.date);
                if (!dueP.dateOnly) r.addAlarm($.EKAlarm.alarmWithAbsoluteDate(dueP.date));
            }
        }
        var err = Ref();
        if (!store.saveReminderCommitError(r, true, err)) return JSON.stringify({ ok: false, error: "Failed to update reminder" });
        return JSON.stringify({ ok: true, output: reminderObj(r), display: "Updated reminder " + strVal(r.title) });
    }

    return JSON.stringify({ ok: false, error: "Unknown EventKit operation: " + op });
}
"#;

    const NOTES_JXA: &str = r#"
ObjC.import("Foundation");

function escapeHtml(s) {
    return String(s || "")
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;")
        .replace(/"/g, "&quot;")
        .replace(/\r?\n/g, "<br>");
}

function run() {
    var raw = $.NSProcessInfo.processInfo.environment.objectForKey("NOLA_OSA_ARGS");
    if (!raw || raw.isNil()) return JSON.stringify({ ok: false, error: "missing NOLA_OSA_ARGS" });
    var req = JSON.parse(ObjC.unwrap(raw));
    var op = req.op || "";
    var a = req.args || {};
    var Notes = Application("Notes");

    function findFolder(name) {
        if (!name || typeof name !== "string" || !name.trim()) return null;
        var target = name.trim().toLowerCase();
        var folders = Notes.folders();
        for (var i = 0; i < folders.length; i++) {
            if (String(folders[i].name()).toLowerCase() === target) return folders[i];
        }
        return null;
    }

    if (op === "search_notes") {
        var q = (typeof a.query === "string" ? a.query.trim().toLowerCase() : "");
        var limit = Math.max(1, Math.min(30, Number(a.limit) || 15));
        var folder = findFolder(a.folder);
        var list = folder ? folder.notes() : Notes.notes();
        var out = [];
        for (var i = 0; i < list.length && out.length < limit; i++) {
            var n = list[i];
            var title = String(n.name() || "");
            var plain = "";
            try { plain = String(n.plaintext() || ""); } catch (_e) {}
            if (q && (title + "\n" + plain).toLowerCase().indexOf(q) === -1) continue;
            var mod = "";
            try { mod = n.modificationDate().toISOString(); } catch (_e) {}
            var folderName = "";
            try { folderName = String(n.container().name() || ""); } catch (_e) {}
            out.push({
                id: String(n.id() || ""),
                title: title,
                folder: folderName,
                modification_date: mod,
                preview: plain.length > 400 ? plain.slice(0, 400) + "…" : plain
            });
        }
        return JSON.stringify({ ok: true, output: { notes: out, count: out.length }, display: "Found " + out.length + " notes" });
    }

    if (op === "create_note") {
        var title = (typeof a.title === "string" ? a.title.trim() : "");
        var body = (typeof a.body === "string" ? a.body : "");
        if (!title && !body.trim()) return JSON.stringify({ ok: false, error: "title or body is required" });
        var html = (title ? "<h1>" + escapeHtml(title) + "</h1>" : "") + "<div>" + escapeHtml(body) + "</div>";
        var targetFolder = findFolder(a.folder) || Notes.defaultAccount().defaultFolder();
        var created = Notes.Note({ body: html });
        targetFolder.notes.push(created);
        return JSON.stringify({
            ok: true,
            output: {
                id: String(created.id() || ""),
                title: String(created.name() || title),
                folder: String(targetFolder.name() || "")
            },
            display: "Created note " + (title || "Untitled")
        });
    }

    if (op === "append_note") {
        var id = (typeof a.id === "string" ? a.id.trim() : "");
        var title = (typeof a.title === "string" ? a.title.trim() : "");
        var text = (typeof a.text === "string" ? a.text : "");
        if (!text.trim()) return JSON.stringify({ ok: false, error: "text is required" });
        if (!id && !title) return JSON.stringify({ ok: false, error: "id or title is required" });
        var folder = findFolder(a.folder);
        var list = folder ? folder.notes() : Notes.notes();
        var target = null;
        for (var i = 0; i < list.length; i++) {
            var n = list[i];
            if (id && String(n.id() || "") === id) { target = n; break; }
            if (!id && title && String(n.name() || "").toLowerCase() === title.toLowerCase()) { target = n; break; }
        }
        if (!target) return JSON.stringify({ ok: false, error: "Matching note not found" });
        var prev = String(target.body() || "");
        target.body = prev + "<div><br></div><div>" + escapeHtml(text) + "</div>";
        return JSON.stringify({
            ok: true,
            output: {
                id: String(target.id() || ""),
                title: String(target.name() || title)
            },
            display: "Appended to note " + String(target.name() || title)
        });
    }

    return JSON.stringify({ ok: false, error: "Unknown Notes operation: " + op });
}
"#;

    struct Operation {
        op: &'static str,
        description: &'static str,
        parameters: Value,
        read_only: bool,
        use_notes: bool,
    }

    struct MacOsProductivityTool {
        operation: Operation,
        source: Option<(&'static str, Store)>,
    }

    impl SourceReader for MacOsProductivityTool {
        fn permits(&self, session: &str, cloud: bool, _result: Option<(&Value, &Value)>) -> bool {
            self.source.as_ref().is_some_and(|(id, store)| {
                nola_modules::source_access::conversation_source_allowed(store, session, id, cloud)
                    .unwrap_or(false)
            })
        }
    }

    impl ToolHandler for MacOsProductivityTool {
        fn source_reader(&self) -> Option<&dyn SourceReader> {
            self.source.as_ref().map(|_| self as &dyn SourceReader)
        }

        fn spec(&self) -> ToolSpec {
            ToolSpec {
                schema: ToolSchema {
                    name: self.operation.op.to_string(),
                    description: self.operation.description.to_string(),
                    parameters: self.operation.parameters.clone(),
                },
                tier: ToolTier::Deferred,
                domain: CapabilityDomain::System,
                read_only: self.operation.read_only,
            }
        }

        fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
            let script = if self.operation.use_notes { NOTES_JXA } else { EVENTKIT_JXA };
            let run = || run_jxa(self.operation.op, &args, script);
            let Some((id, store)) = &self.source else { return run() };
            let cloud = ctx.model_discloses_externally();
            let allowed = || self.permits(&ctx.session_id, cloud, None);
            let denied = || ToolExecutionResult::err_structured("source_unavailable", "source_unavailable", None);
            if !allowed() { return denied(); }
            let result = run();
            if !allowed() { return denied(); }
            if !result.is_error && nola_modules::data_sources::record_data_source_usage(
                store, id, None, Some(&ctx.session_id), cloud,
            ).is_err() {
                return ToolExecutionResult::err_structured("storage_error", "storage_error", None);
            }
            result
        }
    }

    pub fn register_macos_productivity_tools(registry: &mut ToolRegistry, store: &Store, readers_only: bool) {
        let defs = [
            Operation {
                op: "search_calendar_events",
                description: "Search macOS Calendar events within a date range (ISO-8601 start_date/end_date) and optional text query.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "start_date": { "type": "string", "description": "Optional ISO-8601 start timestamp (default now)." },
                        "end_date": { "type": "string", "description": "Optional ISO-8601 end timestamp (default +30 days)." },
                        "query": { "type": "string", "description": "Optional case-insensitive substring filter." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                    }
                }),
                read_only: true,
                use_notes: false,
            },
            Operation {
                op: "create_calendar_event",
                description: "Create a macOS Calendar event with title, ISO-8601 start_date, optional end_date or duration_minutes, location, notes, and calendar name.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "start_date": { "type": "string", "description": "ISO-8601 start date/time." },
                        "end_date": { "type": "string", "description": "Optional ISO-8601 end date/time." },
                        "duration_minutes": { "type": "integer", "minimum": 1, "maximum": 10080 },
                        "all_day": { "type": "boolean" },
                        "location": { "type": "string" },
                        "notes": { "type": "string" },
                        "calendar": { "type": "string" }
                    },
                    "required": ["title", "start_date"]
                }),
                read_only: false,
                use_notes: false,
            },
            Operation {
                op: "search_reminders",
                description: "Search macOS Reminders items (incomplete by default, or include_completed=true) with optional query.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "include_completed": { "type": "boolean" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                    }
                }),
                read_only: true,
                use_notes: false,
            },
            Operation {
                op: "create_reminder",
                description: "Create a macOS Reminders item with title, optional due_date (ISO-8601), notes, priority (0-9), and list name.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "due_date": { "type": "string", "description": "Optional ISO-8601 due date/time." },
                        "notes": { "type": "string" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 9 },
                        "list": { "type": "string" }
                    },
                    "required": ["title"]
                }),
                read_only: false,
                use_notes: false,
            },
            Operation {
                op: "update_reminder",
                description: "Update an existing macOS Reminders item by identifier (title, notes, due_date, completed, priority).",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "identifier": { "type": "string" },
                        "title": { "type": "string" },
                        "notes": { "type": "string" },
                        "due_date": { "type": "string" },
                        "completed": { "type": "boolean" },
                        "priority": { "type": "integer", "minimum": 0, "maximum": 9 }
                    },
                    "required": ["identifier"]
                }),
                read_only: false,
                use_notes: false,
            },
            Operation {
                op: "search_notes",
                description: "Search macOS Apple Notes by optional query and folder name, returning note IDs, titles, folders, and bounded previews.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "folder": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 30 }
                    }
                }),
                read_only: true,
                use_notes: true,
            },
            Operation {
                op: "create_note",
                description: "Create a new macOS Apple Note (e.g., diary entry or summary) with title, body text, and optional folder name.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "body": { "type": "string" },
                        "folder": { "type": "string" }
                    },
                    "required": ["title", "body"]
                }),
                read_only: false,
                use_notes: true,
            },
            Operation {
                op: "append_note",
                description: "Append text to an existing macOS Apple Note matched by id or title (and optional folder).",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "text": { "type": "string" },
                        "folder": { "type": "string" }
                    },
                    "required": ["text"]
                }),
                read_only: false,
                use_notes: true,
            },
        ];
        for operation in defs {
            let source_id = DeviceRead::eventkit_reader(operation.op).and_then(DeviceRead::mac_source);
            if readers_only && source_id.is_none() { continue; }
            registry.register(Arc::new(MacOsProductivityTool {
                operation,
                source: source_id.map(|id| (id, store.clone())),
            }));
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos_impl::register_macos_productivity_tools;

#[cfg(not(target_os = "macos"))]
pub(crate) fn register_macos_productivity_tools(
    _registry: &mut nola_tools::ToolRegistry, _store: &nola_store::Store, _readers_only: bool,
) {}
