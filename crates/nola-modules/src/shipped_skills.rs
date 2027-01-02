// SPDX-License-Identifier: AGPL-3.0-only
//! The Skills that come with Nola. Their packages lie in `skills/` and are part of the program, so every
//! device offers the same ones. A saved record counts only for what the person changed: whatever they
//! left alone follows the program and its translations.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::{fs, io};

use nola_store::{Store, StoreError};
use nola_types::{new_id, SkillDescriptor};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::skills::{parse_skill_md, skill_disabled_kv_key};

mod files { include!(concat!(env!("OUT_DIR"), "/shipped_skills.rs")); }

/// The names that Core used before it took over the Skills of the Mac app. Bots and tasks still hold them.
const EARLIER_NAMES: [(&str, &str); 4] = [
    ("code-review", "review-code"), ("deep-research", "conduct-deep-research"), ("meeting-summary", "assist-meetings"), ("tdd", "test-software"),
];
/// Summaries of earlier versions. A record that holds one was not rewritten by the person.
const EARLIER_SUMMARIES: [&str; 9] = [
    "Systematic security, correctness, and maintainability review workflow",
    "Structured multi-source research, synthesis, and citation verification",
    "Distill notes and discussions into decisions, owners, and action items",
    "Test-driven development loop (red -> green -> refactor)",
    "Inspect repository guidance, implement focused code changes and verify behavior with actual tools",
    "Review code changes for correctness, compatibility, security and missing regression coverage",
    "Design and execute meaningful software tests, diagnose failures and verify fixes",
    "Plan and create requested visual art using available image or vector tools, then inspect the result",
    "Find, download, configure, and validate a hardware-compatible open-source model variant",
];
/// The kind of every Skill that did not come with Nola.
pub const OWN: &str = "custom";
const TEXTS: [&str; 3] = ["display_name", "summary", "instructions_text"];
const REFERENCE: &str = "builtin://";
/// Where the Mac app once noted which of its Skills the person had removed.
pub const HIDDEN_BEFORE: &str = "product_setting:skill.builtin.hidden";

pub struct ShippedSkill {
    pub id: String,
    pub summary: String,
    pub category: String,
    pub body: String,
    pub manifest: Value,
    localized: Value,
    /// It has scripts or references of its own.
    has_files: bool,
}

fn text(path: &str) -> Option<&'static str> {
    let at = files::FILES.binary_search_by(|(name, _)| Path::new(name).cmp(Path::new(path))).ok()?;
    std::str::from_utf8(files::FILES[at].1).ok()
}

/// The kinds of Skills with their names in every language. Every list shows them in this order.
pub static CATEGORIES: LazyLock<Vec<Value>> = LazyLock::new(|| serde_json::from_str(text("categories.json").expect("Skill kinds")).expect("Skill kinds"));

static ALL: LazyLock<Vec<ShippedSkill>> = LazyLock::new(|| {
    let mut localized: BTreeMap<String, Value> = serde_json::from_str(text("localized.json").expect("Skill names")).expect("Skill names");
    let mut all: Vec<ShippedSkill> = files::FILES.iter().filter_map(|(path, _)| path.strip_suffix("/NOLA_MANIFEST.json")).map(|id| {
        let manifest: Value = text(&format!("{id}/NOLA_MANIFEST.json")).and_then(|raw| serde_json::from_str(raw).ok()).expect("Skill manifest");
        let read = |field: &str| manifest[field].as_str().unwrap_or_default().to_owned();
        let body = parse_skill_md(Path::new(id), text(&format!("{id}/SKILL.md")).expect("Skill text"), true).body;
        ShippedSkill {
            id: id.to_owned(), summary: read("summary"), category: read("category"), body, localized: localized.remove(id).unwrap_or_default(),
            has_files: files::FILES.iter().filter(|(path, _)| path.split_once('/').is_some_and(|(folder, _)| folder == id)).count() > 2, manifest,
        }
    }).collect();
    all.sort_by_key(|skill| (CATEGORIES.iter().position(|kind| kind["id"] == *skill.category), skill.id.clone()));
    all
});

impl ShippedSkill {
    /// Phones have no shell, and some programs exist only on a Mac.
    fn runs_here(&self) -> bool {
        self.manifest["platforms"].as_array().is_some_and(|all| all.iter().any(|name| name == std::env::consts::OS))
    }

    fn text(&self, field: &str) -> &str {
        match field { "summary" => &self.summary, "instructions_text" => &self.body, _ => &self.id }
    }

