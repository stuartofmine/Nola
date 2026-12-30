// SPDX-License-Identifier: AGPL-3.0-only
//! Where each coding agent stands in a chat. An agent keeps a conversation of its own, so a chat that is
//! cut or branched also decides from which point the agent continues.

use super::{Store, StoreError, StoreTx};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_MARKS: usize = 64;

/// The conversation that an agent continues. `at` is the last point of it that the chat still has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSession {
    pub id: String,
    pub at: Option<String>,
}

impl AgentSession {
    pub fn whole(id: &str) -> Option<Self> {
        let id = id.trim();
        (!id.is_empty()).then(|| Self { id: id.to_owned(), at: None })
    }
}

/// The end of a turn, as the chat and as the agent know it.
#[derive(Serialize, Deserialize)]
struct Mark { seq: i64, session: String, at: String }

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Standing {
    session_id: String,
    /// Up to here the agent was told what the chat says.
    last_synced_seq: i64,
    /// A turn that failed may have reached the agent without counting as told.
    seen_seq: i64,
    marks: Vec<Mark>,
    /// The agent knows messages that this chat does not have.
    ahead: bool,
}

pub(super) fn key(conversation: &str, agent: &str) -> String {
    let agent = nola_types::ExternalAgentId::parse(agent).map_or(agent, |known| known.as_str());
    format!("conv_ext_session:{conversation}:{agent}")
}

fn read(value: Option<Value>) -> Option<Standing> {
    match value? {
        Value::String(session_id) => Some(Standing { session_id, ..Default::default() }),
        value => serde_json::from_value(value).ok(),
    }
}

fn write(tx: &StoreTx<'_>, conversation: &str, agent: &str, standing: &Standing) -> Result<(), StoreError> {
    tx.set_kv(&key(conversation, agent), &serde_json::to_value(standing)?)
}

/// The messages from `from` on are gone.
pub(super) fn cut(tx: &Transaction<'_>, conversation: &str, from: i64) -> Result<(), StoreError> {
    let tx = StoreTx { tx };
    for agent in nola_types::SUPPORTED_EXTERNAL_AGENTS {
        let Some(mut standing) = read(tx.get_kv(&key(conversation, agent.canonical_id))?) else { continue };
        let seen = standing.seen_seq.max(standing.last_synced_seq);
        // Zero comes from a version that did not note it.
        if seen != 0 && seen < from { continue; }
        standing.end_before(from);
        write(&tx, conversation, agent.canonical_id, &standing)?;
    }
    Ok(())
}

/// A copy of the chat up to `last`. Both chats go on from there without knowing about each other.
pub(super) fn branch(tx: &Transaction<'_>, source: &str, copy: &str, last: i64) -> Result<(), StoreError> {
    let tx = StoreTx { tx };
    for agent in nola_types::SUPPORTED_EXTERNAL_AGENTS {
        let Some(mut standing) = read(tx.get_kv(&key(source, agent.canonical_id))?) else { continue };
        standing.end_before(last.saturating_add(1));
        if !standing.marks.is_empty() { write(&tx, copy, agent.canonical_id, &standing)?; }
    }
    Ok(())
}

impl Standing {
    fn end_before(&mut self, seq: i64) {
        self.marks.retain(|mark| mark.seq < seq);
        self.ahead = true;
        self.last_synced_seq = self.marks.last().map_or(0, |mark| mark.seq);
        self.seen_seq = self.last_synced_seq;
    }
}

impl Store {
    /// The conversation in which the agent continues, and up to which event it knows the chat.
    /// `None`: this agent has not worked in the chat yet.
    pub fn agent_session(&self, conversation: &str, agent: &str) -> Result<Option<(Option<AgentSession>, i64)>, StoreError> {
        Ok(read(self.get_kv(&key(conversation, agent))?).map(|standing| {
            let session = if standing.ahead {
                standing.marks.last().map(|mark| AgentSession { id: mark.session.clone(), at: Some(mark.at.clone()) })
            } else {
                AgentSession::whole(&standing.session_id)
            };
            (session, standing.last_synced_seq)
        }))
    }

    /// The agent works in session `id`. It was told the chat up to `told` and may have seen it up to `seen`.
    /// `at` names the point that it reached, when the agent can go back to one.
    pub fn remember_agent_session(
        &self, conversation: &str, agent: &str, id: &str, told: i64, seen: i64, at: Option<&str>,
    ) -> Result<(), StoreError> {
        let id = id.trim();
        if id.is_empty() { return Ok(()); }
        self.with_write_tx(|tx| {
            if tx.conversation_deleted(conversation)? { return Ok(()); }
            let mut standing = read(tx.get_kv(&key(conversation, agent))?).unwrap_or_default();
            (standing.session_id, standing.ahead) = (id.to_owned(), false);
            (standing.last_synced_seq, standing.seen_seq) = (told.max(0), seen.max(told).max(0));
            if let Some(at) = at {
                standing.marks.retain(|mark| mark.seq < told);
                standing.marks.push(Mark { seq: told, session: id.to_owned(), at: at.to_owned() });
                let surplus = standing.marks.len().saturating_sub(MAX_MARKS);
                standing.marks.drain(..surplus);
            }
            write(tx, conversation, agent, &standing)
        })
    }
}
