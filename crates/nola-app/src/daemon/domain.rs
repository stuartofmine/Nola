// SPDX-License-Identifier: Apache-2.0
//! Domain command dispatchers (skills, data sources, memory, MCP, automations, goals, etc.).

use crate::json_args::{
    pick_bool, pick_i64, pick_str, pick_str_non_empty, pick_u64, JsonValueExt, StorageErrExt,
};
use nola_modules::{local_models_plugins::effective_mcp_records, ModulesSuite};
use crate::mcp_control::mcp_snapshot;
use nola_store::Store;
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

use super::extract_sub_command;
use nola_modules::skills::{advance_skill_revision, skill_catalog, write_skill};

const SKILL_VISIBILITY: &str = "product_setting:skill.builtin.hidden";

fn revision_conflict(scope: &str, expected: u64, actual: u64) -> (&'static str, String) {
    (
        "revision_conflict",
        json!({"scope_id":scope,"expected_revision":expected,"actual_revision":actual}).to_string(),
    )
}

fn next_skill_revision(revision: u64) -> Result<u64, (&'static str, String)> {
    revision.checked_add(1).ok_or(("revision_conflict", "skill revision exhausted".into()))
}

enum SkillAction {
    Enable(bool),
    Delete,
    Restore,
}

struct SkillBatch {
    revision: u64,
    current: BTreeMap<String, Value>,
    seen: HashSet<String>,
    writes: Vec<Value>,
}

impl SkillBatch {
    fn new(store: &Store) -> Result<Self, (&'static str, String)> {
        let revision = store
            .get_kv(nola_modules::skills::SETTINGS_REVISION)
            .storage_err()?
            .and_then(|n| n.as_u64())
            .unwrap_or(1);
        let current = nola_modules::skills::skill_records(store)
            .storage_err()?
            .into_iter()
            .filter_map(|r| Some((r["id"].as_str()?.to_owned(), r)))
            .collect();
        Ok(Self { revision, current, seen: HashSet::new(), writes: vec![] })
    }

    fn checked(
        &self,
        id: &str,
        expected: Option<u64>,
        restoring: bool,
    ) -> Result<&Value, (&'static str, String)> {
        let record = self
            .current
            .get(id)
            .filter(|r| restoring || r["deleted_at_ms"].is_null())
            .ok_or(("not_found", format!("skill '{id}' not found or was deleted")))?;
        let revision = record["revision"].as_u64().unwrap_or(1);
        if let Some(wanted) = expected.filter(|v| *v != revision) {
            return Err(revision_conflict(&format!("skill_revision_conflict:skill:{id}"), wanted, revision));
        }
        Ok(record)
    }

    fn toggle(
        &mut self,
        id: &str,
        expected: Option<u64>,
        action: SkillAction,
        ts: i64,
    ) -> Result<Value, (&'static str, String)> {
        let mut record = self.checked(id, expected, matches!(action, SkillAction::Restore))?.clone();
        let enabled = matches!(action, SkillAction::Restore | SkillAction::Enable(true));
        let delete = matches!(action, SkillAction::Delete);
        record["enabled"] = json!(enabled);
        record["deleted_at_ms"] = json!(delete.then_some(ts));
        self.stage(id, record, ts)
    }

    fn stage(&mut self, id: &str, mut record: Value, ts: i64) -> Result<Value, (&'static str, String)> {
        if !self.seen.insert(id.to_owned()) {
            return Err(("invalid_argument", format!("duplicate skill id '{id}'")));
        }
        record["id"] = json!(id);
        let mut revision = 1;
        if let Some(prev) = self.current.get(id) {
            revision = prev["revision"].as_u64().unwrap_or(1);
            let old = canonical_skill_editor_envelope(prev, Some(id), revision);
            let mut candidate = canonical_skill_editor_envelope(&record, Some(id), revision);
            for field in ["created_at_ms", "updated_at_ms"] {
                candidate["record"][field] = old["record"][field].clone();
            }
            if old["record"] == candidate["record"] {
                return Ok(old);
            }
            revision = next_skill_revision(revision)?;
        }
        record["updated_at_ms"] = json!(ts);
        record["revision"] = json!(revision);
        let editor = canonical_skill_editor_envelope(&record, Some(id), revision);
        self.writes.push(record);
        Ok(editor)
    }

    fn commit(
        &self,
        store: &Store,
        visibility: Option<(Option<Value>, Value)>,
    ) -> Result<(), (&'static str, String)> {
        if self.writes.is_empty() && visibility.is_none() {
            return Ok(());
        }
        let saved = store
            .with_write_tx(|tx| {
                if tx.get_kv(nola_modules::skills::SETTINGS_REVISION)?.and_then(|v| v.as_u64()).unwrap_or(1)
                    != self.revision
                {
                    return Ok(false);
                }
                if let Some((prior, value)) = visibility {
                    if tx.get_kv(SKILL_VISIBILITY)? != prior {
                        return Ok(false);
                    }
                    tx.set_kv(SKILL_VISIBILITY, &value)?;
                }
                for row in &self.writes {
                    write_skill(tx, row)?;
                }
                advance_skill_revision(tx)?;
                Ok(true)
            })
            .storage_err()?;
        if !saved {
            return Err(("revision_conflict", "skill_settings_conflict".into()));
        }
        Ok(())
    }
}

