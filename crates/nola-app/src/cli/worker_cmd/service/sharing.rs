// SPDX-License-Identifier: AGPL-3.0-only
//! Local desktop consent. A pairing command cannot opt a Bot in. Only IDs and
//! the revisions that the device owner actually reviewed are accepted.
use super::*;
use crate::verify_runtime::delegation::{available_publications, current_publications};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    id: String,
    revision: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    fingerprint: String,
    share_bots: Vec<Choice>,
}

pub(super) fn select(
    choices: Vec<Choice>,
    source: &str,
    tasks: &str,
    database: Option<&Path>,
) -> Result<(Option<PathBuf>, Vec<BotProfile>), String> {
    if source != "worker" || !matches!(tasks, "models" | "all") {
        return Err(messages::sharing_mode().into());
    }
    if choices.is_empty() {
        return Ok((None, Vec::new()));
    }
    let path = match database {
        Some(path) if path.is_absolute() => path.to_owned(),
        Some(_) => return Err(messages::store().into()),
        None => {
            std::path::absolute(crate::config::default_db_path()).map_err(|_| messages::store())?
        }
    };
    let ids: Vec<_> = choices.iter().map(|c| c.id.clone()).collect();
    let approved = shared_bots_at(&ids, &path)?;
    if approved
        .iter()
        .zip(&choices)
        .any(|(bot, choice)| bot.id != choice.id || bot.revision != Some(choice.revision))
    {
        return Err(messages::unshared().into());
    }
    Ok((Some(path), approved))
}

impl Profile {
    fn database_path(&self) -> PathBuf {
        self.bot_database
            .clone()
            .unwrap_or_else(crate::config::default_db_path)
    }

    // Do not re-approve new private data after login or a service restart.
    // CLI flags were validated at install, the vault stores the approved copies.
    pub(super) fn startup(&self) -> Result<WorkerCliConfig, String> {
        let mut cfg = parse_worker_args(&self.args, BotStore::Inspect)?;
        if !self.published.is_empty() {
            if cfg.model_source != "worker" || cfg.tasks == "commands" {
                return Err(messages::sharing_mode().into());
            }
            if !self.bot_database.as_deref().is_some_and(Path::is_absolute) {
                return Err(messages::store().into());
            }
            // Keep the complete approval list. Transient read errors withdraw
            // an advertisement but must not lose consent after recovery.
            cfg.shared_bots.clone_from(&self.published);
            cfg.bot_database.clone_from(&self.bot_database);
        }
        Ok(cfg)
    }

    // Never enumerate local choices over a network API or in activity polling.
    pub(super) fn desktop_sharing(&self, value: &mut Value) {
        if !self.desktop || value["source"] != "worker" || value["tasks"] == "commands" {
            return;
        }
        let path = self.database_path();
        let editable = !self.enabled && value["running"] == false;
        let current = if editable {
            if self.published.is_empty() && path.try_exists().is_ok_and(|exists| !exists) {
                Ok(Vec::new())
            } else {
                available_publications(&path)
            }
        } else if self.published.is_empty() {
            Ok(Vec::new())
        } else {
            current_publications(&path, &self.published)
        };
        let Ok(current) = current else {
            value["share_read_failed"] = json!(true);
            value["shared_bots"] = json!(self.published);
            return;
        };
        if editable {
            value["available_bots"] = json!(current);
        }
        let approved: Vec<_> = self
            .published
            .iter()
            .map(|profile| {
                let mut entry = json!(profile);
                if !current.contains(profile) {
                    entry["changed"] = json!(true);
                }
                entry
            })
            .collect();
        value["shared_bots"] = json!(approved);
    }

    // Called under the same management lock as install, stop and uninstall.
    pub(super) fn update_sharing(&mut self, desktop: bool, rest: &[String]) -> Result<(), String> {
        if !desktop || !self.desktop || rest != ["--stdin"] || self.enabled || running()? {
            return Err(messages::options().into());
        }
        let change: Change = read_input()?;
        let status = summary(self, false)?;
        if status["fingerprint"] != change.fingerprint {
            return Err(messages::pairing().into());
        }
        let (path, profiles) = select(
            change.share_bots,
            status["source"].as_str().ok_or_else(messages::options)?,
            status["tasks"].as_str().ok_or_else(messages::options)?,
            self.bot_database.as_deref(),
        )?;
        self.bot_database = path;
        self.published = profiles;
        save(self)
    }
}
