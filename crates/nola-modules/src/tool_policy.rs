// SPDX-License-Identifier: AGPL-3.0-only
//! What work may do when nobody is there to ask.
use nola_engine::{tool_policy::ToolLimits, EffectivePolicy};
use nola_store::Store;
use nola_types::PermissionProfile;
use std::path::Path;

pub const KV_APPLIED_CONFIG: &str = "nola_v2_applied_config";

/// Whether the app may go online at all.
pub fn network_enabled(store: &Store) -> bool {
    store.get_kv(KV_APPLIED_CONFIG).is_ok_and(|config| {
        config.is_none_or(|v| !v["network_policy"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("deny")))
    })
}

/// The rules of work that nobody attends: cautious, and without trust in the files of a project.
pub fn unattended(store: &Store, workspace: &Path, home: Option<&Path>) -> EffectivePolicy {
    unattended_as(store, workspace, home, PermissionProfile::Cautious)
}

/// The same with the permissions that the person chose for this work.
pub(crate) fn unattended_as(store: &Store, workspace: &Path, home: Option<&Path>, profile: PermissionProfile) -> EffectivePolicy {
    EffectivePolicy::load(workspace, home, profile == PermissionProfile::AllowAll, Some(profile), network_enabled(store))
}

/// Read at execution time, even in a worker without an interactive host. Says whether a script may run.
pub(crate) fn apply_scheduled(store: &Store, policy: &mut EffectivePolicy, granted: &[String]) -> bool {
    policy.network_allowed &= network_enabled(store) && granted.iter().any(|c| c == "network");
    policy.grant_tool_types(granted);
    policy.apply_saved_limits(store);
    ToolLimits::saved(store).script_allowed(granted)
}
