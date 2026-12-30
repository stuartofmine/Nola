// SPDX-License-Identifier: AGPL-3.0-only
//! Transport ordering only. No entry in this catalog grants permission to execute.
use super::extract_sub_command;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Contract {
    observations: HashSet<String>,
    nested_observations: HashMap<String, HashSet<String>>,
    write_if_present: HashMap<String, Vec<String>>,
}

static CONTRACT: LazyLock<Contract> = LazyLock::new(|| {
    serde_json::from_str(include_str!("command_contract.json"))
        .expect("invalid embedded Application command contract")
});

pub(super) fn is_mutating_command(kind: &str, args: &Value) -> bool {
    if CONTRACT.write_if_present.get(kind).is_some_and(|paths| {
        paths.iter().any(|path| {
            path.split('.')
                .try_fold(args, |node, field| node.get(field))
                .is_some()
        })
    }) {
        return true;
    }
    if CONTRACT.observations.contains(kind) {
        return false;
    }
    let Some(queries) = CONTRACT.nested_observations.get(kind) else {
        // Includes unrecognized commands. Never bypass durable ordering by default.
        return true;
    };
    let (op, payload) = extract_sub_command(args);
    if kind == "automation" && matches!(op, "definition" | "run") {
        let (sub, _) = extract_sub_command(payload);
        return !queries.contains(&format!("{op}.{sub}"));
    }
    op.contains('.') || !queries.contains(op)
}
