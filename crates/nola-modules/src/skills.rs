// SPDX-License-Identifier: Apache-2.0
//! Skills discovery (`SKILL.md` with YAML frontmatter + optional `NOLA_MANIFEST.json`),
//! persistent enable/disable state (`kv` `skill_disabled:{name}`), GitHub skill package
//! preparation, and tail-safe `skill_load` tool.

use std::collections::{HashMap, HashSet};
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

pub fn skill_disabled_kv_key(name: &str) -> String {
    format!("skill_disabled:{}", name.trim().to_ascii_lowercase())
}

pub const SETTINGS_REVISION: &str = "skill_settings_revision";

pub fn write_skill(tx: &StoreTx<'_>, record: &Value) -> Result<(), StoreError> {
    let id = record["id"].as_str().ok_or_else(|| StoreError::Other("invalid_skill_identity".into()))?;
    tx.put_module_record("skill", id, record)?;
    let disabled = json!(record["enabled"] == false || !record["deleted_at_ms"].is_null());
    let name = builtin_key(record).or(record["display_name"].as_str()).unwrap_or(id);
    tx.set_kv(&skill_disabled_kv_key(name), &disabled)?;
    if name != id {
        tx.set_kv(&skill_disabled_kv_key(id), &disabled)?;
    }
    Ok(())
}

pub fn advance_skill_revision(tx: &StoreTx<'_>) -> Result<(), StoreError> {
    let rev = tx.get_kv(SETTINGS_REVISION)?.and_then(|n| n.as_u64()).unwrap_or(1);
    tx.set_kv(
        SETTINGS_REVISION,
        &json!(rev.checked_add(1).ok_or_else(|| StoreError::Other("revision_conflict".into()))?),
    )
}

fn builtin_key(record: &Value) -> Option<&str> {
    record["instructions_ref"].as_str().filter(|_| record["source"] == "built_in")?.strip_prefix("builtin://")
}

pub fn builtin_skills() -> Vec<SkillDescriptor> {
    vec![
        SkillDescriptor {
            name: "code-review".into(),
            description: "Systematic security, correctness, and maintainability review workflow".into(),
            path: "builtin://code-review".into(),
            body: "1. Read git diff and surrounding code context.\n2. Check invariants, error handling, security boundaries, and concurrency.\n3. Report concrete file:line findings ordered by severity.".into(),
        },
        SkillDescriptor {
            name: "debugging".into(),
            description: "Root-cause debugging workflow with minimal reproduction before patching".into(),
            path: "builtin://debugging".into(),
            body: "1. Reproduce the failure deterministically.\n2. Form a hypothesis and verify with targeted logs/tests.\n3. Apply the minimal root-cause fix and add a regression test.".into(),
        },
        SkillDescriptor {
            name: "tdd".into(),
            description: "Test-driven development loop (red -> green -> refactor)".into(),
            path: "builtin://tdd".into(),
            body: "1. Write a failing test defining the expected contract.\n2. Implement the cleanest code to make it pass.\n3. Refactor while keeping tests green.".into(),
        },
        SkillDescriptor {
            name: "deep-research".into(),
            description: "Structured multi-source research, synthesis, and citation verification".into(),
            path: "builtin://deep-research".into(),
            body: "1. Break the question into verifiable sub-questions.\n2. Gather primary sources and cross-check conflicting claims.\n3. Synthesize findings with clear structure, caveats, and source citations.".into(),
        },
        SkillDescriptor {
            name: "writing-polish".into(),
            description: "Clear, concise editing and tone refinement for documents and messages".into(),
            path: "builtin://writing-polish".into(),
            body: "1. Preserve the author's core intent and factual claims.\n2. Tighten structure, eliminate redundancy, and improve clarity.\n3. Match the requested tone, audience, and language.".into(),
        },
        SkillDescriptor {
            name: "meeting-summary".into(),
            description: "Distill notes and discussions into decisions, owners, and action items".into(),
            path: "builtin://meeting-summary".into(),
            body: "1. Summarize key context and outcomes in 3-5 bullet points.\n2. List explicit decisions made and open questions remaining.\n3. Extract concrete action items with owner and due date where stated.".into(),
        },
        SkillDescriptor {
            name: "nola-plugin-builder".into(),
            description: "Design, scaffold, validate, and end-to-end test Nola native plugins (universal model providers, MCP servers, UI pages, skills, and hooks)".into(),
            path: "builtin://nola-plugin-builder".into(),
            body: "\
1. Layout: Create `<workspace>/.nola/plugins/<plugin-id>/nola-plugin.json` (lowercase kebab-case id, no symlinks, stay within 64 files / 2 MiB per file).\n\
2. Manifest (`nola-plugin.json`) fields:\n\
   - Required metadata: `id`, `name`, `version`, `description`, `enabled: true`.\n\
   - Universal Model Providers (`providers` array): each item declares `id`, `name`, `protocol` (`chat_completions` | `responses` | `anthropic` | `gemini`), `endpoint` (`http://` or `https://`), optional `api_key_env`, optional `headers`, `default_model`, `supports_discovery`, and `models` (`[{id, display_name, context_window, max_output_tokens, reasoning, tool_calls, vision}]`).\n\
   - UI Pages (`pages` array — ONLY include when the plugin genuinely provides a dedicated UI page): `{id, title, render_mode: \"html\"|\"a2ui\"|\"local_service\", entry}` (relative file inside plugin dir, or loopback URL for `local_service`).\n\
   - MCP Servers (`mcp_servers` array): stdio/http/sse tool servers.\n\
   - Bundled Skills: place under `skills/<skill-name>/SKILL.md`.\n\
   - Lifecycle Hooks: optional `hooks.json` (`PreToolUse`, `PostToolUse`, `SessionStart`, `Stop`).\n\
3. Mandatory Real Verification:\n\
   - Run `plugin_manage` with `action: \"test\"` (or `plugin_test` RPC) and verify `ok: true`, `errors: []`, and that every declared `providers`, `pages`, and `skills` entry is discovered.\n\
   - If the plugin declares `providers`, verify activation via `plugin_model_provider_activate` (`POST /api/plugins/model-providers/activate`) and confirm the connection appears in active model connections without leaking secrets.\n\
   - If the plugin declares `pages`, verify `plugin_page_read` loads the HTML/A2UI document cleanly with valid relative assets.\n\
   - Report exact file paths, test output, and any required API key environment variables.".into(),
        },
    ]
}

