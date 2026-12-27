// SPDX-License-Identifier: AGPL-3.0-only
//! TLS authenticates the pinned host. A fresh Ed25519 challenge authenticates the worker.
use super::*;
use ring::signature::{UnparsedPublicKey, ED25519};
const PAIRS: &str = "verify_worker_identity_v1";

#[derive(Serialize, Deserialize, Default)]
struct Pair {
    key: String,
    challenge: String,
    until: i64,
    session_hash: String,
}

fn random() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(hex::encode(bytes))
}

pub(crate) fn proof_message(
    source: &str,
    token_hash: &str,
    fingerprint: &str,
    nonce: &str,
) -> String {
    if source == "delegated" {
        format!("nola-worker-v3/{source}/{token_hash}/{fingerprint}/{nonce}")
    } else {
        format!("nola-worker-v1/{nonce}")
    }
}

pub(crate) fn session(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    body: &Value,
    fingerprint: &str,
) -> Option<Value> {
    let _guard = verify_mutation_guard();
    if !store.with_read_snapshot(|view| authorization_active(view, worker)).ok()? {
        return None;
    }
    let source = worker.secure_source.as_deref()?;
    let id = &worker.token_id;
    let key = body["key"].as_str()?;
    if key.len() != 64 || body["source"].as_str() != worker.secure_source.as_deref() {
        return None;
    }
    let pk = hex::decode(key).ok()?;
    let now = now_ms();
    // First possession of the pairing command must be confirmed within five minutes.
    let allowed = |p: &Pair| {
        if p.key.is_empty() {
            now < worker.created_at_ms + 300_000
        } else {
            p.key == key
        }
    };
    let secret = random()?;
    if body["signature"].is_null() {
        store
            .insert_module_record(PAIRS, id, &Pair::default())
            .ok()?;
        store
            .update_module_record::<Pair>(PAIRS, id, |p| {
                if !allowed(p) {
                    return false;
                }
                p.challenge = secret.clone();
                p.until = now + 30_000;
                true
            })
            .ok()??;
        return Some(json!({"challenge":secret}));
    }
    let sig = hex::decode(body["signature"].as_str().filter(|s| s.len() == 128)?).ok()?;
    store
        .update_module_record::<Pair>(PAIRS, id, |p| {
            if !allowed(p)
                || p.until <= now
                || p.challenge.is_empty()
                || UnparsedPublicKey::new(&ED25519, &pk)
                    .verify(
                        proof_message(source, &worker.token_hash, fingerprint, &p.challenge)
                            .as_bytes(),
                        &sig,
                    )
                    .is_err()
            {
                return false;
            }
            p.key = key.to_owned();
            p.challenge.clear();
            p.session_hash = sha256_hex(secret.as_bytes());
            true
        })
        .ok()??;
    Some(json!({"session":secret}))
}

pub(crate) fn authenticated(
    store: &Store,
    worker: &VerifyWorkerTokenRecord,
    session: &str,
) -> bool {
    session.len() == 64
        && store
            .get_module_record::<Pair>(PAIRS, &worker.token_id)
            .ok()
            .flatten()
            .is_some_and(|p| ct_eq(&p.session_hash, &sha256_hex(session.as_bytes())))
}

pub(crate) fn list(
    store: &Store,
    invite: Option<&pair_code::Invite>,
) -> Result<Value, (&'static str, String)> {
    let now = now_ms();
    let entries = store.with_read_snapshot(|view| {
        let tokens = view.list_module_records::<VerifyWorkerTokenRecord>(KIND_VERIFY_WORKER_TOKEN)?;
        // Relay enrollment has its own identity, lifetime and revocation action.
        // Match by token, never by a user-editable device name.
        let relay_tokens = crate::relay::worker_token_ids(view)?;
        let mut entries = Vec::new();
        for token in tokens.iter()
            .filter(|t| !t.revoked && t.secure_source.is_some() && !relay_tokens.contains(&t.token_id))
            .chain(invite.and_then(pair_code::Invite::pending))
        {
            let bound = view.get_module_record::<Pair>(PAIRS, &token.token_id)?.is_some_and(|p| !p.key.is_empty());
            if bound || token.created_at_ms.saturating_add(300_000) > now {
                entries.push(json!({
                    "token_id": token.token_id, "node_id": token.node_id, "source": token.secure_source,
                    "bound": bound, "os": token.os,
                }));
            }
        }
        Ok(entries)
    }).map_err(storage_error)?;
    Ok(json!({"ok": true, "pairings": entries}))
}

pub(crate) fn revoke(store: &Store, id: &str) -> Result<Value, (&'static str, String)> {
    let _guard = verify_mutation_guard();
    let revoked = store.with_write_tx(|tx| {
        revoke_token(tx, id, false)
    }).map_err(storage_error)?;
    if !revoked { return Err(("not_found", "Unknown worker pairing".into())); }
    Ok(json!({"ok": true}))
}

/// A relay device may use the host's model and have no secure_source. Only the
/// relay owner may retire that kind of token. LAN requests still check scope.
pub(crate) fn revoke_token(tx: &StoreTx<'_>, id: &str, relay: bool) -> Result<bool, StoreError> {
    let Some(mut token) = tx.get_module_record::<VerifyWorkerTokenRecord>(KIND_VERIFY_WORKER_TOKEN, id)?
        .filter(|t| relay || t.secure_source.is_some()) else { return Ok(false); };
    if token.revoked { return Ok(true); }
    token.revoked = true;
    tx.put_module_record(KIND_VERIFY_WORKER_TOKEN, id, &token)?;
    tx.delete_module_record(PAIRS, id)?;
    // A replacement pairing may already own a node with the same display name.
    if tx.get_module_record::<RegisteredNode>(KIND_VERIFY_NODE, &token.node_id)?
        .is_some_and(|entry| entry.belongs_to(&token))
    {
        tx.delete_module_record(KIND_VERIFY_NODE, &token.node_id)?;
    }

    // A revoked runner cannot send a completion or acknowledge cancellation.
    // A queued task pinned to this exact registration also has no future
    // claimant. Keep unpinned work and new pairings under the same name.
    let registration = sha256_hex(id.as_bytes());
    let now = now_ms();
    let mut affected = BTreeSet::new();
    for mut job in tx.list_module_records_matching::<VerifyJobRecord>(
        KIND_VERIFY_JOB, "$.status", &["running", "queued"],
    )? {
        if job.claimed_token_id.as_deref() != Some(id)
            && !job.assignment.as_ref().is_some_and(|a| a.pinned_to(&token.node_id, &registration))
        {
            continue;
        }
        cancel_active_job(&mut job, now);
        questions::close(tx, &job)?;
        tx.put_module_record(KIND_VERIFY_JOB, &job.job_id, &job)?;
        affected.insert(job.run_id);
    }
    for run_id in affected {
        if let Some(mut run) = tx.get_module_record::<VerifyRunRecord>(KIND_VERIFY_RUN, &run_id)? {
            finish_epoch(tx, &mut run, now)?;
        }
    }
    Ok(true)
}
