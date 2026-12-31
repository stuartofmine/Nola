// SPDX-License-Identifier: AGPL-3.0-only
//! Skills discovery (`SKILL.md` + optional `NOLA_MANIFEST.json`), persistent enable/disable
//! state (`kv` `skill_disabled:{name}`), GitHub skill package preparation, and `skill_load`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use nola_store::{Store, StoreError, StoreTx, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{path_within_workspace, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{new_id, now_ms, CapabilityDomain, SkillDescriptor, ToolExecutionResult, ToolSpec};
use serde_json::{json, Value};

use crate::tool_helpers::{deferred_spec, err_tool, ok_json, unsupported_action, Args};
use crate::ModulesSuite;

const MAX_SKILL_DOWNLOAD_BYTES: u64 = 256 * 1024;
const MAX_SUPPORTING_SKILL_FILES: usize = 16;
pub const KIND_SKILL_SKIP: &str = "skill_skip";
pub const SETTINGS_REVISION: &str = "skill_settings_revision";

pub fn skill_disabled_kv_key(name: &str) -> String {
    format!("skill_disabled:{}", name.trim().to_ascii_lowercase())
}

pub fn write_skill(tx: &StoreTx<'_>, record: &Value) -> Result<(), StoreError> {
    let id = record["id"].as_str().ok_or_else(|| StoreError::Other("invalid_skill_identity".into()))?;
    tx.put_module_record("skill", id, record)?;
    let disabled = json!(record["enabled"] == false || !record["deleted_at_ms"].is_null());
    let name = builtin_key(record).or(record["display_name"].as_str()).unwrap_or(id);
    tx.set_kv(&skill_disabled_kv_key(name), &disabled)?;
    if name != id { tx.set_kv(&skill_disabled_kv_key(id), &disabled)?; }
    Ok(())
}

pub fn advance_skill_revision(tx: &StoreTx<'_>) -> Result<(), StoreError> {
    let rev = tx.get_kv(SETTINGS_REVISION)?.and_then(|n| n.as_u64()).unwrap_or(1);
    tx.set_kv(SETTINGS_REVISION, &json!(rev.checked_add(1).ok_or_else(|| StoreError::Other("revision_conflict".into()))?))
}

fn builtin_key(record: &Value) -> Option<&str> {
    record["instructions_ref"].as_str().filter(|_| record["source"] == "built_in")?.strip_prefix("builtin://")
}

pub fn builtin_skills() -> Vec<SkillDescriptor> {
    [
        ("code-review", "Systematic security, correctness, and maintainability review workflow",
            "1. Read the diff with surrounding context and question where invariants actually hold: trace backwards from final egress, storage, and execution boundaries across all entry points and fallbacks.\n2. Look for duplicated logic or split ownership that belongs in one authoritative source.\n3. Think beyond compilation into runtime, external-contract, and concurrency realities (e.g., platform manifests, partial-write recovery, trust boundaries, explicit error surfacing, cancellation races, graceful degradation)—using these as lenses to uncover whatever blind spots fit the code at hand.\n4. Report concrete file:line findings ordered by severity with root cause and minimal fix."),
        ("debugging", "Root-cause debugging workflow with minimal reproduction before patching",
            "1. Reproduce the failure deterministically in a realistic environment rather than assuming mocks match runtime behavior.\n2. Question assumptions across layers—inspect actual runtime evidence (logs, wire exchanges, persisted state, environment config) instead of trusting surface symptoms.\n3. Fix the underlying systemic root cause rather than patching downstream symptoms, verify both normal and failure/interrupted paths, and add a regression test."),
        ("tdd", "Test-driven development loop (red -> green -> refactor)",
            "1. Write failing tests for both intended behavior and realistic failure/edge scenarios (e.g., rejected responses, transient faults, concurrency races, or unsupported inputs relevant to the task).\n2. Prefer real-environment integration verification over brittle mocks whenever practical.\n3. Implement the cleanest solution, eliminate duplication during refactor, and verify affected target platforms."),
        ("deep-research", "Structured multi-source research, synthesis, and citation verification",
            "1. Break the question into verifiable sub-questions.\n2. Verify facts and external specs against current primary documentation rather than memory, avoiding volatile hardcoded assumptions.\n3. Cross-check conflicting sources, separate verified facts from unknowns, and present structured findings with clear citations."),
        ("writing-polish", "Clear, concise editing and tone refinement for documents and messages",
            "1. Preserve the author's core intent and factual claims.\n2. Tighten structure, eliminate redundancy, and improve clarity.\n3. Match the requested tone, audience, and language."),
        ("meeting-summary", "Distill notes and discussions into decisions, owners, and action items",
            "1. Summarize key context and outcomes in 3-5 bullet points.\n2. List explicit decisions made and open questions remaining.\n3. Extract concrete action items with owner and due date where stated."),
        ("nola-plugin-builder", "Build, configure, update and verify Nola plugin bundles with model providers, MCP servers, data sources, skills, pages, settings and Bot access.",
            include_str!("skills/nola-plugin-builder.md")),
        ("invariant-audit", "Systemic backward-egress, SSOT, runtime-contract, and adversarial-lifecycle audit workflow",
            include_str!("skills/invariant-audit.md")),
    ].into_iter().map(|(name, desc, body)| SkillDescriptor {
        name: name.into(), description: desc.into(), path: format!("builtin://{name}"), body: body.into(),
    }).collect()
}