fn read_skill_manifest(skill_file: &Path) -> Option<Value> {
    let parent = skill_file.parent()?;
    let manifest_path = parent.join("NOLA_MANIFEST.json");
    let raw = fs::read_to_string(manifest_path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

// Tombstones and installed overrides reserve both their id and name.
// Virtual built-ins must be addressable before their first persistent edit.
pub fn skill_records(store: &Store) -> Result<Vec<Value>, StoreError> {
    let all_persisted: Vec<Value> = store.list_module_records("skill")?;
    let mut known_keys = HashSet::new();
    for rec in &all_persisted {
        if let Some(id) = rec["id"].as_str() {
            known_keys.insert(id.trim().to_ascii_lowercase());
        }
        if let Some(name) = rec["display_name"].as_str().or(rec["name"].as_str()) {
            known_keys.insert(name.trim().to_ascii_lowercase());
        }
    }
    let mut combined = all_persisted;
    for (idx, builtin) in builtin_skills().into_iter().enumerate() {
        let stable_id = format!("22222222-2222-4222-8222-2222222222{:02}", idx + 1);
        let name_key = builtin.name.trim().to_ascii_lowercase();
        if known_keys.contains(&stable_id) || known_keys.contains(&name_key) {
            continue;
        }
        let category = match name_key.as_str() {
            "code-review" | "debugging" | "tdd" => "workspace",
            "deep-research" => "research",
            "writing-polish" | "meeting-summary" => "communication",
            _ => "general",
        };
        combined.push(json!({
            "id": stable_id,
            "source": "built_in",
            "display_name": builtin.name,
            "summary": builtin.description,
            "category": category,
            "instructions_ref": builtin.path,
            "instructions_text": builtin.body,
            "required_tools": [],
            "default_mode": "inline",
            "version": "1.0.0",
            "enabled": !store.get_kv(&skill_disabled_kv_key(&builtin.name))?.is_some_and(|v| v == true),
            "revision": 1
        }));
    }
    Ok(combined)
}

pub fn skill_catalog(store: &Store) -> Result<Vec<Value>, StoreError> {
    Ok(skill_records(store)?.into_iter().filter(|r| r["deleted_at_ms"].is_null()).collect())
}

fn filesystem_skills(store: &Store, workspace_root: &Path, user_home: Option<&Path>) -> Vec<SkillDescriptor> {
    let mut roots = vec![workspace_root.join(".nola/skills")];
    if let Some(home) = user_home {
        roots.push(home.join(".nola/skills"));
    }
    roots.extend(crate::local_models_plugins::installed_skill_dirs(store, workspace_root));
    let mut out = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let skill_file = if p.is_dir() {
                p.join("SKILL.md")
            } else if p.file_name().and_then(|s| s.to_str()) == Some("SKILL.md") {
                p
            } else {
                continue;
            };
            if !fs::symlink_metadata(&skill_file).is_ok_and(|m| m.is_file())
                || !path_within_workspace(&root, &skill_file)
            {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&skill_file) {
                if let Some(mut desc) = parse_skill_md(&skill_file, &raw) {
                    if let Some(manifest) = read_skill_manifest(&skill_file) {
                        if let Some(m_name) =
                            manifest.get("name").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty())
                        {
                            desc.name = m_name.to_string();
                        }
                        if desc.description.is_empty() {
                            if let Some(m_desc) = manifest.get("description").and_then(|v| v.as_str()) {
                                desc.description = m_desc.to_string();
                            }
                        }
                    }
                    if !out.iter().any(|s: &SkillDescriptor| s.name.eq_ignore_ascii_case(&desc.name)) {
                        out.push(desc);
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Workspace packages retain their actual paths. Catalog records never supply a
/// filesystem path, even if the author sets a path-like instructions reference.
fn catalog_id(record: &Value) -> &str {
    builtin_key(record).unwrap_or_else(|| record["id"].as_str().unwrap_or_default())
}

pub fn discover_skills_detailed(
    store: &Store,
    workspace_root: &Path,
    user_home: Option<&Path>,
) -> Vec<Value> {
    let mut catalog = std::collections::BTreeMap::new();
    let Ok(records) = skill_catalog(store) else {
        return Vec::new();
    };
    for record in records {
        let id = catalog_id(&record);
        let builtin = record["source"] == "built_in";
        let instructions_ref = record["instructions_ref"].as_str().unwrap_or("");
        let derived_base_dir = instructions_ref
            .strip_prefix("file://")
            .and_then(|p| Path::new(p).parent())
            .map(|p| p.to_string_lossy().into_owned());
        let item = json!({
            "id":id, "name":record["display_name"], "description":record["summary"],
            "body":record["instructions_text"],"enabled":record["enabled"],
            "source": if builtin {"builtin"} else {"custom"},
            "path":builtin_key(&record).map(|key| format!("builtin://{key}")),
            "base_directory":derived_base_dir, "manifest":null
        });
        catalog.insert(id.to_owned(), item);
    }
    let Ok(settings) = store.get_kv("agent_settings") else {
        return Vec::new();
    };
    let settings = settings.unwrap_or_default();
    let overrides: HashMap<_, _> = settings["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    for skill in filesystem_skills(store, workspace_root, user_home) {
        let edit = overrides.get(skill.name.as_str()).copied().unwrap_or(&Value::Null);
        if edit["source"] == "hidden" {
            continue;
        }
        let name = edit["name"].as_str().unwrap_or(&skill.name);
        let path = Path::new(&skill.path);
        let enabled =
            matches!(store.get_kv(&skill_disabled_kv_key(&skill.name)), Ok(None | Some(Value::Bool(false))))
            && (name == skill.name
                || matches!(store.get_kv(&skill_disabled_kv_key(name)), Ok(None | Some(Value::Bool(false)))));
        let item = json!({
            "id":skill.name, "name":name, "description":edit["description"].as_str().unwrap_or(&skill.description),
            "body":edit["content"].as_str().unwrap_or(&skill.body), "path":skill.path,
            "base_directory":path.parent(), "manifest":read_skill_manifest(path),
            "source":"discovered","enabled":enabled
        });
        catalog.insert(skill.name, item);
    }
    catalog.into_values().collect()
}

/// Web edits are prepared without holding SQLite's write lock. Only file
/// overlays belong in agent_settings. All other edits update the same records
/// as native editors, under the same revision fence.
pub struct SkillChanges {
    revision: u64,
    records: Vec<Value>,
    overlays: Vec<Value>,
    switches: Vec<(String, bool)>,
}

impl SkillChanges {
    pub fn prepare(suite: &ModulesSuite, body: &Value) -> Result<Self, &'static str> {
        let store = &suite.store;
        let revision = store
            .get_kv(SETTINGS_REVISION)
            .map_err(|_| "storage_error")?
            .and_then(|v| v.as_u64())
            .unwrap_or(1);
        let baseline = body["skill_baseline"].as_array().map(Vec::as_slice).unwrap_or_default();
        if baseline.iter().any(|row| row["revision"].as_u64().is_some_and(|v| v != revision)) {
            return Err("skill_settings_conflict");
        }
        let mut records: HashMap<_, _> = skill_catalog(store)
            .map_err(|_| "storage_error")?
            .into_iter()
            .map(|row| (catalog_id(&row).to_owned(), row))
            .collect();
        let files: HashMap<_, _> =
            filesystem_skills(store, &suite.workspace_root, suite.user_home.as_deref())
                .into_iter()
                .map(|s| (s.name.clone(), s))
                .collect();
        let settings = store.get_kv("agent_settings").map_err(|_| "storage_error")?.unwrap_or_default();
        let mut overlays: std::collections::BTreeMap<String, Value> = settings["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone())))
            .collect();
        let disabled = body["disabled_skills"].as_array().map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .collect::<HashSet<_>>()
        });
        let mut result = Self { revision, records: vec![], overlays: vec![], switches: vec![] };
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        if let Some(rows) = body.get("skills") {
            for row in rows.as_array().ok_or("invalid_skills")? {
                let name = row["name"].as_str().or(row["id"].as_str()).unwrap_or_default().trim();
                let id = row["id"].as_str().unwrap_or(name).trim();
                if name.is_empty()
                    || id.is_empty()
                    || !ids.insert(id)
                    || !names.insert(name.to_ascii_lowercase())
                {
                    return Err("invalid_skill_identity");
                }
                let enabled = disabled.as_ref().map_or_else(
                    || row["enabled"].as_bool().unwrap_or(true),
                    |set| !set.contains(&name.to_ascii_lowercase()),
                );
                let description = row["description"].as_str();
                let content = row["content"].as_str().or(row["body"].as_str());
                if let Some(file) = files.get(id) {
                    if row["source"] != "discovered" {
                        return Err("skill_settings_conflict");
                    }
                    let mut edit = json!({"id":id,"source":"override"});
                    for (field, value, default) in [
                        ("name", Some(name), &file.name),
                        ("description", description, &file.description),
                        ("content", content, &file.body),
                    ] {
                        if let Some(v) = value.filter(|v| *v != default.as_str()) {
                            edit[field] = json!(v);
                        }
                    }
                    overlays.remove(id);
                    if edit.as_object().is_some_and(|m| m.len() > 2) {
                        overlays.insert(id.to_owned(), edit);
                    }
                    result.switches.push((name.to_owned(), enabled));
                    continue;
                }
                if row["source"] == "discovered" {
                    return Err("skill_settings_conflict");
                }
                let mut record = match records.remove(id) {
                    Some(r) => r,
                    None => {
                        if baseline.iter().any(|r| r["id"] == id)
                            || store
                                .get_module_record::<Value>("skill", id)
                                .map_err(|_| "storage_error")?
                                .is_some()
                        {
                            return Err("skill_settings_conflict");
                        }
                        json!({"id":id,"source":"user","version":"1.0.0","created_at_ms":now_ms(),
                            "instructions_ref":format!("nola://skills/{id}"),"category":"user","required_tools":[]})
                    }
                };
                if record["display_name"] != name
                    || record["enabled"] != enabled
                    || description.is_some_and(|v| record["summary"] != v)
                    || content.is_some_and(|v| record["instructions_text"] != v)
                {
                    record["display_name"] = json!(name);
                    record["enabled"] = json!(enabled);
                    if let Some(v) = description {
                        record["summary"] = json!(v);
                    }
                    if let Some(v) = content {
                        if record["instructions_text"] != v {
                            record["version"] = json!(new_id());
                        }
                        record["instructions_text"] = json!(v);
                    }
                    result.records.push(record);
                }
            }
            for id in baseline.iter().filter_map(|r| r["id"].as_str()).filter(|id| !ids.contains(id)) {
                if files.contains_key(id) {
                    overlays.insert(id.to_owned(), json!({"id":id,"source":"hidden"}));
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
                let enabled = !disabled
                    .contains(&record["display_name"].as_str().unwrap_or_default().to_ascii_lowercase());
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
        if tx.get_kv(SETTINGS_REVISION)?.and_then(|v| v.as_u64()).unwrap_or(1) != self.revision {
            return Ok(false);
        }
        for mut record in self.records {
            let revision = record["revision"].as_u64().unwrap_or(0);
            record["revision"] = json!(revision
                .checked_add(1)
                .ok_or_else(|| StoreError::Other("revision_conflict".into()))?);
            record["updated_at_ms"] = json!(now_ms());
            write_skill(tx, &record)?;
        }
        for (name, enabled) in self.switches {
            tx.set_kv(&skill_disabled_kv_key(&name), &json!(!enabled))?;
        }
        settings["skills"] = Value::Array(self.overlays);
        advance_skill_revision(tx)?;
        Ok(true)
    }
}

fn is_valid_github_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Parse and validate a GitHub skill reference (`owner/repo`, `owner/repo/path/SKILL.md`,
/// `https://github.com/owner/repo/...`, or `https://raw.githubusercontent.com/...`) and prepare
/// its installation descriptor and destination directory inside `skills_dir` for `nola skills install` & mobile FFI.
pub fn prepare_github_skill_package(
    query_or_url: &str,
    skills_dir: &Path,
) -> Result<Value, String> {
    let trimmed = query_or_url.trim();
    if trimmed.is_empty() {
        return Err("skill package reference must not be empty".into());
    }

    let (owner, repo, branch, skill_path): (String, String, String, String) =
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            let parsed = url::Url::parse(trimmed)
                .map_err(|e| format!("invalid GitHub skill URL: {e}"))?;
            if parsed.scheme() != "https" {
                return Err("GitHub skill URL must use https://".into());
            }
            let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
            let segs: Vec<&str> = parsed
                .path_segments()
                .map(|s| s.filter(|p| !p.is_empty()).collect())
                .unwrap_or_default();
            if host == "github.com" || host == "www.github.com" {
                if segs.len() < 2 {
                    return Err("GitHub URL must include owner/repo".into());
                }
                let owner = segs[0].to_string();
                let repo = segs[1].trim_end_matches(".git").to_string();
                let (branch, path) = if segs.len() >= 4 && (segs[2] == "blob" || segs[2] == "tree")
                {
                    let br = segs[3].to_string();
                    let rest = if segs.len() > 4 {
                        segs[4..].join("/")
                    } else {
                        "SKILL.md".to_string()
                    };
                    (
                        br,
                        if rest.ends_with(".md") {
                            rest
                        } else {
                            format!("{}/SKILL.md", rest.trim_end_matches('/'))
                        },
                    )
                } else {
                    ("HEAD".to_string(), "SKILL.md".to_string())
                };
                (owner, repo, branch, path)
            } else if host == "raw.githubusercontent.com" {
                if segs.len() < 4 {
                    return Err(
                        "raw.githubusercontent.com URL must include owner/repo/branch/path".into(),
                    );
                }
                (
                    segs[0].to_string(),
                    segs[1].to_string(),
                    segs[2].to_string(),
                    segs[3..].join("/"),
                )
            } else {
                return Err(format!(
                    "unsupported skill host '{host}'; expected github.com or raw.githubusercontent.com"
                ));
            }
        } else {
            let segs: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
            if segs.len() < 2 {
                return Err("skill spec must be 'owner/repo' or a GitHub URL".into());
            }
            let owner = segs[0].to_string();
            let repo = segs[1].to_string();
            let path = if segs.len() == 2 {
                "SKILL.md".to_string()
            } else {
                let tail = segs[2..].join("/");
                if tail.ends_with(".md") {
                    tail
                } else {
                    format!("{}/SKILL.md", tail.trim_end_matches('/'))
                }
            };
            (owner, repo, "HEAD".to_string(), path)
        };

    if !is_valid_github_segment(&owner)
        || !is_valid_github_segment(&repo)
        || !is_valid_github_segment(&branch)
    {
        return Err("invalid GitHub owner, repo, or branch segment".into());
    }
    let clean_path = skill_path.trim_start_matches('/');
    if clean_path.is_empty()
        || clean_path.contains('?')
        || clean_path.contains('#')
        || clean_path.contains('\\')
        || !clean_path.split('/').all(is_valid_github_segment)
    {
        return Err("invalid skill_path segment or traversal forbidden".into());
    }

    let derived_name = Path::new(clean_path)
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&repo);
    let safe_name: String = derived_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if safe_name.is_empty() {
        return Err("could not derive valid local skill name".into());
    }

    let raw_url = format!(
        "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{clean_path}"
    );
    let manifest_rel = match Path::new(clean_path).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            format!(
                "{}/NOLA_MANIFEST.json",
                parent.to_string_lossy().replace('\\', "/")
            )
        }
        _ => "NOLA_MANIFEST.json".to_string(),
    };
    let manifest_url = format!(
        "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{manifest_rel}"
    );
    let dest_dir = skills_dir.join(&safe_name);
    let dest_file = dest_dir.join("SKILL.md");

    Ok(json!({
        "name": safe_name,
        "repo": format!("{owner}/{repo}"),
        "owner": owner,
        "repository": repo,
        "branch": branch,
        "skill_path": clean_path,
        "raw_url": raw_url,
        "manifest_url": manifest_url,
        "base_directory": dest_dir.display().to_string(),
        "dest_file": dest_file.display().to_string()
    }))
}

fn github_http_client() -> Result<reqwest::blocking::Client, (&'static str, String)> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| ("http_error", e.to_string()))
}

/// Search GitHub repositories for Nola skills using the GitHub Search API.
pub fn search_github_skills(
    query: &str,
    limit: Option<usize>,
) -> Result<Vec<Value>, (&'static str, String)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(("invalid_argument", "query must not be empty".into()));
    }
    let per_page = limit.unwrap_or(10).clamp(1, 30);
    let client = github_http_client()?;
    let resp = client
        .get("https://api.github.com/search/repositories")
        .query(&[
            ("q", format!("{trimmed} skill")),
            ("per_page", per_page.to_string()),
        ])
        .send()
        .map_err(|e| ("github_error", e.to_string()))?;
    let status = resp.status();
    let body: Value = resp
        .json()
        .map_err(|e| ("github_error", e.to_string()))?;
    if !status.is_success() {
        let detail = body
            .get("message")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("GitHub search failed");
        return Err(("github_error", format!("GitHub API HTTP {status}: {detail}")));
    }
    let items: Vec<Value> = body
        .get("items")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|r| {
                    json!({
                        "repo": r["full_name"],
                        "description": r["description"],
                        "stars": r["stargazers_count"],
                        "url": r["html_url"],
                        "default_branch": r["default_branch"],
                        "updated_at": r["updated_at"]
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(items)
}

/// Validate and resolve a GitHub skill install request (`source` plus optional `skill_path`,
/// `git_ref`, and local `name` overrides) into a canonical installation descriptor without
/// performing any network I/O.
pub fn resolve_github_skill_install_spec(
    source: &str,
    skill_path: Option<&str>,
    git_ref: Option<&str>,
    name: Option<&str>,
    skills_dir: &Path,
) -> Result<Value, (&'static str, String)> {
    let pkg = prepare_github_skill_package(source, skills_dir)
        .map_err(|e| ("invalid_source", e))?;
    let owner = pkg["owner"]
        .as_str()
        .ok_or(("invalid_source", "missing GitHub owner".into()))?
        .to_string();
    let repo = pkg["repository"]
        .as_str()
        .ok_or(("invalid_source", "missing GitHub repository".into()))?
        .to_string();
    let mut branch = pkg["branch"]
        .as_str()
        .unwrap_or("HEAD")
        .to_string();
    let mut clean_path = pkg["skill_path"]
        .as_str()
        .unwrap_or("SKILL.md")
        .to_string();
    let mut safe_name = pkg["name"]
        .as_str()
        .unwrap_or(&repo)
        .to_string();

    if let Some(raw_ref) = git_ref.map(str::trim).filter(|s| !s.is_empty()) {
        if !is_valid_github_segment(raw_ref) {
            return Err(("invalid_ref", "invalid GitHub ref".into()));
        }
        branch = raw_ref.to_string();
    }

    if let Some(raw_path) = skill_path.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = raw_path.trim_start_matches('/').trim_end_matches('/');
        if stripped.is_empty()
            || stripped.contains('?')
            || stripped.contains('#')
            || stripped.contains('\\')
            || !stripped.split('/').all(is_valid_github_segment)
        {
            return Err((
                "invalid_path",
                "invalid skill_path segment or traversal forbidden".into(),
            ));
        }
        clean_path = if stripped.ends_with(".md") {
            stripped.to_string()
        } else {
            format!("{stripped}/SKILL.md")
        };
        if name.map(str::trim).filter(|s| !s.is_empty()).is_none() {
            let derived = Path::new(&clean_path)
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&repo);
            let sanitized: String = derived
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if sanitized.is_empty() {
                return Err(("invalid_name", "could not derive valid local skill name".into()));
            }
            safe_name = sanitized;
        }
    }

    if let Some(raw_name) = name.map(str::trim).filter(|s| !s.is_empty()) {
        let sanitized: String = raw_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if sanitized.is_empty() {
            return Err(("invalid_name", "invalid skill name".into()));
        }
        safe_name = sanitized;
    }

    let raw_url = format!(
        "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{clean_path}"
    );
    let manifest_rel = match Path::new(&clean_path).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            format!(
                "{}/NOLA_MANIFEST.json",
                parent.to_string_lossy().replace('\\', "/")
            )
        }
        _ => "NOLA_MANIFEST.json".to_string(),
    };
    let manifest_url = format!(
        "https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{manifest_rel}"
    );
    let dest_dir = skills_dir.join(&safe_name);
    let dest_file = dest_dir.join("SKILL.md");

    Ok(json!({
        "name": safe_name,
        "repo": format!("{owner}/{repo}"),
        "owner": owner,
        "repository": repo,
        "branch": branch,
        "skill_path": clean_path,
        "raw_url": raw_url,
        "manifest_url": manifest_url,
        "base_directory": dest_dir.display().to_string(),
        "dest_file": dest_file.display().to_string()
    }))
}

/// Validate, download, and atomically install a GitHub skill into `<workspace_root>/.nola/skills`.
pub fn install_github_skill(
    suite: &ModulesSuite,
    source: &str,
    skill_path: Option<&str>,
    git_ref: Option<&str>,
    name: Option<&str>,
) -> Result<Value, (&'static str, String)> {
    let skills_dir = suite.workspace_root.join(".nola/skills");
    let pkg = resolve_github_skill_install_spec(source, skill_path, git_ref, name, &skills_dir)?;
    let safe_name = pkg["name"].as_str().unwrap_or("skill");
    let raw_url = pkg["raw_url"]
        .as_str()
        .ok_or(("invalid_source", "missing raw_url".into()))?;
    let (dest, dest_dir, manifest_loaded, installed_files) =
        download_github_skill_files(&skills_dir, safe_name, raw_url)?;
    let catalog = discover_skills_detailed(
        &suite.store,
        &suite.workspace_root,
        suite.user_home.as_deref(),
    );
    let installed_entry = catalog
        .iter()
        .find(|skill| skill["path"].as_str().is_some_and(|path| Path::new(path) == dest));
    let load_name = installed_entry.and_then(|skill| skill["name"].as_str());
    let description = installed_entry
        .and_then(|skill| skill["description"].as_str())
        .unwrap_or("");
    Ok(json!({
        "name": safe_name,
        "load_name": load_name,
        "description": description,
        "repo": pkg["repo"],
        "branch": pkg["branch"],
        "skill_path": pkg["skill_path"],
        "raw_url": raw_url,
        "path": dest.display().to_string(),
        "base_directory": dest_dir.display().to_string(),
        "manifest_loaded": manifest_loaded,
        "supporting_files": installed_files
    }))
}

/// Download and validate the instruction file and optional manifest resources.
pub fn download_github_skill_files(
    skills_dir: &Path,
    name: &str,
    raw_url: &str,
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    if !is_valid_github_segment(name) || !raw_url.starts_with("https://raw.githubusercontent.com/") {
        return Err(("invalid_source", "Invalid Skill package destination or origin".into()));
    }
    let client = github_http_client()?;
    let fetch = |url: &str, optional: bool| -> Result<Option<Vec<u8>>, String> {
        let response = client.get(url).send().map_err(|e| e.to_string())?;
        if optional && response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(format!("{url}: HTTP {}", response.status()));
        }
        let mut bytes = Vec::new();
        response
            .take(MAX_SKILL_DOWNLOAD_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_SKILL_DOWNLOAD_BYTES {
            return Err(format!("{url} exceeds {MAX_SKILL_DOWNLOAD_BYTES} bytes"));
        }
        Ok(Some(bytes))
    };
    fetch_and_install_skill(skills_dir, name, raw_url, fetch)
}

fn parse_skill_md(path: &Path, raw: &str) -> Option<SkillDescriptor> {
    let fallback_name = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_string();

    let normalized = raw.replace("\r\n", "\n");
    let mut name = fallback_name;
    let mut description = String::new();
    let mut body = normalized.trim().to_string();

    if let Some(rest) = normalized.strip_prefix("---\n") {
        let fm_and_tail = rest
            .split_once("\n---\n")
            .or_else(|| rest.strip_suffix("\n---").map(|fm| (fm, "")));
        if let Some((fm, tail)) = fm_and_tail {
            let mut lines = fm.lines().peekable();
            while let Some(line) = lines.next() {
                if let Some(v) = line.strip_prefix("name:") {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        name = v.to_string();
                    }
                } else if let Some(v) = line.strip_prefix("description:") {
                    let trimmed = v.trim();
                    if matches!(trimmed, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                        let mut parts = Vec::new();
                        while let Some(&next) = lines.peek() {
                            if next.starts_with(' ') || next.starts_with('\t') {
                                parts.push(next.trim());
                                lines.next();
                            } else if next.trim().is_empty() {
                                lines.next();
                            } else {
                                break;
                            }
                        }
                        description = parts.join(" ");
                    } else {
                        description = trimmed.trim_matches('"').trim_matches('\'').to_string();
                    }
                }
            }
            body = tail.trim().to_string();
        }
    }

    Some(SkillDescriptor {
        name,
        description,
        path: path.display().to_string(),
        body,
    })
}

