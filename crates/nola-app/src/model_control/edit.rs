// SPDX-License-Identifier: AGPL-3.0-only
//! Commit a single manual model edit and its projections together. Unrelated
//! account credentials and product settings stay with their current owners.

use super::connections::{configured_connection_record, write_error, write_record, ConnectionVersion};
use crate::config::{self, AppliedConfig, KV_APPLIED_CONFIG, PRODUCT_SETTING_IMAGE_MODEL, PRODUCT_SETTING_SUBAGENT_ROUTING, PRODUCT_SETTING_VIDEO_MODEL};
use nola_store::{Store, StoreError, StoreTx};
use serde_json::{json, Value};

type Outcome<T> = Result<T, (&'static str, String)>;

pub(crate) fn credential_key(id: &str) -> String {
    format!("endpoint_cred_rev:{id}")
}

pub(crate) fn bump_credential_revision(tx: &StoreTx<'_>, id: &str) -> Result<(), StoreError> {
    let key = credential_key(id);
    let revision = match tx.get_kv(&key)? {
        None => 1,
        Some(raw) => raw.as_i64().filter(|rev| *rev > 0)
            .ok_or_else(|| StoreError::Conflict("invalid credential revision".into()))?,
    };
    let next = revision.checked_add(1).ok_or_else(|| StoreError::Conflict("credential revision exhausted".into()))?;
    tx.set_kv(&key, &json!(next))
}

struct Slot {
    key: &'static str,
    before: Option<Value>,
    initial: Value,
}

impl Slot {
    fn write(&self, tx: &StoreTx<'_>, next: Value) -> Result<(), StoreError> {
        if self.initial == next { return Ok(()); }
        let key = format!("product_setting:{}", self.key);
        if tx.get_kv(&key)? != self.before { return Err(StoreError::Conflict(self.key.into())); }
        tx.set_kv(&key, &config::product_setting_envelope(self.key, self.before.as_ref(), next)?)
    }
}

pub(crate) struct ModelConfigEdit {
    pub cfg: AppliedConfig,
    id: String,
    version: ConnectionVersion,
    routing: Slot,
    image: Slot,
    video: Slot,
}

impl ModelConfigEdit {
    pub fn load(store: &Store, id: &str) -> Outcome<Self> {
        let version = ConnectionVersion::read(store, id, &Value::Null, &Value::Null)?;
        let setting = |key| store.get_kv(&format!("product_setting:{key}")).map_err(write_error);
        let routing = setting(PRODUCT_SETTING_SUBAGENT_ROUTING)?;
        let image = setting(PRODUCT_SETTING_IMAGE_MODEL)?;
        let video = setting(PRODUCT_SETTING_VIDEO_MODEL)?;
        let cfg = config::load_active_config(store);
        Ok(Self {
            id: id.to_owned(), version,
            routing: Slot { key: PRODUCT_SETTING_SUBAGENT_ROUTING, before: routing, initial: config::subagent_routing_setting_value(&cfg.llm) },
            image: Slot { key: PRODUCT_SETTING_IMAGE_MODEL, before: image, initial: config::image_model_setting_value(&cfg.llm) },
            video: Slot { key: PRODUCT_SETTING_VIDEO_MODEL, before: video, initial: config::video_model_setting_value(&cfg.llm) },
            cfg,
        })
    }

    pub fn commit(self, store: &Store, changes_key: bool, source: Option<&str>) -> Outcome<()> {
        self.commit_checked(store, changes_key, source, |_| Ok(true))
    }

    pub(super) fn commit_checked(
        self, store: &Store, changes_key: bool, source: Option<&str>,
        check: impl FnOnce(&StoreTx<'_>) -> Result<bool, StoreError>,
    ) -> Outcome<()> {
        let id = self.id.as_str();
        config::validate_config(&self.cfg).map_err(|e| ("invalid_argument", e))?;
        let record = if let Some(source) = source {
            let mut record = configured_connection_record(store, &self.cfg, id)
                .ok_or_else(|| ("invalid_argument", "missing connection".to_owned()))?;
            record["source"] = json!(source);
            record["catalog"]["source"] = json!(source);
            record["updated_at_ms"] = json!(nola_types::now_ms());
            Some(record)
        } else { None };
        let vault = config::open_vault_for_store(store).map_err(|e| ("storage_error", e))?;
        store.with_write_tx(|tx| {
            if !self.version.unchanged(tx, id)? || !check(tx)? {
                return Err(StoreError::Conflict(id.into()));
            }
            self.routing.write(tx, config::subagent_routing_setting_value(&self.cfg.llm))?;
            self.image.write(tx, config::image_model_setting_value(&self.cfg.llm))?;
            self.video.write(tx, config::video_model_setting_value(&self.cfg.llm))?;
            if let Some(record) = record { write_record(tx, id, record)?; }
            if changes_key { bump_credential_revision(tx, id)?; }
            let saved = config::prepare_model_edit(
                &vault, &self.cfg, self.version.config.as_ref(), changes_key.then_some(id),
            ).map_err(StoreError::Other)?;
            if Some(&saved) != self.version.config.as_ref() { tx.set_kv(KV_APPLIED_CONFIG, &saved)?; }
            Ok(())
        }).map_err(write_error)?;
        crate::web_api::invalidate_read_caches(store.instance_id());
        Ok(())
    }
}
