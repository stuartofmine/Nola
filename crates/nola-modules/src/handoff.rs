// SPDX-License-Identifier: AGPL-3.0-only
//! Authority of the current synchronous caller. Writers check the lease
//! under the same transaction that changes the conversation.
use nola_store::conversation_access::{handoff_deadline as deadline, HANDOFF_PREFIX as PREFIX};
use nola_types::{now_ms, sha256_hex};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    rc::Rc,
};

// Passed separately from command arguments. Neither a prompt nor tool JSON can
// supply this credential. The synchronous request guard restores the prior
// context before a pooled thread can serve a different caller.
thread_local! {
    static CLAIM: RefCell<Option<String>> = const { RefCell::new(None) };
    static HOST: Cell<bool> = const { Cell::new(false) };
}

/// The host goes on with work that a device was allowed to leave to it. A
/// device that takes the conversation over meanwhile does not stop that work.
pub struct HostScope(bool, PhantomData<Rc<()>>);

pub fn host_scope() -> HostScope {
    HostScope(HOST.replace(true), PhantomData)
}

impl Drop for HostScope {
    fn drop(&mut self) {
        HOST.set(self.0);
    }
}

pub struct RequestScope(Option<String>, PhantomData<Rc<()>>);

impl Drop for RequestScope {
    fn drop(&mut self) {
        CLAIM.with(|value| value.replace(self.0.take()));
    }
}

pub fn request_scope(key: Option<&str>) -> RequestScope {
    let claim = key.map(|raw| {
        if (32..=96).contains(&raw.len())
            && raw
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            sha256_hex(raw.as_bytes())
        } else {
            String::new()
        }
    });
    RequestScope(CLAIM.with(|slot| slot.replace(claim)), PhantomData)
}

pub fn key(id: &str) -> String {
    format!("{PREFIX}{id}")
}

fn matches_owner(record: &Value, claim: Option<&str>) -> bool {
    claim.is_some_and(|v| !v.is_empty() && record["owner"].as_str() == Some(v))
}

pub fn owner(record: &Value) -> bool {
    CLAIM.with(|slot| matches_owner(record, slot.borrow().as_deref()))
}

pub fn current_claim() -> Option<String> {
    CLAIM
        .with(|slot| slot.borrow().clone())
        .filter(|v| !v.is_empty())
}

pub fn validate_record(record: Option<&Value>) -> Result<(), (&'static str, String)> {
    if HOST.get() {
        return Ok(());
    }
    CLAIM.with(|slot| validate_claim(record, slot.borrow().as_deref()))
}

fn validate_claim(
    record: Option<&Value>,
    claim: Option<&str>,
) -> Result<(), (&'static str, String)> {
    let record = record.unwrap_or(&Value::Null);
    if deadline(record, now_ms()) > 0 {
        if !matches_owner(record, claim) {
            return Err(("conversation_locked", "conversation_locked".into()));
        }
    } else if claim.is_some() {
        // A delayed packet must not turn back into an unleased mutation.
        return Err(("handoff_expired", "handoff_expired".into()));
    }
    Ok(())
}

/// Carry one grant across a model call or onto a tool thread, never the
/// caller's raw key or host bypass.
#[derive(Clone)]
pub struct ToolClaim {
    conversation: String,
    digest: String,
    generation: String,
}

impl ToolClaim {
    pub fn capture(
        store: &nola_store::Store,
        conversation: &str,
    ) -> Result<Option<Self>, (&'static str, String)> {
        if CLAIM.with(|slot| slot.borrow().is_none()) {
            return Ok(None);
        }
        let record = store
            .get_kv(&key(conversation))
            .map_err(|_| ("storage_error", "storage_error".into()))?;
        Self::from_record(conversation, record.as_ref())
    }

    pub fn from_record(
        conversation: &str,
        record: Option<&Value>,
    ) -> Result<Option<Self>, (&'static str, String)> {
        let Some(digest) = current_claim() else {
            return validate_record(record).map(|()| None);
        };
        validate_claim(record, Some(&digest))?;
        Ok(Some(Self {
            conversation: conversation.into(),
            digest,
            generation: record
                .and_then(|r| r["generation"].as_str())
                .unwrap_or_default()
                .to_owned(),
        }))
    }

    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn is_current(&self, store: &nola_store::Store) -> bool {
        store
            .get_kv(&key(&self.conversation))
            .is_ok_and(|lease| self.validate(&self.conversation, lease.as_ref()).is_ok())
    }

    fn validate(&self, id: &str, record: Option<&Value>) -> Result<(), (&'static str, String)> {
        if self.conversation != id {
            return Err(("conversation_locked", "conversation_locked".into()));
        }
        validate_claim(record, Some(&self.digest))?;
        // Reacquiring, even with the same device key, is a new grant.
        if record
            .and_then(|r| r["generation"].as_str())
            .unwrap_or_default()
            != self.generation
        {
            return Err(("handoff_expired", "handoff_expired".into()));
        }
        Ok(())
    }
}

pub fn validate_access(
    id: &str,
    record: Option<&Value>,
    claim: Option<&ToolClaim>,
) -> Result<(), (&'static str, String)> {
    match claim {
        Some(claim) => claim.validate(id, record),
        None => validate_record(record),
    }
}
