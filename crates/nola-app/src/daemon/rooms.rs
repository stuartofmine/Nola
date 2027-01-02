// SPDX-License-Identifier: AGPL-3.0-only
//! Agent rooms, peer directory, role templates and expert templates.

use nola_modules::expert_roles::{built_in_role_templates, role_templates};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{new_id, now_ms, AgentRoom, Session};
use serde_json::{json, Value};

use crate::json_args::{
    pick_bool, pick_i64, pick_str, pick_str_non_empty, pick_u64, pick_val, JsonValueExt, KvExt,
    StorageErrExt,
};
use super::context::build_conversation_projection_response;
use super::{extract_sub_command, get_session_case_insensitive};

type RoomResult = Result<Value, (&'static str, String)>;

fn ensure_default_experts_seeded(store: &Store) -> Result<(), nola_store::StoreError> {
    const KEY: &str = "default_experts_seeded_v1";
    if store.get_kv(KEY)? == Some(json!(true)) { return Ok(()); }
    store.with_write_tx(|tx| {
        if tx.get_kv(KEY)? == Some(json!(true)) { return Ok(()); }
        if tx.list_module_record_ids("expert_peer")?.is_empty() {
            let ts = now_ms();
            // Lists show the newest first, so the first template goes in last.
            for t in role_templates().iter().rev() {
                let id = match t.str_or(&["role_id"], "") {
                    "code_writer" => "33333333-3333-4333-8333-333333333301",
                    "architect" => "33333333-3333-4333-8333-333333333302",
                    "researcher" => "33333333-3333-4333-8333-333333333303",
                    "writer" => "33333333-3333-4333-8333-333333333304",
                    _ => continue,
                };
                let tools = &t["tool_pack"]["tools"];
                tx.put_module_record("expert_peer", id, &json!({
                    "id": id, "role": t["role_id"], "name": t["name"]["en"], "description": t["description"]["en"],
                    "availability": "active", "revision": 1, "created_at_ms": ts, "updated_at_ms": ts,
                    "system_prompt": t["prompt"], "allowed_tools": tools,
                    "defaults": {"roleTemplateId": t["id"], "systemPrompt": t["prompt"], "allowedTools": tools}
                }))?;
            }
            tx.set_kv("agent_directory_revision", &json!(1))?;
        }
        tx.set_kv(KEY, &json!(true))
    })
}

/// Built-in experts are saved in English, because no client is known when they are
/// created. Add the translations of every text the user has not changed, for display
/// only: mentions and edits keep using the saved name.
fn localize_builtin_experts(experts: &mut [Value]) {
    let roles = built_in_role_templates();
    for expert in experts {
        // The terminal makes an expert of a role when it is called for the first time.
        let word = expert["id"].as_str().and_then(|id| id.strip_prefix("builtin-"));
        let Some(role) = roles.iter().find(|role| expert.pointer("/defaults/roleTemplateId") == Some(&role["template_id"]) || word == role["id"].as_str()) else { continue };
        let localized: serde_json::Map<_, _> = ["name", "description"].into_iter()
            .filter(|field| expert[*field] == role[*field])
            .map(|field| (field.to_owned(), role["localized"][field].clone())).collect();
        if !localized.is_empty() { expert["localized"] = Value::Object(localized); }
    }
}

pub(crate) fn directory_records(store: &Store, suite: &ModulesSuite, web: bool) -> Result<(Vec<AgentRoom>, Vec<Value>), (&'static str, String)> {
    ensure_default_experts_seeded(store).storage_err()?;
    let mut experts: Vec<Value> = suite.list_records("expert_peer").storage_err()?;
    crate::model_control::routing::mark_expert_models(store, &mut experts, web);
    localize_builtin_experts(&mut experts);
    for expert in &mut experts {
        expert["color"] = json!(nola_types::identity_color::identity_color(expert["color"].as_str(), expert.str_or(&["id"], "")));
    }
    Ok((suite.list_records("agent_room").storage_err()?, experts))
}

pub(crate) fn canonical_agent_directory_payload(store: &Store, suite: &ModulesSuite) -> RoomResult {
    let (rooms, experts) = directory_records(store, suite, false)?;
    let dir_rev = store.get_kv("agent_directory_revision").storage_err()?.and_then(|v| v.as_i64()).unwrap_or(0);
    let agents: Vec<Value> = experts.iter().map(|exp| json!({
        "id": exp.str_or(&["id"], ""), "name": exp.str_or(&["name"], "Expert"),
        "revision": exp.i64_any(&["revision"]).unwrap_or(1), "availability": exp.str_or(&["availability"], "active"),
        "defaults": exp.get("defaults").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({})),
        "description": exp.str_or(&["description"], ""), "color": exp["color"], "localized": exp["localized"],
    })).collect();
    Ok(json!({
        "revision": dir_rev, "agents": agents, "rooms": rooms, "entries": rooms,
        "experts": experts, "role_templates": built_in_role_templates()
    }))
}