/// Translations of a built-in summary the user has not rewritten, for display only.
/// The saved text stays in English because no client is known when it is created.
pub fn localized_skill_text(record: &Value) -> Option<Value> {
    static SUMMARIES: std::sync::LazyLock<Value> = std::sync::LazyLock::new(||
        serde_json::from_str(include_str!("skills/builtin_summaries.json")).expect("built-in skill summaries"));
    static TITLES: std::sync::LazyLock<Value> = std::sync::LazyLock::new(||
        serde_json::from_str(include_str!("skills/builtin_titles.json")).expect("built-in skill titles"));
    // An app that ships its own Skills supplies their translations with them.
    let Some(key) = builtin_key(record) else { return record.get("localized").filter(|text| text.is_object()).cloned() };
    let original = builtin_skills().into_iter().find(|skill| skill.name == key)?;
    let summary = SUMMARIES.get(key).filter(|_| record["summary"] == original.description)?;
    let mut text = json!({"summary": summary});
    if record["display_name"] == key {
        text["display_name"] = TITLES.get(key)?.clone();
    }
    Some(text)
}

pub fn skill_records(store: &Store) -> Result<Vec<Value>, StoreError> {
    let all_persisted: Vec<Value> = store.list_module_records("skill")?;
    let mut known_keys = HashSet::new();
    for rec in &all_persisted {
        if let Some(id) = rec["id"].as_str() { known_keys.insert(id.trim().to_ascii_lowercase()); }
        if let Some(name) = rec["display_name"].as_str().or(rec["name"].as_str()) { known_keys.insert(name.trim().to_ascii_lowercase()); }
    }
    let mut combined = all_persisted;
    for (idx, builtin) in builtin_skills().into_iter().enumerate() {
        let stable_id = format!("22222222-2222-4222-8222-2222222222{:02}", idx + 1);
        let name_key = builtin.name.trim().to_ascii_lowercase();
        if known_keys.contains(&stable_id) || known_keys.contains(&name_key) { continue; }
        let category = match name_key.as_str() {
            "code-review" | "debugging" | "tdd" | "invariant-audit" => "workspace",
            "deep-research" => "research",
            "writing-polish" | "meeting-summary" => "communication",
            _ => "general",
        };
        // Bundled entries have no persisted timestamps until their first edit.
        // Reads must return the same snapshot, independent of the wall clock.
        combined.push(json!({
            "created_at_ms": 0, "updated_at_ms": 0,
            "id": stable_id, "source": "built_in", "display_name": builtin.name, "summary": builtin.description,
            "category": category, "instructions_ref": builtin.path, "instructions_text": builtin.body,
            "required_tools": [], "default_mode": "inline", "version": "1.0.0",
            "enabled": !store.get_kv(&skill_disabled_kv_key(&builtin.name))?.is_some_and(|v| v == true), "revision": 1
        }));
    }
    // The first change to a built-in Skill saves a record for it. It still belongs
    // after the user's own Skills, in the order of the catalog.
    let catalog: Vec<String> = builtin_skills().into_iter().map(|skill| skill.name).collect();
    combined.sort_by_key(|row| builtin_key(row).and_then(|key| catalog.iter().position(|name| name == key)).map_or(0, |at| at + 1));
    Ok(combined)
}

pub fn skill_catalog(store: &Store) -> Result<Vec<Value>, StoreError> {
    Ok(skill_records(store)?.into_iter().filter(|r| r["deleted_at_ms"].is_null()).collect())
}

/// Ignore links, devices and pipes before opening them. Re-check the handle to
/// keep a racing replacement from turning discovery into an unbounded read.
fn read_skill_text(root: &Path, path: &Path, max: u64) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max || !path_within_workspace(root, path) {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut text = String::new();
    file.take(max + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= max).then_some(text)
}

fn filesystem_skills(
    store: &Store, workspace_root: &Path, user_home: Option<&Path>, include_body: bool,
) -> Result<Vec<(SkillDescriptor, Option<Value>)>, StoreError> {
    let mut roots = Vec::new();
    for parent in std::iter::once(workspace_root).chain(user_home) {
        let dir = parent.join(".nola/skills");
        if dir.is_dir() && path_within_workspace(parent, &dir) {
            roots.push(dir);
        }
    }
    roots.extend(crate::local_models_plugins::installed_skill_dirs(store, workspace_root)?);
    let mut seen_roots = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut out = Vec::new();
    for root in roots {
        let Ok(resolved) = root.canonicalize() else { continue };
        if !seen_roots.insert(resolved) { continue; }
        let Ok(entries) = fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            let skill_file = if p.is_dir() { p.join("SKILL.md") }
                else if p.file_name().and_then(|s| s.to_str()) == Some("SKILL.md") { p }
                else { continue };
            let Some(raw) = read_skill_text(&root, &skill_file, 4 * 1024 * 1024) else { continue };
            let mut desc = parse_skill_md(&skill_file, &raw, include_body);
            let manifest = skill_file.parent()
                .and_then(|dir| read_skill_text(&root, &dir.join("NOLA_MANIFEST.json"), MAX_SKILL_DOWNLOAD_BYTES))
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            if let Some(info) = &manifest {
                if let Some(name) = info["name"].as_str().filter(|s| !s.trim().is_empty()) { desc.name = name.to_owned(); }
                if desc.description.is_empty() {
                    if let Some(text) = info["description"].as_str() { desc.description = text.to_owned(); }
                }
            }
            if seen_names.insert(desc.name.to_ascii_lowercase()) {
                out.push((desc, manifest));
            }
        }
    }
    out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    Ok(out)
}

fn catalog_id(record: &Value) -> &str {
    builtin_key(record).unwrap_or_else(|| record["id"].as_str().unwrap_or_default())
}

pub fn discover_skills_detailed(store: &Store, workspace_root: &Path, user_home: Option<&Path>) -> Vec<Value> {
    try_discover_skills(store, workspace_root, user_home, true).unwrap_or_default()
}

