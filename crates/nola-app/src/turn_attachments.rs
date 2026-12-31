// SPDX-License-Identifier: AGPL-3.0-only
//! Attachment normalization and model input shared by native and HTTP turns.
mod staging;
use crate::conversation_resources::ENCODED_FIELDS;
use crate::json_args::JsonValueExt;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use nola_tools::{binary_docs, ToolContext};
use nola_types::data_tier::{DOCUMENT_BOUNDARY, REFERENCE_BOUNDARY};
use nola_types::{DocumentMedia, MediaAttachment, ModelRouteConfig, INLINE_DOCUMENT_CHARS};
use serde_json::{json, Value};

pub(crate) const INVALID_UPLOAD: &str =
    "The attachment is invalid or too large. Choose the file again.";
pub(crate) const STAGING_FAILED: &str =
    "Could not save the attachment. Check the workspace folder and its permissions.";

pub(crate) struct Upload<'a> {
    raw: &'a Value,
    pub name: &'a str,
    mime: Option<&'a str>,
    pub text: Option<&'a str>,
}

impl<'a> Upload<'a> {
    pub fn read(raw: &'a Value, fallback: &'a str) -> Self {
        Self {
            raw,
            name: raw.str_non_empty(&["name", "filename"]).unwrap_or(fallback),
            mime: raw.str_non_empty(&["mime_type", "mimeType", "media_type", "mediaType"]),
            text: raw
                .str_any(&["extracted_text", "extractedText", "text"])
                .filter(|s| !s.trim().is_empty()),
        }
    }

    fn payload(&self) -> Option<(&str, &str)> {
        let encoded = self.raw.str_non_empty(ENCODED_FIELDS)?;
        let mut mime = self.mime.unwrap_or_default();
        let payload = if let Some(url) = encoded.strip_prefix("data:") {
            let (meta, data) = url.split_once(',')?;
            if !meta.split(';').any(|s| s.eq_ignore_ascii_case("base64")) {
                return None;
            }
            if let Some(kind) = meta.split(';').next().filter(|s| !s.trim().is_empty()) {
                mime = kind.trim();
            }
            data
        } else {
            encoded
        };
        Some((mime, payload))
    }

    fn decode(&self) -> Option<(MediaAttachment, Vec<u8>)> {
        let (mime, payload) = self.payload()?;
        decode_media(self.name, mime, payload)
    }

    /// The model route does not decide which uploaded bytes survive an edit.
    /// A text attachment may itself be the entire UTF-8 payload. Never turn an
    /// extracted preview of a binary document into a file of that format.
    pub fn saved_content(&self) -> Option<MediaAttachment> {
        if self.raw.str_non_empty(ENCODED_FIELDS).is_some() {
            return self.decode().map(|(file, _)| file);
        }
        if self
            .raw
            .str_non_empty(&["resourceId", "resource_id", "path"])
            .is_some()
        {
            return None;
        }
        let text = self.raw["text"].as_str().filter(|t| !t.is_empty())?;
        let ext = self.name.rsplit_once('.')?.1.to_ascii_lowercase();
        let mime = match ext.as_str() {
            "txt" => "text/plain",
            "md" | "markdown" => "text/markdown",
            "csv" => "text/csv",
            "tsv" => "text/tab-separated-values",
            "json" => "application/json",
            _ => return None,
        };
        let declared = self
            .mime
            .unwrap_or_default()
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            declared.as_str(),
            "" | "text/plain" | "application/octet-stream"
        ) && declared != mime
        {
            return None;
        }
        if self
            .raw
            .u64_any(&["byteCount", "sizeBytes", "size_bytes"])
            .is_some_and(|size| size != text.len() as u64)
        {
            return None;
        }
        Some(binary_docs::make_media_attachment(
            mime,
            self.name.to_owned(),
            text.as_bytes(),
        ))
    }
}

pub(crate) fn parse_media_array(raw: Option<&Value>) -> Vec<MediaAttachment> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            Upload::read(item, &format!("attachment_{idx}"))
                .decode()
                .map(|(media, _)| media)
        })
        .collect()
}

pub(crate) fn validated_media(name: &str, mime: &str, raw: &str) -> Option<MediaAttachment> {
    decode_media(name, mime, raw).map(|(media, _)| media)
}

