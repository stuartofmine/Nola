// SPDX-License-Identifier: AGPL-3.0-only
//! One memory editor for Web, native commands and CLI. Revisions are assigned by Core.
use crate::json_args::{pick_str_non_empty, pick_val, JsonValueExt, StorageErrExt};
use crate::web_api::ms_to_rfc3339;
use nola_modules::memory::{write_memory_draft, MemoryMetadata};
use nola_store::{db::MemoryRow, Store, StoreError, StoreTx};
use nola_types::{new_id, now_ms, MemoryItem};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

type Failure = (&'static str, String);
fn conflict() -> Failure { ("memory_snapshot_conflict", "memory snapshot changed".into()) }
fn invalid() -> Failure { ("invalid_argument", "invalid memory draft".into()) }

fn draft(payload: &Value) -> &Value {
    let input = payload.get("input").unwrap_or(payload);
    input.val_any(&["record", "draft"]).unwrap_or(input)
}

fn persist(
    tx: &StoreTx<'_>, id: String, input: &Value, prior: Option<MemoryRow>, revise: bool,
) -> Result<MemoryRow, StoreError> {
    let now = now_ms();
    let (old, mut meta) = prior.map_or((None, None), |(item, meta)| (Some(item), meta));
    let mut data = input.clone();
    if revise {
        if let Some(m) = &mut meta {
            m.access_count = 0;
            m.last_accessed_ms = None;
            m.provenance.supersedes.clear();
        }
        let mut ids = data.arr_any(&["supersedes"]).cloned().unwrap_or_default();
        if let Some(previous) = &old { ids.push(json!(previous.id)); }
        data["supersedes"] = Value::Array(ids);
    }
    let mut item = old.unwrap_or_else(|| MemoryItem {
        id: id.clone(), namespace: String::new(), title: String::new(), content: String::new(),
        tags: Vec::new(), created_at_ms: now, updated_at_ms: 0,
    });
    item.id = id;
    if revise { item.created_at_ms = now; }
    item.updated_at_ms = now.max(item.updated_at_ms.saturating_add(1));
    if let Some(value) = data.str_any(&["summary", "title"]) { item.title = value.trim().to_owned(); }
    if let Some(value) = data["content"].as_str() { item.content = value.trim().to_owned(); }
    if let Some(tags) = data["tags"].as_array() {
        item.tags = tags.iter().filter_map(Value::as_str).map(str::to_owned).collect();
    }
    if let Some(ns) = data.str_non_empty(&["namespace"]).or_else(|| data["namespace"].str_non_empty(&["name", "kind"])) {
        item.namespace = ns.to_owned();
    } else if item.namespace.is_empty() || data.get("scope").is_some() || data.get("kind").is_some() {
        let scope = meta.as_ref().map(|m| m.scope.as_string()).unwrap_or_else(|| "global".into());
        let kind = meta.as_ref().map_or("fact", |m| m.kind.as_str());
        item.namespace = format!("{}:{}", data.str_or(&["scope"], &scope), data.str_or(&["kind"], kind));
        if let Some(m) = &mut meta { if let Some(obj) = m.editor.as_object_mut() { obj.remove("namespace"); } }
    }
    let meta = write_memory_draft(tx, &item, meta, &data)?;
    Ok((item, Some(meta)))
}

fn expected_revision(layers: &[&Value]) -> Result<Option<i64>, Failure> {
    pick_val(layers, &["expected_revision", "__envelope_expected_revision", "expected_updated_at"])
        .filter(|v| !v.is_null()).map(|v| v.as_i64().or_else(|| {
            chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|date| date.timestamp_millis())
        }).ok_or_else(invalid)).transpose()
}

pub(crate) fn delete(store: &Store, id: &str, layers: &[&Value]) -> Result<bool, Failure> {
    let expected = expected_revision(layers)?;
    store.with_write_tx(|tx| {
        if expected.is_some() && tx.memory_revision(id)? != expected { return Ok(Err(conflict())); }
        Ok(Ok(tx.delete_memory(id)?))
    }).storage_err()?
}

