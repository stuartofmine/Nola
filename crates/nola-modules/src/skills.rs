// SPDX-License-Identifier: Apache-2.0
//! Skills discovery (`SKILL.md` with YAML frontmatter + optional `NOLA_MANIFEST.json`),
//! persistent enable/disable state (`kv` `skill_disabled:{name}`), GitHub skill package
//! preparation, and tail-safe `skill_load` tool.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use nola_store::{Store, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{path_within_workspace, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, CapabilityDomain, SkillDescriptor, ToolExecutionResult, ToolSchema, ToolSpec,
    ToolTier,
};
use serde_json::{json, Value};

use crate::ModulesSuite;

const MAX_SKILL_DOWNLOAD_BYTES: u64 = 256 * 1024;
const MAX_SUPPORTING_SKILL_FILES: usize = 16;
pub const KIND_SKILL_SKIP: &str = "skill_skip";

pub fn skill_disabled_kv_key(name: &str) -> String {
    format!("skill_disabled:{}", name.trim().to_ascii_lowercase())
}

/// Check whether a skill is enabled in the store (defaults to `true`).
pub fn is_skill_enabled(store: &Store, name: &str) -> bool {
    let key = skill_disabled_kv_key(name);
    match store.get_kv(&key).ok().flatten() {
        Some(Value::Bool(disabled)) => !disabled,
        _ => true,
    }
}

/// Persist a skill's enabled/disabled toggle under `kv` key `skill_disabled:{name}`.
pub fn set_skill_enabled(
    store: &Store,
    name: &str,
    enabled: bool,
) -> Result<(), nola_store::StoreError> {
    let key = skill_disabled_kv_key(name);
    store.set_kv(&key, &Value::Bool(!enabled))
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
    ]
}

fn read_skill_manifest(skill_file: &Path) -> Option<Value> {
    let parent = skill_file.parent()?;
    let manifest_path = parent.join("NOLA_MANIFEST.json");
    let raw = fs::read_to_string(manifest_path).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

pub fn discover_skills(workspace_root: &Path, user_home: Option<&Path>) -> Vec<SkillDescriptor> {
    discover_skills_with_store(None, workspace_root, user_home)
}

pub fn discover_skills_with_store(store: Option<&Store>, workspace_root: &Path, user_home: Option<&Path>) -> Vec<SkillDescriptor> {
    let mut roots = vec![workspace_root.join(".nola/skills")];
    if let Some(home) = user_home {
        roots.push(home.join(".nola/skills"));
    }
    if let Some(store) = store {
        roots.extend(crate::local_models_plugins::installed_skill_dirs(store, workspace_root));
    }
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
                || !path_within_workspace(&root, &skill_file) {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&skill_file) {
                if let Some(mut desc) = parse_skill_md(&skill_file, &raw) {
                    if let Some(manifest) = read_skill_manifest(&skill_file) {
                        if let Some(m_name) = manifest
                            .get("name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                        {
                            desc.name = m_name.to_string();
                        }
                        if desc.description.is_empty() {
                            if let Some(m_desc) =
                                manifest.get("description").and_then(|v| v.as_str())
                            {
                                desc.description = m_desc.to_string();
                            }
                        }
                    }
                    if !out.iter().any(|s: &SkillDescriptor| s.name == desc.name) {
                        out.push(desc);
                    }
                }
            }
        }
    }
    for builtin in builtin_skills() {
        if !out.iter().any(|s| s.name == builtin.name) {
            out.push(builtin);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Store user-authored entries and edits independently of the live filesystem catalog.
pub fn skill_settings_edits(
    base: &[SkillDescriptor],
    entries: &[Value],
    baseline: &[Value],
    previous: &[Value],
) -> Result<Vec<Value>, &'static str> {
    let mut edits = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for entry in entries {
        let name = entry["name"]
            .as_str()
            .or(entry["id"].as_str())
            .unwrap_or("")
            .trim();
        let id = entry["id"].as_str().unwrap_or(name).trim();
        if name.is_empty()
            || id.is_empty()
            || !ids.insert(id)
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err("invalid_skill_identity");
        }
        let original = base.iter().find(|s| s.name == id);
        if original.is_none()
            && matches!(
                entry["source"].as_str(),
                Some("discovered" | "built_in" | "builtin")
            )
        {
            continue;
        }
        let mut edit =
            json!({"id":id, "source":if original.is_some() {"override"} else {"custom"}});
        for (key, value, default) in [
            ("name", Some(name), original.map(|s| s.name.as_str())),
            (
                "description",
                entry["description"].as_str(),
                original.map(|s| s.description.as_str()),
            ),
            (
                "content",
                entry["content"].as_str().or(entry["body"].as_str()),
                original.map(|s| s.body.as_str()),
            ),
        ] {
            if value.is_some() && value != default {
                edit[key] = json!(value);
            }
        }
        if original.is_none() || edit.as_object().is_some_and(|m| m.len() > 2) {
            edits.push(edit);
        }
    }
    for original in base {
        if !ids.contains(original.name.as_str())
            && !original.path.starts_with("builtin://")
            && (baseline.iter().any(|row| row["id"] == original.name)
                || previous
                    .iter()
                    .any(|row| row["id"] == original.name && row["source"] == "hidden"))
        {
            edits.push(json!({"id": original.name, "source":"hidden"}));
        }
    }
    Ok(edits)
}

