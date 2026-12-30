// SPDX-License-Identifier: AGPL-3.0-only
//! What the person lets each model connection receive.

use crate::{Store, StoreError};
use nola_types::DataTrustTier;
use std::collections::BTreeMap;

pub const KV_SECURITY_POLICY: &str = "security_policy_v1";

/// A choice that this version does not know is read as the strictest one.
pub fn connection_tiers(store: &Store) -> Result<BTreeMap<String, DataTrustTier>, StoreError> {
    Ok(store.get_kv(KV_SECURITY_POLICY)?
        .and_then(|policy| policy["connection_trust_tiers"].as_object().map(|tiers| {
            tiers.iter().map(|(id, tier)| {
                let tier = tier.as_str().and_then(|raw| DataTrustTier::parse_strict(raw).ok());
                (id.clone(), tier.unwrap_or(DataTrustTier::StrictIsolated))
            }).collect()
        }))
        .unwrap_or_default())
}

pub fn connection_tier(store: &Store, connection: &str) -> Result<Option<DataTrustTier>, StoreError> {
    Ok(connection_tiers(store)?.remove(connection))
}