/// The composer needs identifiers, display text and enabled state only. Keep
/// the same overlay precedence and disable switches as the full skill loader.
pub fn try_discover_skills(
    store: &Store, workspace_root: &Path, user_home: Option<&Path>, detailed: bool,
) -> Result<Vec<Value>, StoreError> {
    let mut catalog = BTreeMap::new();
    for mut record in skill_catalog(store)? {
        let id = catalog_id(&record).to_owned();
        let mut item = json!({
            "id": id, "name": record["display_name"], "description": record["summary"], "enabled": record["enabled"]
        });
        if let Some(text) = localized_skill_text(&record) { item["localized"] = text; }
        if detailed {
            // The Mac writes a real URL, where a space is `%20`.
            let base_dir = record["instructions_ref"].as_str().and_then(|link| url::Url::parse(link).ok())
                .and_then(|link| link.to_file_path().ok()).and_then(|path| Some(path.parent()?.to_string_lossy().into_owned()));
            item["source"] = json!(if record["source"] == "built_in" { "builtin" } else { "custom" });
            item["path"] = json!(builtin_key(&record).map(|key| format!("builtin://{key}")));
            item["base_directory"] = json!(base_dir);
            item["manifest"] = Value::Null;
            item["body"] = record.get_mut("instructions_text").map(Value::take).unwrap_or_default();
        }
        catalog.insert(id, item);
    }
    let files = filesystem_skills(store, workspace_root, user_home, detailed)?;
    if files.is_empty() { return Ok(catalog.into_values().collect()); }
    store.with_kv_snapshot(|read| {
        let settings = read("agent_settings")?.unwrap_or_default();
        let overrides: HashMap<_, _> = settings["skills"].as_array().into_iter().flatten()
            .filter_map(|row| Some((row["id"].as_str()?, row))).collect();
        let is_on = |key: &str| read(&skill_disabled_kv_key(key)).map(|value| matches!(value, None | Some(Value::Bool(false))));
        for (skill, manifest) in files {
            let edit = overrides.get(skill.name.as_str()).copied().unwrap_or(&Value::Null);
            if edit["source"] == "hidden" { continue; }
            let name = edit["name"].as_str().unwrap_or(&skill.name);
            let enabled = is_on(&skill.name)? && (name == skill.name || is_on(name)?);
            let mut item = json!({
                "id": skill.name, "name": name,
                "description": edit["description"].as_str().unwrap_or(&skill.description), "enabled": enabled
            });
            if detailed {
                let path = Path::new(&skill.path);
                let plugin_id = path.ancestors().find(|p| p.parent().is_some_and(|d| d.ends_with(".nola/plugins")))
                    .and_then(Path::file_name).and_then(|n| n.to_str());
                item["plugin_id"] = json!(plugin_id);
                item["base_directory"] = json!(path.parent());
                item["path"] = Value::String(skill.path);
                item["manifest"] = manifest.unwrap_or_default();
                item["source"] = json!("discovered");
                item["body"] = Value::String(edit["content"].as_str().map(str::to_owned).unwrap_or(skill.body));
            }
            catalog.insert(skill.name, item);
        }
        Ok(catalog.into_values().collect())
    })
}

pub struct SkillChanges {
    revision: u64,
    records: Vec<Value>,
    overlays: Vec<Value>,
    switches: Vec<(String, bool)>,
}

impl SkillChanges {
    pub fn prepare(suite: &ModulesSuite, body: &Value) -> Result<Self, &'static str> {
        let store = &suite.store;
        let revision = store.get_kv(SETTINGS_REVISION).map_err(|_| "storage_error")?.and_then(|v| v.as_u64()).unwrap_or(1);
        let baseline = body["skill_baseline"].as_array().map(Vec::as_slice).unwrap_or_default();
        if baseline.iter().any(|row| row["revision"].as_u64().is_some_and(|v| v != revision)) {
            return Err("skill_settings_conflict");
        }
        let mut records: HashMap<_, _> = skill_catalog(store).map_err(|_| "storage_error")?
            .into_iter().map(|row| (catalog_id(&row).to_owned(), row)).collect();
        let files: HashMap<_, _> = filesystem_skills(store, &suite.workspace_root, suite.user_home.as_deref(), true)
            .map_err(|_| "storage_error")?.into_iter().map(|(s, _)| (s.name.clone(), s)).collect();
        let settings = store.get_kv("agent_settings").map_err(|_| "storage_error")?.unwrap_or_default();
        let mut overlays: BTreeMap<String, Value> = settings["skills"].as_array().into_iter().flatten()
            .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone()))).collect();
        let disabled = body["disabled_skills"].as_array().map(|rows| {
            rows.iter().filter_map(Value::as_str).map(|s| s.trim().to_ascii_lowercase()).collect::<HashSet<_>>()
        });
        let (mut result, mut ids, mut names) = (Self { revision, records: vec![], overlays: vec![], switches: vec![] }, HashSet::new(), HashSet::new());

        if let Some(rows) = body.get("skills") {
            for row in rows.as_array().ok_or("invalid_skills")? {
                let name = row["name"].as_str().or(row["id"].as_str()).unwrap_or_default().trim();
                let id = row["id"].as_str().unwrap_or(name).trim();
                if name.is_empty() || id.is_empty() || !ids.insert(id) || !names.insert(name.to_ascii_lowercase()) {
                    return Err("invalid_skill_identity");
                }
                let enabled = disabled.as_ref().map_or_else(|| row["enabled"].as_bool().unwrap_or(true), |s| !s.contains(&name.to_ascii_lowercase()));
                let (description, content) = (row["description"].as_str(), row["content"].as_str().or(row["body"].as_str()));
                if let Some(file) = files.get(id) {
                    if row["source"] != "discovered" { return Err("skill_settings_conflict"); }
                    let mut edit = json!({"id": id, "source": "override"});
                    for (field, value, default) in [("name", Some(name), &file.name), ("description", description, &file.description), ("content", content, &file.body)] {
                        if let Some(v) = value.filter(|v| *v != default.as_str()) { edit[field] = json!(v); }
                    }
                    overlays.remove(id);
                    if edit.as_object().is_some_and(|m| m.len() > 2) { overlays.insert(id.to_owned(), edit); }
                    result.switches.push((name.to_owned(), enabled));
                    continue;
                }
                if row["source"] == "discovered" { return Err("skill_settings_conflict"); }
                let mut record = match records.remove(id) {
                    Some(r) => r,
                    None => {
                        if baseline.iter().any(|r| r["id"] == id) || store.get_module_record::<Value>("skill", id).map_err(|_| "storage_error")?.is_some() {
                            return Err("skill_settings_conflict");
                        }
                        json!({"id": id, "source": "user", "version": "1.0.0", "created_at_ms": now_ms(),
                            "instructions_ref": format!("nola://skills/{id}"), "category": "user", "required_tools": []})
                    }
                };
                if record["display_name"] != name || record["enabled"] != enabled
                    || description.is_some_and(|v| record["summary"] != v)
                    || content.is_some_and(|v| record["instructions_text"] != v)
                {
                    if record["display_name"] != name || description.is_some_and(|v| record["summary"] != v) {
                        if let Some(fields) = record.as_object_mut() { fields.remove("localized"); }
                    }
                    record["display_name"] = json!(name);
                    record["enabled"] = json!(enabled);
                    if let Some(v) = description { record["summary"] = json!(v); }
                    if let Some(v) = content {
                        if record["instructions_text"] != v { record["version"] = json!(new_id()); }
                        record["instructions_text"] = json!(v);
                    }
                    result.records.push(record);
                }
            }
            for id in baseline.iter().filter_map(|r| r["id"].as_str()).filter(|id| !ids.contains(id)) {
                if files.contains_key(id) {
                    overlays.insert(id.to_owned(), json!({"id": id, "source": "hidden"}));
                } else if let Some(mut row) = records.remove(id) {
                    row["deleted_at_ms"] = json!(now_ms());
                    row["enabled"] = json!(false);
                    result.records.push(row);
                }
            }
        }
        if let Some(disabled) = disabled {
            for file in files.keys().filter(|id| !ids.contains(id.as_str())) {
                result.switches.push((file.clone(), !disabled.contains(&file.to_ascii_lowercase())));
            }
            for mut record in records.into_values() {
                let enabled = !disabled.contains(&record["display_name"].as_str().unwrap_or_default().to_ascii_lowercase());
                if record["enabled"] != enabled {
                    record["enabled"] = json!(enabled);
                    result.records.push(record);
                }
            }
        }
        result.overlays = overlays.into_values().collect();
        Ok(result)
    }

    pub fn apply(self, tx: &StoreTx<'_>, settings: &mut Value) -> Result<bool, StoreError> {
        if tx.get_kv(SETTINGS_REVISION)?.and_then(|v| v.as_u64()).unwrap_or(1) != self.revision { return Ok(false); }
        for mut record in self.records {
            let rev = record["revision"].as_u64().unwrap_or(0);
            record["revision"] = json!(rev.checked_add(1).ok_or_else(|| StoreError::Other("revision_conflict".into()))?);
            record["updated_at_ms"] = json!(now_ms());
            write_skill(tx, &record)?;
        }
        for (name, enabled) in self.switches { tx.set_kv(&skill_disabled_kv_key(&name), &json!(!enabled))?; }
        settings["skills"] = Value::Array(self.overlays);
        advance_skill_revision(tx)?;
        Ok(true)
    }
}

