// SPDX-License-Identifier: AGPL-3.0-only
//! A single v2 attachment record for native commands and the HTTP host.
//! Transport encodings never determine the digest or size of binary content.
use base64::{engine::general_purpose, Engine as _};
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;

const PDF: &str = "application/pdf";
const MAX_UPLOAD_BYTES: usize = 8 * 1024 * 1024;
const ENCODED_FIELDS: &[&str] = &[
    "data_base64",
    "dataBase64",
    "content_base64",
    "data",
    "base64",
    "dataUrl",
    "data_url",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Upload {
    Binary,
    PdfCommand,
}

fn decode(input: &str) -> Option<Vec<u8>> {
    let body = if input.starts_with("data:") {
        input.split_once(',')?.1
    } else {
        input
    };
    if let Ok(data) = general_purpose::STANDARD.decode(body) {
        return Some(data);
    }
    // Existing clients may wrap base64 or omit padding.
    let normalized: Vec<_> = body
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| match b {
            b'-' => b'+',
            b'_' => b'/',
            _ => b,
        })
        .collect();
    general_purpose::STANDARD
        .decode(&normalized)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(&normalized))
        .ok()
}

pub(crate) fn raw_bytes(res: &Value) -> Option<Vec<u8>> {
    ENCODED_FIELDS
        .iter()
        .find_map(|field| {
            res[*field]
                .as_str()
                .filter(|v| !v.is_empty())
                .and_then(decode)
        })
        .or_else(|| {
            ["extracted_text", "text", "content"]
                .iter()
                .find_map(|key| {
                    res[*key]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.as_bytes().to_vec())
                })
        })
}

/// Absence retains v2's global query. Explicitly invalid input must not
/// silently widen a scoped query to every conversation on the host.
pub(crate) fn optional_owner(raw: Option<&Value>) -> Result<Option<&str>, (&'static str, String)> {
    raw.map(|value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ("invalid_argument", "invalid 'conversation_id'".to_owned()))
    })
    .transpose()
}

pub(crate) fn upload(
    store: &Store,
    owner: &str,
    input: &Value,
    mode: Upload,
) -> Result<Value, String> {
    let name = input
        .str_non_empty(&["displayName", "filename", "name"])
        .unwrap_or("document.pdf");
    let id = input
        .str_non_empty(&["resourceId", "resource_id", "id"])
        .map(str::to_owned)
        .unwrap_or_else(new_id);
    if owner.trim().is_empty()
        || id.len() > 512
        || matches!(id.as_str(), "." | "..")
        || id.contains(['/', '\\'])
        || id.chars().any(char::is_control)
    {
        return Err("invalid conversation or resource id".into());
    }
    let mime = input
        .str_non_empty(&["mimeType", "mime_type"])
        .unwrap_or(PDF)
        .split(';')
        .next()
        .unwrap_or(PDF)
        .trim()
        .to_ascii_lowercase();
    let kind = match mime.as_str() {
        PDF => "pdf",
        s if s.starts_with("image/") => "image",
        s if s.starts_with("audio/") => "audio",
        s if s.starts_with("video/") => "video",
        _ => "file",
    };
    let encoded = input.str_non_empty(ENCODED_FIELDS);
    let (data, size, digest) = if let Some(encoded) = encoded {
        if mode == Upload::Binary && encoded.len() > MAX_UPLOAD_BYTES * 2 {
            return Err("resource size must be between 1 byte and 8 MiB".into());
        }
        let bytes = decode(encoded).ok_or("invalid dataBase64")?;
        if bytes.is_empty() || (mode == Upload::Binary && bytes.len() > MAX_UPLOAD_BYTES) {
            return Err("resource size must be between 1 byte and 8 MiB".into());
        }
        (
            general_purpose::STANDARD.encode(&bytes),
            bytes.len() as u64,
            sha256_hex(&bytes),
        )
    } else if mode == Upload::PdfCommand {
        // v2 also supports native metadata/extracted-text records without the original PDF.
        (
            String::new(),
            input.u64_any(&["size_bytes"]).unwrap_or_default(),
            input
                .str_non_empty(&["sha256"])
                .map(str::to_owned)
                .unwrap_or_else(|| sha256_hex(b"")),
        )
    } else {
        return Err("missing dataBase64".into());
    };
    let ts = now_ms();
    let mut record = json!({
        "resource_id": id, "resourceId": id, "id": id,
        "conversation_id": owner, "conversationId": owner, "kind": kind,
        "mime_type": mime, "mimeType": mime, "filename": name, "displayName": name,
        "size_bytes": size, "byteCount": size, "sha256": digest,
        "created_at_ms": ts, "updated_at_ms": ts
    });
    record["data_base64"] = Value::String(data);
    if mode == Upload::PdfCommand {
        record["page_count"] = json!(input.u64_any(&["page_count"]).unwrap_or(1));
        record["extracted_text"] = json!(input.str_or(&["extracted_text", "text"], ""));
    }
    store
        .with_write_tx(|tx| tx.put_conversation_resource(owner, &id, &record))
        .map_err(|e| e.to_string())?;
    Ok(record)
}

