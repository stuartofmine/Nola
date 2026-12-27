// SPDX-License-Identifier: AGPL-3.0-only
//! Opt-in, stateless reuse of authenticated HTTP response blocks. The host
//! always runs the ordinary route first, including lease and access checks.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const BLOCK: usize = 8192;
const LIMIT: usize = 4 << 20;

pub(super) fn eligible(path: &str) -> bool {
    let route = path.split('?').next().unwrap_or_default();
    (route.starts_with("/api/chat/conversations/")
        || route.starts_with("/api/mobile/chat/conversations/"))
        && (route.ends_with("/messages") || route.ends_with("/runtime-snapshot"))
}

fn tag(bytes: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(bytes))
}

pub(super) struct Base {
    bytes: Vec<u8>,
    tags: Vec<String>,
}

#[derive(Default)]
pub(super) struct Cache(std::collections::VecDeque<(String, Arc<Base>)>);

impl Cache {
    pub(super) fn get(&self, key: &str) -> Option<Arc<Base>> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| Arc::clone(v))
    }
    pub(super) fn insert(&mut self, key: String, bytes: &[u8]) {
        self.0.retain(|(k, _)| k != &key);
        if !(1024..=LIMIT).contains(&bytes.len()) {
            return;
        }
        while self.0.len() >= 6
            || self.0.iter().map(|(_, v)| v.bytes.len()).sum::<usize>() + bytes.len() > 2 * LIMIT
        {
            self.0.pop_front();
        }
        self.0.push_back((
            key,
            Arc::new(Base {
                bytes: bytes.to_vec(),
                tags: bytes.chunks(BLOCK).map(tag).collect(),
            }),
        ));
    }
}

impl Base {
    pub(super) fn tags(&self) -> &[String] {
        &self.tags
    }
    pub(super) fn restore(&self, patch: &Value, data: &[u8]) -> Option<Vec<u8>> {
        let size = usize::try_from(patch["size"].as_u64()?).ok()?;
        if !(1024..=LIMIT).contains(&size) {
            return None;
        }
        let mask = patch["reuse"].as_str()?.as_bytes();
        if mask.len() != size.div_ceil(BLOCK) {
            return None;
        }
        let mut result = Vec::with_capacity(size);
        let mut offset = 0;
        for (i, flag) in mask.iter().enumerate() {
            let len = (size - result.len()).min(BLOCK);
            match flag {
                b'1' => result.extend_from_slice(self.bytes.get(i * BLOCK..i * BLOCK + len)?),
                b'0' => {
                    result.extend_from_slice(data.get(offset..offset + len)?);
                    offset += len;
                }
                _ => return None,
            }
        }
        (offset == data.len() && patch["digest"].as_str()? == tag(&result)).then_some(result)
    }
}

pub(super) fn encode(tags: &Value, bytes: &[u8]) -> Option<(Value, Vec<u8>)> {
    let tags = tags.as_array()?;
    if tags.is_empty() || tags.len() > LIMIT / BLOCK || !(1024..=LIMIT).contains(&bytes.len()) {
        return None;
    }
    let mut reuse = String::new();
    let mut changed = Vec::new();
    for (i, block) in bytes.chunks(BLOCK).enumerate() {
        if tags
            .get(i)
            .and_then(Value::as_str)
            .is_some_and(|s| s == tag(block))
        {
            reuse.push('1');
        } else {
            reuse.push('0');
            changed.extend_from_slice(block);
            if changed.len() > super::desktop_bridge::MAX_HTTP_CHUNK_BYTES {
                return None;
            }
        }
    }
    if bytes.len() - changed.len() < 1024 {
        return None;
    }
    Some((
        json!({"size":bytes.len(),"reuse":reuse,"digest":tag(bytes)}),
        changed,
    ))
}