fn is_valid_github_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_valid_skill_path(p: &str) -> bool {
    !p.is_empty() && !p.contains(['?', '#', '\\']) && p.split('/').all(is_valid_github_segment)
}

fn sanitize_skill_name(raw: &str) -> String {
    raw.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect()
}

fn build_github_skill_descriptor(owner: &str, repo: &str, branch: &str, clean_path: &str, safe_name: &str, skills_dir: &Path) -> Value {
    let raw_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{clean_path}");
    let manifest_rel = match Path::new(clean_path).parent() {
        Some(p) if !p.as_os_str().is_empty() => format!("{}/NOLA_MANIFEST.json", p.to_string_lossy().replace('\\', "/")),
        _ => "NOLA_MANIFEST.json".into(),
    };
    let manifest_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{manifest_rel}");
    let dest_dir = skills_dir.join(safe_name);
    json!({
        "name": safe_name, "repo": format!("{owner}/{repo}"), "owner": owner, "repository": repo,
        "branch": branch, "skill_path": clean_path, "raw_url": raw_url, "manifest_url": manifest_url,
        "base_directory": dest_dir.display().to_string(), "dest_file": dest_dir.join("SKILL.md").display().to_string()
    })
}

pub fn prepare_github_skill_package(query_or_url: &str, skills_dir: &Path) -> Result<Value, String> {
    let trimmed = query_or_url.trim();
    if trimmed.is_empty() { return Err("skill package reference must not be empty".into()); }
    let normalize_md = |tail: String| if tail.ends_with(".md") { tail } else { format!("{}/SKILL.md", tail.trim_end_matches('/')) };

    let (owner, repo, branch, skill_path) = if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        let parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid GitHub skill URL: {e}"))?;
        if parsed.scheme() != "https" { return Err("GitHub skill URL must use https://".into()); }
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let segs: Vec<&str> = parsed.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
        if host == "github.com" || host == "www.github.com" {
            if segs.len() < 2 { return Err("GitHub URL must include owner/repo".into()); }
            let (owner, repo) = (segs[0].to_string(), segs[1].trim_end_matches(".git").to_string());
            let (branch, path) = if segs.len() >= 4 && matches!(segs[2], "blob" | "tree") {
                (segs[3].to_string(), if segs.len() > 4 { normalize_md(segs[4..].join("/")) } else { "SKILL.md".into() })
            } else { ("HEAD".into(), "SKILL.md".into()) };
            (owner, repo, branch, path)
        } else if host == "raw.githubusercontent.com" {
            if segs.len() < 4 { return Err("raw.githubusercontent.com URL must include owner/repo/branch/path".into()); }
            (segs[0].to_string(), segs[1].to_string(), segs[2].to_string(), segs[3..].join("/"))
        } else {
            return Err(format!("unsupported skill host '{host}'; expected github.com or raw.githubusercontent.com"));
        }
    } else {
        let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() < 2 { return Err("skill spec must be 'owner/repo' or a GitHub URL".into()); }
        let path = if segs.len() == 2 { "SKILL.md".into() } else { normalize_md(segs[2..].join("/")) };
        (segs[0].to_string(), segs[1].to_string(), "HEAD".into(), path)
    };

    if !is_valid_github_segment(&owner) || !is_valid_github_segment(&repo) || !is_valid_github_segment(&branch) {
        return Err("invalid GitHub owner, repo, or branch segment".into());
    }
    let clean_path = skill_path.trim_start_matches('/');
    if !is_valid_skill_path(clean_path) { return Err("invalid skill_path segment or traversal forbidden".into()); }
    let derived = Path::new(clean_path).parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(&repo);
    let safe_name = sanitize_skill_name(derived);
    if safe_name.is_empty() { return Err("could not derive valid local skill name".into()); }
    Ok(build_github_skill_descriptor(&owner, &repo, &branch, clean_path, &safe_name, skills_dir))
}

