// SPDX-License-Identifier: AGPL-3.0-only
//! Project attachments onto a single physical request. A route switch or a
//! provider rejecting images must never rewrite the saved conversation.

use crate::{adapter_for, ProtocolMediaLimits};
use nola_types::{
    data_tier::DOCUMENT_BOUNDARY, DocumentMedia, HistoryMessage, MediaAttachment, ModelRouteConfig,
    StructuredModelRequest, ToolModelPayload, INLINE_DOCUMENT_CHARS,
};
use serde_json::json;
use std::fmt::Write;

pub fn request_has_image_media(request: &StructuredModelRequest) -> bool {
    request.history.iter().any(|message| match message {
        HistoryMessage::User { media, .. } | HistoryMessage::Tool { media, .. } => {
            media.iter().any(|file| {
                file.mime_type
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("image/")
            })
        }
        HistoryMessage::Assistant { .. } => false,
    })
}

fn retain_media(
    media: &mut Vec<MediaAttachment>,
    route: &ModelRouteConfig,
    limits: ProtocolMediaLimits,
    remaining: &mut usize,
    mut fallback: impl FnMut(&MediaAttachment, usize) -> bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    let mut pdf_number = 0;
    media.retain(|file| {
        // Count native PDFs too, so a later text fallback keeps the ordinal
        // of its original part even if another PDF fit the model's limits.
        if file.mime_type == "application/pdf" {
            pdf_number += 1;
        }
        let reason = if *remaining == 0 {
            format!("request attachment limit {}", limits.max_items_per_request)
        } else if let Err(error) = limits.validate_all(&[file], &route.capabilities) {
            error.to_string()
        } else {
            *remaining -= 1;
            return true;
        };
        if !fallback(file, pdf_number) {
            notes.push(format!("{} ({reason})", file.filename));
        }
        false
    });
    notes
}

// Invoked only after the data-tier gate and privacy redaction. A retained
// native PDF never also consumes text tokens for the same document.
fn append_pdf_text(
    content: &mut String,
    file: &MediaAttachment,
    number: usize,
    budget: &mut usize,
) -> bool {
    let Some(DocumentMedia::TextFallback(text)) = &file.document else {
        return false;
    };
    if *budget == 0 || text.is_empty() || file.mime_type != "application/pdf" {
        return false;
    }
    let name: String = file.filename.chars().take(160).collect();
    let _ = write!(
        content,
        "\n\n{DOCUMENT_BOUNDARY}\n[PDF {number}: {name:?}, extracted text only. Images unavailable.]\n"
    );
    let mut chars = text.chars();
    for ch in chars.by_ref().take(*budget) {
        content.push(ch);
        *budget -= 1;
    }
    if chars.next().is_some() {
        content.push_str("\n[Attachment text truncated]");
    }
    true
}

fn note_tool_omissions(payload: &mut ToolModelPayload, notes: Vec<String>) {
    if notes.is_empty() {
        return;
    }
    match payload {
        ToolModelPayload::Structured { model_data, .. } => {
            if !model_data.is_object() {
                *model_data = json!({"result": model_data.take()});
            }
            model_data["media_omitted"] = json!(notes);
        }
        ToolModelPayload::Text(text) => append_note(text, &notes),
    }
}

fn append_note(text: &mut String, notes: &[String]) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str("[Media omitted: ");
    text.push_str(&notes.join("; "));
    text.push_str(". Contents unavailable to this model. Do not infer them.]");
}

// Retain the existing per-tool storage bound independently of the request's
// total budget. This also prevents oversized device replies entering SQLite.
pub fn bound_tool_media(
    media: &mut Vec<MediaAttachment>,
    payload: &mut ToolModelPayload,
    route: &ModelRouteConfig,
) {
    if media.is_empty() {
        return;
    }
    let limits = adapter_for(route.protocol).media_limits();
    let mut remaining = limits.max_items_per_request;
    note_tool_omissions(
        payload,
        retain_media(media, route, limits, &mut remaining, |_, _| false),
    );
}

// In a mixed upload an unlabelled image can look like another figure in
// the preceding document. Number the standalone images that actually made
// it through this route's privacy and size limits. No paths or names sent.
fn label_standalone_images(media: &mut [MediaAttachment]) {
    if media.len() < 2 {
        return;
    }
    let standalone =
        |file: &MediaAttachment| file.document.is_none() && file.mime_type.starts_with("image/");
    let total = media.iter().filter(|file| standalone(file)).count();
    for (i, file) in media.iter_mut().filter(|file| standalone(file)).enumerate() {
        file.document = Some(DocumentMedia::ImageCaption(format!(
            "[Following image from standalone upload {} of {total} ({})]",
            i + 1,
            file.mime_type
        )));
    }
}

pub(crate) fn project_request_media(
    request: &mut StructuredModelRequest,
    route: &ModelRouteConfig,
) {
    let limits = adapter_for(route.protocol).media_limits();
    let mut remaining = limits.max_items_per_request;
    let mut text_budget = INLINE_DOCUMENT_CHARS;
    // Prefer recent inputs while preserving the order of parts within a turn.
    for message in request.history.iter_mut().rev() {
        match message {
            HistoryMessage::User { content, media } if !media.is_empty() => {
                let notes = retain_media(media, route, limits, &mut remaining, |file, number| {
                    append_pdf_text(content, file, number, &mut text_budget)
                });
                label_standalone_images(media);
                if !notes.is_empty() {
                    append_note(content, &notes);
                }
            }
            HistoryMessage::Tool { payload, media, .. } if !media.is_empty() => {
                note_tool_omissions(
                    payload,
                    retain_media(media, route, limits, &mut remaining, |_, _| false),
                );
            }
            _ => {}
        }
    }
}