pub(crate) fn edit(
    store: &Store, op: &str, payload: &Value, args: &Value, explicit_id: Option<&str>,
) -> Result<MemoryRow, Failure> {
    let input = draft(payload);
    if !input.is_object() { return Err(invalid()); }
    let layers = [payload, &payload["input"], input, args];
    let id = explicit_id.or_else(|| pick_str_non_empty(&layers, &["id"]));
    let expected = expected_revision(&layers)?;
    if op == "update_if_revision" && expected.is_none() { return Err(invalid()); }
    if id.is_none() && (expected.is_some() || matches!(op, "update" | "revise" | "promote")) { return Err(invalid()); }
    let id = id.map(str::to_owned).unwrap_or_else(new_id);
    store.with_write_tx(|tx| {
        let prior = tx.memory_row(&id)?;
        if expected.is_some() && prior.as_ref().map(|r| r.0.updated_at_ms) != expected
            || (op == "create" && prior.is_some())
            || prior.as_ref().and_then(|r| r.1.as_ref()).is_some_and(|m| m.superseded_by.is_some()) {
            return Ok(Err(conflict()));
        }
        if prior.is_none() && matches!(op, "update" | "revise" | "promote") {
            return Ok(Err(("memory_not_found", id)));
        }
        let promoted;
        let data = if op == "promote" {
            promoted = json!({"scope":pick_str_non_empty(&layers, &["scope"]).unwrap_or("global"),
                "kind":pick_str_non_empty(&layers, &["kind"])});
            &promoted
        } else { input };
        let revise = op == "revise";
        Ok(Ok(persist(tx, if revise { new_id() } else { id }, data, prior, revise)?))
    }).storage_err()?
}

pub(crate) fn replace(store: &Store, payload: &Value) -> Result<Value, Failure> {
    let layers = [&payload["input"], payload];
    let candidates = pick_val(&layers, &["candidates", "records", "items"]).and_then(Value::as_array).ok_or_else(invalid)?;
    let expected = pick_val(&layers, &["expected"]).and_then(Value::as_array).ok_or_else(invalid)?;
    let mut baseline = HashMap::new();
    for env in expected {
        let rec = draft(env);
        let id = rec.str_non_empty(&["id"]).ok_or_else(invalid)?;
        if baseline.insert(id, (env, rec)).is_some() { return Err(conflict()); }
    }
    let mut ids = HashSet::new();
    let mut changes = Vec::new();
    for raw in candidates {
        let rec = draft(raw);
        let id = rec.str_non_empty(&["id"]).ok_or_else(invalid)?;
        if !ids.insert(id) { return Err(invalid()); }
        if baseline.get(id).is_none_or(|(_, old)| *old != rec) { changes.push((id, rec)); }
    }
    let rows = store.with_write_tx(|tx| {
        let existing = tx.memory_snapshot()?;
        if existing.len() != baseline.len() || existing.iter().any(|m| {
            baseline.get(m.id.as_str()).is_none_or(|(env, rec)| {
                rec["content"].as_str() != Some(m.content.as_str()) ||
                    env["updated_at_ms"].as_i64() != Some(m.updated_at_ms)
            })
        }) { return Ok(None); }
        for old in &existing {
            if !ids.contains(old.id.as_str()) { tx.delete_memory(&old.id)?; }
        }
        for (id, rec) in changes {
            let prior = if baseline.contains_key(id) { tx.memory_row(id)? } else { None };
            persist(tx, id.to_owned(), rec, prior, false)?;
        }
        tx.memory_rows().map(Some)
    }).storage_err()?.ok_or_else(conflict)?;
    Ok(Value::Array(rows.iter().map(envelope).collect()))
}

/// The part of the user's profile a memory belongs to. Every writer picks its own
/// namespace, so pages must not guess from it: what an agent remembers is recalled
/// in chats and has to be visible and removable next to what the user typed.
fn profile_section(item: &MemoryItem, record: &Value) -> Option<&'static str> {
    if record["scope"] != "global" || record["owner"]["kind"] != "profile" || !item.eligible_for_context_recall() { return None; }
    match item.namespace.as_str() {
        "user_preferences" => Some("user_preferences"),
        "long_term" => Some("long_term"),
        _ if record["kind"] == "preference" => Some("user_preferences"),
        _ => Some("long_term"),
    }
}