/// Shared catalog consumed by skill_load and settings. Filesystem paths and manifests
/// always come from discovery; user-authored instructions have no backing directory.
pub fn discover_skills_detailed(
    store: Option<&Store>,
    workspace_root: &Path,
    user_home: Option<&Path>,
) -> Vec<Value> {
    let settings = store.and_then(|s| s.get_kv("agent_settings").ok().flatten());
    let edits = settings
        .as_ref()
        .and_then(|s| s["skills"].as_array())
        .into_iter()
        .flatten();
    let mut catalog = std::collections::BTreeMap::new();
    for skill in discover_skills_with_store(store, workspace_root, user_home) {
        let built_in = skill.path.starts_with("builtin://");
        let path = Path::new(&skill.path);
        let base_directory = (!built_in).then(|| path.parent()).flatten();
        let manifest = (!built_in).then(|| read_skill_manifest(path)).flatten();
        let item = json!({
            "id":skill.name, "name":skill.name, "description":skill.description, "body":skill.body,
            "path":skill.path, "base_directory":base_directory, "manifest":manifest,
            "source":if built_in {"builtin"} else {"discovered"}
        });
        catalog.insert(skill.name, item);
    }
    for entry in edits {
        let Some(id) = entry["id"].as_str().or(entry["name"].as_str()) else {
            continue;
        };
        match entry["source"].as_str() {
            Some("hidden") => {
                catalog.remove(id);
            }
            Some("override") => {
                if let Some(item) = catalog.get_mut(id) {
                    for (key, target) in [
                        ("name", "name"),
                        ("description", "description"),
                        ("content", "body"),
                    ] {
                        if let Some(value) = entry[key].as_str() {
                            item[target] = json!(value);
                        }
                    }
                }
            }
            // Older saved settings can contain a materialized disk or built-in catalog.
            Some("built_in" | "builtin" | "discovered") => {}
            _ if !catalog.contains_key(id) => {
                catalog.insert(
                    id.to_owned(),
                    json!({
                        "id":id,"name":entry["name"].as_str().unwrap_or(id), "source":"custom",
                        "description":entry["description"].as_str().unwrap_or(""),
                        "body":entry["content"].as_str().or(entry["body"].as_str()).unwrap_or(""),
                        "path":null,"manifest":null,"base_directory":null
                    }),
                );
            }
            _ => {}
        }
    }
    catalog
        .into_values()
        .map(|mut item| {
            item["enabled"] = json!(
                store.is_none_or(|s| is_skill_enabled(s, item["name"].as_str().unwrap_or("")))
            );
            item
        })
        .collect()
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
        Some(&suite.store),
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
        if let Some((fm, tail)) = rest.split_once("\n---\n") {
            for line in fm.lines() {
                if let Some(v) = line.strip_prefix("name:") {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        name = v.to_string();
                    }
                } else if let Some(v) = line.strip_prefix("description:") {
                    description = v.trim().trim_matches('"').trim_matches('\'').to_string();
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
        ToolSpec {
            schema: ToolSchema {
                name: "github_skill".into(),
                description: "Search GitHub for Nola SKILL.md repositories or install a skill into .nola/skills (action: find|install).".into(),
                parameters: json!({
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
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Network,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if !ctx.network_allowed {
            return ToolExecutionResult::err_structured(
                "network_denied",
                "github_skill blocked by network policy",
                None,
            );
        }
        match args.get("action").and_then(|v| v.as_str()).unwrap_or("find") {
            "find" => {
                let q = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("SKILL.md");
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                match search_github_skills(q, limit) {
                    Ok(items) => {
                        let count = items.len();
                        ToolExecutionResult::ok_structured(
                            json!({"count": count, "repositories": items}),
                            format!("Found {count} GitHub skill repo(s)"),
                        )
                    }
                    Err((code, msg)) => ToolExecutionResult::err_structured(code, msg, None),
                }
            }
            "install" => {
                let client = match github_http_client() {
                    Ok(c) => c,
                    Err((code, msg)) => return ToolExecutionResult::err_structured(code, msg, None),
                };
                let Some(repo) = args.get("repo").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'repo' (owner/name)", None);
                };
                let parts: Vec<&str> = repo.split('/').collect();
                if parts.len() != 2
                    || !is_valid_github_segment(parts[0])
                    || !is_valid_github_segment(parts[1])
                {
                    return ToolExecutionResult::err_structured(
                        "invalid_repo",
                        "repo must strictly be 'owner/name' using [A-Za-z0-9._-]",
                        None,
                    );
                }
                let skill_path = args
                    .get("skill_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("SKILL.md")
                    .trim_start_matches('/');
                if skill_path.is_empty()
                    || skill_path.contains('?')
                    || skill_path.contains('#')
                    || skill_path.contains('\\')
                    || !skill_path.split('/').all(is_valid_github_segment)
                {
                    return ToolExecutionResult::err_structured(
                        "invalid_path",
                        "invalid skill_path segment or traversal forbidden",
                        None,
                    );
                }
                let name = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or(parts[1]);
                let safe_name: String = name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if safe_name.is_empty() {
                    return ToolExecutionResult::err_structured("invalid_name", "invalid skill name", None);
                }
                let branch = args.get("branch").and_then(Value::as_str).unwrap_or("HEAD");
                if !is_valid_github_segment(branch) {
                    return ToolExecutionResult::err_structured("invalid_repo", "invalid GitHub ref", None);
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
                    response.take(MAX_SKILL_DOWNLOAD_BYTES + 1).read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    if bytes.len() as u64 > MAX_SKILL_DOWNLOAD_BYTES {
                        return Err(format!("{url} exceeds {MAX_SKILL_DOWNLOAD_BYTES} bytes"));
                    }
                    Ok(Some(bytes))
                };
                let root = self.suite.workspace_root.join(".nola/skills");
                match fetch_and_install_skill(&root, &safe_name, &raw_url, fetch) {
                    Ok((dest, dest_dir, manifest_loaded, installed_files)) => {
                        let catalog = discover_skills_detailed(
                            Some(&self.suite.store), &self.suite.workspace_root, self.suite.user_home.as_deref(),
                        );
                        let load_name = catalog.iter()
                            .find(|skill| skill["path"].as_str().is_some_and(|path| Path::new(path) == dest))
                            .and_then(|skill| skill["name"].as_str());
                        ToolExecutionResult::ok_structured(
                            json!({
                                "installed": true,
                                "name": safe_name,
                                "load_name": load_name,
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
                    Err((code, msg)) => {
                        ToolExecutionResult::err_structured(code, msg, None)
                    }
                }
            }
            other => ToolExecutionResult::err_structured("invalid_action", format!("unsupported github_skill action '{other}'"), None),
        }
    }
}

struct SkillLoadTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for SkillLoadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "skill_load".into(),
                description: "List skills or load instructions by name. Call skill_load alone in its tool batch, then use the returned instructions before making other tool calls.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Exact skill ID, unique display name, or unique installation directory. Omit to list skills and IDs." }
                    }
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let detailed = discover_skills_detailed(
            Some(&self.suite.store),
            &self.suite.workspace_root,
            self.suite.user_home.as_deref(),
        );
        let Some(name) = args
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            let list: Vec<Value> = detailed
                .into_iter()
                .map(|s| {
                    json!({
                        "id": s["id"],
                        "name": s["name"],
                        "description": s["description"],
                        "path": s["path"],
                        "base_directory": s["base_directory"],
                        "enabled": s["enabled"],
                        "manifest": s["manifest"]
                    })
                })
                .collect();
            let count = list.len();
            return ToolExecutionResult::ok_structured(
                json!({"count": count, "skills": list}),
                format!("Discovered {count} skill(s)"),
            );
        };
        let name = name.trim();
        let skill = if let Some(by_id) = detailed.iter().find(|s| s["id"].as_str() == Some(name)) {
            Some(by_id)
        } else {
            let mut candidates: Vec<_> = detailed.iter()
                .filter(|s| s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                .collect();
            if candidates.is_empty() {
                candidates.extend(detailed.iter().filter(|s| {
                    s["base_directory"].as_str().and_then(|base| Path::new(base).file_name())
                        .and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name))
                }));
            }
            if candidates.len() > 1 {
                let ids: Vec<_> = candidates.iter().filter_map(|s| s["id"].as_str()).collect();
                return ToolExecutionResult::err_structured(
                    "ambiguous_skill", ids.join(", "), Some(json!({"candidate_ids": ids})),
                );
            }
            candidates.pop()
        };
        match skill {
            Some(skill) => {
                if skill.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                    return ToolExecutionResult::err_structured(
                        "skill_disabled",
                        format!("skill '{name}' is disabled"),
                        None,
                    );
                }
                let sname = skill["name"].as_str().unwrap_or(name).to_string();
                ToolExecutionResult::ok_structured(skill.clone(), format!("Loaded skill '{sname}'"))
            }
            None => ToolExecutionResult::err_structured(
                "skill_not_found",
                format!("skill '{name}' not found"),
                None,
            ),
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
        ToolSpec {
            schema: ToolSchema {
                name: "skill_skip".into(),
                description: "Explicitly record why an advertised skill was skipped for the current task.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Advertised skill name being skipped" },
                        "reason": { "type": "string", "description": "Concise rationale for skipping the skill" },
                        "session_id": { "type": "string", "description": "Optional session ID (defaults to current session)" }
                    },
                    "required": ["name", "reason"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(name) = args
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'name'", None);
        };
        let Some(reason) = args
            .get("reason")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'reason'", None);
        };
        let session_id = args
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(ctx.session_id.as_str());
        let ts = now_ms();
        let skip_id = new_id();
        let entry = json!({
            "id": skip_id,
            "name": name,
            "reason": reason,
            "session_id": session_id,
            "skipped_at_ms": ts
        });
        let _ = self.suite.upsert_record(KIND_SKILL_SKIP, &skip_id, &entry);
        let _ = self.suite.store.append_event(
            session_id,
            "skill_skipped",
            entry.clone(),
            DEFAULT_MAX_EVENTS_PER_SCOPE,
        );
        ToolExecutionResult::ok_structured(
            entry,
            format!("Recorded skip for skill '{name}': {reason}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_parse_manifest_persist_enabled_and_prepare_github_package() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join(".nola/skills/test-install-directory");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: release\n---\nRun cargo test before tagging.\n",
        )
        .unwrap();
        fs::write(
            skill_dir.join("NOLA_MANIFEST.json"),
            r#"{"name":"release","description":"Release checklist from manifest","version":"1.0.0"}"#,
        )
        .unwrap();

        let store = Store::open_in_memory().unwrap();
        assert!(is_skill_enabled(&store, "release"));
        set_skill_enabled(&store, "release", false).unwrap();
        assert!(!is_skill_enabled(&store, "release"));

        let detailed = discover_skills_detailed(Some(&store), dir.path(), None);
        let rel = detailed.iter().find(|s| s["name"] == "release").unwrap();
        assert_eq!(rel["description"], "Release checklist from manifest");
        assert_eq!(rel["enabled"], false);
        assert_eq!(rel["base_directory"], skill_dir.display().to_string());
        assert_eq!(rel["manifest"]["version"], "1.0.0");

        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().into(), None));
        let loader = SkillLoadTool { suite };
        let load = |name: &str| {
            loader
                .execute(&ToolContext::new(dir.path()), json!({"name":name}))
                .payload
                .to_model_value()
        };
        assert_eq!(load("test-install-directory")["error"], "skill_disabled");
        let base = discover_skills(dir.path(), None);
        let mut rows = detailed.clone();
        rows.push(json!({"id":"editor-id","name":"reviewer","content":"first draft"}));
        let mut edits = skill_settings_edits(&base, &rows, &detailed, &[]).unwrap();
        assert_eq!(edits.len(), 1);
        store
            .set_kv("agent_settings", &json!({"skills":edits}))
            .unwrap();
        assert_eq!(load("reviewer")["body"], "first draft");
        rows.last_mut().unwrap()["content"] = json!("revised draft");
        edits = skill_settings_edits(&base, &rows, &detailed, &edits).unwrap();
        store
            .set_kv("agent_settings", &json!({"skills":edits}))
            .unwrap();
        assert_eq!(load("reviewer")["body"], "revised draft");
        let mut duplicate = edits.clone();
        duplicate.push(json!({"id":"second-reviewer","name":"Reviewer","content":"another review"}));
        store.set_kv("agent_settings", &json!({"skills":duplicate})).unwrap();
        assert_eq!(load(" reviewer ")["error"], "ambiguous_skill");
        assert_eq!(load("editor-id")["body"], "revised draft");
        assert_eq!(load("second-reviewer")["body"], "another review");
        assert!(load("")["skills"].as_array().unwrap().iter().any(|s| s["id"] == "second-reviewer"));
        store.set_kv("agent_settings", &json!({"skills":edits})).unwrap();
        set_skill_enabled(&store, "reviewer", false).unwrap();
        assert_eq!(load("reviewer")["error"], "skill_disabled");
        rows.retain(|row| row["name"] != "reviewer");
        edits = skill_settings_edits(&base, &rows, &detailed, &edits).unwrap();
        store
            .set_kv("agent_settings", &json!({"skills":edits}))
            .unwrap();
        assert_eq!(load("reviewer")["error"], "skill_not_found");
        set_skill_enabled(&store, "release", true).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: release\n---\nFresh disk instructions.\n",
        )
        .unwrap();
        assert_eq!(load("release")["body"], "Fresh disk instructions.");
        assert_eq!(load("test-install-directory")["body"], load("release")["body"]);
        let pkg = prepare_github_skill_package(
            "https://github.com/acme/nola-skills/blob/main/skills/audit/SKILL.md",
            &dir.path().join(".nola/skills"),
        )
        .unwrap();
        assert_eq!(pkg["repo"], "acme/nola-skills");
        assert_eq!(pkg["name"], "audit");
        assert_eq!(
            pkg["raw_url"],
            "https://raw.githubusercontent.com/acme/nola-skills/main/skills/audit/SKILL.md"
        );
    }

    #[test]
    fn manifest_supporting_files_validate_traversal_limits_and_skill_skip_records_event() {
        // Valid supporting files list
        let ok = extract_manifest_supporting_files(&json!({
            "files": ["scripts/check.sh", "references/checklist.md"]
        }))
        .unwrap();
        assert_eq!(ok, vec!["scripts/check.sh", "references/checklist.md"]);

        // Reject traversal & absolute paths
        assert!(extract_manifest_supporting_files(&json!({
            "files": ["../escape.sh"]
        }))
        .is_err());
        assert!(extract_manifest_supporting_files(&json!({
            "files": ["/etc/passwd"]
        }))
        .is_err());

        // Reject > 16 files
        let too_many: Vec<String> = (0..17).map(|i| format!("file_{i}.txt")).collect();
        assert!(extract_manifest_supporting_files(&json!({ "files": too_many })).is_err());

        // SkillSkipTool persists skip event and module record
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None));
        let mut reg = ToolRegistry::default();
        register_tools(&suite, &mut reg);
        let ctx = ToolContext::new(dir.path()).with_session_id("sess-skip-1");
        let res = reg.execute(
            "skill_skip",
            &ctx,
            json!({"name": "tdd", "reason": "Pure documentation edit with no code changes"}),
        );
        assert!(!res.is_error);
        let evs = store.read_event_range("sess-skip-1", 1, 10).unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "skill_skipped");
        assert_eq!(evs[0].payload["name"], "tdd");
    }

    #[test]
    fn atomic_skill_install_rejects_malicious_manifest_without_leaving_files() {
        let dir = tempfile::tempdir().unwrap();
        let skills_root = dir.path().join(".nola/skills");
        let malicious_manifest = serde_json::to_vec(&json!({
            "files": ["../escape.sh"]
        }))
        .unwrap();

        let err = install_skill_bundle_atomically(
            &skills_root,
            "evil-skill",
            b"# Evil Skill",
            Some(&malicious_manifest),
            &[],
        )
        .unwrap_err();
        assert_eq!(err.0, "invalid_manifest_files");
        // Neither skill dir nor SKILL.md may exist on disk!
        assert!(!skills_root.join("evil-skill").exists());
        assert!(!skills_root.join("evil-skill/SKILL.md").exists());

        // Invalid JSON manifest also leaves nothing on disk
        let err_json = install_skill_bundle_atomically(
            &skills_root,
            "corrupt-skill",
            b"# Corrupt",
            Some(b"{not valid json"),
            &[],
        )
        .unwrap_err();
        assert_eq!(err_json.0, "invalid_manifest_json");
        assert!(!skills_root.join("corrupt-skill").exists());

        // A declared support file that fails to download must prevent publication.
        let url = "https://raw.githubusercontent.com/example/repo/pinned/skills/demo/SKILL.md";
        let result = fetch_and_install_skill(&skills_root, "incomplete", url, |url, optional| {
            if url.ends_with("SKILL.md") { Ok(Some(b"# test".to_vec())) }
            else if optional { Ok(Some(br#"{"files":["scripts/check.sh"]}"#.to_vec())) }
            else { Err(format!("missing {url}")) }
        });
        assert!(result.unwrap_err().1.ends_with("/pinned/skills/demo/scripts/check.sh"));
        assert!(!skills_root.join("incomplete").exists());

        // Valid bundle installs cleanly
        let valid_manifest = serde_json::to_vec(&json!({
            "files": ["scripts/run.sh"]
        }))
        .unwrap();
        let (dest, dest_dir, manifest_loaded, installed) = install_skill_bundle_atomically(
            &skills_root,
            "good-skill",
            b"# Good Skill",
            Some(&valid_manifest),
            &[(
                "scripts/run.sh".into(),
                PathBuf::from("scripts/run.sh"),
                b"echo ok".to_vec(),
            )],
        )
        .unwrap();
        assert!(dest.is_file());
        assert!(dest_dir.join("NOLA_MANIFEST.json").is_file());
        assert!(dest_dir.join("scripts/run.sh").is_file());
        assert!(manifest_loaded);
        assert_eq!(installed, vec!["scripts/run.sh"]);
    }

    #[test]
    fn p1_56_atomic_skill_upgrade_preserves_existing_on_failure_and_rejects_symlink_ancestors() {
        let dir = tempfile::tempdir().unwrap();
        let skills_root = dir.path().join("skills");

        // Install v1
        let (dest_v1, dest_dir, _, _) = install_skill_bundle_atomically(
            &skills_root,
            "upgrade-skill",
            b"# v1",
            None,
            &[(
                "sub/helper.sh".into(),
                PathBuf::from("sub/helper.sh"),
                b"echo v1".to_vec(),
            )],
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&dest_v1).unwrap(), "# v1");

        // Failed upgrade (invalid supporting path) must leave v1 completely intact!
        let err = install_skill_bundle_atomically(
            &skills_root,
            "upgrade-skill",
            b"# v2-broken",
            None,
            &[("../escape.sh".into(), PathBuf::from("../escape.sh"), b"bad".to_vec())],
        )
        .unwrap_err();
        assert_eq!(err.0, "invalid_manifest_files");
        assert_eq!(fs::read_to_string(&dest_v1).unwrap(), "# v1");
        assert_eq!(
            fs::read_to_string(dest_dir.join("sub/helper.sh")).unwrap(),
            "echo v1"
        );

        // Symlinked ancestor inside existing skill must be rejected without touching outside dir
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside");
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, dest_dir.join("evil_link")).unwrap();
            let sym_err = install_skill_bundle_atomically(
                &skills_root,
                "upgrade-skill",
                b"# v2-sym",
                None,
                &[(
                    "evil_link/nested/pwn.sh".into(),
                    PathBuf::from("evil_link/nested/pwn.sh"),
                    b"pwn".to_vec(),
                )],
            )
            .unwrap_err();
            assert_eq!(sym_err.0, "symlink_rejected");
            assert!(!outside.join("nested/pwn.sh").exists());
            assert_eq!(fs::read_to_string(&dest_v1).unwrap(), "# v1");
            let _ = fs::remove_file(dest_dir.join("evil_link"));
        }

        // Valid upgrade atomically replaces v1 with v2 and leaves no temp dirs behind
        install_skill_bundle_atomically(
            &skills_root,
            "upgrade-skill",
            b"# v2",
            None,
            &[(
                "sub/helper.sh".into(),
                PathBuf::from("sub/helper.sh"),
                b"echo v2".to_vec(),
            )],
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&dest_v1).unwrap(), "# v2");
        assert_eq!(
            fs::read_to_string(dest_dir.join("sub/helper.sh")).unwrap(),
            "echo v2"
        );
        let leftovers: Vec<_> = fs::read_dir(&skills_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.contains(".stage-") || name.contains(".backup-")
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover staging/backup dirs found");
    }
}
