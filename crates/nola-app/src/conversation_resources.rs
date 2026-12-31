// SPDX-License-Identifier: AGPL-3.0-only
//! A single v2 attachment record for native commands and the HTTP host.
//! Transport encodings never determine the digest or size of binary content.
use base64::{engine::general_purpose, Engine as _};
use nola_store::Store;
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

use crate::json_args::JsonValueExt;

const PDF: &str = "application/pdf";
pub(crate) const UNAVAILABLE: &str = "This attachment is no longer available in this conversation.";
const MAX_UPLOAD_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const ENCODED_FIELDS: &[&str] = &[
    "data_base64",
    "dataBase64",
    "content_base64",
    "data",
    "base64",
    "base64Data",
    "base64_data",
    "bytes_base64",
    "dataUrl",
    "data_url",
];

pub(crate) fn decode(input: &str) -> Option<Vec<u8>> {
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

fn extracted_text(res: &Value) -> Option<&str> {
    ["extracted_text", "extractedText", "text", "content"].iter()
        .find_map(|key| res[*key].as_str().filter(|s| !s.is_empty()))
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
        .or_else(|| extracted_text(res).map(|s| s.as_bytes().to_vec()))
}

pub(crate) fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(b as char); }
        else { out.push_str(&format!("%{:02X}", b)); }
    }
    out
}

pub(crate) fn preview_url(owner: &str, id: &str) -> String {
    format!("/api/chat/conversations/{}/resources/{}", percent_encode_path_segment(owner), percent_encode_path_segment(id))
}

/// The device owns the draft URLs. Keep the native payload for editing, but
/// give other readers just the display fields when no indexed file exists.
#[derive(Default, PartialEq)]
pub(crate) struct NativeQuestion {
    pub display: Option<String>,
    payload: Option<String>,
}

impl NativeQuestion {
    pub fn read(input: &Value) -> Self {
        let Some(meta) = input["user_content_json"].as_str()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok()) else { return Self::default() };
        Self {
            display: meta.str_any(&["displayText", "nola.displayMessage"]).map(str::to_owned),
            payload: meta["nola.attachments"].as_str().filter(|p| !p.is_empty()).map(str::to_owned),
        }
    }

    pub fn has_attachments(&self) -> bool { self.payload.is_some() }

    pub fn annotate(&self, event: &mut Value) {
        let Some(payload) = &self.payload else { return };
        if let Some(text) = &self.display { event["display_text"] = json!(text); }
        event["attachment_payload"] = json!(payload);
        if event["attachments"].as_array().is_some_and(|files| !files.is_empty()) { return; }
        // The published mobile encodings carry different local handles. Neither
        // a content URI nor a file URL is a transferable resource identity.
        let files: Vec<_> = if let Some(rows) = payload.strip_prefix("nola-attachments-v1\n") {
            rows.lines().filter_map(|row| {
                let mut parts = row.split('\t');
                let name = parts.next()?;
                let size = parts.nth(1)?.parse::<i64>().ok()?;
                let uri = parts.next()?;
                let mime = parts.next()?;
                if parts.next().is_some() || name.trim().is_empty() || uri.trim().is_empty() { return None; }
                let unescape = |s: &str| serde_json::from_str::<String>(&format!("\"{}\"", s.replace('"', "\\\"")))
                    .unwrap_or_else(|_| s.to_owned());
                Some(json!({"name": unescape(name), "sizeBytes": size, "mimeType": unescape(mime)}))
            }).collect()
        } else {
            let data = serde_json::from_str::<Value>(payload).unwrap_or_default();
            data["items"].as_array().into_iter().flatten().filter_map(|item| {
                let name = item.str_non_empty(&["name"])?;
                Some(json!({"name": name, "sizeBytes": item["sizeBytes"]}))
            }).collect()
        };
        if !files.is_empty() { event["attachments"] = Value::Array(files); }
    }
}

