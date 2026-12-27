// SPDX-License-Identifier: AGPL-3.0-only
//! Runner protocol 3. Pinned TLS authenticates the sender. HPKE limits decryption
//! to the job-specific recipient, even after transport buffers are decoded.
use super::*;
use hpke::{
    aead::{AeadTag, AesGcm256},
    kdf::HkdfSha256,
    kem::X25519HkdfSha256 as X25519,
    Deserializable, Kem, OpModeR, OpModeS, Serializable,
};
use nola_types::{ModelProtocol, ModelRouteConfig};
use rand_core::TryRngCore;
use zeroize::{Zeroize, Zeroizing};

const INFO: &[u8] = b"nola/verification/runner/v3";
const INVALID: &str = "Invalid encrypted worker credential";
const LOCK: &str = "Cannot lock credential memory";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    endpoint: String,
    model: String,
    protocol: ModelProtocol,
    max_output_tokens: u32,
    enc: String,
    ciphertext: String,
    tag: String,
}

impl Grant {
    fn aad(&self, id: &str, ticket: &str) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&(
            id,
            sha256_hex(ticket.as_bytes()),
            &self.endpoint,
            &self.model,
            &self.protocol,
            self.max_output_tokens,
        ))
        .map_err(|_| INVALID.into())
    }

    pub(crate) fn seal(
        mut route: ModelRouteConfig,
        id: &str,
        ticket: &str,
        recipient: &str,
        local_peer: bool,
    ) -> Result<Self, String> {
        let mut key = Zeroizing::new(std::mem::take(&mut route.api_key).into_bytes());
        if !model::secure_endpoint(&route.endpoint)
            || (!local_peer && nola_llm::is_loopback_url(&route.endpoint))
            || key.iter().all(u8::is_ascii_whitespace)
            || key.len() > 8192
            || route.model.trim().is_empty()
            || matches!(
                route.protocol,
                ModelProtocol::SiwcResponses | ModelProtocol::AntigravityAcp
            )
        {
            return Err(INVALID.into());
        }
        let pk =
            <X25519 as Kem>::PublicKey::from_bytes(&hex::decode(recipient).map_err(|_| INVALID)?)
                .map_err(|_| INVALID)?;
        let mut sealed = Self {
            endpoint: route.endpoint,
            model: route.model,
            protocol: route.protocol,
            max_output_tokens: route.max_output_tokens.unwrap_or(2048).clamp(1, 4096) as u32,
            enc: String::new(),
            tag: String::new(),
            ciphertext: String::new(),
        };
        let (enc, tag) =
            hpke::single_shot_seal_in_place_detached::<AesGcm256, HkdfSha256, X25519, _>(
                &OpModeS::Base,
                &pk,
                INFO,
                &mut key,
                &sealed.aad(id, ticket)?,
                &mut rand_core::OsRng.unwrap_err(),
            )
            .map_err(|_| INVALID)?;
        sealed.enc = hex::encode(enc.to_bytes());
        sealed.tag = hex::encode(tag.to_bytes());
        sealed.ciphertext = hex::encode(key.as_slice());
        Ok(sealed)
    }

    pub(crate) fn open(
        &self,
        seed: &Recipient,
        id: &str,
        ticket: &str,
    ) -> Result<LockedRoute, String> {
        let aad = self.aad(id, ticket)?;
        let enc =
            <X25519 as Kem>::EncappedKey::from_bytes(&hex::decode(&self.enc).map_err(|_| INVALID)?)
                .map_err(|_| INVALID)?;
        let tag = AeadTag::<AesGcm256>::from_bytes(&hex::decode(&self.tag).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        let mut data = Zeroizing::new(hex::decode(&self.ciphertext).map_err(|_| INVALID)?);
        if data.is_empty() || data.len() > 8192 {
            return Err(INVALID.into());
        }
        let lock = region::lock(data.as_ptr(), data.len()).map_err(|_| LOCK)?;
        let (sk, _) = X25519::derive_keypair(seed.bytes());
        if hpke::single_shot_open_in_place_detached::<AesGcm256, HkdfSha256, X25519>(
            &OpModeR::Base,
            &sk,
            &enc,
            INFO,
            &mut data,
            &aad,
            &tag,
        )
        .is_err()
            || std::str::from_utf8(&data).is_err()
        {
            data.zeroize();
            return Err(INVALID.into());
        }
        drop(sk);
        let conn = crate::config::ConnectionConfig {
            id: "delegated".into(),
            endpoint: self.endpoint.clone(),
            protocol: Some(self.protocol.as_str().into()),
            ..Default::default()
        };
        let mut cfg = crate::config::AppliedConfig::default();
        cfg.network_policy = Some("deny".into());
        let mut route = cfg.configured_route(&conn, &self.model);
        route.max_output_tokens = Some(self.max_output_tokens as usize);
        // Reuse the locked allocation; there is no second plaintext JSON buffer.
        route.api_key = String::from_utf8(std::mem::take(&mut *data)).map_err(|_| INVALID)?;
        Ok(LockedRoute { _lock: lock, route })
    }
}

// Drop wipes the key before the guard unlocks the pages and String releases them.
pub(crate) struct LockedRoute {
    _lock: region::LockGuard,
    route: ModelRouteConfig,
}
impl LockedRoute {
    pub(crate) fn route(&mut self) -> &mut ModelRouteConfig {
        &mut self.route
    }
}
impl Drop for LockedRoute {
    fn drop(&mut self) {
        self.route.api_key.zeroize();
    }
}

// Dedicated pages avoid unlocking an unrelated allocation on the same heap page.
pub(crate) struct Recipient {
    _lock: region::LockGuard,
    memory: region::Allocation,
}
impl Recipient {
    pub(crate) fn new() -> Result<Self, String> {
        let memory = region::alloc(32, region::Protection::READ_WRITE).map_err(|_| LOCK)?;
        let lock = region::lock(memory.as_ptr::<u8>(), memory.len()).map_err(|_| LOCK)?;
        let mut seed = Self {
            _lock: lock,
            memory,
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if unsafe {
            libc::madvise(
                seed.memory.as_mut_ptr(),
                seed.memory.len(),
                libc::MADV_DONTDUMP,
            )
        } != 0
        {
            return Err(LOCK.into());
        }
        getrandom::getrandom(seed.bytes_mut()).map_err(|_| INVALID)?;
        Ok(seed)
    }
    fn bytes_mut(&mut self) -> &mut [u8] {
        // The allocation is writable, at least 32 bytes, and exclusively borrowed.
        unsafe { std::slice::from_raw_parts_mut(self.memory.as_mut_ptr(), 32) }
    }
    fn bytes(&self) -> &[u8] {
        // The allocation stays mapped for the lifetime of this borrow.
        unsafe { std::slice::from_raw_parts(self.memory.as_ptr(), 32) }
    }
    pub(crate) fn public(&self) -> [u8; 32] {
        let (_, pk) = X25519::derive_keypair(self.bytes());
        pk.to_bytes().into()
    }
}
impl Drop for Recipient {
    fn drop(&mut self) {
        self.bytes_mut().zeroize();
    }
}