pub(crate) fn envelope((item, meta): &MemoryRow) -> Value {
    let meta = meta.as_ref();
    let mut rec = memory_record(item, meta);
    let editor = meta.map(|m| &m.editor).unwrap_or(&Value::Null);
    rec["owner"] = editor.get("owner").cloned().unwrap_or_else(|| json!({"kind":"profile","profile_id":"local","id":"local"}));
    rec["namespace"] = editor.get("namespace").cloned().unwrap_or_else(|| json!({"kind":"custom","name":item.namespace}));
    rec["title"] = json!(item.title);
    rec["summary"] = json!(item.title);
    rec["retention"] = if let Some(expiry) = rec["expires_at"].as_str() {
        json!({"mode":"expires_at","expires_at":expiry})
    } else {
        editor.get("retention").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({"mode":"permanent"}))
    };
    if editor["provenance"]["kind"].is_null() {
        rec["provenance"]["kind"] = json!("explicit_user");
    }
    if rec["provenance"]["item_ids"].is_null() {
        rec["provenance"]["item_ids"] = json!([]);
    }
    let section = profile_section(item, &rec);
    json!({
        "record":rec, "profile_section":section, "created_at_ms":item.created_at_ms, "updated_at_ms":item.updated_at_ms,
        "last_used_at_ms":meta.and_then(|m| m.last_accessed_ms), "deleted_at_ms":Value::Null
    })
}

pub(crate) fn rows(store: &Store, query: &str, namespace: Option<&str>, limit: usize) -> Result<Vec<MemoryRow>, StoreError> {
    if query.trim().is_empty() && namespace.is_none() { return store.memory_window(limit); }
    store.search_memory(query, namespace, limit)?.into_iter().map(|item| {
        let meta = store.get_module_record(nola_modules::memory::KIND_MEMORY_META, &item.id)?;
        Ok((item, meta))
    }).collect()
}

pub(crate) fn active_memories(store: &Store, query: &str) -> Result<(Vec<Value>, Vec<MemoryItem>), StoreError> {
    let now = now_ms();
    let rows = rows(store, query, None, if query.trim().is_empty() { usize::MAX } else { 2000 })?;
    Ok(rows.into_iter()
        .filter(|(item, meta)| item.eligible_for_context_recall() && meta.as_ref().is_none_or(|m| m.is_active_at(now)))
        .map(|(item, meta)| (memory_record(&item, meta.as_ref()), item)).unzip())
}

pub(crate) fn memory_record(item: &MemoryItem, meta: Option<&MemoryMetadata>) -> Value {
    let (scope, kind) = item.namespace.rsplit_once(':').unwrap_or(("global", &item.namespace));
    let source = meta.map(|m| m.provenance.source.as_str()).filter(|s| !s.is_empty()).unwrap_or("user");
    let updated = ms_to_rfc3339(item.updated_at_ms);
    let mut provenance = json!({"kind":source,"source":source,"observed_at":updated});
    if let Some(m) = meta {
        if let Some(extra) = m.editor["provenance"].as_object() {
            provenance.as_object_mut().unwrap().extend(extra.clone());
        }
        if let Some(id) = &m.provenance.session_id { provenance["session_id"] = json!(id); }
        if let Some(id) = &m.provenance.turn_id { provenance["turn_id"] = json!(id); }
    }
    let round = |v: f32| (f64::from(v) * 10_000.0).round() / 10_000.0;
    json!({
        "id":item.id, "content":item.content, "tags":item.tags,
        "scope":meta.map(|m| m.scope.as_string()).unwrap_or_else(|| scope.to_owned()),
        "kind":meta.map(|m| m.kind.as_str()).unwrap_or(if matches!(kind, "" | "default") { "fact" } else { kind }),
        "summary":(!item.title.is_empty()).then_some(&item.title),
        "source":source, "provenance":provenance,
        "confidence":meta.map_or(1.0, |m| round(m.confidence)),
        "importance":meta.map_or(0.5, |m| round(m.importance)),
        "supersedes":meta.map_or(&[][..], |m| m.provenance.supersedes.as_slice()),
        "sensitivity":meta.map(|m| m.sensitivity),
        "expires_at":meta.and_then(|m| m.valid_until_ms).map(ms_to_rfc3339),
        "created_at":ms_to_rfc3339(item.created_at_ms), "updated_at":updated
    })
}