/// Native clients read an original only when it is opened. Offsets count
/// decoded bytes, including for unaligned ranges. Never look up by filename.
pub(crate) fn read_chunk(store: &Store, args: &Value) -> Result<Value, (&'static str, String)> {
    const MAX_CHUNK: usize = 768 * 1024;
    let failure = |code| (code, crate::reasons::explain(
        UNAVAILABLE, crate::continuity::locale(args.str_non_empty(&["locale"])),
    ));
    let invalid = || failure("invalid_argument");
    crate::web_api::check_expected_source(store, args).map_err(failure)?;
    let owner = args.str_non_empty(&["conversation_id"]).ok_or_else(invalid)?;
    let owner = crate::runtime_state::resolve_canonical_session_id(store, owner);
    let id = args.str_non_empty(&["resource_id"]).ok_or_else(invalid)?;
    let bytes = |key: &str, default| match args.get(key) {
        None => Ok(default),
        Some(n) => n.as_u64().and_then(|v| usize::try_from(v).ok()).ok_or_else(invalid),
    };
    let offset = bytes("offset_bytes", 0)?;
    let limit = bytes("limit_bytes", MAX_CHUNK)?.min(MAX_CHUNK);
    if limit == 0 { return Err(invalid()); }
    store.with_conversation_resource(&owner, id, |file, data| {
        let unavailable = || failure("invalid_resource");
        let data = data.as_deref().ok_or_else(unavailable)?;
        let total = file.u64_any(&["size_bytes", "byteCount"])
            .and_then(|n| usize::try_from(n).ok()).ok_or_else(unavailable)?;
        if total == 0 || total.div_ceil(3).checked_mul(4) != Some(data.len()) { return Err(unavailable()); }
        if offset > total { return Err(invalid()); }
        let end = offset.saturating_add(limit).min(total);
        // Indexed records contain canonical, padded Base64. An aligned read only
        // copies its own span. Decode at most one chunk for an arbitrary offset.
        let span = data.get(offset / 3 * 4..end.div_ceil(3) * 4).ok_or_else(unavailable)?;
        let chunk = if offset % 3 == 0 && (end == total || end % 3 == 0) {
            span.to_owned()
        } else {
            let decoded = general_purpose::STANDARD.decode(span).map_err(|_| unavailable())?;
            let from = offset % 3;
            let slice = decoded.get(from..from + (end - offset)).ok_or_else(unavailable)?;
            general_purpose::STANDARD.encode(slice)
        };
        let mut reply = json!({
            "conversation_id": owner, "resource_id": id,
            "filename": file["filename"], "mime_type": file["mime_type"], "sha256": file["sha256"],
            "total_bytes": total, "offset_bytes": offset, "next_offset_bytes": end,
            "end_of_content": end == total,
        });
        reply["data_base64"] = Value::String(chunk);
        Ok(reply)
    }).map_err(|_| failure("storage_error"))?.ok_or_else(|| failure("not_found"))?
}

