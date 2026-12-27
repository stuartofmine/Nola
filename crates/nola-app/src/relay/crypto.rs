// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-002 Stateless Room Identity, Role-Bound Capability Tickets, Anti-MITM X25519+PSK HKDF,
//! Pre-Encryption `deflate-raw` Compression, and Context-Bound AES-256-GCM Frame/Blob Crypto.

use std::io::{Read, Write};

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce, Tag};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use ring::hkdf::{self, HKDF_SHA256};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use x25519_dalek::{x25519, X25519_BASEPOINT_BYTES};
use zeroize::Zeroizing;

pub const RELAY_PROTO_VERSION: u8 = 1;
pub const COMPRESS_THRESHOLD_BYTES: usize = 512;
pub const MAX_DECOMPRESSED_RELAY_FRAME_BYTES: usize = 8 * 1024 * 1024;
const BLOB_MAGIC: &[u8; 8] = b"NOLABLOB";
const BLOB_VERSION: u8 = 1;
const BASE32_ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

pub fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0u8; N];
    getrandom::getrandom(&mut out).map_err(|e| format!("csprng failure: {e}"))?;
    Ok(out)
}

pub fn base64url_encode(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

pub fn base64url_decode(s: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(s.trim())
        .map_err(|_| "invalid base64url encoding".into())
}

/// RFC 4648 lowercase Base32 without padding (used for deterministic Ed25519 `room_id`).
pub fn base32_lower_nopad_encode(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity((input.len() * 8).div_ceil(5));
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &b in input {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((buffer >> bits) & 0x1f) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits > 0 {
        let idx = ((buffer << (5 - bits)) & 0x1f) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

pub fn base32_lower_nopad_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() * 5) / 8);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &c in bytes {
        let val: u32 = match c {
            b'a'..=b'z' => u32::from(c - b'a'),
            b'2'..=b'7' => u32::from(c - b'2') + 26,
            _ => return Err("invalid base32 character".into()),
        };
        buffer = (buffer << 5) | val;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    if bits > 0 && (buffer & ((1u32 << bits) - 1)) != 0 {
        return Err("non-zero trailing base32 bits".into());
    }
    Ok(out)
}

pub fn decode_room_sign_pk(room_id: &str) -> Result<[u8; 32], String> {
    if room_id.len() != 52 {
        return Err("room_id must be 52 lowercase base32 characters".into());
    }
    let raw = base32_lower_nopad_decode(room_id)?;
    raw.try_into().map_err(|_| "invalid room_id public key length".into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayDesktopIdentity {
    pub sign_seed_b64: String,
    pub kem_sk_b64: String,
    pub room_id: String,
    pub epoch: u64,
}

impl RelayDesktopIdentity {
    pub fn generate(epoch: u64) -> Result<Self, String> {
        let sign_seed = random_bytes::<32>()?;
        let kp = Ed25519KeyPair::from_seed_unchecked(&sign_seed)
            .map_err(|_| "failed to construct Ed25519 keypair".to_string())?;
        let room_id = base32_lower_nopad_encode(kp.public_key().as_ref());
        let mut kem_sk = random_bytes::<32>()?;
        clamp_x25519_scalar(&mut kem_sk);
        Ok(Self {
            sign_seed_b64: base64url_encode(&sign_seed),
            kem_sk_b64: base64url_encode(&kem_sk),
            room_id,
            epoch: epoch.max(1),
        })
    }

    pub fn sign_keypair(&self) -> Result<Ed25519KeyPair, String> {
        let seed = Zeroizing::new(base64url_decode(&self.sign_seed_b64)?);
        if seed.len() != 32 {
            return Err("corrupted relay sign seed".into());
        }
        Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| "invalid relay Ed25519 seed".to_string())
    }

    pub fn sign_public_key(&self) -> Result<[u8; 32], String> {
        decode_room_sign_pk(&self.room_id)
    }

    pub fn kem_secret_key(&self) -> Result<[u8; 32], String> {
        let raw = Zeroizing::new(base64url_decode(&self.kem_sk_b64)?);
        let arr: [u8; 32] = raw
            .as_slice()
            .try_into()
            .map_err(|_| "corrupted relay kem_sk".to_string())?;
        Ok(arr)
    }

    pub fn kem_public_key(&self) -> Result<[u8; 32], String> {
        let sk = self.kem_secret_key()?;
        Ok(x25519(sk, X25519_BASEPOINT_BYTES))
    }

    pub fn kem_public_key_b64(&self) -> Result<String, String> {
        Ok(base64url_encode(&self.kem_public_key()?))
    }
}

pub fn clamp_x25519_scalar(sk: &mut [u8; 32]) {
    sk[0] &= 248;
    sk[31] &= 127;
    sk[31] |= 64;
}

pub fn generate_x25519_keypair() -> Result<([u8; 32], [u8; 32]), String> {
    let mut sk = random_bytes::<32>()?;
    clamp_x25519_scalar(&mut sk);
    let pk = x25519(sk, X25519_BASEPOINT_BYTES);
    Ok((sk, pk))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapTicketPayload {
    pub v: u8,
    pub room_id: String,
    pub role: String,
    pub device_id: String,
    pub exp: i64,
    pub epoch: u64,
}

pub fn sign_cap_ticket(identity: &RelayDesktopIdentity, payload: &CapTicketPayload) -> Result<String, String> {
    let kp = identity.sign_keypair()?;
    let json_bytes = serde_json::to_vec(payload).map_err(|e| format!("encode cap_ticket: {e}"))?;
    let payload_b64 = base64url_encode(&json_bytes);
    let sig = kp.sign(payload_b64.as_bytes());
    Ok(format!("{payload_b64}.{}", base64url_encode(sig.as_ref())))
}

pub fn verify_cap_ticket(
    room_id: &str,
    ticket: &str,
    now_unix_sec: i64,
) -> Result<CapTicketPayload, String> {
    let pk = decode_room_sign_pk(room_id)?;
    let (payload_b64, sig_b64) = ticket
        .split_once('.')
        .ok_or_else(|| "invalid cap_ticket format".to_string())?;
    let sig = base64url_decode(sig_b64)?;
    UnparsedPublicKey::new(&ED25519, &pk)
        .verify(payload_b64.as_bytes(), &sig)
        .map_err(|_| "invalid cap_ticket signature".to_string())?;
    let raw = base64url_decode(payload_b64)?;
    let payload: CapTicketPayload =
        serde_json::from_slice(&raw).map_err(|_| "invalid cap_ticket payload".to_string())?;
    if payload.v != 1 || payload.room_id != room_id || payload.exp <= now_unix_sec {
        return Err("cap_ticket expired or invalid".into());
    }
    Ok(payload)
}

pub fn build_desktop_nats_auth_token(identity: &RelayDesktopIdentity, device_id: &str) -> Result<String, String> {
    let kp = identity.sign_keypair()?;
    let ts_ms = nola_types::now_ms();
    let nonce = hex::encode(random_bytes::<16>()?);
    let msg = format!(
        "nola-relay-auth-v1\ndesktop\n{}\n{}\n{}\n{}",
        identity.room_id, device_id, ts_ms, nonce
    );
    let sig = kp.sign(msg.as_bytes());
    let env = serde_json::json!({
        "proto": RELAY_PROTO_VERSION,
        "role": "desktop",
        "room_id": identity.room_id,
        "device_id": device_id,
        "ts_ms": ts_ms,
        "nonce": nonce,
        "sig": base64url_encode(sig.as_ref()),
    });
    let bytes = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok(base64url_encode(&bytes))
}

pub fn build_desktop_blob_auth_token(
    identity: &RelayDesktopIdentity,
    method: &str,
    blob_id: &str,
    device_id: &str,
) -> Result<String, String> {
    let kp = identity.sign_keypair()?;
    let ts_ms = nola_types::now_ms();
    let nonce = hex::encode(random_bytes::<16>()?);
    let msg = format!(
        "nola-relay-blob-v1\n{}\n{}\n{}\n{}\n{}",
        method, identity.room_id, blob_id, ts_ms, nonce
    );
    let sig = kp.sign(msg.as_bytes());
    let env = serde_json::json!({
        "proto": RELAY_PROTO_VERSION,
        "role": "desktop",
        "room_id": identity.room_id,
        "device_id": device_id,
        "ts_ms": ts_ms,
        "nonce": nonce,
        "sig": base64url_encode(sig.as_ref()),
    });
    let bytes = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok(base64url_encode(&bytes))
}

pub fn build_peer_auth_token(
    role: &str,
    room_id: &str,
    device_id: &str,
    cap_ticket: &str,
) -> Result<String, String> {
    let env = serde_json::json!({
        "proto": RELAY_PROTO_VERSION,
        "role": role,
        "room_id": room_id,
        "device_id": device_id,
        "cap_ticket": cap_ticket,
    });
    let bytes = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    Ok(base64url_encode(&bytes))
}

struct HkdfKeyLen32;
impl hkdf::KeyType for HkdfKeyLen32 {
    fn len(&self) -> usize {
        32
    }
}

/// Anti-MITM session key derivation:
/// `K_session = HKDF-SHA256(ikm = X25519(my_kem_sk, peer_kem_pk) || pair_psk, salt = desktop_sign_pk, info = "nola-relay-e2ee-v1")`
pub fn derive_session_key(
    my_kem_sk: &[u8; 32],
    peer_kem_pk: &[u8; 32],
    pair_psk: &[u8; 32],
    desktop_sign_pk: &[u8; 32],
) -> Result<[u8; 32], String> {
    let shared = Zeroizing::new(x25519(*my_kem_sk, *peer_kem_pk));
    if shared.iter().all(|&b| b == 0) {
        return Err("rejected low-order X25519 shared secret".into());
    }
    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[..32].copy_from_slice(&shared[..]);
    ikm[32..].copy_from_slice(pair_psk);
    let salt = hkdf::Salt::new(HKDF_SHA256, desktop_sign_pk);
    let prk = salt.extract(&ikm[..]);
    let okm = prk
        .expand(&[b"nola-relay-e2ee-v1"], HkdfKeyLen32)
        .map_err(|_| "hkdf session key expand failed".to_string())?;
    let mut key = [0u8; 32];
    okm.fill(&mut key)
        .map_err(|_| "hkdf session key fill failed".to_string())?;
    Ok(key)
}

pub fn derive_blob_key(session_key: &[u8; 32], blob_id: &str) -> Result<[u8; 32], String> {
    let salt = hkdf::Salt::new(HKDF_SHA256, blob_id.as_bytes());
    let prk = salt.extract(session_key);
    let okm = prk
        .expand(&[b"nola-blob-v1"], HkdfKeyLen32)
        .map_err(|_| "hkdf blob key expand failed".to_string())?;
    let mut key = [0u8; 32];
    okm.fill(&mut key)
        .map_err(|_| "hkdf blob key fill failed".to_string())?;
    Ok(key)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayEncryptedFrame {
    pub proto: u8,
    pub room_id: String,
    pub role: String,
    pub sender_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kem_pk: Option<String>,
    pub seq: u64,
    pub comp: String,
    pub nonce: String,
    pub ct: String,
}

fn build_frame_aad(
    proto: u8,
    room_id: &str,
    role: &str,
    sender_id: &str,
    subject: &str,
    seq: u64,
) -> Vec<u8> {
    format!("nola-relay-aad-v1\n{proto}\n{room_id}\n{role}\n{sender_id}\n{subject}\n{seq}")
        .into_bytes()
}

pub fn seal_relay_frame(
    session_key: &[u8; 32],
    room_id: &str,
    role: &str,
    sender_id: &str,
    kem_pk_b64: Option<String>,
    subject: &str,
    seq: u64,
    plaintext: &[u8],
) -> Result<RelayEncryptedFrame, String> {
    let (comp, mut data) = if plaintext.len() > COMPRESS_THRESHOLD_BYTES {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder
            .write_all(plaintext)
            .map_err(|e| format!("deflate-raw write: {e}"))?;
        let compressed = encoder
            .finish()
            .map_err(|e| format!("deflate-raw finish: {e}"))?;
        if compressed.len() < plaintext.len() {
            ("deflate-raw".to_string(), compressed)
        } else {
            ("none".to_string(), plaintext.to_vec())
        }
    } else {
        ("none".to_string(), plaintext.to_vec())
    };

    let nonce_bytes = random_bytes::<12>()?;
    let aad = build_frame_aad(RELAY_PROTO_VERSION, room_id, role, sender_id, subject, seq);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(session_key));
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), &aad, &mut data)
        .map_err(|_| "aes-256-gcm encrypt failed".to_string())?;
    data.extend_from_slice(tag.as_slice());

    Ok(RelayEncryptedFrame {
        proto: RELAY_PROTO_VERSION,
        room_id: room_id.to_string(),
        role: role.to_string(),
        sender_id: sender_id.to_string(),
        kem_pk: kem_pk_b64,
        seq,
        comp,
        nonce: base64url_encode(&nonce_bytes),
        ct: base64url_encode(&data),
    })
}

pub fn open_relay_frame(
    session_key: &[u8; 32],
    subject: &str,
    frame: &RelayEncryptedFrame,
) -> Result<Vec<u8>, String> {
    if frame.proto != RELAY_PROTO_VERSION {
        return Err(format!("unsupported relay frame proto {}", frame.proto));
    }
    let nonce_bytes = base64url_decode(&frame.nonce)?;
    if nonce_bytes.len() != 12 {
        return Err("invalid aes-gcm nonce length".into());
    }
    let mut ct_and_tag = base64url_decode(&frame.ct)?;
    if ct_and_tag.len() < 16 {
        return Err("ciphertext shorter than aes-gcm tag".into());
    }
    let tag_start = ct_and_tag.len() - 16;
    let tag = Tag::from_slice(&ct_and_tag[tag_start..]).to_owned();
    ct_and_tag.truncate(tag_start);

    let aad = build_frame_aad(
        frame.proto,
        &frame.room_id,
        &frame.role,
        &frame.sender_id,
        subject,
        frame.seq,
    );
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(session_key));
    cipher
        .decrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), &aad, &mut ct_and_tag, &tag)
        .map_err(|_| "aes-256-gcm authentication failed".to_string())?;

    match frame.comp.as_str() {
        "none" => Ok(ct_and_tag),
        "deflate-raw" => {
            let mut decoder = DeflateDecoder::new(ct_and_tag.as_slice())
                .take((MAX_DECOMPRESSED_RELAY_FRAME_BYTES + 1) as u64);
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .map_err(|e| format!("deflate-raw decode failed: {e}"))?;
            if out.len() > MAX_DECOMPRESSED_RELAY_FRAME_BYTES {
                return Err("decompressed relay frame exceeds 8 MiB limit".into());
            }
            Ok(out)
        }
        other => Err(format!("unsupported compression '{other}'")),
    }
}