fn canonical_role_template_catalog() -> Value {
    json!({
        "version": 1,
        "features": {
            "reasoning_effort": true, "explicit_generation_reasoning": true, "rejoin": true,
            "main_agent_delegation": true, "inline_expert_mentions": true, "external_expert_executors": true
        },
        "templates": role_templates(),
        "available_tools": ["web_search", "web_fetch", "read_file", "edit_file", "write_file", "grep", "codebase_search", "git", "bash", "memory_search", "skill_load"],
        "role_templates": built_in_role_templates()
    })
}

fn read_roster(tx: &nola_store::StoreTx<'_>, room: &str) -> Result<Vec<Value>, nola_store::StoreError> {
    Ok(tx.get_kv(&format!("room_participants:{room}"))?.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

fn write_roster(tx: &nola_store::StoreTx<'_>, room: &AgentRoom, roster: Vec<Value>, revision: i64) -> Result<(), nola_store::StoreError> {
    tx.put_module_record("agent_room", &room.id, room)?;
    tx.set_kv(&format!("room_participants:{}", room.id), &Value::Array(roster))?;
    tx.set_kv(&format!("room_revision:{}", room.id), &json!(revision + 1))
}

fn reconcile_room_roster_tx(
    tx: &nola_store::StoreTx<'_>,
    room: &mut AgentRoom,
    desired_expert_ids: &[String],
    ts: i64,
) -> Result<(), nola_store::StoreError> {
    let revision = tx.get_kv(&format!("room_revision:{}", room.id))?.and_then(|v| v.as_i64()).unwrap_or(0);
    let mut members: Vec<Value> = read_roster(tx, &room.id)?
        .into_iter()
        .filter(|entry| entry.is_object())
        .collect();
    for p in &mut members {
        let keep = p["agent_id"].as_str().is_some_and(|aid| desired_expert_ids.iter().any(|d| d == aid));
        if !keep {
            p["active"] = json!(false);
        }
    }
    let mut normalized_ids: Vec<String> = Vec::new();
    for raw_target in desired_expert_ids {
        let target = raw_target.trim();
        if target.is_empty() || normalized_ids.iter().any(|x| x == target) {
            continue;
        }
        normalized_ids.push(target.to_string());
        if members.iter().any(|p| p["agent_id"] == target && p["active"] == true) {
            continue;
        }
        if let Some(ex) = tx.get_module_record::<Value>("expert_peer", target)? {
            let rev = ex.i64_any(&["revision"]).unwrap_or(1);
            let (pid, cid, name) = (new_id(), new_id(), ex.str_or(&["name"], "Expert"));
            tx.upsert_session(&Session {
                id: cid.clone(),
                title: name.into(),
                workspace_root: room.workspace_root.clone(),
                model_connection: None,
                model_id: None,
                created_at_ms: ts,
                updated_at_ms: ts,
            })?;
            tx.set_kv(
                &format!("conv_settings:{cid}"),
                &json!(json!({"agentRoomOwner": {"room_id": room.id, "participant_id": pid, "agent_id": target}}).to_string()),
            )?;
            members.insert(0, json!({
                "id": pid,
                "agent_id": target,
                "agent_revision": rev,
                "display_name": name,
                "description": ex.str_or(&["description"], ""),
                "context_conversation_id": cid,
                "active": true
            }));
        }
    }
    room.participant_expert_ids = normalized_ids;
    write_roster(tx, room, members, revision)
}

pub(crate) fn delete_expert_and_prune_rooms(store: &Store, id: &str) -> Result<bool, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        if !tx.delete_module_record("expert_peer", id)? { return Ok(false); }
        for rid in tx.list_module_record_ids("agent_room")? {
            let Some(mut room) = tx.get_module_record::<AgentRoom>("agent_room", &rid)? else { continue };
            if !room.participant_expert_ids.iter().any(|x| x == id) { continue; }
            let mut participants = read_roster(tx, &rid)?;
            for p in participants.iter_mut().filter(|p| p["agent_id"] == id) { p["active"] = json!(false); }
            room.participant_expert_ids.retain(|x| x != id);
            room.updated_at_ms = now_ms();
            let rev = tx.get_kv(&format!("room_revision:{rid}"))?.and_then(|v| v.as_i64()).unwrap_or(1);
            write_roster(tx, &room, participants, rev)?;
        }
        let rev = tx.get_kv("agent_directory_revision")?.and_then(|v| v.as_i64()).unwrap_or(0);
        tx.set_kv("agent_directory_revision", &json!(rev + 1))?;
        Ok(true)
    })
}