fn resource_record(owner: &str, id: &str, name: &str, mime: &str, data: String, size: u64, digest: &str) -> Value {
    let kind = match mime {
        PDF => "pdf",
        s if s.starts_with("image/") => "image",
        s if s.starts_with("audio/") => "audio",
        s if s.starts_with("video/") => "video",
        _ => "file",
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
    record
}

/// The chat journal only needs a reference to the original document. The
/// indexed resource and the question are committed in one transaction. Keep
/// extracted text for clients which preview it or send it to a text-only route.
#[derive(Default)]
pub(crate) struct QuestionAttachments(Vec<Value>);

impl QuestionAttachments {
    /// File paths belong to the process invoking Core. They are neither
    /// portable download URLs nor authority to read files in another client.
    pub(crate) fn native(
        owner: &str, event: &mut Value, files: &[Value], media: &[nola_types::MediaAttachment],
    ) -> Self {
        if !files.is_empty() {
            let mut attachments = files.to_vec();
            for file in &mut attachments {
                if let Some(fields) = file.as_object_mut() {
                    fields.remove("path");
                }
            }
            event["attachments"] = Value::Array(attachments);
        }
        Self::detach(owner, event, media)
    }

    // Both native media and document uploads use the same immutable reference.
    // Native media has already been decoded and hashed by parse_media_array.
    fn index(&mut self, owner: &str, file: &mut Value, media: nola_types::MediaAttachment) {
        let Some(fields) = file.as_object_mut() else { return };
        let id = format!("doc-{}", new_id());
        self.0.push(resource_record(
            owner, &id, &media.filename, &media.mime_type, media.bytes_base64,
            media.raw_bytes_len as u64, &media.sha256,
        ));
        for &key in ENCODED_FIELDS { fields.remove(key); }
        for field in ["resource_id", "mime_type", "media_type", "mediaType"] { fields.remove(field); }
        fields.insert("mimeType".into(), Value::String(media.mime_type));
        fields.insert("resourceId".into(), Value::String(id));
        fields.insert("byteCount".into(), json!(media.raw_bytes_len));
        fields.insert("sha256".into(), Value::String(media.sha256));
    }

    pub(crate) fn detach(owner: &str, event: &mut Value, media: &[nola_types::MediaAttachment]) -> Self {
        let mut originals = Self::default();
        for file in event.get_mut("attachments").and_then(Value::as_array_mut).into_iter().flatten() {
            let upload = crate::turn_attachments::Upload::read(file, "document");
            let Some(data) = upload.saved_content() else {
                // Text recovery must not keep a broken original in the question.
                if upload.text.is_some() {
                    if let Some(fields) = file.as_object_mut() {
                        for &key in ENCODED_FIELDS { fields.remove(key); }
                    }
                }
                continue;
            };
            originals.index(owner, file, data);
        }
        for item in media {
            if originals.0.iter().any(|r| r["filename"] == item.filename && r["sha256"] == item.sha256) {
                continue;
            }
            if event.get("attachments").is_none() {
                event["attachments"] = json!([]);
            }
            if let Some(files) = event["attachments"].as_array_mut() {
                let mut file = json!({ "name": item.filename });
                originals.index(owner, &mut file, item.clone());
                files.push(file);
            }
        }
        originals
    }

    pub(crate) fn save(&self, tx: &nola_store::StoreTx<'_>, owner: &str) -> Result<(), nola_store::StoreError> {
        for record in &self.0 {
            tx.put_conversation_resource(owner, record.str_or(&["resource_id"], ""), record)?;
        }
        Ok(())
    }
}

fn is_document(name: &str, mime: &str) -> bool {
    mime.eq_ignore_ascii_case(PDF) || name.to_ascii_lowercase().ends_with(".pdf")
        || nola_tools::binary_docs::supports_office_images(name, mime)
}

// Only call on complete records. List queries on the resource table elide the
// original bytes and must not be mistaken for text-only uploads.
fn download_view(mut record: Value) -> Value {
    if record.str_non_empty(ENCODED_FIELDS).is_some() { return record; }
    let Some(text) = extracted_text(&record) else { return record };
    let name = record.str_non_empty(&["displayName", "filename", "name"]).unwrap_or("document");
    let mime = record.str_or(&["mimeType", "mime_type"], "");
    if !is_document(name, mime) { return record; }
    let count = text.len();
    let digest = sha256_hex(text.as_bytes());
    let name = format!("{name}.txt");
    record["displayName"] = json!(name);
    record["mimeType"] = json!("text/plain");
    record["byteCount"] = json!(count);
    record["sha256"] = json!(digest);
    record["kind"] = json!("file");
    record
}

/// An edit can only reuse an original referenced by that exact question. Do
/// not use the filename fallback in find(): multiple uploads can share a name.
pub(crate) fn restore_question_attachments(
    store: &Store, owner: &str, seq: Option<i64>, files: &mut [Value],
) -> Result<Vec<(usize, Value)>, nola_store::StoreError> {
    let mut question = None;
    let mut restored = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (index, file) in files.iter_mut().enumerate() {
        let Some(id) = file.str_non_empty(&["resourceId", "resource_id", "id"])
            .filter(|id| nola_types::is_question_resource_id(id))
        else { continue };
        let seq = seq.ok_or_else(|| nola_store::StoreError::Conflict("invalid_resource".into()))?;
        if !seen.insert(id.to_owned()) {
            return Err(nola_store::StoreError::Conflict("invalid_resource".into()));
        }
        if question.is_none() {
            question = store.read_event_range(owner, seq, 1)?.pop()
                .filter(|event| event.seq == seq && matches!(event.kind.as_str(), "chat_user" | "user_message"));
        }
        let original = question.as_ref().and_then(|q| q.payload.arr_any(&["attachments"]))
            .and_then(|items| items.iter().find(|item| item["resourceId"] == id))
            .ok_or_else(|| nola_store::StoreError::Conflict("invalid_resource".into()))?;
        let mut resource = store.conversation_resource(Some(owner), id)?
            .filter(|r| r["sha256"].is_string() && r["sha256"] == original["sha256"] && r["data_base64"].is_string())
            .ok_or_else(|| nola_store::StoreError::Conflict("invalid_resource".into()))?;
        // A client may only echo 'id'. Preserve the canonical reference and
        // digest for subsequent edits, without copying the file into the event.
        restored.push((index, original.clone()));
        *file = original.clone();
        file["dataBase64"] = resource["data_base64"].take();
    }
    Ok(restored)
}

pub(crate) enum UploadFailure {
    Invalid,
    Reserved,
    Storage,
}

pub(crate) fn upload(
    store: &Store,
    owner: &str,
    input: &Value,
) -> Result<Value, UploadFailure> {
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
        return Err(UploadFailure::Invalid);
    }
    let mime = input
        .str_non_empty(&["mimeType", "mime_type"])
        .unwrap_or(PDF)
        .split(';')
        .next()
        .unwrap_or(PDF)
        .trim()
        .to_ascii_lowercase();
    let bytes = input.str_non_empty(ENCODED_FIELDS)
        .filter(|data| data.len() <= MAX_UPLOAD_BYTES * 2)
        .and_then(decode)
        .filter(|data| (1..=MAX_UPLOAD_BYTES).contains(&data.len()))
        .ok_or(UploadFailure::Invalid)?;
    let record = resource_record(owner, &id, name, &mime, general_purpose::STANDARD.encode(&bytes),
        bytes.len() as u64, &sha256_hex(&bytes));
    drop(bytes);
    store.with_write_tx(|tx| tx.put_conversation_resource(owner, &id, &record))
        .map_err(|e| match e {
            nola_store::StoreError::Conflict(_) => UploadFailure::Reserved,
            _ => UploadFailure::Storage,
        })?;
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
    let mut push = |id: String, value: Value, embedded: bool| {
        if seen.insert(id.clone()) {
            let value = if embedded { download_view(value) } else { value };
            resources.push(metadata(value, owner, &id));
        }
        None::<()>
    };
    for (index, raw) in store
        .conversation_resource_list(Some(owner), false)?
        .into_iter()
        .enumerate()
    {
        push(embedded_id(&raw, || format!("mod-res-{index}")), raw, false);
    }
    visit_embedded(store, owner, on_event, |id, raw| push(id, raw, true))?;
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
        return Ok(Some(download_view(hit)));
    }
    if store.conversation_deleted(owner)? {
        return Ok(None);
    }
    // Never resolve a removed question's URL to another upload named after it.
    let allow_alias = !nola_types::is_question_resource_id(id);
    let by_name = |value: &Value| allow_alias
        && value.str_non_empty(&["displayName", "filename", "name"]) == Some(id);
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
                return Some(download_view(value));
            }
            if allow_alias && fallback.is_none() {
                let alias = by_name(&value);
                let value = download_view(value);
                if alias || by_name(&value) { fallback = Some(value); }
            }
            None
        },
    )?;
    if hit.is_some() || !allow_alias {
        return Ok(hit);
    }
    // Keep the v2 display-name alias, but give a stable identifier priority.
    if let Some(raw) = store
        .conversation_resource_list(Some(owner), false)?
        .into_iter()
        .find(by_name)
    {
        if let Some(key) = raw.str_non_empty(&["resource_id", "resourceId", "id"]) {
            return Ok(store.conversation_resource(Some(owner), key)?.map(download_view));
        }
    }
    Ok(fallback)
}