fn decode_media(name: &str, mime: &str, raw: &str) -> Option<(MediaAttachment, Vec<u8>)> {
    let (bytes, encoded) = if let Ok(bytes) = BASE64_STANDARD.decode(raw) {
        (bytes, raw.to_owned())
    } else {
        let bytes = crate::conversation_resources::decode(raw)?;
        let encoded = BASE64_STANDARD.encode(&bytes);
        (bytes, encoded)
    };
    if bytes.is_empty() {
        return None;
    }
    let media = MediaAttachment {
        filename: name.to_owned(),
        mime_type: binary_docs::attachment_mime(name, mime, &bytes),
        bytes_base64: encoded,
        sha256: nola_types::sha256_hex(&bytes),
        raw_bytes_len: bytes.len(),
        document: None,
    };
    Some((media, bytes))
}

fn append_prompt_block(prompt: &mut String, block: &str) {
    if block.trim().is_empty() {
        return;
    }
    if prompt.trim().is_empty() {
        prompt.clear();
        prompt.push_str(block);
    } else {
        prompt.push_str("\n\n");
        prompt.push_str(block);
    }
}

pub(crate) fn push_unique_media(out: &mut Vec<MediaAttachment>, media: MediaAttachment) {
    if let Some(existing) = out
        .iter_mut()
        .find(|item| item.sha256 == media.sha256 && item.mime_type == media.mime_type)
    {
        if let Some(context) = media.document {
            match (&mut existing.document, context) {
                (slot @ None, context) => *slot = Some(context),
                (Some(DocumentMedia::ImageCaption(labels)), DocumentMedia::ImageCaption(label))
                    if !labels.lines().any(|line| line == label) =>
                {
                    labels.push('\n');
                    labels.push_str(&label);
                }
                _ => {}
            }
        }
    } else {
        out.push(media);
    }
}

const PREVIEW_CHARS: usize = 1_200;

pub(crate) fn document_context(text: &str, ctx: Option<&mut ToolContext>) -> String {
    let end = text
        .char_indices()
        .nth(nola_tools::binary_docs::MAX_DOCUMENT_CHARS)
        .map(|(i, _)| i);
    let text = &text[..end.unwrap_or(text.len())];
    let mut output = if let Some(ctx) =
        ctx.filter(|_| text.chars().nth(INLINE_DOCUMENT_CHARS).is_some())
    {
        let id = ctx.attach_text(text);
        let lines = text.lines().count();
        let preview: String = text.chars().take(PREVIEW_CHARS).collect();
        format!("[Long attachment, {lines} extracted lines. Preview only. Use read_file path={id} with query for literal search or start_line/end_line to read sections. Reuse this path for follow-up questions while the attachment is retained.]\n{preview}\n[End preview]")
    } else {
        text.to_owned()
    };
    if end.is_some() {
        output.push_str("\n[Attachment text truncated]");
    }
    output
}

#[derive(Default)]
pub(crate) struct TurnAttachments {
    media: Vec<MediaAttachment>,
    documents: Vec<(String, String)>,
    multiple: bool,
    office_images: usize,
    office_image_bytes: usize,
}

impl TurnAttachments {
    /// An external executor receives text and staged paths, never a provider's media parts.
    pub fn prepare(
        base: Vec<MediaAttachment>,
        attachments: &[Value],
        route: Option<&ModelRouteConfig>,
        local_paths: bool,
    ) -> Self {
        let mut input = Self {
            multiple: base.len() + attachments.len() > 1,
            ..Self::default()
        };
        for media in base {
            input.add_media(media, None, None, route);
        }
        for (idx, att) in attachments.iter().enumerate() {
            let fallback = format!("attachment_{idx}");
            let file = Upload::read(att, &fallback);
            if let Some((media, bytes)) = file.decode() {
                input.add_media(media, file.text, Some(&bytes), route);
            } else {
                input.add_reference(file, att.str_non_empty(&["path"]).filter(|_| local_paths));
            }
        }
        input
    }