fn room_revision(store: &Store, room_id: &str) -> i64 {
    store.kv_opt(&format!("room_revision:{room_id}")).and_then(|v| v.as_i64()).unwrap_or(1).max(1)
}

fn bump_room_revision(store: &Store, room_id: &str) -> i64 {
    let next = store.kv_opt(&format!("room_revision:{room_id}")).and_then(|v| v.as_i64()).unwrap_or(0) + 1;
    let _ = store.set_kv(&format!("room_revision:{room_id}"), &json!(next));
    next
}

fn load_room_participants(store: &Store, room: &AgentRoom) -> Vec<Value> { store.kv_arr(&format!("room_participants:{}", room.id)) }

fn load_all_room_participants(store: &Store, room: &AgentRoom) -> Vec<Value> {
    let mut parts = load_room_participants(store, room);
    parts.extend(store.kv_arr(&format!("room_historical_participants:{}", room.id)));
    parts
}

fn find_room_for_conversation(store: &Store, suite: &ModulesSuite, conv_id: &str, ignore_case: bool) -> Result<Option<AgentRoom>, (&'static str, String)> {
    if conv_id.is_empty() { return Ok(None); }
    let rooms: Vec<AgentRoom> = suite.list_records("agent_room").storage_err()?;
    let mapped_id = store.kv_str(&format!("conv_room:{conv_id}"));
    Ok(rooms.into_iter().find(|r| {
        let eq = |a: &str| if ignore_case { a.eq_ignore_ascii_case(conv_id) } else { a == conv_id };
        eq(&r.session_id) || eq(&r.id) || mapped_id.as_deref() == Some(r.id.as_str())
    }))
}

fn canonical_room_snapshot(store: &Store, room: &AgentRoom) -> Value {
    let mut participants = load_room_participants(store, room);
    for participant in &mut participants {
        let agent = participant.str_or(&["agent_id"], "");
        let chosen = store.get_module_record::<Value>("expert_peer", agent).ok().flatten();
        let color = nola_types::identity_color::identity_color(chosen.as_ref().and_then(|e| e["color"].as_str()), agent);
        participant["color"] = json!(color);
    }
    json!({
        "revision": room_revision(store, &room.id),
        "room": {
            "id": room.id, "title": room.name, "name": room.name, "session_id": room.session_id,
            "workspace_root": room.workspace_root, "participant_expert_ids": room.participant_expert_ids,
            "participants": participants,
            "created_at_ms": room.created_at_ms, "updated_at_ms": room.updated_at_ms
        }
    })
}