fn github_http_client() -> Result<reqwest::blocking::Client, (&'static str, String)> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| ("http_error", e.to_string()))
}

pub fn search_github_skills(query: &str, limit: Option<usize>) -> Result<Vec<Value>, (&'static str, String)> {
    let trimmed = query.trim();
    if trimmed.is_empty() { return Err(("invalid_argument", "query must not be empty".into())); }
    let resp = github_http_client()?
        .get("https://api.github.com/search/repositories")
        .query(&[("q", format!("{trimmed} skill")), ("per_page", limit.unwrap_or(10).clamp(1, 30).to_string())])
        .send().map_err(|e| ("github_error", e.to_string()))?;
    let status = resp.status();
    let body: Value = resp.json().map_err(|e| ("github_error", e.to_string()))?;
    if !status.is_success() {
        let detail = body["message"].as_str().filter(|s| !s.is_empty()).unwrap_or("GitHub search failed");
        return Err(("github_error", format!("GitHub API HTTP {status}: {detail}")));
    }
    Ok(body["items"].as_array().map(|arr| arr.iter().map(|r| json!({
        "repo": r["full_name"], "description": r["description"], "stars": r["stargazers_count"],
        "url": r["html_url"], "default_branch": r["default_branch"], "updated_at": r["updated_at"]
    })).collect()).unwrap_or_default())
}

pub fn resolve_github_skill_install_spec(
    source: &str, skill_path: Option<&str>, git_ref: Option<&str>, name: Option<&str>, skills_dir: &Path,
) -> Result<Value, (&'static str, String)> {
    let pkg = prepare_github_skill_package(source, skills_dir).map_err(|e| ("invalid_source", e))?;
    let owner = pkg["owner"].as_str().ok_or(("invalid_source", "missing GitHub owner".into()))?;
    let repo = pkg["repository"].as_str().ok_or(("invalid_source", "missing GitHub repository".into()))?;
    let mut branch = pkg["branch"].as_str().unwrap_or("HEAD").to_string();
    let mut clean_path = pkg["skill_path"].as_str().unwrap_or("SKILL.md").to_string();
    let mut safe_name = pkg["name"].as_str().unwrap_or(repo).to_string();

    if let Some(raw_ref) = git_ref.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_github_segment(raw_ref) { return Err(("invalid_ref", "invalid GitHub ref".into())); }
        branch = raw_ref.to_string();
    }
    if let Some(raw_path) = skill_path.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = raw_path.trim_start_matches('/').trim_end_matches('/');
        if !is_valid_skill_path(stripped) { return Err(("invalid_path", "invalid skill_path segment or traversal forbidden".into())); }
        clean_path = if stripped.ends_with(".md") { stripped.to_string() } else { format!("{stripped}/SKILL.md") };
        if name.map(str::trim).filter(|s| !s.is_empty()).is_none() {
            let derived = Path::new(&clean_path).parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or(repo);
            let sanitized = sanitize_skill_name(derived);
            if sanitized.is_empty() { return Err(("invalid_name", "could not derive valid local skill name".into())); }
            safe_name = sanitized;
        }
    }
    if let Some(raw_name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        let sanitized = sanitize_skill_name(raw_name);
        if sanitized.is_empty() { return Err(("invalid_name", "invalid skill name".into())); }
        safe_name = sanitized;
    }
    Ok(build_github_skill_descriptor(owner, repo, &branch, &clean_path, &safe_name, skills_dir))
}

pub fn install_github_skill(
    suite: &ModulesSuite, source: &str, skill_path: Option<&str>, git_ref: Option<&str>, name: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let skills_dir = suite.workspace_root.join(".nola/skills");
    let pkg = resolve_github_skill_install_spec(source, skill_path, git_ref, name, &skills_dir)?;
    let safe_name = pkg["name"].as_str().unwrap_or("skill");
    let raw_url = pkg["raw_url"].as_str().ok_or(("invalid_source", "missing raw_url".into()))?;
    let (dest, dest_dir, manifest_loaded, installed_files) = download_github_skill_files(&skills_dir, safe_name, raw_url)?;
    let catalog = discover_skills_detailed(&suite.store, &suite.workspace_root, suite.user_home.as_deref());
    let installed_entry = catalog.iter().find(|s| s["path"].as_str().is_some_and(|p| Path::new(p) == dest));
    Ok(json!({
        "name": safe_name, "load_name": installed_entry.and_then(|s| s["name"].as_str()),
        "description": installed_entry.and_then(|s| s["description"].as_str()).unwrap_or(""),
        "repo": pkg["repo"], "branch": pkg["branch"], "skill_path": pkg["skill_path"], "raw_url": raw_url,
        "path": dest.display().to_string(), "base_directory": dest_dir.display().to_string(),
        "manifest_loaded": manifest_loaded, "supporting_files": installed_files
    }))
}