    /// The iPhone needs a UUID. The same Skill has the same one on every device.
    fn record_id(&self) -> String {
        let hash = hex::encode(&Sha256::digest(format!("nola-skill:{}", self.id))[..16]);
        format!("{}-{}-4{}-8{}-{}", &hash[..8], &hash[8..12], &hash[13..16], &hash[17..20], &hash[20..32])
    }

    /// Which of its texts the person rewrote.
    fn rewritten(&self, record: &Value) -> Vec<&'static str> {
        if let Some(fields) = record["edited"].as_array() { return TEXTS.into_iter().filter(|name| fields.iter().any(|field| field == name)).collect(); }
        // Records of earlier versions hold the whole text and do not say whose it is.
        let reference = record["instructions_ref"].as_str().unwrap_or_default();
        let held = |field: &str| record[field].as_str().unwrap_or_default();
        TEXTS.into_iter().filter(|field| match *field {
            "display_name" => current_name(held(field)) != Some(self.id.as_str()),
            "summary" => held(field).replace('`', "") != self.summary && !EARLIER_SUMMARIES.contains(&held(field)),
            // Every client gave a rewritten text a new version. The Mac kept its own in a folder.
            _ if reference.starts_with(REFERENCE) => record["version"] != "1.0.0",
            _ => reference.starts_with("nola://") || reference.contains("/built-in-skill-overrides/"),
        }).collect()
    }

    /// What every client shows: the shipped Skill with the changes of the person.
    fn record(&self, saved: Option<&Value>, enabled: bool) -> Value {
        let mut record = json!({
            "id": self.record_id(), "source": "built_in", "display_name": self.id, "summary": self.summary, "category": self.category,
            "instructions_ref": format!("{REFERENCE}{}", self.id), "instructions_text": self.body, "required_tools": [],
            // A Skill that nobody touched has no time of its own. Reads must return the same, whatever the clock says.
            "default_mode": "inline", "version": "1.0.0", "enabled": enabled, "revision": 1, "created_at_ms": 0, "updated_at_ms": 0,
        });
        let edited = saved.map(|saved| self.rewritten(saved)).unwrap_or_default();
        if let Some(saved) = saved {
            let kept = ["id", "version", "enabled", "revision", "created_at_ms", "updated_at_ms", "deleted_at_ms"];
            for field in kept.iter().chain(&edited) { if let Some(value) = saved.get(*field) { record[*field] = value.clone(); } }
        }
        // Translations describe the shipped texts. They never follow a text that the person wrote.
        let localized: serde_json::Map<_, _> = self.localized.as_object().into_iter().flatten()
            .filter(|(field, _)| !edited.contains(&field.as_str())).map(|(field, text)| (field.clone(), text.clone())).collect();
        if !localized.is_empty() { record["localized"] = Value::Object(localized); }
        record["edited"] = json!(edited);
        record
    }
}

/// The name that a Skill has now, for one that it has or had.
pub fn current_name(name: &str) -> Option<&'static str> {
    let now = EARLIER_NAMES.iter().find(|(old, _)| *old == name).map_or(name, |(_, now)| now);
    ALL.iter().find(|skill| skill.id == now).map(|skill| skill.id.as_str())
}

/// The shipped Skill that a record stands for. Records of the Mac app name it by their own id.
pub fn shipped(record: &Value) -> Option<&'static ShippedSkill> {
    if record["source"] != "built_in" { return None; }
    let name = record["instructions_ref"].as_str().and_then(|link| link.strip_prefix(REFERENCE)).or(record["id"].as_str())?;
    let now = current_name(name)?;
    ALL.iter().find(|skill| skill.id == now)
}

pub(crate) fn by_link(link: &Value) -> Option<&'static ShippedSkill> {
    let id = link.as_str()?.strip_prefix(REFERENCE)?;
    ALL.iter().find(|skill| skill.id == id)
}

/// Notes what the person changed, before a record is saved. The shipped translations are not saved.
pub(crate) fn note_changes(record: &mut Value) {
    let edited = shipped(record).map(|skill| TEXTS.into_iter().filter(|field| record[*field].as_str().is_some_and(|text| text != skill.text(field))).collect::<Vec<_>>());
    let Some(fields) = record.as_object_mut() else { return };
    fields.remove("localized");
    match edited { Some(edited) => fields.insert("edited".into(), json!(edited)), None => fields.remove("edited") };
}