pub(crate) fn dispatch_agent_room_command(store: &Store, suite: &ModulesSuite, args: &Value) -> RoomResult {
    let (op, payload) = extract_sub_command(args);
    let input = payload.get("input").unwrap_or(payload);
    match op {
        "directory" => canonical_agent_directory_payload(store, suite),
        "list" | "list_rooms" => {
            if payload.get("limit").is_some() || payload.get("offset").is_some() {
                let (offset, limit) = (payload.u64_any(&["offset"]).unwrap_or(0) as usize, payload.u64_any(&["limit"]).unwrap_or(50) as usize);
                let rooms: Vec<AgentRoom> = suite.list_records("agent_room").storage_err()?;
                return Ok(Value::Array(rooms.iter().skip(offset).take(limit).map(|r| canonical_room_snapshot(store, r)).collect()));
            }
            canonical_agent_directory_payload(store, suite)
        }
        "for_conversation" | "ensure_for_conversation" => {
            let conv_id = pick_str(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let existing = find_room_for_conversation(store, suite, conv_id, false)?;
            if op == "for_conversation" {
                let Some(found) = existing else { return Ok(Value::Null) };
                return Ok(json!({"conversation_id": conv_id, "room_id": found.id, "revision": room_revision(store, &found.id), "room": canonical_room_snapshot(store, &found)}));
            }
            let (room, rev, created) = if let Some(room) = existing {
                let rev = room_revision(store, &room.id);
                (room, rev, false)
            } else {
                let (ts, room_id) = (pick_i64(&[input, payload], &["at_ms"]).unwrap_or_else(now_ms), new_id());
                let room = AgentRoom {
                    id: room_id.clone(), name: input.str_or(&["name", "title"], "Conversation Room").to_string(),
                    workspace_root: suite.workspace_root.display().to_string(), participant_expert_ids: Vec::new(),
                    session_id: conv_id.to_string(), created_at_ms: ts, updated_at_ms: ts,
                };
                suite.upsert_record("agent_room", &room.id, &room).storage_err()?;
                let rev = bump_room_revision(store, &room.id);
                let _ = store.set_kv(&format!("conv_room:{conv_id}"), &json!(room_id));
                (room, rev, true)
            };
            Ok(json!({"ok": true, "created": created, "conversation_id": conv_id, "room_id": room.id, "revision": rev, "room": canonical_room_snapshot(store, &room)}))
        }
        "child_conversations" => {
            let conv_id = pick_str(&[input, args], &["conversation_id", "room_id"]).unwrap_or("");
            let (limit, offset) = (pick_u64(&[input, payload], &["limit"]).unwrap_or(30) as usize, pick_u64(&[input, payload], &["offset"]).unwrap_or(0) as usize);
            let mut all_children = Vec::new();
            let (room_id_val, room_rev_val) = if let Some(rm) = find_room_for_conversation(store, suite, conv_id, false)? {
                for p in load_all_room_participants(store, &rm) {
                    let cid = p.str_or(&["context_conversation_id"], "");
                    let active = p.bool_any(&["active"]).unwrap_or(false);
                    let sess = get_session_case_insensitive(store, cid).ok().flatten();
                    let lookup_id = sess.as_ref().map_or(cid, |s| s.id.as_str());
                    let title = p.str_any(&["display_name"]).or_else(|| sess.as_ref().map(|s| s.title.as_str())).unwrap_or("Expert");
                    all_children.push(json!({
                        "conversation_id": lookup_id,
                        "revision": store.get_kv(&crate::web_api::session_meta_key(lookup_id)).storage_err()?.and_then(|m| m["revision"].as_i64()),
                        "title": title, "participant_id": p.get("id").cloned().unwrap_or(Value::Null),
                        "agent_id": p.get("agent_id").cloned().unwrap_or(Value::Null), "agent_revision": p.get("agent_revision"),
                        "display_name": title, "is_current": active, "active": active,
                        "created_at_ms": sess.as_ref().map_or(rm.created_at_ms, |s| s.created_at_ms),
                        "updated_at_ms": sess.as_ref().map_or(rm.updated_at_ms, |s| s.updated_at_ms),
                        "message_count": crate::web_api::reconstruct_v2_messages(store, lookup_id).0.len()
                    }));
                }
                (json!(rm.id), json!(room_revision(store, &rm.id)))
            } else { (Value::Null, Value::Null) };
            let total = all_children.len();
            let page: Vec<Value> = all_children.into_iter().skip(offset).take(limit).collect();
            let has_more = offset + page.len() < total;
            Ok(json!({
                "version": 1, "conversation_id": conv_id, "room_id": room_id_val, "room_revision": room_rev_val,
                "children": page, "conversations": page, "items": page,
                "has_more": has_more, "next_offset": has_more.then_some((offset + page.len()) as i64)
            }))
        }
        "child_history" => {
            let parent_conv_id = pick_str(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let child_conv_id = pick_str(&[input, args], &["child_conversation_id"]).ok_or(("invalid_argument", "missing 'child_conversation_id'".into()))?;
            let rm = find_room_for_conversation(store, suite, parent_conv_id, true)?
                .ok_or(("not_found", format!("room for conversation '{parent_conv_id}' not found")))?;
            if !load_all_room_participants(store, &rm).iter().any(|p| p.str_any(&["context_conversation_id"]).is_some_and(|c| c.eq_ignore_ascii_case(child_conv_id))) {
                return Err(("not_found", format!("child conversation '{child_conv_id}' does not belong to room '{}'", rm.id)));
            }
            let child_sess = get_session_case_insensitive(store, child_conv_id).storage_err()?
                .ok_or(("not_found", format!("child conversation '{child_conv_id}' not found")))?;
            let window = build_conversation_projection_response(store, &child_sess, 0, Some(input.u64_any(&["limit"]).unwrap_or(50) as usize), input.i64_any(&["before_ordinal"]), true, args.str_non_empty(&["locale"]));
            Ok(json!({
                "version": 1, "conversation_id": parent_conv_id, "child_conversation_id": child_sess.id,
                "room_id": rm.id, "room_revision": room_revision(store, &rm.id),
                "source_owner": {"kind": "local"}, "window": window, "expert_exchanges": []
            }))
        }
        "configure_agent" | "create_expert" | "upsert_expert" => {
            let id_keys = if op == "configure_agent" { ["expert_id", "agent_id", "id"] } else { ["id", "expert_id", "agent_id"] };
            let id = [input, payload].into_iter().flat_map(|s| id_keys.iter().filter_map(move |k| s.get(k)))
                .find_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(new_id);
            let expert = suite.save_expert(&id, payload, "specialist")?;
            let mut resp = if op == "configure_agent" { canonical_agent_directory_payload(store, suite)? } else { json!({}) };
            resp["ok"] = json!(true);
            resp["expert"] = expert;
            Ok(resp)
        }
        "join" | "rejoin" | "deactivate" => {
            let rid = pick_str(&[input, payload, args], &["room_id", "id"]).ok_or(("invalid_argument", "missing room_id".into()))?;
            let target = pick_str(&[input, payload], if op == "deactivate" { &["participant_id", "expert_id", "agent_id"] } else { &["agent_id", "expert_id"] })
                .ok_or(("invalid_argument", "missing participant or agent".into()))?;
            let ts = pick_i64(&[input, payload], &["at_ms"]).unwrap_or_else(now_ms);
            let room = store.with_write_tx(|tx| {
                let Some(mut room) = tx.get_module_record::<AgentRoom>("agent_room", rid)? else {
                    return Ok(Err(("not_found", format!("agent_room '{rid}' not found"))));
                };
                let revision = tx.get_kv(&format!("room_revision:{rid}"))?.and_then(|v| v.as_i64()).unwrap_or(1);
                let conflict = |scope: String, expected: i64, actual: i64| ("revision_conflict", json!({"scope_id": scope, "expected_revision": expected, "actual_revision": actual}).to_string());
                if let Some(expected) = input.i64_any(&["expected_room_revision", "expected_revision"]) {
                    if expected != revision { return Ok(Err(conflict(format!("room:{rid}"), expected, revision))); }
                }
                let mut members = read_roster(tx, rid)?;
                if op == "deactivate" {
                    let Some(agent) = members.iter().find(|p| p["id"] == target || p["agent_id"] == target).and_then(|p| p["agent_id"].as_str()).map(str::to_owned) else {
                        return Ok(Err(("not_found", "participant not found".into())));
                    };
                    for p in members.iter_mut().filter(|p| p["id"] == target || p["agent_id"] == target) { p["active"] = json!(false); }
                    if !members.iter().any(|p| p["agent_id"] == agent && p["active"] == true) { room.participant_expert_ids.retain(|id| id != &agent); }
                } else {
                    let Some(ex) = tx.get_module_record::<Value>("expert_peer", target)? else {
                        return Ok(Err(("not_found", format!("expert '{target}' not found"))));
                    };
                    if !ex.str_or(&["availability"], "active").eq_ignore_ascii_case("active") {
                        return Ok(Err(("invalid_state", format!("expert '{target}' unavailable"))));
                    }
                    let rev = ex.i64_any(&["revision"]).unwrap_or(1);
                    if let Some(expected) = input.i64_any(&["expected_agent_revision", "agent_revision"]) {
                        if expected != rev { return Ok(Err(conflict(format!("agent:{target}"), expected, rev))); }
                    }
                    if op == "join" && members.iter().any(|p| p["agent_id"] == target && p["active"] == true) { return Ok(Ok(room)); }
                    if op == "rejoin" {
                        let key = format!("room_historical_participants:{rid}");
                        let mut history: Vec<Value> = tx.get_kv(&key)?.map(serde_json::from_value).transpose()?.unwrap_or_default();
                        members.retain_mut(|p| {
                            if p["agent_id"] != target { return true; }
                            p["active"] = json!(false);
                            history.insert(0, p.take());
                            false
                        });
                        tx.set_kv(&key, &Value::Array(history))?;
                    }
                    let (pid, cid, name) = (new_id(), new_id(), ex.str_or(&["name"], "Expert"));
                    tx.upsert_session(&Session {
                        id: cid.clone(), title: name.into(), workspace_root: room.workspace_root.clone(),
                        model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
                    })?;
                    tx.set_kv(&format!("conv_settings:{cid}"), &json!(json!({"agentRoomOwner": {"room_id": rid, "participant_id": pid, "agent_id": target}}).to_string()))?;
                    members.insert(0, json!({"id": pid, "agent_id": target, "agent_revision": rev, "display_name": name, "description": ex.str_or(&["description"], ""), "context_conversation_id": cid, "active": true}));
                    if !room.participant_expert_ids.iter().any(|id| id == target) { room.participant_expert_ids.push(target.into()); }
                }
                room.updated_at_ms = ts;
                write_roster(tx, &room, members, revision)?;
                Ok(Ok(room))
            }).storage_err()??;
            Ok(canonical_room_snapshot(store, &room))
        }
        "read" => {
            let room_id = pick_str(&[input, payload, args], &["room_id", "id"]).ok_or(("invalid_argument", "missing 'room_id'".into()))?;
            Ok(suite.get_record::<AgentRoom>("agent_room", room_id).storage_err()?.map(|r| canonical_room_snapshot(store, &r)).unwrap_or(Value::Null))
        }
        "list_role_templates" | "role_templates" => Ok(canonical_role_template_catalog()),
        "readable_templates" => readable_templates(suite),
        "list_experts" => {
            let (_, experts) = directory_records(store, suite, false)?;
            Ok(json!({"experts": experts, "role_templates": built_in_role_templates()}))
        }
        "get" | "get_room" => {
            let id = payload.req_str(&["id", "room_id"], "invalid_argument", "missing 'id'")?;
            Ok(serde_json::to_value(suite.get_record::<AgentRoom>("agent_room", id).storage_err()?).unwrap_or(Value::Null))
        }
        "create" | "create_room" | "upsert_room" => {
            let (ts, id) = (now_ms(), pick_str_non_empty(&[input, payload], &["id"]).map(str::to_owned).unwrap_or_else(new_id));
            let participant_expert_ids: Vec<String> = pick_val(&[input, payload], &["participant_expert_ids", "participantExpertIds"]).and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect()).unwrap_or_default();
            let mut room = AgentRoom {
                id: id.clone(), name: pick_str_non_empty(&[input, payload], &["name", "title"]).unwrap_or("Agent Room").to_string(),
                workspace_root: pick_str(&[input, payload], &["workspace_root"]).map(ToString::to_string).unwrap_or_else(|| suite.workspace_root.display().to_string()),
                participant_expert_ids: participant_expert_ids.clone(),
                session_id: pick_str(&[input, payload], &["session_id"]).map(ToString::to_string).unwrap_or_else(|| format!("room_{id}")),
                created_at_ms: ts, updated_at_ms: ts,
            };
            if participant_expert_ids.is_empty() {
                suite.upsert_record("agent_room", &room.id, &room).storage_err()?;
                let _ = bump_room_revision(store, &room.id);
            } else {
                store.with_write_tx(|tx| reconcile_room_roster_tx(tx, &mut room, &participant_expert_ids, ts)).storage_err()?;
            }
            Ok(canonical_room_snapshot(store, &room))
        }
        "update_room" => {
            let id = pick_str_non_empty(&[input, payload], &["id", "room_id", "roomId"]).ok_or(("invalid_argument", "missing room id".into()))?;
            let mut room = suite.get_record::<AgentRoom>("agent_room", id).storage_err()?.ok_or(("not_found", format!("room '{id}' not found")))?;
            if let Some(name) = pick_str(&[input, payload], &["name", "title"]) { room.name = name.to_string(); }
            if let Some(ws) = pick_str(&[input, payload], &["workspace_root"]) { room.workspace_root = ws.to_string(); }
            let mut participants_changed = false;
            let mut desired_participants = room.participant_expert_ids.clone();
            if let Some(arr) = pick_val(&[input, payload], &["participant_expert_ids", "participantExpertIds"]).and_then(Value::as_array) {
                let next: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect();
                if next != room.participant_expert_ids { desired_participants = next; participants_changed = true; }
            }
            let prev_session_id = room.session_id.clone();
            if pick_bool(&[input, payload], &["detach"]).unwrap_or(false) { room.session_id.clear(); }
            else if let Some(sv) = pick_val(&[input, payload], &["session_id", "conversation_id", "conversationId"]) {
                if sv.is_null() { room.session_id.clear(); } else if let Some(s) = sv.as_str() { room.session_id = s.trim().to_string(); }
            }
            if !prev_session_id.is_empty() && room.session_id != prev_session_id { let _ = store.delete_kv(&format!("conv_room:{prev_session_id}")); }
            if !room.session_id.is_empty() && room.session_id != prev_session_id { let _ = store.set_kv(&format!("conv_room:{}", room.session_id), &json!(room.id)); }
            let ts = now_ms();
            room.updated_at_ms = ts;
            if participants_changed {
                store.with_write_tx(|tx| reconcile_room_roster_tx(tx, &mut room, &desired_participants, ts)).storage_err()?;
            } else {
                suite.upsert_record("agent_room", id, &room).storage_err()?;
            }
            Ok(json!({"ok": true, "room": room}))
        }
        "delete_room" | "delete_expert" | "delete_agent" => {
            let keys: &[&str] = if op == "delete_room" { &["id", "room_id", "roomId"] } else { &["id", "expert_id", "agent_id"] };
            let id = pick_str_non_empty(&[input, payload], keys).ok_or(("invalid_argument", "missing 'id'".into()))?;
            let deleted = if op == "delete_room" {
                let existing = store.get_module_record::<AgentRoom>("agent_room", id).ok().flatten();
                let removed = suite.delete_record("agent_room", id).storage_err()?;
                if removed {
                    for k in [format!("room_participants:{id}"), format!("room_historical_participants:{id}"), format!("room_revision:{id}")] {
                        let _ = store.delete_kv(&k);
                    }
                    if let Some(sess_id) = existing.map(|r| r.session_id).filter(|s| !s.is_empty()) {
                        let _ = store.delete_kv(&format!("conv_room:{sess_id}"));
                    }
                }
                removed
            } else { delete_expert_and_prune_rooms(store, id).storage_err()? };
            Ok(json!({"ok": true, "deleted": deleted, "id": id}))
        }
        other => Err(("unsupported_command", format!("unsupported agent_room operation '{other}'"))),
    }
}

fn sanitize_template_record(raw: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["id", "name", "role", "description", "system_prompt", "suggested_tools", "revision", "builtin", "updated_at_ms"] {
        if let Some(v) = raw.get(key) { out.insert(key.to_string(), v.clone()); }
    }
    out.entry("revision").or_insert_with(|| json!(1));
    Value::Object(out)
}

fn readable_templates(suite: &ModulesSuite) -> RoomResult {
    let mut templates: Vec<Value> = built_in_role_templates().into_iter().map(|mut t| {
        t["revision"] = json!(1);
        t["builtin"] = json!(true);
        sanitize_template_record(&t)
    }).collect();
    templates.extend(suite.list_records::<Value>("expert_template").storage_err()?.iter().map(sanitize_template_record));
    let revision = templates.iter().filter_map(|t| t.i64_any(&["revision"])).max().unwrap_or(1).max(1);
    Ok(json!({"revision": revision, "templates": templates}))
}