    /// The Host and external CLI executors also have a trusted workspace.
    /// A caller-supplied path is never accepted as a staged upload.
    pub fn in_workspace(
        root: &std::path::Path,
        attachments: &mut [Value],
        route: Option<&ModelRouteConfig>,
    ) -> Result<Self, &'static str> {
        let mut input = Self {
            multiple: attachments.len() > 1,
            ..Self::default()
        };
        let mut staged = None;
        let mut changes = Vec::new();
        for (idx, att) in attachments.iter().enumerate() {
            let fallback = format!("attachment_{idx}");
            let file = Upload::read(att, &fallback);
            let Some((media, bytes)) = file.decode() else {
                if att.str_non_empty(ENCODED_FIELDS).is_some() && file.text.is_none() {
                    return Err(INVALID_UPLOAD);
                }
                input.add_reference(file, None);
                continue;
            };
            let mime = media.mime_type.as_str();
            let data_url = att.str_non_empty(&["dataUrl", "data_url"]).is_some();
            let requires_file = file.text.is_none()
                && route.is_none_or(|r| {
                    !data_url
                        && mime != "application/pdf"
                        && !nola_llm::takes_media(r, mime)
                        && !binary_docs::supports_office_images(file.name, mime)
                });
            if requires_file {
                if route.is_some() {
                    if let Some(text) =
                        nola_tools::extract_document_text_from_bytes(file.name, mime, &bytes)
                    {
                        input.add_document(file.name, text.clone());
                        changes
                            .push((idx, json!({"name":file.name, "mimeType":mime, "text":text})));
                        continue;
                    }
                }
                if bytes.len() > 20 * 1024 * 1024 {
                    return Err(INVALID_UPLOAD);
                }
                let dir = match &staged {
                    Some(dir) => dir,
                    None => {
                        staged.insert(staging::Directory::create(root).map_err(|_| STAGING_FAILED)?)
                    }
                };
                let path = dir
                    .write(file.name, idx, &bytes)
                    .map_err(|_| STAGING_FAILED)?;
                let path = path.to_string_lossy();
                input.add_staged(file.name, mime, &path);
                if !data_url {
                    changes.push((
                        idx,
                        json!({"name": file.name, "mimeType": mime, "path": path}),
                    ));
                }
            } else {
                input.add_media(media, file.text, Some(&bytes), route);
            }
        }
        // Keep originals available for retry until all writes succeed.
        for att in attachments.iter_mut().filter_map(Value::as_object_mut) {
            att.remove("path");
        }
        for (index, value) in changes {
            attachments[index] = value;
        }
        Ok(input)
    }

    fn add_reference(&mut self, file: Upload<'_>, path: Option<&str>) {
        let name = file.name;
        if let Some(text) = file.text {
            self.add_document(name, text.to_owned());
        } else if let Some(path) = path {
            let mime = file.mime.unwrap_or("application/octet-stream");
            self.add_staged(name, mime, path);
        } else {
            let mime = file.mime.unwrap_or("application/octet-stream");
            self.documents.push((
                format!("[Attached media: {name:?} ({mime:?}), contents unavailable]"),
                String::new(),
            ));
        }
    }

    fn add_staged(&mut self, name: &str, mime: &str, path: &str) {
        // A path occupies the same upload slot as a document or an image.
        self.documents.push((
            format!("{REFERENCE_BOUNDARY}\n- {name:?} ({mime:?}): {path:?}"),
            String::new(),
        ));
    }

    pub fn add_document(&mut self, name: &str, text: String) {
        self.documents
            .push((format!("[Attached file: {name:?}]"), text));
    }

    fn add_media(
        &mut self,
        mut media: MediaAttachment,
        text: Option<&str>,
        decoded: Option<&[u8]>,
        route: Option<&ModelRouteConfig>,
    ) {
        let mime = media.mime_type.as_str();
        let name = &media.filename;
        let pdf = mime == "application/pdf";
        // Providers group text before media. Leave a slot in the text for
        // each separate upload, even when the same bytes are sent only once.
        let position = self.documents.len() + 1;
        if !pdf && route.is_some_and(|r| nola_llm::takes_media(r, mime)) {
            if self.multiple {
                if mime.starts_with("image/") && media.document.is_none() {
                    media.document = Some(DocumentMedia::ImageCaption(format!(
                        "[Following image from standalone upload {position}]"
                    )));
                }
                self.documents.push((
                    format!("[Standalone {mime}]"),
                    text.unwrap_or_default().to_owned(),
                ));
            } else if let Some(text) = text {
                self.add_document(name, text.to_owned());
            }
            push_unique_media(&mut self.media, media);
            return;
        }
        // Keep originals in the conversation across route changes. Only the
        // per-request projection may decide whether the provider sees them.
        let pictures = route.is_some() && binary_docs::supports_office_images(name, mime);
        let bytes = if decoded.is_none() && (pictures || text.is_none()) {
            BASE64_STANDARD.decode(&media.bytes_base64).ok()
        } else {
            None
        };
        let raw = decoded.or(bytes.as_deref());
        let extracted = text
            .map(str::to_owned)
            .or_else(|| nola_tools::extract_document_text_from_bytes(name, mime, raw?));
        if route.is_some() && pdf {
            if self.multiple {
                let ordinal = 1 + self
                    .media
                    .iter()
                    .filter(|part| part.mime_type == mime)
                    .take_while(|part| part.sha256 != media.sha256)
                    .count();
                self.documents
                    .push((format!("[PDF {ordinal}]"), String::new()));
            }
            media.document = extracted.map(DocumentMedia::TextFallback);
            push_unique_media(&mut self.media, media);
            return;
        }
        if let Some(raw) = raw.filter(|_| pictures) {
            self.add_office_images(name, mime, raw);
        }
        let kind = if pdf { "PDF" } else { "file" };
        if let Some(text) = extracted {
            self.documents
                .push((format!("[Attached {kind}: {name:?}]"), text));
        } else {
            let reason = if ["image/", "audio/", "video/"]
                .iter()
                .any(|kind| mime.starts_with(kind))
            {
                format!("{mime}, a type this model cannot take. Its content is unknown: say so")
            } else {
                "no readable text extracted".into()
            };
            self.documents.push((
                format!("[Attached {kind}: {name:?} ({reason})]"),
                String::new(),
            ));
        }
    }

    fn add_office_images(&mut self, name: &str, mime: &str, bytes: &[u8]) {
        // Share a single expansion budget across the turn. Only images referenced
        // from the document are eligible, never arbitrary ZIP members or URLs.
        let hint = if binary_docs::supports_office_images(name, "") {
            name
        } else {
            mime
        };
        let images = binary_docs::extract_office_images(
            hint,
            bytes,
            binary_docs::MAX_UPLOAD_IMAGES.saturating_sub(self.office_images),
            binary_docs::MAX_UPLOAD_IMAGE_BYTES.saturating_sub(self.office_image_bytes),
        );
        if images.is_empty() {
            return;
        }
        let source: String = name.chars().take(160).collect();
        let source = if self.multiple {
            format!("{source:?} (upload {})", self.documents.len() + 1)
        } else {
            format!("{source:?}")
        };
        for image in images {
            let digest = nola_types::sha256_hex(&image.bytes);
            self.office_images += 1;
            self.office_image_bytes += image.bytes.len();
            let location: String = image.location.chars().take(256).collect();
            let caption = format!(
                "[Following image from {source}, image {}, location {location:?}]",
                image.image_index
            );
            let ext = if image.mime_type == "image/jpeg" {
                "jpg"
            } else {
                "png"
            };
            push_unique_media(
                &mut self.media,
                MediaAttachment {
                    filename: format!("{name}-{}.{}", image.image_index, ext),
                    mime_type: image.mime_type.into(),
                    sha256: digest,
                    raw_bytes_len: image.bytes.len(),
                    document: Some(DocumentMedia::ImageCaption(caption)),
                    bytes_base64: BASE64_STANDARD.encode(&image.bytes),
                },
            );
        }
    }

    pub fn finish(
        mut self,
        prompt: &str,
        mut ctx: Option<&mut ToolContext>,
    ) -> (String, Vec<MediaAttachment>) {
        for file in &mut self.media {
            if let Some(DocumentMedia::TextFallback(text)) = &mut file.document {
                if let Some((end, ch)) = text.char_indices().nth(INLINE_DOCUMENT_CHARS) {
                    if ctx.is_some() {
                        *text = document_context(text, ctx.as_deref_mut());
                    } else {
                        // One extra character lets the projection flag truncation.
                        text.truncate(end + ch.len_utf8());
                    }
                }
            }
        }
        let mut result = prompt.to_owned();
        if !self.documents.is_empty() {
            append_prompt_block(&mut result, DOCUMENT_BOUNDARY);
        }
        let count = self.documents.len();
        if count > 1 && !self.media.is_empty() {
            result.push_str("\n[Upload numbers give the original file order. Media parts and PDF extracts below belong to these uploads.]");
        }
        for (index, (label, text)) in self.documents.iter().enumerate() {
            if count > 1 {
                append_prompt_block(
                    &mut result,
                    &format!("[Upload {} of {count}] {label}", index + 1),
                );
            } else {
                append_prompt_block(&mut result, label);
            }
            if !text.is_empty() {
                result.push('\n');
                result.push_str(&document_context(text, ctx.as_deref_mut()));
            }
        }
        (result, self.media)
    }
}