fn canonical_skill_editor_envelope(
    raw: &Value,
    fallback_id: Option<&str>,
    fallback_rev: u64,
) -> Value {
    let rec = raw.get("record").unwrap_or(raw);
    let ts = now_ms();
    let id = rec.val_any(&["id", "name"])
        .or_else(|| raw.get("id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or(fallback_id)
        .unwrap_or("skill")
        .to_string();
    let path_str = rec.str_or(&["path"], "");
    let raw_source = rec.str_any(&["source"]).unwrap_or(
        if path_str.starts_with("builtin://") {
            "built_in"
        } else {
            "user"
        },
    );
    let source = match raw_source {
        "builtin" | "built_in" => "built_in",
        "user" => "user",
        _ => {
            if path_str.starts_with("builtin://") {
                "built_in"
            } else {
                "user"
            }
        }
    };
    let display_name = rec.str_any(&["display_name", "name"])
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&id)
        .to_string();
    let summary = rec.str_or(&["summary", "description"], "")
        .to_string();
    let category = rec.str_any(&["category"])
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("general")
        .to_string();
    let instructions_ref = rec.str_or(&["instructions_ref", "path"], "")
        .to_string();
    let instructions_text = rec.str_or(&["instructions_text", "body"], "")
        .to_string();
    let required_tools = rec.arr_any(&["required_tools"])
        .cloned()
        .unwrap_or_default();
    let version = rec.str_any(&["version"])
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("1.0.0")
        .to_string();
    let enabled = rec.bool_any(&["enabled"]).unwrap_or(true);
    let updated_at_ms = rec.i64_any(&["updated_at_ms"])
        .unwrap_or(ts);
    let created_at_ms = rec.i64_any(&["created_at_ms"])
        .unwrap_or(updated_at_ms);
    let default_mode = rec.get("default_mode").cloned().unwrap_or(Value::Null);
    let deleted_at_ms = rec.get("deleted_at_ms").cloned().unwrap_or(Value::Null);
    let revision = raw
        .get("revision")
        .or_else(|| rec.get("revision"))
        .and_then(|v| v.as_u64())
        .unwrap_or(fallback_rev)
        .max(1);

    json!({
        "record": {
            "id": id,
            "source": source,
            "display_name": display_name,
            "summary": summary,
            "category": category,
            "instructions_ref": instructions_ref,
            "instructions_text": instructions_text,
            "required_tools": required_tools,
            "default_mode": default_mode,
            "version": version,
            "enabled": enabled,
            "created_at_ms": created_at_ms,
            "updated_at_ms": updated_at_ms,
            "deleted_at_ms": deleted_at_ms
        },
        "revision": revision
    })
}

fn canonicalize_data_source_record(mut rec: Value, fallback_id: Option<&str>) -> Value {
    let ts = now_ms();
    let Some(obj) = rec.as_object_mut() else {
        return json!({});
    };
    let id = fallback_id
        .or_else(|| obj.str_non_empty(&["id"]))
        .map(str::to_owned)
        .unwrap_or_else(new_id);
    let name = obj
        .str_non_empty(&["name"])
        .or_else(|| obj.str_non_empty(&["title"]))
        .unwrap_or(&id)
        .to_owned();
    obj.insert("id".into(), json!(id));
    obj.insert("name".into(), json!(name));
    let revision = obj.i64_any(&["revision"]).unwrap_or(1).max(1);
    let enabled = obj.bool_any(&["default_enabled", "enabled"]).unwrap_or(false);
    obj.insert("revision".into(), json!(revision));
    obj.insert("default_enabled".into(), json!(enabled));
    let policy = obj
        .get("accessPolicy")
        .cloned()
        .unwrap_or_else(|| json!("read_only"));
    obj.entry("access_policy").or_insert(policy);
    let location = obj.str_any(&["location"]).unwrap_or_default().to_owned();
    obj.entry("configuration").or_insert_with(|| {
        json!({
            "connector_id":"generic", "location_kind":"http_url", "location":location,
            "parameters":{}, "secret_references":[]
        })
    });
    obj.entry("authorization").or_insert_with(|| {
        json!({
            "state":"not_required", "capability":null, "observed_at_ms":ts
        })
    });
    obj.entry("freshness_policy").or_insert_with(|| {
        json!({
            "maximum_age_minutes":60, "allow_stale_fallback":true
        })
    });
    obj.entry("kind").or_insert_with(|| json!("http"));
    obj.entry("lifecycle").or_insert_with(|| json!("draft"));
    obj.entry("capabilities").or_insert_with(|| json!([]));
    obj.entry("privacy").or_insert_with(|| json!("local"));
    obj.entry("last_successful_read_at_ms").or_insert(Value::Null);
    obj.entry("created_at_ms").or_insert(json!(ts));
    obj.entry("updated_at_ms").or_insert(json!(ts));
    obj.entry("deleted_at_ms").or_insert(Value::Null);
    for (key, status, fields) in [
        (
            "validation",
            "not_validated",
            &["validation_token", "contract", "attempted_at_ms"][..],
        ),
        (
            "read_state",
            "never_read",
            &[
                "read_token",
                "content_reference",
                "observed_at_ms",
                "schema_version",
                "record_count",
                "requested_at_ms",
            ][..],
        ),
    ] {
        let state = obj.entry(key).or_insert(Value::Null);
        if !state["status"].is_string() {
            *state = json!({"status":status});
        }
        for field in fields.iter().copied().chain(["diagnostic", "completed_at_ms"]) {
            if state.get(field).is_none() {
                state[field] = Value::Null;
            }
        }
    }
    rec
}

type SourceResult = Result<Value, (&'static str, String)>;

pub(crate) fn mutate_source(
    store: &Store, op: &str, payload: &Value, args: &Value,
    finalize: impl FnOnce(&mut Value) -> Result<(), (&'static str, String)>,
) -> SourceResult {
    let input = payload.get("input").unwrap_or(payload);
    let record = input.get("record").unwrap_or(input);
    let create = matches!(op, "create_draft" | "create");
    let id = pick_str_non_empty(&[payload, input, record, args], &["id", "data_source_id"])
        .map(str::to_owned)
        .or_else(|| create.then(new_id))
        .ok_or(("invalid_argument", "missing 'id'".into()))?;
    let expected = crate::json_args::pick_val(&[payload, input], &["expected_revision"])
        .or_else(|| args.get("__envelope_expected_revision"))
        .filter(|v| !v.is_null())
        .map(|v| v.as_u64().ok_or(("invalid_argument", "expected_revision".into())))
        .transpose()?;
    // Validate the version and consume the operation token under the same writer lock.
    let result = store
        .with_write_tx(|tx| {
            let existing = tx
                .get_module_record::<Value>("data_source", &id)?
                .filter(|v| v["deleted_at_ms"].is_null());
            let mut rec = match (create, existing) {
                (true, Some(_)) => {
                    return Ok(Err(("conflict", format!("data source '{id}' already exists"))))
                }
                (false, None) => return Ok(Err(("not_found", format!("data source '{id}' not found")))),
                (true, None) => json!({}),
                (false, Some(row)) => canonicalize_data_source_record(row, Some(&id)),
            };
            let revision = rec["revision"].as_u64().unwrap_or(0);
            if let Some(wanted) = expected.filter(|v| *v != revision) {
                return Ok(Err(revision_conflict(
                    &format!("data_source:{id}"),
                    wanted,
                    revision,
                )));
            }
            if op == "delete" {
                tx.delete_module_record("data_source", &id)?;
                tx.delete_source_chunks(&id)?;
                return Ok(Ok(json!(true)));
            }
            if revision >= i64::MAX as u64 {
                return Ok(Err(("revision_conflict", "revision".into())));
            }
            let before = (rec["kind"].clone(), rec["configuration"].clone());
            let ts = match change_source(&mut rec, op, payload, input, record) {
                Ok(ts) => ts,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = finalize(&mut rec) {
                return Ok(Err(e));
            }
            if !create && (rec["kind"] != before.0 || rec["configuration"] != before.1) {
                if let Some(meta) = rec["metadata"].as_object_mut() {
                    for k in ["indexed_files", "indexed_chunks", "indexed_at_ms", "total_messages", "redacted_security_emails"] {
                        meta.remove(k);
                    }
                }
                tx.delete_source_chunks(&id)?;
            }
            rec["revision"] = json!(revision + 1);
            rec["updated_at_ms"] = json!(ts);
            let rec = canonicalize_data_source_record(rec, Some(&id));
            tx.put_module_record("data_source", &id, &rec)?;
            Ok(Ok(rec))
        })
        .storage_err()??;
    if op == "delete" {
        if let Ok(vault) = nola_store::Vault::open(crate::config::resolve_vault_path_for_store(store)) {
            let _ = vault.delete_secret(&nola_modules::data_sources::data_source_vault_key(&id));
        }
    }
    Ok(result)
}

pub(crate) fn finish_source_validation(
    rec: &mut Value, status: &str, contract: Value, diagnostic: Value, ts: i64,
) -> Result<(), (&'static str, String)> {
    let (status, lifecycle) = match status {
        "succeeded" | "verified" => ("verified", "ready"),
        "succeeded_empty" | "verified_empty" => ("verified_empty", "ready"),
        "failed" => ("failed", "failed"),
        _ => return Err(("invalid_argument", "status".into())),
    };
    let attempted = rec["validation"]["attempted_at_ms"].as_i64().unwrap_or(ts);
    rec["validation"] = json!({
        "status":status, "contract":contract, "diagnostic":diagnostic, "validation_token":null,
        "attempted_at_ms":attempted, "completed_at_ms":ts
    });
    rec["lifecycle"] = json!(lifecycle);
    Ok(())
}

fn change_source(
    rec: &mut Value,
    op: &str,
    payload: &Value,
    input: &Value,
    record: &Value,
) -> Result<i64, (&'static str, String)> {
    let layers = &[payload, input];
    let timestamp = |field| pick_i64(layers, &[field]).unwrap_or_else(now_ms);
    match op {
        "create" | "create_draft" | "update" | "update_configuration" => {
            let fields = record.as_object().ok_or(("invalid_argument", "record".into()))?;
            let ts = record["updated_at_ms"]
                .as_i64()
                .unwrap_or_else(|| timestamp("updated_at_ms"));
            let create = matches!(op, "create" | "create_draft");
            if create {
                rec["created_at_ms"] = json!(record["created_at_ms"].as_i64().unwrap_or(ts));
                rec["default_enabled"] = json!(false);
            }
            let mut changed = create;
            for key in [
                "name",
                "title",
                "kind",
                "configuration",
                "access_policy",
                "authorization",
                "freshness_policy",
                "capabilities",
                "privacy",
            ] {
                if let Some(v) = fields.get(key) {
                    changed |= matches!(key, "kind" | "configuration") && rec[key] != *v;
                    rec[key] = v.clone();
                }
            }
            if changed || rec["validation"]["status"] == "pending" {
                rec["validation"] = Value::Null;
                rec["lifecycle"] = json!("draft");
            }
            if changed {
                rec["read_state"] = Value::Null;
                rec["last_successful_read_at_ms"] = Value::Null;
            } else if rec["read_state"]["status"] == "pending" {
                rec["read_state"]["read_token"] = Value::Null;
                rec["read_state"]["status"] = json!("never_read");
            }
            Ok(ts)
        }
        "probe" => Ok(now_ms()),
        "set_default_enabled" => {
            rec["default_enabled"] = json!(pick_bool(layers, &["enabled", "default_enabled"])
                .ok_or(("invalid_argument", "missing boolean 'enabled'".into()))?);
            Ok(timestamp("updated_at_ms"))
        }
        "request_validation" => {
            let ts = timestamp("requested_at_ms");
            rec["validation"] = json!({"status":"pending","validation_token":new_id(),"attempted_at_ms":ts});
            Ok(ts)
        }
        "request_refresh" => {
            let state = &mut rec["read_state"];
            if state["status"] == "pending" && state["read_token"].is_string() {
                return Err(("conflict", "pending refresh".into()));
            }
            let ts = timestamp("requested_at_ms");
            state["status"] = json!("pending");
            state["read_token"] = json!(new_id());
            state["diagnostic"] = Value::Null;
            state["requested_at_ms"] = json!(ts);
            Ok(ts)
        }
        "record_validation" | "record_read" => {
            let validation = op == "record_validation";
            let (key, token) = if validation {
                ("validation", "validation_token")
            } else {
                ("read_state", "read_token")
            };
            let state = &mut rec[key];
            let pending = state[token].as_str().filter(|s| !s.is_empty());
            if state["status"] != "pending" || pending.is_none() || pending != pick_str(layers, &[token]) {
                return Err(("conflict", token.into()));
            }
            let result = crate::json_args::pick_val(layers, &["result"]).unwrap_or(input);
            let ts = timestamp("recorded_at_ms");
            let status = result["status"].as_str().unwrap_or_default();
            if validation {
                finish_source_validation(rec, status, result["contract"].clone(), result["diagnostic"].clone(), ts)?;
            } else {
                state[token] = Value::Null;
                state["completed_at_ms"] = json!(ts);
                state["diagnostic"] = result["diagnostic"].clone();
                let status = match status {
                    "succeeded" | "ready" => "ready",
                    "succeeded_empty" | "empty" => "empty",
                    "denied" | "unavailable" => status,
                    "failed" | "cancelled" => "failed",
                    _ => return Err(("invalid_argument", "status".into())),
                };
                state["status"] = json!(status);
                if let Some(code) = result.str_non_empty(&["code"]) {
                    let detail = result["diagnostic"].as_str().unwrap_or_default();
                    if !detail.starts_with(&format!("{code}:")) {
                        state["diagnostic"] = json!(format!("{code}: {detail}").trim_end());
                    }
                }
                if matches!(status, "ready" | "empty") {
                    for field in ["content_reference", "schema_version", "record_count"] {
                        state[field] = result[field].clone();
                    }
                    state["observed_at_ms"] = json!(result["observed_at_ms"].as_i64().unwrap_or(ts));
                    rec["last_successful_read_at_ms"] = json!(ts);
                } else if status == "denied" && result["authorization"].is_object() {
                    rec["authorization"] = result["authorization"].clone();
                }
            }
            Ok(ts)
        }
        _ => unreachable!(),
    }
}

pub(crate) fn github_skills_search(
    store: &Store,
    query: &str,
    limit: Option<usize>,
) -> Result<Value, (&'static str, String)> {
    if crate::config::load_active_config(store)
        .network_policy
        .as_deref()
        .is_some_and(|policy| policy.eq_ignore_ascii_case("deny"))
    {
        return Err(("network_denied", "github_skill blocked by network policy".into()));
    }
    let results = nola_modules::search_github_skills(query, limit)?;
    let count = results.len();
    Ok(json!({ "ok": true, "query": query, "count": count, "results": results }))
}

pub(crate) fn github_skills_install(
    store: &Store,
    suite: &ModulesSuite,
    source: &str,
    skill_path: Option<&str>,
    git_ref: Option<&str>,
    name: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let skills_dir = suite.workspace_root.join(".nola/skills");
    let _ = nola_modules::resolve_github_skill_install_spec(
        source, skill_path, git_ref, name, &skills_dir,
    )?;
    if crate::config::load_active_config(store)
        .network_policy
        .as_deref()
        .is_some_and(|policy| policy.eq_ignore_ascii_case("deny"))
    {
        return Err(("network_denied", "github_skill blocked by network policy".into()));
    }
    let installed = nola_modules::install_github_skill(suite, source, skill_path, git_ref, name)?;
    Ok(json!({ "ok": true, "installed": installed }))
}

pub(crate) use crate::model_control::connections::{
    build_connection_snapshot, config_connection_to_canonical_record,
    normalize_wire_protocol,
};

pub(super) fn dispatch_domain_command(
    store: &Store,
    suite: &ModulesSuite,
    domain: &str,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let (op, payload) = extract_sub_command(args);

    match (domain, op) {
        // --- Model Domain ---
        ("model", "list_profiles" | "list") => crate::model_control::profiles::list(store, op == "list"),
        ("model", "get" | "get_profile") => {
            let id = pick_str_non_empty(&[payload, args], &["id", "profile_id"])
                .ok_or(("invalid_argument", "missing id".into()))?;
            crate::model_control::profiles::get(store, id)
        }
        ("model", "list_connections") => {
            let cfg = crate::config::load_active_config(store);
            let mut list: Vec<Value> = Vec::new();
            let mut seen_ids: HashSet<String> = HashSet::new();
            for rec in suite
                .list_records::<Value>("model_connection")
                .unwrap_or_default()
            {
                if let Some(id) = rec.str_any(&["id"]) {
                    seen_ids.insert(id.to_string());
                }
                list.push(build_connection_snapshot(&rec));
            }
            for conn in &cfg.llm.connections {
                if !conn.id.is_empty() && !seen_ids.contains(&conn.id) {
                    let canonical = config_connection_to_canonical_record(store, &cfg, conn);
                    list.push(build_connection_snapshot(&canonical));
                }
            }
            Ok(json!({"connections": list}))
        }
        ("model", "list_accounts") => {
            let mut list: Vec<Value> = Vec::new();
            for rec in suite
                .list_records::<Value>("model_account")
                .unwrap_or_default()
            {
                let rev = rec.i64_any(&["revision"]).unwrap_or(1);
                list.push(json!({
                    "revision": rev,
                    "account": rec
                }));
            }
            Ok(json!({"accounts": list}))
        }
        ("model", "get_connection") => {
            let id = payload.val_any(&["id", "connection_id"])
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            let cfg = crate::config::load_active_config(store);
            let record = crate::model_control::connections::connection_record(store, &cfg, id).storage_err()?;
            Ok(record.as_ref().map(build_connection_snapshot).unwrap_or(Value::Null))
        }
        ("model", "get_account") => {
            let id = payload.val_any(&["id", "account_id"])
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            if let Ok(Some(rec)) = suite.get_record::<Value>("model_account", id) {
                let rev = rec.i64_any(&["revision"]).unwrap_or(1);
                return Ok(json!({
                    "revision": rev,
                    "account": rec
                }));
            }
            Ok(Value::Null)
        }
        ("model", "save_account") => crate::model_control::connections::save_account(store, payload, args),
        ("model", op @ ("save_connection" | "import_connection")) => {
            crate::model_control::connections::save(store, payload, args, op == "import_connection")
        }
        ("model", "delete_connection") => crate::model_control::connections::delete(store, payload, args),
        ("model", "set_connection_capability_override") => {
            crate::model_control::profiles::set_connection_capability_override(store, payload, args)
        }
        ("model", "refresh_connection_catalog") => crate::model_control::connections::refresh(store, payload, args),
        ("model", "configure_connection_models") => {
            crate::model_control::profiles::configure(store, payload, args, true)
        }
        ("model", "report_runtime") => {
            let input = payload.get("input").unwrap_or(payload);
            let id = input.str_or(&["host_id", "runtime_id", "id"], "default");
            let mut rec = input.clone();
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("reported_at_ms".into(), json!(now_ms()));
            }
            store
                .set_kv(&format!("model_runtime:{id}"), &rec)
                .storage_err()?;
            Ok(json!({"ok": true, "runtime": rec}))
        }
        ("model", "get_runtime") => {
            let id = payload.val_any(&["host_id", "runtime_id", "id"])
                .or_else(|| args.get("host_id"))
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let found = store
                .get_kv(&format!("model_runtime:{id}"))
                .storage_err()?;
            Ok(found.unwrap_or(Value::Null))
        }
        ("model", "upsert_profile" | "configure_parameters" | "reset_parameters"
            | "delete_profile" | "delete" | "replace_profiles") =>
            crate::model_control::profiles::mutate(store, op, payload, args),

        // --- Skill Domain ---
        ("skill", "list" | "list_editors") => {
            let items: Vec<_> = skill_catalog(store)
                .storage_err()?
                .iter()
                .map(|raw| {
                    let mut editor = canonical_skill_editor_envelope(raw, None, 1);
                    if op == "list_editors" {
                        editor
                    } else {
                        editor["record"].take()
                    }
                })
                .collect();
            Ok(json!({"kind": "skill", "items": items, "skills": items}))
        }
        ("skill", "get" | "get_editor") => {
            let id = payload
                .val_any(&["id", "skill_id", "name"])
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            let record = store.get_module_record::<Value>("skill", id).storage_err()?;
            let found = match record {
                Some(row) => row["deleted_at_ms"].is_null().then_some(row),
                None => skill_catalog(store).storage_err()?.into_iter().find(|r| r["id"] == id),
            };
            Ok(found.map(|r| canonical_skill_editor_envelope(&r, Some(id), 1)).unwrap_or(Value::Null))
        }
        ("skill", "upsert" | "create_user" | "configure_user") => {
            let input = payload.get("input").unwrap_or(payload);
            let record = input.get("skill").or_else(|| input.get("record")).unwrap_or(input);
            let id = record
                .get("id")
                .or_else(|| input.get("id"))
                .or_else(|| payload.get("id"))
                .or_else(|| record.get("name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let mut batch = SkillBatch::new(store)?;
            let prev = batch.current.get(&id);
            let deleted = prev.is_some_and(|r| !r["deleted_at_ms"].is_null());
            if op == "configure_user" {
                let previous = prev
                    .filter(|_| !deleted)
                    .ok_or(("skill_deleted", format!("skill '{id}' not found or was deleted")))?;
                let revision = previous.u64_any(&["revision"]).unwrap_or(1);
                if let Some(expected) =
                    pick_u64(&[payload, input, args], &["expected_revision", "__envelope_expected_revision"])
                        .filter(|v| *v != revision)
                {
                    return Err(("skill_revision_conflict",format!("skill_revision_conflict: skill '{id}' expected revision {expected}, actual {revision}")));
                }
            } else if deleted || (op == "create_user" && prev.is_some()) {
                return Err(("conflict", format!("skill '{id}' already exists or was previously deleted")));
            }
            let mut row = canonical_skill_editor_envelope(record, Some(&id), 1)["record"].take();
            if let Some(created) = prev.and_then(|v| v.get("created_at_ms")) {
                row["created_at_ms"] = created.clone();
            }
            let editor = batch.stage(&id, row, now_ms())?;
            batch.commit(store, None)?;
            Ok(
                json!({"ok":true,"id":id,"revision":editor["revision"],"record":editor["record"],"skill":editor["record"]}),
            )
        }
        (
            "skill",
            "synchronize_built_ins"
            | "restore_built_ins"
            | "remove_built_in"
            | "apply_changes"
            | "set_enabled_checked"
            | "delete_user_checked"
            | "delete_user"
            | "delete",
        ) => {
            let input = payload.get("input").unwrap_or(payload);
            let ts = pick_i64(
                &[input, payload],
                &["updated_at_ms", "updatedAtMs", "deleted_at_ms", "deletedAtMs"],
            )
            .unwrap_or_else(now_ms);
            let mut batch = SkillBatch::new(store)?;
            let mut editors = Vec::new();
            let mut visibility = None;
            let mut applied_count = None;
            let id = || {
                pick_str_non_empty(&[input, payload, args], &["id", "name"])
                    .ok_or(("invalid_argument", "missing skill id".into()))
            };
            let expected = pick_u64(&[input, payload], &["expected_revision", "expectedRevision"]);
            let single = match op {
                "synchronize_built_ins" => {
                    if let Some(inputs) = input.arr_any(&["inputs"]) {
                        for item in inputs {
                            let id = item
                                .req_str_non_empty(
                                    &["id", "name"],
                                    "invalid_argument",
                                    "missing built-in skill id",
                                )?
                                .trim();
                            item.req_str_non_empty(
                                &["display_name", "name"],
                                "invalid_argument",
                                "missing skill display name",
                            )?;
                            if item
                                .str_any(&["instructions_text", "instructions"])
                                .is_some_and(|s| s.trim().is_empty())
                            {
                                return Err(("invalid_argument", format!("empty instructions for '{id}'")));
                            }
                            let mut record =
                                canonical_skill_editor_envelope(item, Some(id), 1)["record"].take();
                            record["source"] = json!("built_in");
                            if let Some(prev) = batch.current.get(id) {
                                if prev["source"] != "built_in" {
                                    return Err(("conflict", format!("skill '{id}' already exists")));
                                }
                                for field in ["enabled", "created_at_ms", "deleted_at_ms"] {
                                    if let Some(value) = prev.get(field) {
                                        record[field] = value.clone();
                                    }
                                }
                            }
                            editors.push(batch.stage(id, record, ts)?);
                        }
                    } else {
                        editors.extend(
                            batch
                                .current
                                .values()
                                .filter(|r| r["source"] == "built_in" && r["deleted_at_ms"].is_null())
                                .map(|r| canonical_skill_editor_envelope(r, None, 1)),
                        );
                    }
                    None
                }
                "restore_built_ins" | "remove_built_in" => {
                    let restoring = op == "restore_built_ins";
                    let prior = store.get_kv(SKILL_VISIBILITY).storage_err()?;
                    let visible = prior.clone().and_then(super::decode_product_setting_entry);
                    let revision = visible.as_ref().map(|entry| entry.2);
                    let wanted = pick_u64(&[input, payload], &["expected_visibility_revision"]);
                    if wanted != revision {
                        return Err(revision_conflict(
                            SKILL_VISIBILITY,
                            wanted.unwrap_or(0),
                            revision.unwrap_or(0),
                        ));
                    }
                    let next = next_skill_revision(
                        prior.as_ref().and_then(|v| v["revision"].as_u64()).unwrap_or(0),
                    )?;
                    let mut setting =
                        json!({"__nola_setting":true,"deleted":restoring,"updated_at_ms":ts,"revision":next});
                    let result = if restoring {
                        if let Some(expected) = input
                            .val_any(&["expected_revisions", "expectedRevisions"])
                            .and_then(Value::as_object)
                        {
                            for (key, rev) in expected {
                                batch.checked(key, Some(rev.as_u64().unwrap_or(0)), true)?;
                            }
                        }
                        let ids: Vec<_> = batch
                            .current
                            .iter()
                            .filter(|(_, v)| v["source"] == "built_in")
                            .map(|(k, _)| k.clone())
                            .collect();
                        for key in ids {
                            editors.push(batch.toggle(&key, None, SkillAction::Restore, ts)?);
                        }
                        None
                    } else {
                        let key = id()?;
                        if batch.checked(key, expected, false)?["source"] != "built_in" {
                            return Err(("invalid_argument", format!("not a built-in skill: {key}")));
                        }
                        let mut hidden = visible.map(|entry| entry.0).unwrap_or(Value::Null);
                        if let Some(raw) = hidden.as_str() {
                            hidden = serde_json::from_str(raw)
                                .map_err(|_| ("invalid_argument", "invalid skill visibility".into()))?;
                        }
                        let mut ids: std::collections::BTreeSet<String> = if hidden.is_null() {
                            Default::default()
                        } else {
                            serde_json::from_value(hidden["ids"].take())
                                .map_err(|_| ("invalid_argument", "invalid hidden skill ids".into()))?
                        };
                        ids.insert(key.into());
                        let val = json!({"schemaVersion":1,"ids":ids});
                        setting["value_json"] = json!(val.to_string());
                        setting["value"] = val;
                        Some(batch.toggle(key, expected, SkillAction::Enable(false), ts)?)
                    };
                    visibility = Some((prior, setting));
                    result
                }
                "apply_changes" => {
                    if let Some(commands) = input.arr_any(&["commands"]) {
                        for command in commands {
                            let key = command.req_str_non_empty(
                                &["id", "name"],
                                "invalid_argument",
                                "missing skill id",
                            )?;
                            let enabled = command
                                .bool_any(&["enabled"])
                                .ok_or(("invalid_argument", "missing enabled".into()))?;
                            editors.push(batch.toggle(
                                key,
                                command.u64_any(&["expected_revision", "expectedRevision"]),
                                SkillAction::Enable(enabled),
                                command.i64_any(&["updated_at_ms", "updatedAtMs"]).unwrap_or(ts),
                            )?);
                        }
                    } else {
                        for entry in input.arr_any(&["upserts", "changes"]).into_iter().flatten() {
                            let key = entry
                                .str_any(&["id", "name"])
                                .filter(|v| !v.trim().is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(new_id);
                            if batch.current.get(&key).is_some_and(|r| !r["deleted_at_ms"].is_null()) {
                                return Err(("conflict", format!("skill '{key}' was deleted")));
                            }
                            batch.stage(
                                &key,
                                canonical_skill_editor_envelope(entry, Some(&key), 1)["record"].take(),
                                ts,
                            )?;
                        }
                        for key in input.arr_any(&["deletes"]).into_iter().flatten() {
                            batch.toggle(
                                key.as_str().ok_or(("invalid_argument", "missing skill id".into()))?,
                                None,
                                SkillAction::Delete,
                                ts,
                            )?;
                        }
                        applied_count = Some(batch.seen.len());
                    }
                    None
                }
                _ => {
                    let deleting = op != "set_enabled_checked";
                    let enabled = !deleting
                        && pick_bool(&[input, payload], &["enabled"])
                            .ok_or(("invalid_argument", "missing enabled".into()))?;
                    let editor = batch.toggle(
                        id()?,
                        expected,
                        if deleting { SkillAction::Delete } else { SkillAction::Enable(enabled) },
                        ts,
                    )?;
                    Some(if deleting { json!(true) } else { editor })
                }
            };
            batch.commit(store, visibility)?;
            Ok(if let Some(applied) = applied_count {
                json!({"ok":true,"applied":applied,"revision":batch.revision+u64::from(!batch.writes.is_empty())})
            } else {
                single.unwrap_or(Value::Array(editors))
            })
        }
        ("skill", "github_search") => {
            let input = payload.get("input").unwrap_or(payload);
            let query = pick_str_non_empty(&[input, payload, args], &["query", "q"])
                .ok_or(("invalid_argument", "missing 'query'".into()))?;
            let limit = pick_u64(&[input, payload, args], &["limit"]).map(|n| n as usize);
            github_skills_search(store, query, limit)
        }
        ("skill", "github_install") => {
            let input = payload.get("input").unwrap_or(payload);
            let source = pick_str_non_empty(&[input, payload, args], &["source", "repo", "url"])
                .ok_or(("invalid_source", "missing 'source'".into()))?;
            let skill_path = pick_str(&[input, payload, args], &["skill_path", "skillPath"]);
            let git_ref = pick_str(&[input, payload, args], &["ref", "branch"]);
            let name = pick_str(&[input, payload, args], &["name"]);
            github_skills_install(store, suite, source, skill_path, git_ref, name)
        }

        // --- Memory Domain ---
        ("memory", "list" | "recall" | "search" | "query") => {
            let input = payload.get("input").unwrap_or(payload);
            let q = pick_str(&[input, payload, args], &["query"])
                .unwrap_or("");
            let ns = pick_str(&[input, payload, args], &["namespace"]);
            let limit = pick_u64(&[input, payload, args], &["limit"])
                .unwrap_or(100) as usize;
            let rows = if op == "list" {
                crate::memory_control::rows(store, q, ns, limit)
            } else {
                nola_modules::memory::public_recall(store, q, ns, limit)
                    .map(|records| records.into_iter().map(|r| (r.item, Some(r.meta))).collect())
            }.storage_err()?;
            let records: Vec<_> = rows.iter().map(crate::memory_control::envelope).collect();
            let items: Vec<_> = rows.into_iter().map(|r| r.0).collect();
            Ok(json!({"items": items, "records": records, "memories": records}))
        }
        ("memory", "get") => {
            let id = pick_str(&[payload, args], &["id"])
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            Ok(store.memory_row(id).storage_err()?.as_ref().map(crate::memory_control::envelope).unwrap_or(Value::Null))
        }
        ("memory", "commit" | "save" | "upsert" | "update_if_revision") => {
            let row = crate::memory_control::edit(store, op, payload, args, None)?;
            Ok(crate::memory_control::envelope(&row))
        }
        ("memory", "replace") => crate::memory_control::replace(store, payload),
        ("memory", "delete") => {
            let id = pick_str(&[payload, args], &["id"])
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            crate::memory_control::delete(store, id, &[payload, args])?;
            Ok(json!({"deleted": id, "ok": true}))
        }

        // --- MCP Domain ---
        ("mcp", "list" | "get") => {
            let rows = effective_mcp_records(store, &suite.workspace_root).storage_err()?;
            if op == "get" {
                let id = pick_str_non_empty(&[payload, args], &["id", "server_id"])
                    .ok_or(("invalid_argument", "missing 'id'".into()))?;
                return Ok(rows.iter().find(|r| r.config.id == id).map(mcp_snapshot).unwrap_or(Value::Null));
            }
            let servers: Vec<_> = rows.iter().map(mcp_snapshot).collect();
            Ok(json!({"kind":"mcp", "items":servers, "servers":servers}))
        }
        ("mcp", "create" | "configure" | "update" | "update_checked" | "upsert" | "delete_checked" | "delete") => {
            let input = payload.get("input").unwrap_or(payload);
            let expected = pick_u64(&[payload, input, args], &["expected_revision", "__envelope_expected_revision"]);
            let id = pick_str_non_empty(&[payload, input, args], &["id", "server_id"]);
            crate::mcp_control::mutate(store, suite, op, payload, id, expected)
        }

        // --- DataSource Domain ---
        ("data_source", "list") => {
            let items: Vec<Value> = suite
                .list_records::<Value>("data_source")
                .storage_err()?
                .into_iter()
                .filter(|r| r.get("deleted_at_ms").is_none_or(|v| v.is_null()))
                .map(|r| canonicalize_data_source_record(r, None))
                .collect();
            Ok(json!({"kind": "data_source", "items": items}))
        }
        ("data_source", "list_usage") => {
            let limit = pick_u64(&[payload, args], &["limit"])
                .unwrap_or(200) as usize;
            let source_filter = pick_str(&[payload, args], &["source_id"]);
            let mut items: Vec<Value> = suite
                .list_records("data_source_usage")
                .storage_err()?;
            if let Some(sf) = source_filter {
                items.retain(|item| item.str_any(&["source_id"]) == Some(sf));
            }
            items.sort_by(|a, b| {
                let ta = a.i64_any(&["used_at_ms"]).unwrap_or(0);
                let tb = b.i64_any(&["used_at_ms"]).unwrap_or(0);
                tb.cmp(&ta)
            });
            items.truncate(limit);
            Ok(json!({"kind": "data_source_usage", "items": items, "usage": items}))
        }
        ("data_source", "get") => {
            let id = payload.val_any(&["id", "data_source_id"])
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            let found = suite
                .get_record::<Value>("data_source", id)
                .storage_err()?
                .filter(|r| r.get("deleted_at_ms").is_none_or(|v| v.is_null()))
                .map(|r| canonicalize_data_source_record(r, Some(id)));
            Ok(found.unwrap_or(Value::Null))
        }
        ("data_source", "create_draft" | "create" | "update_configuration" | "update"
            | "request_validation" | "record_validation" | "set_default_enabled"
            | "request_refresh" | "record_read" | "delete") => {
            mutate_source(store, op, payload, args, |_| Ok(()))
        }
        ("data_source", "get_conversation_override") => {
            let input = payload.get("input").unwrap_or(payload);
            let conv_id = pick_str(&[input, args], &["conversation_id"])
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let ds_id = input
                .get("source_id")
                .or_else(|| input.get("data_source_id"))
                .or_else(|| input.get("id"))
                .or_else(|| args.get("source_id"))
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'source_id'".into()))?;
            let val = store
                .get_kv(&format!("ds_override:{conv_id}:{ds_id}"))
                .storage_err()?
                .unwrap_or_else(|| json!("inherit"));
            Ok(json!(nola_modules::source_access::canonical_override(&val).unwrap_or("disabled")))
        }
        ("data_source", "set_conversation_override") => {
            let input = payload.get("input").unwrap_or(payload);
            let conv_id = pick_str(&[input, args], &["conversation_id"])
                .filter(|s| !s.trim().is_empty())
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let ds_id = input
                .get("source_id")
                .or_else(|| input.get("data_source_id"))
                .or_else(|| input.get("id"))
                .or_else(|| args.get("source_id"))
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'source_id'".into()))?;
            let override_val = input
                .get("value")
                .or_else(|| input.get("override"))
                .or_else(|| input.get("enabled"))
                .cloned()
                .unwrap_or_else(|| json!("inherit"));
            nola_modules::source_access::set_conversation_override(store, conv_id, ds_id, &override_val)?;
            Ok(json!(true))
        }
        ("data_source", "record_usage") => {
            let input = payload.get("input").unwrap_or(payload);
            let id = input.str_any(&["id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let source_id = input.str_or(&["source_id", "data_source_id"], "default");
            let source_title = input.str_any(&["source_title"])
                .unwrap_or(source_id);
            let consumer = input.str_or(&["consumer"], "chat");
            let purpose = input.str_or(&["purpose", "summary"], "conversation_context");
            let conv_id = pick_str(&[input, args], &["conversation_id"])
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let disclosed = input
                .get("disclosed_to_cloud")
                .cloned()
                .unwrap_or(Value::Null);
            let metadata = input
                .get("metadata")
                .cloned()
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({}));
            let used_at_ms = input.i64_any(&["used_at_ms"])
                .unwrap_or_else(now_ms);
            let record = json!({
                "id": id,
                "source_id": source_id,
                "source_title": source_title,
                "consumer": consumer,
                "purpose": purpose,
                "conversation_id": conv_id,
                "disclosed_to_cloud": disclosed,
                "metadata": metadata,
                "used_at_ms": used_at_ms,
                "summary": input.str_any(&["summary"]).unwrap_or(purpose)
            });
            suite
                .upsert_record("data_source_usage", &id, &record)
                .storage_err()?;
            Ok(json!(true))
        }
        ("data_source", "resolve_for_conversation") => {
            let input = payload.get("input").unwrap_or(payload);
            let conv_id = pick_str(&[payload, input, args], &["conversation_id"]);
            let now = pick_i64(&[payload, input], &["now_ms"])
                .unwrap_or_else(now_ms);
            let access = super::SourceAccess::load(
                store,
                conv_id,
                input["discloses_to_cloud"].as_bool().unwrap_or(false),
            )?;
            let mut selections = Vec::new();
            for rec in suite.list_records::<Value>("data_source").storage_err()? {
                if !rec["deleted_at_ms"].is_null() { continue; }
                let (disabled_reason, selectable) = access.selection(&rec)?;
                let rs = &rec["read_state"];
                let policy = &rec["freshness_policy"];
                let age = policy["maximum_age_minutes"].as_i64().unwrap_or(60);
                let stale = rs["observed_at_ms"].as_i64().is_some_and(|observed| {
                    age > 0 && now.saturating_sub(observed) > age.saturating_mul(60_000)
                });
                let (usable, should_refresh, reason) = if let Some(reason) = disabled_reason {
                    (false, false, match reason {
                        "authorization_unavailable" | "disabled_for_conversation" => reason,
                        _ => "disabled_by_default",
                    })
                } else if rec["lifecycle"] != "ready" {
                    (false, false, "lifecycle_not_ready")
                } else if !nola_modules::source_access::source_validation_ready(&rec) || rec["validation"].is_null() {
                    (false, false, "validation_unavailable")
                } else {
                    match rs.str_or(&["status"], "never_read") {
                        "pending" => (false, false, "read_pending"),
                        "never_read" => (false, true, "refresh_required"),
                        "ready" | "empty" if stale && policy["allow_stale_fallback"] == false =>
                            (false, true, "refresh_required"),
                        "ready" => (true, stale, "ready"),
                        "empty" => (true, stale, "ready_empty"),
                        _ => (false, true, "read_unavailable"),
                    }
                };
                selections.push(json!({
                    "source_id": rec["id"],
                    "source_revision": rec["revision"].as_i64().unwrap_or(1).max(1),
                    "enabled": disabled_reason.is_none(),
                    "can_select": selectable,
                    "policy_reason": disabled_reason,
                    "usable": usable,
                    "should_refresh": should_refresh,
                    "reason": reason,
                    "content_reference": usable.then_some(&rs["content_reference"]),
                    "observed_at_ms": usable.then_some(rs["observed_at_ms"].as_i64()).flatten(),
                    "schema_version": usable.then_some(rs["schema_version"].as_i64()).flatten()
                }));
            }
            Ok(Value::Array(selections))
        }
        ("data_source", "resolve_sources") => {
            let input = payload.get("input").unwrap_or(payload);
            let conv_id = pick_str(&[input, args], &["conversation_id"]);
            let access = super::SourceAccess::load(
                store,
                conv_id,
                input["discloses_to_cloud"].as_bool().unwrap_or(false),
            )?;
            let all: Vec<Value> = suite
                .list_records("data_source")
                .storage_err()?;
            let mut resolved = Vec::new();
            for mut rec in all {
                if rec.get("deleted_at_ms").is_some_and(|v| !v.is_null()) {
                    continue;
                }
                let effective = access.disabled_reason(&rec)?.is_none();
                if let Some(obj) = rec.as_object_mut() {
                    obj.insert("effective_enabled".into(), json!(effective));
                }
                resolved.push(rec);
            }
            Ok(json!({
                "conversation_id": conv_id,
                "sources": resolved,
                "items": resolved
            }))
        }
        // --- Automation Domain ---
        ("automation", "definition") => {
            let (sub_op, sub_payload) = extract_sub_command(payload);
            dispatch_automation_definition(suite, sub_op, sub_payload, args)
        }
        ("automation", "run") => {
            let (sub_op, sub_payload) = extract_sub_command(payload);
            dispatch_automation_run(suite, sub_op, sub_payload, args)
        }
        (
            "automation",
            "list" | "get" | "create" | "upsert" | "update" | "update_if_revision" | "reconcile"
            | "pause" | "resume" | "delete" | "authorize" | "approve_script",
        ) => dispatch_automation_definition(suite, op, payload, args),
        (
            "automation",
            "enqueue" | "claim" | "heartbeat" | "complete" | "fail" | "retry" | "load",
        ) => dispatch_automation_run(suite, op, payload, args),

        _ => Err((
            "unsupported_command",
            format!("unsupported {domain} operation '{op}'"),
        )),
    }
}

fn dispatch_automation_definition(
    suite: &ModulesSuite,
    op: &str,
    payload: &Value,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    use crate::automation_definition::{self, Change};
    use crate::json_args::pick_val;
    let input = payload.get("input").unwrap_or(payload);
    let record = input.val_any(&["definition", "record"]).unwrap_or(input);
    let layers = [input, payload, args];
    let id = pick_str_non_empty(&[input, record, payload, args], &["id", "definition_id"]);
    let expected = pick_val(&layers, &["expected_revision", "expectedRevision"]);
    let store = &suite.store;
    let change = match op {
        "list" => {
            let items: Vec<Value> = suite.list_records("automation").storage_err()?;
            return Ok(json!({"kind": "automation", "items": items, "definitions": items}));
        }
        "get" => {
            let id = id.ok_or(("invalid_argument", "missing 'id'".into()))?;
            return Ok(suite.get_record::<Value>("automation", id).storage_err()?.unwrap_or(Value::Null));
        }
        "reconcile" => return automation_definition::reconcile(store, &layers),
        "create" => Change::Create(record),
        "upsert" => Change::Replace(record),
        "update" | "update_if_revision" => Change::Patch(record),
        "authorize" | "approve_script" => Change::Approve {
            script: op == "approve_script",
            enable: false,
            confirmed: pick_bool(&layers, &["confirmSafety", "confirm_safety"]) == Some(true),
            capabilities: pick_val(&layers, &["approvedCapabilities", "approved_capabilities"]),
        },
        "pause" | "resume" => Change::Enable(op == "resume"),
        "delete" => Change::Delete,
        _ => return Err(("unsupported_command", format!("unsupported automation definition operation '{op}'"))),
    };
    let result = automation_definition::apply(store, id, expected, change)?;
    if matches!(op, "pause" | "resume") {
        return Ok(json!({"ok":true, "id":id, "enabled":op == "resume", "record":result}));
    }
    Ok(result)
}

fn dispatch_automation_run(
    suite: &ModulesSuite,
    op: &str,
    payload: &Value,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = payload.get("input").unwrap_or(payload);
    match op {
        "enqueue" => {
            let automation_id = input.str_or(&["automation_id"], "");
            let occurrence_key = input.str_or(&["occurrence_key"], "");
            let id = input.str_any(&["run_id", "id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let record = suite
                .store
                .with_write_tx(|tx| {
                    if !automation_id.is_empty() && !occurrence_key.is_empty() {
                        if let Some(existing) =
                            tx.automation_occurrence(automation_id, occurrence_key)?
                        {
                            return Ok(Some(existing));
                        }
                    }
                    if tx
                        .get_module_record::<Value>("automation_run", &id)?
                        .is_some()
                    {
                        return Ok(None);
                    }
                    let definition = tx.get_module_record::<Value>("automation", automation_id)?;
                    let def_rev = input["definition_revision"]
                        .as_i64()
                        .or_else(|| definition.as_ref().and_then(|d| d["revision"].as_i64()))
                        .unwrap_or(1);
                    let ts = input.i64_any(&["created_at_ms"])
                        .unwrap_or_else(now_ms);
                    let mut rec = input.clone();
                    if let Some(obj) = rec.as_object_mut() {
                        obj.remove("receipt");
                        obj.insert("id".into(), json!(id));
                        obj.insert("definition_revision".into(), json!(def_rev));
                        obj.entry("status".to_string())
                            .or_insert_with(|| json!("queued"));
                        obj.entry("attempt".to_string()).or_insert_with(|| json!(0));
                        obj.entry("created_at_ms".to_string())
                            .or_insert_with(|| json!(ts));
                        obj.entry("updated_at_ms".to_string())
                            .or_insert_with(|| json!(ts));
                    }
                    tx.put_module_record("automation_run", &id, &rec)?;
                    Ok(Some(rec))
                })
                .storage_err()?;
            record.ok_or((
                "conflict",
                "Run ID belongs to an existing occurrence".into(),
            ))
        }
        "claim" => {
            let worker_id = input.str_or(&["worker_id"], "local-worker");
            let lease_token = input.str_any(&["lease_token"])
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let now = input.i64_any(&["now_ms"])
                .unwrap_or_else(now_ms);
            let lease_until = input.i64_any(&["lease_until_ms"])
                .unwrap_or_else(|| now.saturating_add(60_000));
            if lease_until <= now || lease_token.is_empty() {
                return Ok(json!(false));
            }
            let target_id = input
                .get("run_id")
                .or_else(|| input.get("id"))
                .or_else(|| payload.get("id"))
                .and_then(|v| v.as_str());
            suite
                .store
                .with_write_tx(|tx| {
                    let Some(mut rec) = tx.next_queued_automation(target_id, now)? else {
                        return Ok(json!(false));
                    };
                    let rid = rec.str_or(&["id"], "")
                        .to_string();
                    let attempt = rec["attempt"].as_i64().unwrap_or(0).saturating_add(1);
                    if let Some(obj) = rec.as_object_mut() {
                        obj.insert("status".into(), json!("running"));
                        obj.insert("attempt".into(), json!(attempt));
                        obj.insert("worker_id".into(), json!(worker_id));
                        obj.insert("lease_token".into(), json!(lease_token));
                        obj.insert("lease_until_ms".into(), json!(lease_until));
                        obj.entry("started_at_ms".to_string())
                            .or_insert_with(|| json!(now));
                        obj.insert("updated_at_ms".into(), json!(now));
                    }
                    tx.put_module_record("automation_run", &rid, &rec)?;
                    Ok(json!(true))
                })
                .storage_err()
        }
        "heartbeat" | "complete" | "fail" | "retry" => {
            let id = input
                .get("run_id")
                .or_else(|| input.get("id"))
                .or_else(|| payload.get("id"))
                .or_else(|| args.get("id"))
                .and_then(Value::as_str)
                .ok_or(("invalid_argument", "missing 'id'".into()))?;
            let Some(token) = input["lease_token"]
                .as_str()
                .filter(|token| !token.is_empty())
            else {
                return Ok(json!(false));
            };
            let timestamp_field = match op {
                "retry" => "updated_at_ms",
                "heartbeat" => "now_ms",
                _ => "finished_at_ms",
            };
            let timestamp = input
                .get(timestamp_field)
                .or_else(|| input.get("now_ms"))
                .and_then(Value::as_i64)
                .unwrap_or_else(now_ms);
            let updated = suite
                .store
                .update_module_record("automation_run", id, |rec: &mut Value| {
                    if rec["status"] != "running"
                        || rec["lease_token"].as_str() != Some(token)
                        || rec["lease_until_ms"]
                            .as_i64()
                            .is_none_or(|end| timestamp > end)
                    {
                        return false;
                    }
                    if op == "heartbeat" {
                        let next = input["lease_until_ms"]
                            .as_i64()
                            .unwrap_or_else(|| timestamp.saturating_add(60_000));
                        if next <= timestamp {
                            return false;
                        }
                        rec["lease_until_ms"] =
                            json!(next.max(rec["lease_until_ms"].as_i64().unwrap_or(next)));
                    } else {
                        rec["lease_until_ms"] = Value::Null;
                        rec["lease_token"] = Value::Null;
                        if let Some(error) = input.get("error_json") {
                            rec["error_json"] = error.clone();
                        }
                        if op == "retry" {
                            rec["status"] = json!("queued");
                            rec["worker_id"] = Value::Null;
                            if let Some(next) = input.get("next_retry_at_ms") {
                                rec["next_retry_at_ms"] = next.clone();
                            }
                        } else {
                            rec["status"] = json!(if op == "complete" {
                                "succeeded"
                            } else {
                                "failed"
                            });
                            rec["finished_at_ms"] = json!(timestamp);
                            if let Some(result) = input.get("result_json") {
                                rec["result_json"] = result.clone();
                            }
                        }
                    }
                    rec["updated_at_ms"] = json!(timestamp);
                    true
                })
                .storage_err()?;
            Ok(json!(updated.is_some()))
        }
        "load" | "get" => {
            let id = input
                .get("run_id")
                .or_else(|| input.get("id"))
                .or_else(|| payload.get("run_id"))
                .or_else(|| payload.get("id"))
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
            let found = suite
                .get_record::<Value>("automation_run", id)
                .storage_err()?;
            Ok(found.unwrap_or(Value::Null))
        }
        "list" => {
            let filter_auto = pick_str(&[input, payload], &["automation_id"]);
            let limit = pick_u64(&[input, payload], &["limit"]).unwrap_or(200);
            suite.store.automation_runs(filter_auto, limit).map(Value::Array).storage_err()
        }
        "delete" => {
            let id = input
                .get("run_id")
                .or_else(|| input.get("id"))
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_str())
                .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
            let deleted = suite
                .delete_record("automation_run", id)
                .storage_err()?;
            Ok(json!({"ok": true, "deleted": deleted, "id": id}))
        }
        other => Err((
            "unsupported_command",
            format!("unsupported automation run operation '{other}'"),
        )),
    }
}
