// SPDX-License-Identifier: AGPL-3.0-only
//! Attachment decoding and HTTP presentation of data source operations.

use crate::source_write::SourceWrite;
use crate::tui::i18n::TuiLocale;
use nola_modules::ModulesSuite;
use serde_json::{json, Value};

pub(super) fn parse_attachment_payload(
    filename: &str,
    mime_type: &str,
    bytes: &[u8],
    operation: Option<&str>,
) -> Value {
    let mut result =
        nola_tools::binary_docs::parse_document_input(filename, mime_type, bytes, operation).into_json();
    // Keep both text keys for existing Host clients. A failed parse must never
    // masquerade as a document containing a synthetic binary description.
    result["ok"] = json!(true);
    result["filename"] = json!(filename);
    result["mime_type"] = json!(mime_type);
    result["bytes"] = json!(bytes.len());
    result["content"] = result["text"].clone();
    result
}

fn source_failure((code, detail): (&'static str, String)) -> (u16, Value) {
    let status = match code {
        "not_found" => 404,
        "conflict" | "revision_conflict" => 409,
        "invalid_argument" | "sensitive_local_path_forbidden" => 400,
        _ => 500,
    };
    (status, json!({"ok":false,"error":code,"message":detail}))
}

pub(super) fn save_data_source(
    suite: &ModulesSuite,
    body: &Value,
    operation: SourceWrite,
    locale: TuiLocale,
) -> (u16, Value) {
    match crate::source_write::save_data_source(suite, body, operation, locale) {
        Ok((record, Value::Null)) => (200, record),
        Ok((record, probe)) => (200, json!({
            "source": crate::web_api::normalize_data_source_record(&record),
            "tested":true, "ok":probe["ok"] == true, "probe":probe,
        })),
        Err(e) => source_failure(e),
    }
}