pub fn download_github_skill_files(
    skills_dir: &Path, name: &str, raw_url: &str,
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    if !is_valid_github_segment(name) || !raw_url.starts_with("https://raw.githubusercontent.com/") {
        return Err(("invalid_source", "Invalid Skill package destination or origin".into()));
    }
    let client = github_http_client()?;
    let fetch = |url: &str, optional: bool| -> Result<Option<Vec<u8>>, String> {
        let response = client.get(url).send().map_err(|e| e.to_string())?;
        if optional && response.status() == reqwest::StatusCode::NOT_FOUND { return Ok(None); }
        if !response.status().is_success() { return Err(format!("{url}: HTTP {}", response.status())); }
        let mut bytes = Vec::new();
        response.take(MAX_SKILL_DOWNLOAD_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_SKILL_DOWNLOAD_BYTES { return Err(format!("{url} exceeds {MAX_SKILL_DOWNLOAD_BYTES} bytes")); }
        Ok(Some(bytes))
    };
    fetch_and_install_skill(skills_dir, name, raw_url, fetch)
}

fn parse_skill_md(path: &Path, raw: &str, include_body: bool) -> SkillDescriptor {
    let mut name = path.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).unwrap_or("skill").to_string();
    let normalized = if raw.contains('\r') { std::borrow::Cow::Owned(raw.replace("\r\n", "\n")) } else { std::borrow::Cow::Borrowed(raw) };
    let (mut description, mut body) = (String::new(), normalized.trim());

    if let Some(rest) = normalized.strip_prefix("---\n") {
        if let Some((fm, tail)) = rest.split_once("\n---\n").or_else(|| rest.strip_suffix("\n---").map(|fm| (fm, ""))) {
            let mut lines = fm.lines().peekable();
            while let Some(line) = lines.next() {
                if let Some(v) = line.strip_prefix("name:") {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() { name = v.to_string(); }
                } else if let Some(v) = line.strip_prefix("description:") {
                    let trimmed = v.trim();
                    if matches!(trimmed, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                        let mut parts = Vec::new();
                        while let Some(&next) = lines.peek() {
                            if next.starts_with([' ', '\t']) { parts.push(next.trim()); lines.next(); }
                            else if next.trim().is_empty() { lines.next(); }
                            else { break; }
                        }
                        description = parts.join(" ");
                    } else {
                        description = trimmed.trim_matches('"').trim_matches('\'').to_string();
                    }
                }
            }
            body = tail.trim();
        }
    }
    SkillDescriptor { name, description, path: path.display().to_string(), body: if include_body { body.to_owned() } else { String::new() } }
}

pub fn validate_skill_relative_file_path(rel: &str) -> Result<PathBuf, String> {
    let normalized = rel.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') || normalized.contains(['?', '#']) {
        return Err(format!("invalid supporting skill file path '{rel}'"));
    }
    let mut clean = PathBuf::new();
    for seg in normalized.split('/') {
        if !is_valid_github_segment(seg) {
            return Err(format!("unsafe path segment '{seg}' in supporting skill file '{rel}'"));
        }
        clean.push(seg);
    }
    if clean.as_os_str().is_empty() || clean.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("invalid relative skill file path '{rel}'"));
    }
    Ok(clean)
}

pub fn extract_manifest_supporting_files(manifest: &Value) -> Result<Vec<String>, String> {
    let Some(arr) = manifest.get("files").and_then(Value::as_array) else { return Ok(Vec::new()) };
    if arr.len() > MAX_SUPPORTING_SKILL_FILES {
        return Err(format!("NOLA_MANIFEST.json declares {} supporting files (max {MAX_SUPPORTING_SKILL_FILES})", arr.len()));
    }
    let mut out = Vec::new();
    for entry in arr {
        let raw = entry.as_str().ok_or_else(|| "NOLA_MANIFEST.json 'files' entries must be strings".to_string())?;
        let canonical = validate_skill_relative_file_path(raw)?.to_string_lossy().replace('\\', "/");
        if canonical != "SKILL.md" && canonical != "NOLA_MANIFEST.json" && !out.contains(&canonical) { out.push(canonical); }
    }
    Ok(out)
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(SkillLoadTool { suite: Arc::clone(suite) }));
    registry.register(Arc::new(SkillSkipTool { suite: Arc::clone(suite) }));
    registry.register(Arc::new(GithubSkillTool { suite: Arc::clone(suite) }));
}

struct GithubSkillTool { suite: Arc<ModulesSuite> }