pub(crate) fn metadata(mut raw: Value, owner: &str, id: &str) -> Value {
    let display_name: String = raw
        .str_non_empty(&["displayName", "filename", "name"])
        .unwrap_or("document.pdf")
        .chars()
        .take(256)
        .collect();
    let mime = raw
        .str_non_empty(&["mimeType", "mime_type"])
        .unwrap_or_else(|| {
            if display_name.to_ascii_lowercase().ends_with(".pdf") {
                PDF
            } else {
                "application/octet-stream"
            }
        })
        .to_owned();
    let size = raw
        .u64_any(&["byteCount", "size_bytes", "size"])
        .filter(|n| *n > 0);
    let hash = raw
        .str_any(&["sha256"])
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned);
    let bytes = if size.is_none() || hash.is_none() {
        raw_bytes(&raw)
    } else {
        None
    };
    let count = size
        .or_else(|| bytes.as_ref().map(|b| b.len() as u64))
        .unwrap_or(1);
    let digest = hash.unwrap_or_else(|| {
        bytes.as_ref().map_or_else(
            || sha256_hex(format!("{owner}:{id}:{display_name}").as_bytes()),
            |bytes| sha256_hex(bytes),
        )
    });
    if !raw.is_object() {
        raw = json!({});
    }
    if let Some(obj) = raw.as_object_mut() {
        for &field in ENCODED_FIELDS {
            obj.remove(field);
        }
    }
    raw["id"] = json!(id);
    raw["resourceId"] = json!(id);
    raw["conversationId"] = json!(owner);
    raw["displayName"] = json!(display_name);
    raw["mimeType"] = json!(mime);
    raw["byteCount"] = json!(count);
    raw["sha256"] = json!(digest);
    raw
}

fn embedded_id(value: &Value, default: impl FnOnce() -> String) -> String {
    value
        .str_non_empty(&["resourceId", "resource_id", "id"])
        .map(str::to_owned)
        .unwrap_or_else(default)
}

/// Compatibility with native v2 resources embedded in conversation state and
/// event attachments. Stop as soon as the caller has the requested record.
fn visit_embedded<T>(
    store: &Store,
    owner: &str,
    mut on_event: impl FnMut(&mut nola_store::StoredEvent),
    mut accept: impl FnMut(String, Value) -> Option<T>,
) -> Result<Option<T>, nola_store::StoreError> {
    if let Some(Value::Array(saved)) = store.get_kv(&format!("conv_resources:{owner}"))? {
        for (index, value) in saved.into_iter().enumerate() {
            let id = embedded_id(&value, || format!("kv-res-{index}"));
            if let Some(hit) = accept(id, value) {
                return Ok(Some(hit));
            }
        }
    }
    store.visit_asset_events(owner, false, |mut event| {
        on_event(&mut event);
        let message_id = event
            .payload
            .str_non_empty(&["message_id", "messageId", "id"])
            .map(str::to_owned);
        if let Some(attachments) = event
            .payload
            .get_mut("attachments")
            .and_then(Value::as_array_mut)
        {
            for (index, attachment) in attachments.iter_mut().enumerate() {
                let id = embedded_id(attachment, || format!("res-{}-{index}", event.seq));
                if let Some(obj) = attachment.as_object_mut() {
                    obj.insert("seq".into(), json!(event.seq));
                    obj.entry("created_at_ms")
                        .or_insert_with(|| json!(event.created_at_ms));
                    if let Some(message_id) = &message_id {
                        obj.insert("messageId".into(), json!(message_id));
                    }
                }
                if let Some(hit) = accept(id, attachment.take()) {
                    return Some(hit);
                }
            }
        }
        let value = event
            .payload
            .get_mut("resource")
            .filter(|v| v.is_object())?;
        accept(
            embedded_id(value, || format!("res-{}", event.seq)),
            value.take(),
        )
    })
}

pub(crate) fn list(store: &Store, owner: &str) -> Result<Vec<Value>, nola_store::StoreError> {
    list_with_events(store, owner, |_| {})
}

/// The inspector also projects tool outputs. Share the event cursor with
/// attachments so a long conversation only needs one pass.
pub(crate) fn list_with_events(
    store: &Store,
    owner: &str,
    on_event: impl FnMut(&mut nola_store::StoredEvent),
) -> Result<Vec<Value>, nola_store::StoreError> {
    if store.conversation_deleted(owner)? {
        return Ok(Vec::new());
    }
    let mut seen = std::collections::HashSet::new();
    let mut resources = Vec::new();
    let mut push = |id: String, value: Value| {
        if seen.insert(id.clone()) {
            resources.push(metadata(value, owner, &id));
        }
        None::<()>
    };
    for (index, raw) in store
        .conversation_resource_list(Some(owner), false)?
        .into_iter()
        .enumerate()
    {
        push(embedded_id(&raw, || format!("mod-res-{index}")), raw);
    }
    visit_embedded(store, owner, on_event, push)?;
    Ok(resources)
}

pub(crate) fn find(
    store: &Store,
    owner: &str,
    id: &str,
) -> Result<Option<Value>, nola_store::StoreError> {
    // Indexed lookup first. Do not enumerate unrelated payloads or decode
    // the same image twice on the normal preview path.
    if let Some(hit) = store.conversation_resource(Some(owner), id)? {
        return Ok(Some(hit));
    }
    if store.conversation_deleted(owner)? {
        return Ok(None);
    }
    let by_name =
        |value: &Value| value.str_non_empty(&["displayName", "filename", "name"]) == Some(id);
    let mut fallback = None;
    let hit = visit_embedded(
        store,
        owner,
        |_| {},
        |key, mut value| {
            if key == id {
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("resourceId".into(), json!(key));
                }
                return Some(value);
            }
            if fallback.is_none() && by_name(&value) {
                fallback = Some(value);
            }
            None
        },
    )?;
    if hit.is_some() {
        return Ok(hit);
    }
    // Keep the v2 display-name alias, but give a stable identifier priority.
    if let Some(raw) = store
        .conversation_resource_list(Some(owner), false)?
        .into_iter()
        .find(by_name)
    {
        if let Some(key) = raw.str_non_empty(&["resource_id", "resourceId", "id"]) {
            return store.conversation_resource(Some(owner), key);
        }
    }
    Ok(fallback)
}