/// The record as every client will read it once it is saved.
pub fn settled(mut record: Value) -> Value {
    note_changes(&mut record);
    match shipped(&record) { Some(skill) => skill.record(Some(&record), true), None => record }
}

/// Gives a built-in Skill its shipped name, summary and instructions back. It stays on or off as it is.
pub fn reset(record: &mut Value) -> bool {
    let Some(skill) = shipped(record) else { return false };
    for field in TEXTS { record[field] = json!(skill.text(field)); }
    true
}

pub fn builtin_skills() -> Vec<SkillDescriptor> {
    ALL.iter().filter(|skill| skill.runs_here()).map(|skill| SkillDescriptor {
        name: skill.id.clone(), description: skill.summary.clone(), path: format!("{REFERENCE}{}", skill.id), body: skill.body.clone(),
    }).collect()
}

/// The person's own Skills, then the shipped ones in the order of their kinds. Includes the removed ones.
pub(crate) fn with_shipped(store: &Store, saved: Vec<Value>) -> Result<Vec<Value>, StoreError> {
    let (mut own, mut changed) = (Vec::new(), HashMap::<&str, Value>::new());
    for record in saved {
        let Some(skill) = shipped(&record) else {
            // A package that this version no longer has.
            if record["source"] != "built_in" || record["instructions_ref"].as_str().is_none_or(|link| !link.starts_with("file:")) { own.push(record); }
            continue;
        };
        let newer = changed.get(skill.id.as_str()).is_none_or(|other| other["updated_at_ms"].as_i64() < record["updated_at_ms"].as_i64());
        if newer { changed.insert(&skill.id, record); }
    }
    let taken: BTreeSet<String> = own.iter().flat_map(|record| [&record["id"], &record["display_name"], &record["name"]])
        .filter_map(|name| Some(name.as_str()?.trim().to_ascii_lowercase())).collect();
    let hidden = hidden_before(store)?;
    for skill in ALL.iter().filter(|skill| skill.runs_here()) {
        let saved = changed.get(skill.id.as_str());
        if saved.is_none() && taken.contains(&skill.id) { continue; }
        let off = |name: &str| store.get_kv(&skill_disabled_kv_key(name)).map(|value| value.is_some_and(|value| value == true));
        let mut disabled = off(&skill.id)?;
        for (old, _) in EARLIER_NAMES.iter().filter(|(_, now)| *now == skill.id) { disabled |= off(old)?; }
        let mut record = skill.record(saved, !disabled);
        if hidden.contains(&skill.id) { record["deleted_at_ms"] = json!(record["updated_at_ms"].as_i64().unwrap_or(0).max(1)); }
        own.push(record);
    }
    Ok(own)
}

fn hidden_before(store: &Store) -> Result<BTreeSet<String>, StoreError> {
    let Some(mut setting) = store.get_kv(HIDDEN_BEFORE)?.filter(|setting| setting["deleted"] != true) else { return Ok(Default::default()) };
    let value = match setting["value_json"].as_str() { Some(raw) => serde_json::from_str(raw).unwrap_or_default(), None => setting["value"].take() };
    Ok(serde_json::from_value(value["ids"].clone()).unwrap_or_default())
}

/// The folder with the scripts and references of a Skill, next to the database. Only the first use writes them.
pub(crate) fn unpack(library: &Path, skill: &ShippedSkill) -> io::Result<Option<PathBuf>> {
    if !skill.has_files { return Ok(None); }
    let home = library.join("built-in");
    let folder = home.join(files::EDITION);
    if !folder.is_dir() {
        let fresh = home.join(format!("new-{}", new_id()));
        let write = || {
            for (path, content) in files::FILES {
                // The instructions come with the answer of `skill_load`, as the person may have rewritten them.
                if !path.contains('/') || path.ends_with("/SKILL.md") { continue; }
                let file = fresh.join(path);
                fs::create_dir_all(file.parent().unwrap_or(&fresh))?;
                fs::write(file, content)?;
            }
            fs::rename(&fresh, &folder)
        };
        if let Err(error) = write() {
            let _ = fs::remove_dir_all(&fresh);
            // Another process may have been faster.
            if !folder.is_dir() { return Err(error); }
        }
        // Another version of Nola may still work with its own files.
        let unused = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() > 30 * 86_400));
        for old in fs::read_dir(&home)?.flatten().map(|entry| entry.path()).filter(|path| *path != folder && unused(path)) { let _ = fs::remove_dir_all(old); }
    }
    Ok(Some(folder.join(&skill.id)))
}
