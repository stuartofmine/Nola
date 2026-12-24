// SPDX-License-Identifier: Apache-2.0
//! One pending invitation per listener. The bootstrap transport is untrusted:
//! only a SPAKE2 exchange authenticates the certificate and redemption secret.
use super::*;
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

type Exchange = Spake2<Ed25519Group>;
const CLIENT: &[u8] = b"nola/worker/code/v1";
const SERVER: &[u8] = b"nola/host/code/v1";
pub(crate) fn begin(code: &str) -> (Exchange, Vec<u8>) {
    Exchange::start_a(
        &Password::new(code.as_bytes()),
        &Identity::new(CLIENT),
        &Identity::new(SERVER),
    )
}
pub(crate) fn open(state: Exchange, response: &Value) -> Option<Value> {
    let peer = hex::decode(response["share"].as_str()?).ok()?;
    let key = Zeroizing::new(state.finish(&peer).ok()?);
    let nonce: [u8; 12] = hex::decode(response["nonce"].as_str()?)
        .ok()?
        .try_into()
        .ok()?;
    let data = hex::decode(response["sealed"].as_str()?).ok()?;
    let data = Zeroizing::new(
        Aes256Gcm::new_from_slice(&key)
            .ok()?
            .decrypt(Nonce::from_slice(&nonce), data.as_slice())
            .ok()?,
    );
    serde_json::from_slice(&data).ok()
}

pub(crate) struct Invite {
    token: Zeroizing<String>,
    code: Zeroizing<String>,
    expires: Instant,
    tries: u8,
    claims: Vec<Zeroizing<String>>,
    certificate: String,
    id: String,
}
impl Invite {
    pub(crate) fn new(token: String, cert: &str, id: &str) -> Option<Self> {
        let number = loop {
            let mut raw = [0u8; 4];
            getrandom::getrandom(&mut raw).ok()?;
            let n = u32::from_le_bytes(raw);
            if n < 4_200_000_000 {
                break n % 100_000_000;
            }
        };
        Some(Self {
            token: Zeroizing::new(token),
            code: Zeroizing::new(format!("{number:08}")),
            expires: Instant::now() + Duration::from_secs(300),
            tries: 5,
            claims: vec![],
            certificate: cert.to_owned(),
            id: id.to_owned(),
        })
    }
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn code(&self) -> &str {
        &self.code
    }
    pub(crate) fn reply(
        slot: &mut Option<Self>,
        store: &Store,
        path: &str,
        body: &Value,
    ) -> Option<Value> {
        let invite = slot.as_mut()?;
        if Instant::now() >= invite.expires {
            *slot = None;
            return None;
        }
        let record = authenticate_worker_token(store, &invite.token)?;
        if path == "/api/workers/code/claim" {
            let claim = body["claim"].as_str()?;
            if claim.len() != 64 || !invite.claims.iter().any(|c| ct_eq(c, claim)) {
                return None;
            }
            let reply = json!({"token":invite.token.as_str()});
            *slot = None;
            return Some(reply);
        }
        if path != "/api/workers/code/start" || invite.tries == 0 {
            return None;
        }
        let share = hex::decode(body["share"].as_str()?).ok()?;
        if share.len() != 33 {
            return None;
        }
        invite.tries -= 1;
        let (state, reply) = Exchange::start_b(
            &Password::new(invite.code.as_bytes()),
            &Identity::new(CLIENT),
            &Identity::new(SERVER),
        );
        let key = Zeroizing::new(state.finish(&share).ok()?);
        let mut nonce = [0u8; 12];
        getrandom::getrandom(&mut nonce).ok()?;
        let mut raw = [0u8; 32];
        getrandom::getrandom(&mut raw).ok()?;
        let claim = Zeroizing::new(hex::encode(raw));
        let data=Zeroizing::new(serde_json::to_vec(&json!({"certificate":invite.certificate,"claim":claim.as_str(),
            "source":record.secure_source,"os":record.os,"cap":record.allowed_caps.first(),"id":record.token_id})).ok()?);
        let sealed = Aes256Gcm::new_from_slice(&key)
            .ok()?
            .encrypt(Nonce::from_slice(&nonce), data.as_slice())
            .ok()?;
        invite.claims.push(claim);
        Some(
            json!({"share":hex::encode(reply),"nonce":hex::encode(nonce),"sealed":hex::encode(sealed)}),
        )
    }
}