pub fn validate_skill_relative_file_path(rel: &str) -> Result<PathBuf, String> {
    let normalized = rel.trim().replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains('?')
        || normalized.contains('#')
    {
        return Err(format!("invalid supporting skill file path '{rel}'"));
    }
    let mut clean = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || !is_valid_github_segment(seg) {
            return Err(format!(
                "unsafe path segment '{seg}' in supporting skill file '{rel}'"
            ));
        }
        clean.push(seg);
    }
    if clean.as_os_str().is_empty()
        || clean
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(format!("invalid relative skill file path '{rel}'"));
    }
    Ok(clean)
}

/// Extract and safely validate optional `files` list from `NOLA_MANIFEST.json`
/// (enforcing path traversal checks and the 16-file limit).
pub fn extract_manifest_supporting_files(manifest: &Value) -> Result<Vec<String>, String> {
    let Some(arr) = manifest.get("files").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    if arr.len() > MAX_SUPPORTING_SKILL_FILES {
        return Err(format!(
            "NOLA_MANIFEST.json declares {} supporting files (max {MAX_SUPPORTING_SKILL_FILES})",
            arr.len()
        ));
    }
    let mut out = Vec::new();
    for entry in arr {
        let Some(raw) = entry.as_str() else {
            return Err("NOLA_MANIFEST.json 'files' entries must be strings".into());
        };
        let validated = validate_skill_relative_file_path(raw)?;
        let canonical = validated.to_string_lossy().replace('\\', "/");
        if canonical != "SKILL.md" && canonical != "NOLA_MANIFEST.json" && !out.contains(&canonical)
        {
            out.push(canonical);
        }
    }
    Ok(out)
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(SkillLoadTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(SkillSkipTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(GithubSkillTool {
        suite: Arc::clone(suite),
    }));
}

struct GithubSkillTool {
    suite: Arc<ModulesSuite>,
}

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
        if !ctx.network_allowed {
            return err_tool("network_denied", "github_skill blocked by network policy");
        }
        let a = Args(&args);
        match a.str_or("action", "find") {
            "find" => {
                let q = a.str_trimmed("query").unwrap_or("SKILL.md");
                match search_github_skills(q, a.u64("limit").map(|n| n as usize)) {
                    Ok(items) => {
                        let count = items.len();
                        ok_json(
                            json!({"count": count, "repositories": items}),
                            format!("Found {count} GitHub skill repo(s)"),
                        )
                    }
                    Err((code, msg)) => err_tool(code, msg),
                }
            }
            "install" => {
                let client = match github_http_client() {
                    Ok(c) => c,
                    Err((code, msg)) => return err_tool(code, msg),
                };
                let Some(repo) = a.str("repo") else {
                    return err_tool("missing_param", "missing 'repo' (owner/name)");
                };
                let parts: Vec<&str> = repo.split('/').collect();
                if parts.len() != 2 || !is_valid_github_segment(parts[0]) || !is_valid_github_segment(parts[1]) {
                    return err_tool("invalid_repo", "repo must strictly be 'owner/name' using [A-Za-z0-9._-]");
                }
                let skill_path = a.str_or("skill_path", "SKILL.md").trim_start_matches('/');
                if skill_path.is_empty()
                    || skill_path.contains(['?', '#', '\\'])
                    || !skill_path.split('/').all(is_valid_github_segment)
                {
                    return err_tool("invalid_path", "invalid skill_path segment or traversal forbidden");
                }
                let safe_name: String = a
                    .str_or("name", parts[1])
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if safe_name.is_empty() {
                    return err_tool("invalid_name", "invalid skill name");
                }
                let branch = a.str_or("branch", "HEAD");
                if !is_valid_github_segment(branch) {
                    return err_tool("invalid_repo", "invalid GitHub ref");
                }
                let raw_url = format!("https://raw.githubusercontent.com/{repo}/{branch}/{skill_path}");
                let fetch = |url: &str, optional: bool| -> Result<Option<Vec<u8>>, String> {
                    let response = client.get(url).send().map_err(|e| e.to_string())?;
                    if optional && response.status() == reqwest::StatusCode::NOT_FOUND {
                        return Ok(None);
                    }
                    if !response.status().is_success() {
                        return Err(format!("{url}: HTTP {}", response.status()));
                    }
                    let mut bytes = Vec::new();
                    response.take(MAX_SKILL_DOWNLOAD_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    if bytes.len() as u64 > MAX_SKILL_DOWNLOAD_BYTES {
                        return Err(format!("{url} exceeds {MAX_SKILL_DOWNLOAD_BYTES} bytes"));
                    }
                    Ok(Some(bytes))
                };
                let root = self.suite.workspace_root.join(".nola/skills");
                match fetch_and_install_skill(&root, &safe_name, &raw_url, fetch) {
                    Ok((dest, dest_dir, manifest_loaded, installed_files)) => {
                        let catalog = discover_skills_detailed(
                            &self.suite.store, &self.suite.workspace_root, self.suite.user_home.as_deref(),
                        );
                        let load_name = catalog
                            .iter()
                            .find(|skill| skill["path"].as_str().is_some_and(|p| Path::new(p) == dest))
                            .and_then(|skill| skill["name"].as_str());
                        ok_json(
                            json!({
                                "installed": true, "name": safe_name, "load_name": load_name,
                                "path": dest.display().to_string(),
                                "base_directory": dest_dir.display().to_string(),
                                "manifest_loaded": manifest_loaded,
                                "supporting_files": installed_files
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

struct SkillLoadTool {
    suite: Arc<ModulesSuite>,
}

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

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let detailed = discover_skills_detailed(
            &self.suite.store,
            &self.suite.workspace_root,
            self.suite.user_home.as_deref(),
        );
        let Some(name) = Args(&args).str_trimmed("name") else {
            let list: Vec<Value> = detailed
                .into_iter()
                .map(|s| {
                    json!({
                        "id": s["id"], "name": s["name"], "description": s["description"],
                        "path": s["path"], "base_directory": s["base_directory"],
                        "enabled": s["enabled"], "manifest": s["manifest"]
                    })
                })
                .collect();
            let count = list.len();
            return ok_json(json!({"count": count, "skills": list}), format!("Discovered {count} skill(s)"));
        };
        let skill = if let Some(by_id) = detailed.iter().find(|s| s["id"].as_str() == Some(name)) {
            Some(by_id)
        } else {
            let mut candidates: Vec<_> = detailed
                .iter()
                .filter(|s| s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                .collect();
            if candidates.is_empty() {
                candidates.extend(detailed.iter().filter(|s| {
                    s["base_directory"]
                        .as_str()
                        .and_then(|base| Path::new(base).file_name())
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                }));
            }
            if candidates.len() > 1 {
                let ids: Vec<_> = candidates.iter().filter_map(|s| s["id"].as_str()).collect();
                return ToolExecutionResult::err_structured(
                    "ambiguous_skill",
                    ids.join(", "),
                    Some(json!({"candidate_ids": ids})),
                );
            }
            candidates.pop()
        };
        match skill {
            Some(skill) => {
                if skill["enabled"].as_bool() == Some(false) {
                    return err_tool("skill_disabled", format!("skill '{name}' is disabled"));
                }
                let sname = skill["name"].as_str().unwrap_or(name).to_string();
                ok_json(skill.clone(), format!("Loaded skill '{sname}'"))
            }
            None => err_tool("skill_not_found", format!("skill '{name}' not found")),
        }
    }
}

fn fetch_and_install_skill(
    root: &Path,
    name: &str,
    url: &str,
    fetch: impl Fn(&str, bool) -> Result<Option<Vec<u8>>, String>,
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    let required = |url: &str| {
        fetch(url, false)
            .and_then(|value| value.ok_or_else(|| format!("missing {url}")))
            .map_err(|e| ("download_failed", e))
    };
    let base = url.rsplit_once('/').expect("validated GitHub URL").0;
    let skill = required(url)?;
    let manifest =
        fetch(&format!("{base}/NOLA_MANIFEST.json"), true).map_err(|e| ("download_failed", e))?;
    let mut files = Vec::new();
    if let Some(bytes) = &manifest {
        let value =
            serde_json::from_slice(bytes).map_err(|e| ("invalid_manifest_json", e.to_string()))?;
        for path in
            extract_manifest_supporting_files(&value).map_err(|e| ("invalid_manifest_files", e))?
        {
            let bytes = required(&format!("{base}/{path}"))?;
            files.push((path.clone(), PathBuf::from(path), bytes));
        }
    }
    install_skill_bundle_atomically(root, name, &skill, manifest.as_deref(), &files)
}

fn install_skill_bundle_atomically(
    skills_root: &Path,
    safe_name: &str,
    skill_md_bytes: &[u8],
    manifest_bytes: Option<&[u8]>,
    supporting_files: &[(String, PathBuf, Vec<u8>)],
) -> Result<(PathBuf, PathBuf, bool, Vec<String>), (&'static str, String)> {
    // 1. Validate manifest and all supporting file paths BEFORE touching disk.
    if let Some(m_buf) = manifest_bytes {
        let manifest_val = serde_json::from_slice::<Value>(m_buf)
            .map_err(|e| ("invalid_manifest_json", format!("invalid NOLA_MANIFEST.json: {e}")))?;
        extract_manifest_supporting_files(&manifest_val)
            .map_err(|err| ("invalid_manifest_files", err))?;
    }
    for (rel, _, _) in supporting_files {
        validate_skill_relative_file_path(rel)
            .map_err(|err| ("invalid_manifest_files", err))?;
    }

    let reject_symlink = |p: &Path| -> Result<(), String> {
        if let Ok(meta) = fs::symlink_metadata(p) {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing to write through symlink '{}'", p.display()));
            }
        }
        Ok(())
    };
    let reject_symlink_chain = |root: &Path, rel: &Path| -> Result<(), String> {
        reject_symlink(root)?;
        let mut cur = root.to_path_buf();
        for comp in rel.components() {
            cur.push(comp.as_os_str());
            reject_symlink(&cur)?;
        }
        Ok(())
    };

    reject_symlink(skills_root).map_err(|e| ("symlink_rejected", e))?;
    if let Err(e) = fs::create_dir_all(skills_root) {
        return Err(("write_error", e.to_string()));
    }
    reject_symlink(skills_root).map_err(|e| ("symlink_rejected", e))?;

    let dest_dir = skills_root.join(safe_name);
    reject_symlink(&dest_dir).map_err(|e| ("symlink_rejected", e))?;
    // If an existing skill directory is present, also verify none of its existing ancestor/target
    // paths for the bundle are symlinks before staging.
    if dest_dir.exists() {
        reject_symlink(&dest_dir.join("SKILL.md")).map_err(|e| ("symlink_rejected", e))?;
        if manifest_bytes.is_some() {
            reject_symlink(&dest_dir.join("NOLA_MANIFEST.json"))
                .map_err(|e| ("symlink_rejected", e))?;
        }
        for (_, clean_rel, _) in supporting_files {
            reject_symlink_chain(&dest_dir, clean_rel).map_err(|e| ("symlink_rejected", e))?;
        }
    }

    let stage_dir = skills_root.join(format!(".{safe_name}.stage-{}", new_id()));
    let cleanup_stage = || {
        let _ = fs::remove_dir_all(&stage_dir);
    };

    if let Err(e) = fs::create_dir_all(&stage_dir) {
        return Err(("write_error", e.to_string()));
    }
    if let Err(e) = reject_symlink(&stage_dir) {
        cleanup_stage();
        return Err(("symlink_rejected", e));
    }

    let stage_skill_md = stage_dir.join("SKILL.md");
    if let Err(e) = fs::write(&stage_skill_md, skill_md_bytes) {
        cleanup_stage();
        return Err(("write_error", e.to_string()));
    }

    let mut manifest_loaded = false;
    if let Some(m_buf) = manifest_bytes {
        let manifest_dest = stage_dir.join("NOLA_MANIFEST.json");
        if let Err(e) = fs::write(&manifest_dest, m_buf) {
            cleanup_stage();
            return Err(("write_error", e.to_string()));
        }
        manifest_loaded = true;
    }

    let mut installed_files = Vec::new();
    for (rel, clean_rel, f_buf) in supporting_files {
        let target = stage_dir.join(clean_rel);
        if !path_within_workspace(&stage_dir, &target) {
            cleanup_stage();
            return Err((
                "invalid_manifest_files",
                format!("supporting file '{rel}' escapes skill directory"),
            ));
        }
        if let Err(e) = reject_symlink_chain(&stage_dir, clean_rel) {
            cleanup_stage();
            return Err(("symlink_rejected", e));
        }
        if let Some(parent) = target.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                cleanup_stage();
                return Err(("write_error", e.to_string()));
            }
        }
        if let Err(e) = reject_symlink_chain(&stage_dir, clean_rel) {
            cleanup_stage();
            return Err(("symlink_rejected", e));
        }
        if !path_within_workspace(&stage_dir, &target) {
            cleanup_stage();
            return Err((
                "invalid_manifest_files",
                format!("supporting file '{rel}' escapes skill directory"),
            ));
        }
        if let Err(e) = fs::write(&target, f_buf) {
            cleanup_stage();
            return Err(("write_error", e.to_string()));
        }
        installed_files.push(rel.clone());
    }

    // Re-check symlink guards immediately prior to atomic swap into `dest_dir`.
    if let Err(e) = reject_symlink(skills_root).and_then(|_| reject_symlink(&dest_dir)) {
        cleanup_stage();
        return Err(("symlink_rejected", e));
    }

    if dest_dir.exists() {
        let backup_dir = skills_root.join(format!(".{safe_name}.backup-{}", new_id()));
        if let Err(e) = fs::rename(&dest_dir, &backup_dir) {
            cleanup_stage();
            return Err(("write_error", e.to_string()));
        }
        if let Err(e) = fs::rename(&stage_dir, &dest_dir) {
            let _ = fs::rename(&backup_dir, &dest_dir);
            cleanup_stage();
            return Err(("write_error", e.to_string()));
        }
        let _ = fs::remove_dir_all(&backup_dir);
    } else if let Err(e) = fs::rename(&stage_dir, &dest_dir) {
        cleanup_stage();
        return Err(("write_error", e.to_string()));
    }

    Ok((dest_dir.join("SKILL.md"), dest_dir, manifest_loaded, installed_files))
}

/// Explicitly record why an advertised skill was skipped for the current task (`skill_skip`).
pub struct SkillSkipTool {
    suite: Arc<ModulesSuite>,
}

impl SkillSkipTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self {
        Self { suite }
    }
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
        let Some(name) = a.str_trimmed("name") else {
            return err_tool("missing_param", "missing 'name'");
        };
        let Some(reason) = a.str_trimmed("reason") else {
            return err_tool("missing_param", "missing 'reason'");
        };
        let session_id = a.str_trimmed("session_id").unwrap_or(ctx.session_id.as_str());
        let skip_id = new_id();
        let entry = json!({
            "id": skip_id, "name": name, "reason": reason,
            "session_id": session_id, "skipped_at_ms": now_ms()
        });
        let _ = self.suite.upsert_record(KIND_SKILL_SKIP, &skip_id, &entry);
        let _ = self.suite.store.append_event(session_id, "skill_skipped", entry.clone(), DEFAULT_MAX_EVENTS_PER_SCOPE);
        ok_json(entry, format!("Recorded skip for skill '{name}': {reason}"))
    }
}
