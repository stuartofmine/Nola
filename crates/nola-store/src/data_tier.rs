// SPDX-License-Identifier: AGPL-3.0-only
//! What the person lets each model connection receive.

use crate::{Store, StoreError};
use nola_types::DataTrustTier;
use std::collections::BTreeMap;
use std::path::Path;

pub const KV_SECURITY_POLICY: &str = "security_policy_v1";

/// A choice that this version does not know is read as the strictest one.
pub fn connection_tiers(store: &Store) -> Result<BTreeMap<String, DataTrustTier>, StoreError> {
    Ok(tiers(store.get_kv(KV_SECURITY_POLICY)?))
}

fn tiers(policy: Option<serde_json::Value>) -> BTreeMap<String, DataTrustTier> {
    policy
        .and_then(|policy| policy["connection_trust_tiers"].as_object().map(|tiers| {
            tiers.iter().map(|(id, tier)| {
                let tier = tier.as_str().and_then(|raw| DataTrustTier::parse_strict(raw).ok());
                (id.clone(), tier.unwrap_or(DataTrustTier::StrictIsolated))
            }).collect()
        }))
        .unwrap_or_default()
}

pub fn connection_tier(store: &Store, connection: &str) -> Result<Option<DataTrustTier>, StoreError> {
    Ok(connection_tiers(store)?.remove(connection))
}

/// A config-only worker may have no database. If one exists, read the current
/// policy without creating, changing or migrating anything on the device.
pub fn worker_connection_tier(path: &Path, connection: &str) -> Result<Option<DataTrustTier>, StoreError> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(_) => Store::with_existing_read_snapshot(path, |view| {
            Ok(tiers(view.get_kv(KV_SECURITY_POLICY)?).remove(connection))
        }),
    }
}