pub fn seal_blob_bytes(
    blob_key: &[u8; 32],
    room_id: &str,
    blob_id: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let nonce_bytes = random_bytes::<12>()?;
    let aad = format!("nola-blob-aad-v1\n{room_id}\n{blob_id}");
    let mut buf = plaintext.to_vec();
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(blob_key));
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), aad.as_bytes(), &mut buf)
        .map_err(|_| "blob aes-gcm encrypt failed".to_string())?;
    let mut out = Vec::with_capacity(8 + 1 + 12 + buf.len() + 16);
    out.extend_from_slice(BLOB_MAGIC);
    out.push(BLOB_VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&buf);
    out.extend_from_slice(tag.as_slice());
    Ok(out)
}

pub fn open_blob_bytes(
    blob_key: &[u8; 32],
    room_id: &str,
    blob_id: &str,
    sealed: &[u8],
) -> Result<Vec<u8>, String> {
    const HDR_LEN: usize = 8 + 1 + 12;
    if sealed.len() < HDR_LEN + 16 {
        return Err("sealed blob truncated".into());
    }
    if &sealed[..8] != BLOB_MAGIC || sealed[8] != BLOB_VERSION {
        return Err("invalid sealed blob header".into());
    }
    let nonce_bytes = &sealed[9..21];
    let payload_end = sealed.len() - 16;
    let tag = Tag::from_slice(&sealed[payload_end..]).to_owned();
    let mut buf = sealed[HDR_LEN..payload_end].to_vec();
    let aad = format!("nola-blob-aad-v1\n{room_id}\n{blob_id}");
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(blob_key));
    cipher
        .decrypt_in_place_detached(Nonce::from_slice(nonce_bytes), aad.as_bytes(), &mut buf, &tag)
        .map_err(|_| "blob aes-gcm authentication failed".to_string())?;
    Ok(buf)
}
