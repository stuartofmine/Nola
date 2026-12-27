// SPDX-License-Identifier: AGPL-3.0-only
//! A remote source is established by admission, never by a selected endpoint or a draft.
use super::{StoreError, StoreSnapshot, StoreTx};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConversationSourceOwner {
    Local,
    Remote {
        source_host_id: String,
        source_store_epoch: String,
    },
    Unavailable,
}

impl ConversationSourceOwner {
    pub fn remote(host: &str, epoch: &str) -> Self {
        if host.trim().is_empty() || epoch.trim().is_empty() {
            return Self::Unavailable;
        }
        Self::Remote {
            source_host_id: host.into(),
            source_store_epoch: epoch.into(),
        }
    }

    pub fn allows_host(&self, host: &str) -> bool {
        match self {
            Self::Remote { source_host_id, .. } => source_host_id == host,
            Self::Local => !host.trim().is_empty(),
            Self::Unavailable => false,
        }
    }

    // Older v2 stores persisted the full receipt, without the conversation pin.
    // An incomplete or conflicting admission must not authorize local file access.
    pub fn from_admission(receipt: &Value) -> Self {
        let remote = &receipt["identity"];
        let head = &receipt["admission"];
        let journal = &head["identity"];
        if receipt["protocol_version"] != 1
            || receipt["phase"] != "admitted"
            || [
                "client_id",
                "submission_id",
                "conversation_id",
                "assistant_message_id",
                "user_message_id",
            ]
            .iter()
            .any(|k| remote[*k].as_str().is_none_or(|v| v.trim().is_empty()))
            || remote["user_message_id"] == remote["assistant_message_id"]
            || journal["conversation_id"] != remote["conversation_id"]
            || journal["run_id"] != remote["submission_id"]
            || journal["assistant_message_id"] != remote["assistant_message_id"]
            || head["sequence"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                == 0
            || head["record_digest"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Self::Unavailable;
        }
        Self::remote(
            remote["source_host_id"].as_str().unwrap_or_default(),
            journal["source_store_epoch"].as_str().unwrap_or_default(),
        )
    }
}

fn pin_key(id: &str) -> String {
    if nola_types::is_session_uuid(id) {
        format!("conversation_source_owner:{}", id.to_ascii_lowercase())
    } else {
        format!("conversation_source_owner:{id}")
    }
}

impl StoreSnapshot<'_> {
    pub fn conversation_source_owner(&self, id: &str) -> Result<ConversationSourceOwner, StoreError> {
        use ConversationSourceOwner as Owner;
        if self.0.conversation_deleted(id)? {
            return Ok(Owner::Unavailable);
        }
        if let Some(pin) = self.get_kv(&pin_key(id))? {
            return Ok(Owner::remote(
                pin["source_host_id"].as_str().unwrap_or_default(),
                pin["source_store_epoch"].as_str().unwrap_or_default(),
            ));
        }

        // Resolve previously published v2 evidence read-only. Restrict each range by
        // its embedded identity as an opaque conversation ID may contain a colon.
        let mut owner = Owner::Local;
        let mut stmt = self.0.tx.prepare_cached(
            "SELECT value_json FROM kv WHERE key >= ?1 AND key < ?2
             AND json_extract(value_json,?3)=?4 AND (?5 OR json_extract(value_json,'$.phase')='admitted')",
        )?;
        let mut scopes = vec![id.to_owned()];
        if nola_types::is_session_uuid(id) {
            for other in [id.to_ascii_lowercase(), id.to_ascii_uppercase()] {
                if !scopes.contains(&other) {
                    scopes.push(other);
                }
            }
        }
        for scope in scopes {
            for ns in ["remote_sub_receipt", "observed_remote_run", "received_run_owner"] {
                let run = ns == "received_run_owner";
                let path = if run {
                    "$[1].conversation_id"
                } else {
                    "$.identity.conversation_id"
                };
                let mut rows = stmt.query(params![
                    format!("{ns}:{scope}:"),
                    format!("{ns}:{scope};"),
                    path,
                    scope,
                    run
                ])?;
                while let Some(row) = rows.next()? {
                    let record: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
                    let other = if run {
                        Owner::remote(
                            record[0].as_str().unwrap_or_default(),
                            record[1]["source_store_epoch"].as_str().unwrap_or_default(),
                        )
                    } else {
                        Owner::from_admission(&record)
                    };
                    if owner != Owner::Local && owner != other {
                        return Ok(Owner::Unavailable);
                    }
                    owner = other;
                }
            }
        }
        Ok(owner)
    }
}

impl StoreTx<'_> {
    /// Call inside the same transaction as the corresponding admitted receipt.
    pub fn bind_conversation_source(&self, id: &str, source: &ConversationSourceOwner) -> Result<bool, StoreError> {
        if !matches!(source, ConversationSourceOwner::Remote { .. }) {
            return Ok(false);
        }
        let current = self.snapshot().conversation_source_owner(id)?;
        if current != ConversationSourceOwner::Local && current != *source {
            return Ok(false);
        }
        let key = pin_key(id);
        if self.get_kv(&key)?.is_none() {
            self.set_kv(&key, &serde_json::to_value(source)?)?;
        }
        Ok(true)
    }

    pub(super) fn forget_conversation_source(&self, id: &str) -> Result<(), StoreError> {
        self.delete_kv(&pin_key(id))?;
        Ok(())
    }
}
