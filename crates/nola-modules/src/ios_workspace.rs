// SPDX-License-Identifier: AGPL-3.0-only
//! Only Nola-owned directories have a stable identity across iOS data containers.
use std::path::{Component, Path};

pub fn is_app_root(path: &Path) -> bool {
    if !path.is_absolute()
        || !path.ends_with("Library/Application Support/Nola")
        || path.components().any(|part| part == Component::ParentDir)
    {
        return false;
    }
    let Some(container) = path.ancestors().nth(3) else {
        return false;
    };
    container
        .parent()
        .is_some_and(|base| base.ends_with("Containers/Data/Application"))
        && container
            .file_name()
            .and_then(|id| id.to_str())
            .is_some_and(nola_types::is_session_uuid)
}

/// Returns the app root only for an immediate child of its managed bots directory.
pub fn bot_app_root(path: &Path) -> Option<&Path> {
    let bots = path.parent()?;
    let app = bots.parent()?;
    (path.file_name().is_some() && bots.ends_with("bots") && is_app_root(app)).then_some(app)
}
