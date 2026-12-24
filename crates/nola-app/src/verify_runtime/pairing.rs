// SPDX-License-Identifier: Apache-2.0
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

pub(crate) fn list(store: &Store) -> Result<Value, (&'static str, String)> {
    let tokens = store
        .list_module_records::<VerifyWorkerTokenRecord>(KIND_VERIFY_WORKER_TOKEN)
        .map_err(|_| ("storage_error", "Cannot read worker authorizations".into()))?;
    let mut entries = Vec::new();
    for t in tokens
        .into_iter()
        .filter(|t| !t.revoked && t.secure_source.is_some())
    {
        let bound = store
            .get_module_record::<Pair>(PAIRS, &t.token_id)
            .map_err(|_| ("storage_error", "Cannot read worker identity".to_string()))?
            .is_some_and(|p| !p.key.is_empty());
        if bound || t.created_at_ms + 300_000 > now_ms() {
            entries.push(json!({"token_id":t.token_id,"node_id":t.node_id,"source":t.secure_source,"bound":bound,"os":t.os}));
        }
    }
    Ok(json!({"ok":true,"pairings":entries}))
}

pub(crate) fn revoke(store: &Store, id: &str) -> Result<Value, (&'static str, String)> {
    let _guard = verify_mutation_lock().lock().unwrap();
    store
        .update_module_record::<VerifyWorkerTokenRecord>(KIND_VERIFY_WORKER_TOKEN, id, |t| {
            if t.secure_source.is_none() {
                return false;
            }
            t.revoked = true;
            true
        })
        .map_err(|_| ("storage_error", "Cannot revoke worker".to_string()))?
        .ok_or(("not_found", "Unknown worker pairing".to_string()))?;
    Ok(json!({"ok":true}))
}