pub(crate) fn ingest(store: &Store, request: &Value) -> Result<Value, StoreError> {
    if !request.is_object() { return Err(StoreError::Other("invalid_argument".into())); }
    let mut receipt = json!({"ok":true});
    store.with_write_tx(|tx| {
        for (key, namespace, count) in [
            ("events", "intelligence:event", "ingested_events"),
            ("memory_candidates", "intelligence:memory", "ingested_memories"),
            ("outcomes", "intelligence:outcome", "ingested_outcomes"),
        ] {
            let entries = request.get(key).filter(|v| !v.is_null());
            if entries.is_some_and(|v| !v.is_array()) {
                return Err(StoreError::Other("invalid_argument".into()));
            }
            let batch = entries.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            receipt[count] = json!(batch.len());
            for value in batch {
                let mut raw = value.clone();
                if !raw.is_object() { return Err(StoreError::Other("invalid_argument".into())); }
                let id = if key == "memory_candidates" {
                    if raw.str_non_empty(&["status"]).is_none() { raw["status"] = json!("active"); }
                    raw.str_non_empty(&["semantic_key"]).map(|s| format!("mem:{s}"))
                } else { raw.str_non_empty(&["id"]).map(str::to_owned) }.unwrap_or_else(new_id);
                let serialized = raw.to_string();
                let (title, content) = match key {
                    "events" => (raw.str_or(&["subject", "kind"], "event"), raw.str_non_empty(&["summary"]).unwrap_or(&serialized)),
                    "outcomes" => (raw.str_or(&["task_type"], "task"), serialized.as_str()),
                    _ => (raw.str_or(&["kind"], "semantic"), raw.str_or(&["statement", "content"], "")),
                };
                let mut input = json!({"title":title,"content":content,"tags":[serialized],"namespace":namespace});
                if key == "memory_candidates" {
                    let preference = raw.arr_any(&["tags"]).is_some_and(|tags| tags.iter().any(|t| t == "response_preference"));
                    input["kind"] = json!(if preference { "preference" } else { title });
                    for field in ["confidence", "importance", "sensitivity", "expires_at", "scope"] {
                        if let Some(v) = raw.get(field) { input[field] = v.clone(); }
                    }
                }
                let prior = tx.memory_row(&id)?;
                if prior.as_ref().is_some_and(|r| r.0.namespace != namespace) {
                    return Err(StoreError::Other("memory_snapshot_conflict".into()));
                }
                persist(tx, id, &input, prior, false)?;

            }
        }
        if let Some(content) = request.str_non_empty(&["content", "text"]).filter(|_| {
            ["events", "outcomes", "memory_candidates"].iter().all(|k| request[*k].as_array().is_none_or(Vec::is_empty))
        }) {
            let id = request.str_non_empty(&["id"]).map(str::to_owned).unwrap_or_else(new_id);
            let prior = tx.memory_row(&id)?;
            if prior.as_ref().is_some_and(|r| r.0.namespace != "intelligence:memory") {
                return Err(StoreError::Other("memory_snapshot_conflict".into()));
            }
            let data = json!({"namespace":"intelligence:memory", "title":request.str_or(&["title"],"Intelligence"),
                "content":content,"tags":[]});
            persist(tx, id, &data, prior, false)?;
            receipt["ingested_memories"] = json!(1);
        }
        Ok(receipt)
    })
}

pub(crate) fn intelligence_snapshot(store: &Store) -> Result<Value, StoreError> {
    let mut events = Vec::new();
    let mut memories = Vec::new();
    let mut outcomes = Vec::new();
    let mut active = Vec::new();
    let now = now_ms();
    for (item, meta) in store.memory_rows()? {
        let collection = match item.namespace.as_str() {
            "intelligence:event" => Some(&mut events),
            "intelligence:memory" => Some(&mut memories),
            "intelligence:outcome" => Some(&mut outcomes),
            _ => None,
        };
        let meta = meta.unwrap_or_default();
        let mut evidence = meta.provenance.session_id.iter().cloned().collect::<Vec<_>>();
        if let Some(collection) = collection {
            let raw = item.tags.first().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_else(|| {
                json!({"id":item.id,"title":item.title,"statement":item.content,"content":item.content,"status":"active"})
            });
            evidence.extend(raw["source_event_ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
            if collection.len() < 500 { collection.push(raw); }
        }
        if item.eligible_for_context_recall() && meta.is_active_at(now) {
            active.push(json!({"id":item.id,"statement":item.content,"kind":meta.kind.as_str(),
                "confidence":meta.confidence,"status":"active","source_event_ids":evidence}));
        }
    }
    Ok(json!({"schema_version":1,"events":events,"memories":memories,"active_memories":active,
        "strategies":store.list_module_records::<Value>("memory_strategy")?,"outcomes":outcomes}))
}