impl ToolHandler for GithubSkillTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "github_skill",
            "Search GitHub for Nola SKILL.md repositories or install a skill into .nola/skills (action: find|install).",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["find", "install"] },
                    "query": { "type": "string", "description": "Search keywords (for action=find)" },
                    "repo": { "type": "string", "description": "owner/repo (for action=install)" },
                    "branch": { "type": "string", "description": "Git ref (default HEAD)" },
                    "skill_path": { "type": "string", "description": "Path to SKILL.md in repo (default SKILL.md)" },
                    "name": { "type": "string", "description": "Local skill directory name" }
                },
                "required": ["action"]
            }),
            CapabilityDomain::Network,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if !ctx.network_allowed { return err_tool("network_denied", "github_skill blocked by network policy"); }
        let a = Args(&args);
        match a.str_or("action", "find") {
            "find" => match search_github_skills(a.str_trimmed("query").unwrap_or("SKILL.md"), a.u64("limit").map(|n| n as usize)) {
                Ok(items) => {
                    let count = items.len();
                    ok_json(json!({"count": count, "repositories": items}), format!("Found {count} GitHub skill repo(s)"))
                }
                Err((code, msg)) => err_tool(code, msg),
            },
            "install" => {
                let Some(repo) = a.str("repo") else { return err_tool("missing_param", "missing 'repo' (owner/name)"); };
                let parts: Vec<&str> = repo.split('/').collect();
                if parts.len() != 2 || !is_valid_github_segment(parts[0]) || !is_valid_github_segment(parts[1]) {
                    return err_tool("invalid_repo", "repo must strictly be 'owner/name' using [A-Za-z0-9._-]");
                }
                let skill_path = a.str_or("skill_path", "SKILL.md").trim_start_matches('/');
                if !is_valid_skill_path(skill_path) {
                    return err_tool("invalid_path", "invalid skill_path segment or traversal forbidden");
                }
                let safe_name = sanitize_skill_name(a.str_or("name", parts[1]));
                if safe_name.is_empty() { return err_tool("invalid_name", "invalid skill name"); }
                let branch = a.str_or("branch", "HEAD");
                if !is_valid_github_segment(branch) { return err_tool("invalid_repo", "invalid GitHub ref"); }
                let raw_url = format!("https://raw.githubusercontent.com/{repo}/{branch}/{skill_path}");
                let root = self.suite.workspace_root.join(".nola/skills");
                match download_github_skill_files(&root, &safe_name, &raw_url) {
                    Ok((dest, dest_dir, manifest_loaded, installed_files)) => {
                        let catalog = discover_skills_detailed(&self.suite.store, &self.suite.workspace_root, self.suite.user_home.as_deref());
                        let load_name = catalog.iter().find(|s| s["path"].as_str().is_some_and(|p| Path::new(p) == dest)).and_then(|s| s["name"].as_str());
                        ok_json(
                            json!({
                                "installed": true, "name": safe_name, "load_name": load_name,
                                "path": dest.display().to_string(), "base_directory": dest_dir.display().to_string(),
                                "manifest_loaded": manifest_loaded, "supporting_files": installed_files
                            }),
                            match load_name {
                                Some(name) => format!("Installed {safe_name} from {repo}; load with skill_load(name={name:?})"),
                                None => format!("Installed {safe_name} from {repo}; no visible skill catalog entry"),
                            },
                        )
                    }
                    Err((code, msg)) => err_tool(code, msg),
                }
            }
            other => unsupported_action("github_skill", other),
        }
    }
}

struct SkillLoadTool { suite: Arc<ModulesSuite> }

impl ToolHandler for SkillLoadTool {
    fn spec(&self) -> ToolSpec {
        crate::tool_helpers::tool_spec(
            "skill_load",
            "List skills or load instructions by name. Call skill_load alone in its tool batch, then use the returned instructions before making other tool calls.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Exact skill ID, unique display name, or unique installation directory. Omit to list skills and IDs." }
                }
            }),
            nola_types::ToolTier::Core,
            CapabilityDomain::System,
            true,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Ok(limits) = nola_store::conversation_access::bot_capabilities(&self.suite.store, &ctx.session_id) else {
            return err_tool("conversation_access_unavailable", "Skill access unavailable");
        };
        // The folder of the chat, as in the list that the person picks from.
        let Ok(mut detailed) = try_discover_skills(&self.suite.store, &ctx.workspace_root, self.suite.user_home.as_deref(), true) else {
            return err_tool("storage_error", "Skill catalog unavailable");
        };
        detailed.retain(|s| s["id"].as_str().is_some_and(|id| limits.allows_skill(id)));
        let Some(name) = Args(&args).str_trimmed("name") else {
            let list: Vec<Value> = detailed.into_iter().map(|s| json!({
                "id": s["id"], "name": s["name"], "description": s["description"],
                "path": s["path"], "base_directory": s["base_directory"], "enabled": s["enabled"], "manifest": s["manifest"]
            })).collect();
            let count = list.len();
            return ok_json(json!({"count": count, "skills": list}), format!("Discovered {count} skill(s)"));
        };
        let skill = if let Some(by_id) = detailed.iter().find(|s| s["id"].as_str() == Some(name)) {
            Some(by_id)
        } else {
            let mut candidates: Vec<_> = detailed.iter().filter(|s| s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))).collect();
            if candidates.is_empty() {
                candidates.extend(detailed.iter().filter(|s| {
                    s["base_directory"].as_str().and_then(|b| Path::new(b).file_name()).and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                }));
            }
            if candidates.len() > 1 {
                let ids: Vec<_> = candidates.iter().filter_map(|s| s["id"].as_str()).collect();
                return ToolExecutionResult::err_structured("ambiguous_skill", ids.join(", "), Some(json!({"candidate_ids": ids})));
            }
            candidates.pop()
        };
        match skill {
            Some(s) if s["enabled"].as_bool() == Some(false) => err_tool("skill_disabled", format!("skill '{name}' is disabled")),
            Some(s) => ok_json(s.clone(), format!("Loaded skill '{}'", s["name"].as_str().unwrap_or(name))),
            None => err_tool("skill_not_found", format!("skill '{name}' not found")),
        }
    }
}

fn fetch_and_install_skill(
    root: &Path, name: &str, url: &str, fetch: impl Fn(&str, bool) -> Result<Option<Vec<u8>>, String>,
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    let required = |u: &str| fetch(u, false).and_then(|v| v.ok_or_else(|| format!("missing {u}"))).map_err(|e| ("download_failed", e));
    let base = url.rsplit_once('/').expect("validated GitHub URL").0;
    let skill = required(url)?;
    let manifest = fetch(&format!("{base}/NOLA_MANIFEST.json"), true).map_err(|e| ("download_failed", e))?;
    let mut files = Vec::new();
    if let Some(bytes) = &manifest {
        let value = serde_json::from_slice(bytes).map_err(|e| ("invalid_manifest_json", e.to_string()))?;
        for path in extract_manifest_supporting_files(&value).map_err(|e| ("invalid_manifest_files", e))? {
            let bytes = required(&format!("{base}/{path}"))?;
            files.push((path.clone(), PathBuf::from(path), bytes));
        }
    }
    install_skill_bundle_atomically(root, name, &skill, manifest.as_deref(), &files)
}

fn install_skill_bundle_atomically(
    skills_root: &Path, safe_name: &str, skill_md_bytes: &[u8],
    manifest_bytes: Option<&[u8]>, supporting_files: &[(String, PathBuf, Vec<u8>)],
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    if let Some(m_buf) = manifest_bytes {
        let manifest_val = serde_json::from_slice::<Value>(m_buf).map_err(|e| ("invalid_manifest_json", format!("invalid NOLA_MANIFEST.json: {e}")))?;
        extract_manifest_supporting_files(&manifest_val).map_err(|err| ("invalid_manifest_files", err))?;
    }
    for (rel, _, _) in supporting_files { validate_skill_relative_file_path(rel).map_err(|err| ("invalid_manifest_files", err))?; }

    let reject_symlink = |p: &Path| -> Result<(), String> {
        if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("refusing to write through symlink '{}'", p.display()));
        }
        Ok(())
    };
    let reject_symlink_chain = |root: &Path, rel: &Path| -> Result<(), String> {
        reject_symlink(root)?;
        let mut cur = root.to_path_buf();
        for comp in rel.components() { cur.push(comp.as_os_str()); reject_symlink(&cur)?; }
        Ok(())
    };

    reject_symlink(skills_root).map_err(|e| ("symlink_rejected", e))?;
    fs::create_dir_all(skills_root).map_err(|e| ("write_error", e.to_string()))?;
    reject_symlink(skills_root).map_err(|e| ("symlink_rejected", e))?;

    let dest_dir = skills_root.join(safe_name);
    reject_symlink(&dest_dir).map_err(|e| ("symlink_rejected", e))?;
    if dest_dir.exists() {
        reject_symlink(&dest_dir.join("SKILL.md")).map_err(|e| ("symlink_rejected", e))?;
        if manifest_bytes.is_some() { reject_symlink(&dest_dir.join("NOLA_MANIFEST.json")).map_err(|e| ("symlink_rejected", e))?; }
        for (_, clean_rel, _) in supporting_files { reject_symlink_chain(&dest_dir, clean_rel).map_err(|e| ("symlink_rejected", e))?; }
    }

    let stage_dir = skills_root.join(format!(".{safe_name}.stage-{}", new_id()));
    let cleanup_stage = || { let _ = fs::remove_dir_all(&stage_dir); };
    let fail = |code: &'static str, msg: String| { cleanup_stage(); Err((code, msg)) };

    fs::create_dir_all(&stage_dir).map_err(|e| ("write_error", e.to_string()))?;
    if let Err(e) = reject_symlink(&stage_dir) { return fail("symlink_rejected", e); }
    if let Err(e) = fs::write(stage_dir.join("SKILL.md"), skill_md_bytes) { return fail("write_error", e.to_string()); }

    let manifest_loaded = if let Some(m_buf) = manifest_bytes {
        if let Err(e) = fs::write(stage_dir.join("NOLA_MANIFEST.json"), m_buf) { return fail("write_error", e.to_string()); }
        true
    } else { false };

    let mut installed_files = Vec::new();
    for (rel, clean_rel, f_buf) in supporting_files {
        let target = stage_dir.join(clean_rel);
        if !path_within_workspace(&stage_dir, &target) { return fail("invalid_manifest_files", format!("supporting file '{rel}' escapes skill directory")); }
        if let Err(e) = reject_symlink_chain(&stage_dir, clean_rel) { return fail("symlink_rejected", e); }
        if let Some(parent) = target.parent() {
            if let Err(e) = fs::create_dir_all(parent) { return fail("write_error", e.to_string()); }
        }
        if let Err(e) = reject_symlink_chain(&stage_dir, clean_rel) { return fail("symlink_rejected", e); }
        if !path_within_workspace(&stage_dir, &target) { return fail("invalid_manifest_files", format!("supporting file '{rel}' escapes skill directory")); }
        if let Err(e) = fs::write(&target, f_buf) { return fail("write_error", e.to_string()); }
        installed_files.push(rel.clone());
    }

    if let Err(e) = reject_symlink(skills_root).and_then(|_| reject_symlink(&dest_dir)) { return fail("symlink_rejected", e); }
    if dest_dir.exists() {
        let backup_dir = skills_root.join(format!(".{safe_name}.backup-{}", new_id()));
        if let Err(e) = fs::rename(&dest_dir, &backup_dir) { return fail("write_error", e.to_string()); }
        if let Err(e) = fs::rename(&stage_dir, &dest_dir) {
            let _ = fs::rename(&backup_dir, &dest_dir);
            return fail("write_error", e.to_string());
        }
        let _ = fs::remove_dir_all(&backup_dir);
    } else if let Err(e) = fs::rename(&stage_dir, &dest_dir) {
        return fail("write_error", e.to_string());
    }
    Ok((dest_dir.join("SKILL.md"), dest_dir, manifest_loaded, installed_files))
}

pub struct SkillSkipTool { suite: Arc<ModulesSuite> }

impl SkillSkipTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self { Self { suite } }
}

impl ToolHandler for SkillSkipTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "skill_skip",
            "Explicitly record why an advertised skill was skipped for the current task.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Advertised skill name being skipped" },
                    "reason": { "type": "string", "description": "Concise rationale for skipping the skill" },
                    "session_id": { "type": "string", "description": "Optional session ID (defaults to current session)" }
                },
                "required": ["name", "reason"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let Some(name) = a.str_trimmed("name") else { return err_tool("missing_param", "missing 'name'"); };
        let Some(reason) = a.str_trimmed("reason") else { return err_tool("missing_param", "missing 'reason'"); };
        let session_id = a.str_trimmed("session_id").unwrap_or(ctx.session_id.as_str());
        let skip_id = new_id();
        let entry = json!({ "id": skip_id, "name": name, "reason": reason, "session_id": session_id, "skipped_at_ms": now_ms() });
        let _ = self.suite.upsert_record(KIND_SKILL_SKIP, &skip_id, &entry);
        let _ = self.suite.store.append_event(session_id, "skill_skipped", entry.clone(), DEFAULT_MAX_EVENTS_PER_SCOPE);
        ok_json(entry, format!("Recorded skip for skill '{name}': {reason}"))
    }
}
