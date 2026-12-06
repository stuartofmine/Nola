// SPDX-License-Identifier: Apache-2.0
//! Native binary document readers for `read_file` and attachment parsing:
//! - Magic-byte format sniffing (PDF, ZIP-based DOCX vs XLSX, PNG/JPEG/GIF/WEBP, WAV/MP3/FLAC/OGG/MP4)
//! - Word documents (`.docx`) via `zip` + `quick-xml` (`word/document.xml` paragraphs & tables)
//! - Spreadsheets (`.xlsx`, `.xls`, `.ods`) via `calamine`
//! - PDFs (`.pdf`) via `lopdf` text extraction + optional page-render (`pdftoppm`)
//! - Audio (`.wav`, `.mp3`, `.flac`, `.ogg`, `.m4a`, `.aac`) via `symphonia` + `rustfft` spectral analysis
//! - Images (`.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`) -> validated `MediaAttachment`
//! - `extract_document_text_from_bytes` for in-memory attachment parsing (UTF-8, PDF, DOCX, XLSX)

use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::process::Command;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use calamine::{open_workbook_auto, open_workbook_auto_from_rs, Reader};
use nola_types::{sha256_hex, MediaAttachment, ToolExecutionResult};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use rustfft::{num_complex::Complex, FftPlanner};
use serde_json::{json, Value};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const MAX_SNIFF_READ_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BINARY_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_OFFICE_XML_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_OFFICE_ZIP_ENTRIES: usize = 4_096;
const MAX_DOCX_TEXT_CHARS: usize = 200_000;

fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (bytes.starts_with(b"PK\x03\x04")
            || bytes.starts_with(b"PK\x05\x06")
            || bytes.starts_with(b"PK\x07\x08"))
}

fn check_binary_document_size(
    path: &Path,
    error_code: &str,
    label: &str,
) -> Result<u64, ToolExecutionResult> {
    let meta = fs::metadata(path).map_err(|e| {
        ToolExecutionResult::err_structured(error_code, format!("cannot stat {label}: {e}"), None)
    })?;
    if meta.len() > MAX_BINARY_DOCUMENT_BYTES {
        return Err(ToolExecutionResult::err_structured(
            "document_too_large",
            format!(
                "{label} exceeds {} MiB size limit ({} bytes)",
                MAX_BINARY_DOCUMENT_BYTES / (1024 * 1024),
                meta.len()
            ),
            None,
        ));
    }
    Ok(meta.len())
}

fn read_zip_entry_bounded<R: Read>(
    entry: zip::read::ZipFile<'_, R>,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    if entry.size() > max_bytes {
        return Err(format!(
            "{label} exceeds {} MiB uncompressed limit ({} bytes)",
            max_bytes / (1024 * 1024),
            entry.size()
        ));
    }
    let mut buf = Vec::new();
    entry
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {label}: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{label} exceeds {} MiB uncompressed limit",
            max_bytes / (1024 * 1024)
        ));
    }
    Ok(buf)
}

fn validate_zip_office_entries<R: Read + std::io::Seek>(
    reader: R,
    format_label: &str,
) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|e| format!("failed to open {format_label} zip archive: {e}"))?;
    if archive.len() > MAX_OFFICE_ZIP_ENTRIES {
        return Err(format!(
            "{format_label} zip archive exceeds maximum entry limit ({} > {MAX_OFFICE_ZIP_ENTRIES})",
            archive.len()
        ));
    }
    let mut total_decompressed: u64 = 0;
    let mut scratch = [0u8; 8192];
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("failed to inspect {format_label} zip entry {i}: {e}"))?;
        let name = entry.name().to_string();
        if entry.size() > MAX_OFFICE_XML_ENTRY_BYTES {
            return Err(format!(
                "{format_label} entry '{name}' exceeds {} MiB uncompressed limit ({} bytes)",
                MAX_OFFICE_XML_ENTRY_BYTES / (1024 * 1024),
                entry.size()
            ));
        }
        let mut limited = entry.take(MAX_OFFICE_XML_ENTRY_BYTES + 1);
        let mut entry_bytes: u64 = 0;
        loop {
            let n = limited
                .read(&mut scratch)
                .map_err(|e| format!("failed to decompress {format_label} entry '{name}': {e}"))?;
            if n == 0 {
                break;
            }
            entry_bytes = entry_bytes.saturating_add(n as u64);
            if entry_bytes > MAX_OFFICE_XML_ENTRY_BYTES {
                return Err(format!(
                    "{format_label} entry '{name}' exceeds {} MiB uncompressed limit",
                    MAX_OFFICE_XML_ENTRY_BYTES / (1024 * 1024)
                ));
            }
            total_decompressed = total_decompressed.saturating_add(n as u64);
            if total_decompressed > MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES {
                return Err(format!(
                    "{format_label} archive exceeds {} MiB total uncompressed limit",
                    MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES / (1024 * 1024)
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinaryFormat {
    Pdf,
    Docx,
    Pptx,
    Spreadsheet,
    RichDocument,
    Audio(&'static str),
    Image(&'static str),
}

fn sniff_zip_kind(bytes: &[u8]) -> Option<BinaryFormat> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut has_word = false;
    let mut has_ppt = false;
    let mut has_xl = false;
    let mut is_ods = false;
    let mut is_odt = false;
    for i in 0..archive.len().min(256) {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name();
            if name == "word/document.xml" {
                has_word = true;
                break;
            }
            if name == "ppt/presentation.xml" || name.starts_with("ppt/slides/slide") {
                has_ppt = true;
                break;
            }
            if name == "xl/workbook.xml" {
                has_xl = true;
                break;
            }
            if name == "mimetype" {
                let mut mt = String::new();
                let mut limited = entry.take(256);
                if limited.read_to_string(&mut mt).is_ok() {
                    if mt.contains("opendocument.spreadsheet") {
                        is_ods = true;
                    } else if mt.contains("opendocument.text") {
                        is_odt = true;
                    }
                }
            }
        }
    }
    if has_word {
        Some(BinaryFormat::Docx)
    } else if has_ppt {
        Some(BinaryFormat::Pptx)
    } else if has_xl || is_ods {
        Some(BinaryFormat::Spreadsheet)
    } else if is_odt {
        Some(BinaryFormat::RichDocument)
    } else {
        None
    }
}

/// Sniff binary format from magic bytes first, then fall back to file extension / MIME type.
pub(crate) fn sniff_binary_format(
    bytes: &[u8],
    ext_hint: Option<&str>,
    mime_hint: Option<&str>,
) -> Option<BinaryFormat> {
    // 1. Magic bytes
    if bytes.starts_with(b"%PDF-") {
        return Some(BinaryFormat::Pdf);
    }
    if bytes.starts_with(b"{\\rtf") {
        return Some(BinaryFormat::RichDocument);
    }
    if bytes.len() >= 4
        && (bytes.starts_with(b"PK\x03\x04")
            || bytes.starts_with(b"PK\x05\x06")
            || bytes.starts_with(b"PK\x07\x08"))
    {
        if let Some(kind) = sniff_zip_kind(bytes) {
            return Some(kind);
        }
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(BinaryFormat::Image("image/png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(BinaryFormat::Image("image/jpeg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(BinaryFormat::Image("image/gif"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(BinaryFormat::Image("image/webp"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(BinaryFormat::Audio("wav"));
    }
    if bytes.starts_with(b"fLaC") {
        return Some(BinaryFormat::Audio("flac"));
    }
    if bytes.starts_with(b"OggS") {
        return Some(BinaryFormat::Audio("ogg"));
    }
    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 4
            && bytes[0] == 0xFF
            && (bytes[1] & 0xE0) == 0xE0
            && (bytes[1] & 0x06) != 0x00
            && (bytes[2] & 0xF0) != 0xF0)
    {
        return Some(BinaryFormat::Audio("mp3"));
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(BinaryFormat::Audio("m4a"));
    }

    // 2. Fallback to extension hint
    if let Some(ext) = ext_hint.map(|s| s.to_ascii_lowercase()) {
        match ext.as_str() {
            "pdf" => return Some(BinaryFormat::Pdf),
            "docx" => return Some(BinaryFormat::Docx),
            "pptx" => return Some(BinaryFormat::Pptx),
            "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" => return Some(BinaryFormat::Spreadsheet),
            "rtf" | "doc" | "odt" => return Some(BinaryFormat::RichDocument),
            "wav" => return Some(BinaryFormat::Audio("wav")),
            "mp3" => return Some(BinaryFormat::Audio("mp3")),
            "flac" => return Some(BinaryFormat::Audio("flac")),
            "ogg" => return Some(BinaryFormat::Audio("ogg")),
            "m4a" | "mp4" => return Some(BinaryFormat::Audio("m4a")),
            "aac" => return Some(BinaryFormat::Audio("aac")),
            "png" => return Some(BinaryFormat::Image("image/png")),
            "jpg" | "jpeg" => return Some(BinaryFormat::Image("image/jpeg")),
            "gif" => return Some(BinaryFormat::Image("image/gif")),
            "webp" => return Some(BinaryFormat::Image("image/webp")),
            _ => {}
        }
    }

    // 3. Fallback to MIME hint
    if let Some(mime) = mime_hint.map(|s| s.to_ascii_lowercase()) {
        if mime == "application/pdf" {
            return Some(BinaryFormat::Pdf);
        }
        if mime.contains("wordprocessingml.document") || mime == "application/docx" {
            return Some(BinaryFormat::Docx);
        }
        if mime.contains("presentationml.presentation") || mime == "application/pptx" {
            return Some(BinaryFormat::Pptx);
        }
        if mime.contains("spreadsheetml.sheet")
            || mime.contains("opendocument.spreadsheet")
            || mime == "application/vnd.ms-excel"
        {
            return Some(BinaryFormat::Spreadsheet);
        }
        if mime == "application/rtf"
            || mime == "text/rtf"
            || mime == "application/msword"
            || mime.contains("opendocument.text")
        {
            return Some(BinaryFormat::RichDocument);
        }
        if mime == "image/png" {
            return Some(BinaryFormat::Image("image/png"));
        }
        if mime == "image/jpeg" || mime == "image/jpg" {
            return Some(BinaryFormat::Image("image/jpeg"));
        }
        if mime == "image/gif" {
            return Some(BinaryFormat::Image("image/gif"));
        }
        if mime == "image/webp" {
            return Some(BinaryFormat::Image("image/webp"));
        }
        if mime.starts_with("audio/") {
            return Some(BinaryFormat::Audio("wav"));
        }
    }

    None
}

/// Dispatch binary files (via magic-byte sniffing first, then extension) to rich native extractors;
/// returns `None` for normal UTF-8 text.
pub fn try_read_binary_document(
    path: &Path,
    page: Option<usize>,
    max_rows: usize,
) -> Option<ToolExecutionResult> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    // Read file header (or full bytes if ZIP-based and reasonably sized) for magic-byte sniffing.
    let mut header = [0u8; 16];
    let header_len = fs::File::open(path)
        .ok()
        .and_then(|mut f| f.read(&mut header).ok())
        .unwrap_or(0);
    let sniff_slice: Vec<u8> = if header_len >= 4
        && (header[..4] == *b"PK\x03\x04"
            || header[..4] == *b"PK\x05\x06"
            || header[..4] == *b"PK\x07\x08")
        && fs::metadata(path)
            .map(|m| m.len() <= MAX_SNIFF_READ_BYTES)
            .unwrap_or(false)
    {
        fs::read(path).unwrap_or_else(|_| header[..header_len].to_vec())
    } else {
        header[..header_len].to_vec()
    };

    let fmt = sniff_binary_format(&sniff_slice, ext.as_deref(), None)?;
    match fmt {
        BinaryFormat::Spreadsheet => Some(read_spreadsheet(path, max_rows)),
        BinaryFormat::Docx => Some(read_docx(path)),
        BinaryFormat::Pptx => Some(read_pptx(path)),
        BinaryFormat::RichDocument => Some(read_rich_document(path)),
        BinaryFormat::Pdf => Some(read_pdf(path, page)),
        BinaryFormat::Audio(audio_ext) => Some(read_audio(path, audio_ext)),
        BinaryFormat::Image(mime) => Some(read_image(path, mime)),
    }
}

/// Extract plain text from in-memory bytes for attachment parsing (`web_server.rs /api/attachments/parse`).
/// Supports UTF-8 text, PDF, DOCX, PPTX, XLSX/XLS/ODS, and RTF/ODT/DOC.
pub fn extract_document_text_from_bytes(name: &str, mime: &str, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return None;
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    let mime_opt = (!mime.trim().is_empty()).then_some(mime);

    match sniff_binary_format(bytes, ext.as_deref(), mime_opt) {
        Some(BinaryFormat::Pdf) => extract_pdf_text_from_bytes(bytes).ok(),
        Some(BinaryFormat::Docx) => extract_docx_text_from_bytes(bytes).ok(),
        Some(BinaryFormat::Pptx) => extract_pptx_text_from_bytes(bytes).ok(),
        Some(BinaryFormat::Spreadsheet) => extract_spreadsheet_text_from_bytes(bytes, 500).ok(),
        Some(BinaryFormat::RichDocument) => {
            extract_rich_document_text_from_bytes(name, bytes).ok()
        }
        Some(BinaryFormat::Image(_)) | Some(BinaryFormat::Audio(_)) => None,
        None => {
            if bytes.iter().take(8192).any(|&b| b == 0) {
                return None;
            }
            std::str::from_utf8(bytes).ok().map(ToString::to_string)
        }
    }
}

/// Extract paragraphs and tables from a `.docx` archive (`word/document.xml`).
pub fn extract_docx_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open docx zip archive: {e}"))?;
    let doc_entry = archive
        .by_name("word/document.xml")
        .map_err(|e| format!("docx missing word/document.xml: {e}"))?;
    let xml_bytes = read_zip_entry_bounded(
        doc_entry,
        MAX_OFFICE_XML_ENTRY_BYTES,
        "word/document.xml",
    )?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|e| format!("word/document.xml is not valid UTF-8: {e}"))?;

    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);

    let mut out = String::new();
    let mut in_table = false;
    let mut in_cell = false;
    let mut current_row_cells: Vec<String> = Vec::new();
    let mut current_cell_buf = String::new();
    let mut current_para_buf = String::new();
    let mut in_text = false;

    let push_capped = |dst: &mut String, s: &str| {
        if dst.len() < MAX_DOCX_TEXT_CHARS {
            let rem = MAX_DOCX_TEXT_CHARS - dst.len();
            if s.len() <= rem {
                dst.push_str(s);
            } else {
                let mut end = rem;
                while end > 0 && !s.is_char_boundary(end) {
                    end -= 1;
                }
                dst.push_str(&s[..end]);
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"tbl" => {
                        in_table = true;
                    }
                    b"tr" => {
                        current_row_cells.clear();
                    }
                    b"tc" => {
                        in_cell = true;
                        current_cell_buf.clear();
                    }
                    b"p" => {
                        current_para_buf.clear();
                    }
                    b"t" => {
                        in_text = true;
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"tab" => current_para_buf.push('\t'),
                    b"br" | b"cr" => current_para_buf.push('\n'),
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if in_text {
                    if let Ok(decoded) = e.decode() {
                        let unescaped = quick_xml::escape::unescape(&decoded)
                            .map(|c| c.into_owned())
                            .unwrap_or_else(|_| decoded.into_owned());
                        current_para_buf.push_str(&unescaped);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if in_text {
                    if let Ok(name) = e.decode() {
                        match name.as_ref() {
                            "amp" => current_para_buf.push('&'),
                            "lt" => current_para_buf.push('<'),
                            "gt" => current_para_buf.push('>'),
                            "quot" => current_para_buf.push('"'),
                            "apos" => current_para_buf.push('\''),
                            other => {
                                if let Ok(Some(ch)) = e.resolve_char_ref() {
                                    current_para_buf.push(ch);
                                } else {
                                    current_para_buf.push('&');
                                    current_para_buf.push_str(other);
                                    current_para_buf.push(';');
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"t" => {
                        in_text = false;
                    }
                    b"p" => {
                        let trimmed = current_para_buf.trim_end();
                        if in_cell {
                            if !trimmed.is_empty() {
                                if !current_cell_buf.is_empty() {
                                    current_cell_buf.push(' ');
                                }
                                current_cell_buf.push_str(trimmed);
                            }
                        } else if !trimmed.is_empty() {
                            if !out.is_empty() {
                                push_capped(&mut out, "\n");
                            }
                            push_capped(&mut out, trimmed);
                        }
                        current_para_buf.clear();
                    }
                    b"tc" => {
                        current_row_cells.push(current_cell_buf.trim().to_string());
                        current_cell_buf.clear();
                        in_cell = false;
                    }
                    b"tr" => {
                        if !current_row_cells.is_empty()
                            && current_row_cells.iter().any(|c| !c.is_empty())
                        {
                            if !out.is_empty() {
                                push_capped(&mut out, "\n");
                            }
                            push_capped(&mut out, &current_row_cells.join(" | "));
                        }
                        current_row_cells.clear();
                    }
                    b"tbl" => {
                        in_table = false;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("failed to parse word/document.xml: {e}")),
            _ => {}
        }
    }
    let _ = in_table;
    Ok(out)
}

fn slide_index_from_path(name: &str, prefix: &str) -> Option<usize> {
    let rest = name.strip_prefix(prefix)?.strip_suffix(".xml")?;
    rest.parse::<usize>().ok()
}

fn extract_drawingml_text(xml: &str) -> Result<String, String> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut para = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"p" => para.clear(),
                b"t" => in_text = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"br" {
                    para.push('\n');
                }
            }
            Ok(Event::Text(e)) => {
                if in_text {
                    if let Ok(t) = e.decode() {
                        para.push_str(&t);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if in_text {
                    if let Ok(name) = e.decode() {
                        match name.as_ref() {
                            "amp" => para.push('&'),
                            "lt" => para.push('<'),
                            "gt" => para.push('>'),
                            "quot" => para.push('"'),
                            "apos" => para.push('\''),
                            other => {
                                if let Ok(Some(ch)) = e.resolve_char_ref() {
                                    para.push(ch);
                                } else {
                                    para.push('&');
                                    para.push_str(other);
                                    para.push(';');
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => {
                    let trimmed = para.trim();
                    if !trimmed.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(trimmed);
                    }
                    para.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("failed to parse presentation XML: {e}")),
            _ => {}
        }
    }
    Ok(out)
}

/// Extract slide and speaker-note text from a `.pptx` archive.
pub fn extract_pptx_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open pptx zip archive: {e}"))?;
    if archive.len() > MAX_OFFICE_ZIP_ENTRIES {
        return Err(format!(
            "pptx zip archive exceeds maximum entry limit ({} > {MAX_OFFICE_ZIP_ENTRIES})",
            archive.len()
        ));
    }

    let mut slide_entries: Vec<(usize, String)> = Vec::new();
    let mut note_entries: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(idx) = slide_index_from_path(&name, "ppt/slides/slide") {
                slide_entries.push((idx, name));
            } else if let Some(idx) = slide_index_from_path(&name, "ppt/notesSlides/notesSlide") {
                note_entries.push((idx, name));
            }
        }
    }
    slide_entries.sort_by_key(|(idx, _)| *idx);
    note_entries.sort_by_key(|(idx, _)| *idx);

    let mut sections: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    let mut total_decompressed: u64 = 0;

    for (idx, name) in &slide_entries {
        if total_chars >= MAX_DOCX_TEXT_CHARS {
            break;
        }
        let Ok(entry) = archive.by_name(name) else {
            continue;
        };
        let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, name)?;
        total_decompressed = total_decompressed.saturating_add(xml_bytes.len() as u64);
        if total_decompressed > MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES {
            return Err(format!(
                "pptx archive exceeds {} MiB total uncompressed limit",
                MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES / (1024 * 1024)
            ));
        }
        let Ok(xml) = String::from_utf8(xml_bytes) else {
            continue;
        };
        if let Ok(text) = extract_drawingml_text(&xml) {
            if !text.trim().is_empty() {
                let block = format!("[Slide {idx}]\n{}", text.trim());
                total_chars += block.len();
                sections.push(block);
            }
        }
    }

    for (idx, name) in &note_entries {
        if total_chars >= MAX_DOCX_TEXT_CHARS {
            break;
        }
        let Ok(entry) = archive.by_name(name) else {
            continue;
        };
        let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, name)?;
        total_decompressed = total_decompressed.saturating_add(xml_bytes.len() as u64);
        if total_decompressed > MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES {
            return Err(format!(
                "pptx archive exceeds {} MiB total uncompressed limit",
                MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES / (1024 * 1024)
            ));
        }
        let Ok(xml) = String::from_utf8(xml_bytes) else {
            continue;
        };
        if let Ok(text) = extract_drawingml_text(&xml) {
            if !text.trim().is_empty() {
                let block = format!("[Slide {idx} Notes]\n{}", text.trim());
                total_chars += block.len();
                sections.push(block);
            }
        }
    }

    let joined: String = sections
        .join("\n\n")
        .chars()
        .take(MAX_DOCX_TEXT_CHARS)
        .collect();
    if joined.trim().is_empty() {
        return Err("pptx does not contain extractable slide text".into());
    }
    Ok(joined)
}

fn extract_odt_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open odt zip archive: {e}"))?;
    let entry = archive
        .by_name("content.xml")
        .map_err(|e| format!("odt missing content.xml: {e}"))?;
    let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, "odt content.xml")?;
    let xml = String::from_utf8(xml_bytes)
        .map_err(|e| format!("odt content.xml is not valid UTF-8: {e}"))?;
    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut in_text_block = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"p" | b"h" => in_text_block = true,
                _ => {}
            },
            Ok(Event::Text(e)) => {
                if in_text_block {
                    if let Ok(t) = e.decode() {
                        out.push_str(&t);
                    }
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"p" | b"h" => {
                    in_text_block = false;
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("failed to parse odt content.xml: {e}")),
            _ => {}
        }
    }
    let trimmed: String = out.trim().chars().take(MAX_DOCX_TEXT_CHARS).collect();
    if trimmed.is_empty() {
        return Err("odt does not contain extractable text".into());
    }
    Ok(trimmed)
}

fn strip_rtf_plain_text(raw: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut skip_group_depth: Option<usize> = None;
    let mut depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '{' => {
                depth += 1;
                i += 1;
                // Skip header/font/color/stylesheet destination groups.
                if skip_group_depth.is_none() && i < chars.len() && chars[i] == '\\' {
                    let rest: String = chars[i..chars.len().min(i + 20)].iter().collect();
                    if rest.starts_with("\\fonttbl")
                        || rest.starts_with("\\colortbl")
                        || rest.starts_with("\\stylesheet")
                        || rest.starts_with("\\info")
                        || rest.starts_with("\\*")
                    {
                        skip_group_depth = Some(depth);
                    }
                }
            }
            '}' => {
                if skip_group_depth == Some(depth) {
                    skip_group_depth = None;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if matches!(next, '\\' | '{' | '}') {
                    if skip_group_depth.is_none() {
                        out.push(next);
                    }
                    i += 1;
                } else if next == '\'' && i + 2 < chars.len() {
                    let hex: String = chars[i + 1..i + 3].iter().collect();
                    if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                        if skip_group_depth.is_none() && (0x20..0x7f).contains(&byte) {
                            out.push(byte as char);
                        }
                    }
                    i += 3;
                } else {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    // Optional numeric parameter (e.g. \u20013 or \fs24)
                    let num_start = i;
                    if i < chars.len() && chars[i] == '-' {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num_str: String = chars[num_start..i].iter().collect();
                    if i < chars.len() && chars[i] == ' ' {
                        i += 1;
                    }
                    if skip_group_depth.is_none() {
                        match word.as_str() {
                            "par" | "line" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "u" => {
                                if let Ok(code) = num_str.parse::<i32>() {
                                    let u16_val = if code < 0 {
                                        (code + 65536) as u32
                                    } else {
                                        code as u32
                                    };
                                    if let Some(ch) = char::from_u32(u16_val) {
                                        out.push(ch);
                                    }
                                }
                                // Skip replacement fallback character (typically '?')
                                if i < chars.len() && chars[i] == '?' {
                                    i += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            '\r' | '\n' => {
                i += 1;
            }
            _ => {
                if skip_group_depth.is_none() {
                    out.push(c);
                }
                i += 1;
            }
        }
    }
    out.trim().chars().take(MAX_DOCX_TEXT_CHARS).collect()
}

#[cfg(target_os = "macos")]
fn extract_via_macos_textutil(ext: &str, bytes: &[u8]) -> Option<String> {
    let suffix = match ext {
        "doc" | "rtf" | "odt" => ext,
        _ => "rtf",
    };
    let digest = sha256_hex(bytes);
    let tmp_path = std::env::temp_dir().join(format!(
        "nola-doc-{}-{}.{}",
        std::process::id(),
        &digest[..16],
        suffix
    ));
    if fs::write(&tmp_path, bytes).is_err() {
        return None;
    }
    let output = Command::new("/usr/bin/textutil")
        .args(["-convert", "txt", "-stdout"])
        .arg(&tmp_path)
        .output();
    let _ = fs::remove_file(&tmp_path);
    let out = output.ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(MAX_DOCX_TEXT_CHARS).collect())
    }
}

fn extract_rich_document_text_from_bytes(name: &str, bytes: &[u8]) -> Result<String, String> {
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if is_zip_magic(bytes) || ext == "odt" {
        match extract_odt_text_from_bytes(bytes) {
            Ok(text) => return Ok(text),
            Err(e) if e.contains("uncompressed limit") => return Err(e),
            Err(_) => {}
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(text) = extract_via_macos_textutil(&ext, bytes) {
            return Ok(text);
        }
    }
    if bytes.starts_with(b"{\\rtf") || ext == "rtf" {
        let raw = String::from_utf8_lossy(bytes);
        let text = strip_rtf_plain_text(&raw);
        if !text.is_empty() {
            return Ok(text);
        }
    }
    Err(format!(
        "unable to extract readable text from rich document '{name}'"
    ))
}

fn read_pptx(path: &Path) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "pptx_read_error", "pptx") {
        return err;
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "pptx_read_error",
                format!("cannot read pptx: {e}"),
                None,
            )
        }
    };
    match extract_pptx_text_from_bytes(&bytes) {
        Ok(text) => ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(),
                "format": "pptx",
                "chars": text.len(),
                "text": text,
            }),
            format!("Extracted {} chars from {}", text.len(), path.display()),
        ),
        Err(e) => ToolExecutionResult::err_structured("pptx_parse_error", e, None),
    }
}

fn read_rich_document(path: &Path) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "doc_read_error", "document") {
        return err;
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "doc_read_error",
                format!("cannot read document: {e}"),
                None,
            )
        }
    };
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    match extract_rich_document_text_from_bytes(name, &bytes) {
        Ok(text) => ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(),
                "format": "document",
                "chars": text.len(),
                "text": text,
            }),
            format!("Extracted {} chars from {}", text.len(), path.display()),
        ),
        Err(e) => ToolExecutionResult::err_structured("doc_parse_error", e, None),
    }
}

fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let lopdf_text = lopdf::Document::load_mem(bytes)
        .ok()
        .map(|doc| {
            let total_pages = doc.get_pages().len();
            let max_pages = total_pages.min(50) as u32;
            let mut parts = Vec::new();
            for pn in 1..=max_pages {
                if let Ok(text) = doc.extract_text(&[pn]) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                }
            }
            parts.join("\n\n")
        })
        .unwrap_or_default();

    if !lopdf_text.trim().is_empty() && !is_fragmented_pdf_text(&lopdf_text) {
        return Ok(lopdf_text);
    }

    // Fallback for CJK/CIDFont/object-stream PDFs that lopdf cannot decode cleanly:
    // write to a temporary file and run native PDFKit (macOS) or pdftotext/mutool.
    let tmp = std::env::temp_dir().join(format!("nola-pdf-extract-{}.pdf", nola_types::new_id()));
    if fs::write(&tmp, bytes).is_ok() {
        let fallback = extract_pdf_pages_fallback(&tmp, 50);
        let _ = fs::remove_file(&tmp);
        if let Some((_, pages)) = fallback {
            let joined = pages
                .into_iter()
                .map(|(_, t)| t)
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if !joined.trim().is_empty() {
                return Ok(joined);
            }
        }
    }

    if !lopdf_text.trim().is_empty() {
        return Ok(lopdf_text);
    }

    Err("PDF contains no selectable text or could not be decoded".into())
}

/// Detect broken CJK/CIDFont glyph-run output from `lopdf` (e.g. Kangxi radicals or
/// excessive 1-2 char lines) so native `PDFKit`/`pdftotext` can produce clean text.
fn is_fragmented_pdf_text(text: &str) -> bool {
    if text
        .chars()
        .any(|c| ('\u{2F00}'..='\u{2FDF}').contains(&c) || c == '\u{FFFD}')
    {
        return true;
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() >= 6 {
        let tiny = lines.iter().filter(|l| l.chars().count() <= 2).count();
        if tiny * 100 / lines.len() >= 40 {
            return true;
        }
    }
    false
}

fn extract_pdf_pages_fallback(path: &Path, max_pages: usize) -> Option<(usize, Vec<(u32, String)>)> {
    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import("Foundation");
ObjC.import("PDFKit");
const env = $.NSProcessInfo.processInfo.environment;
const pdfPath = ObjC.unwrap(env.objectForKey("NOLA_PDF_PATH"));
const maxPages = parseInt(ObjC.unwrap(env.objectForKey("NOLA_PDF_MAX_PAGES")) || "50", 10);
const url = $.NSURL.fileURLWithPath(pdfPath);
const doc = $.PDFDocument.alloc.initWithURL(url);
if (!doc || doc.isNil()) {
    JSON.stringify({ ok: false });
} else {
    const total = Number(doc.pageCount);
    const limit = Math.min(total, maxPages);
    const pages = [];
    for (let i = 0; i < limit; i++) {
        const page = doc.pageAtIndex(i);
        const raw = page && !page.isNil() ? ObjC.unwrap(page.string) : "";
        const text = (raw || "").trim();
        pages.push({ page: i + 1, text });
    }
    JSON.stringify({ ok: true, total_pages: total, pages });
}
"#;
        if let Ok(out) = std::process::Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", script])
            .env("NOLA_PDF_PATH", path)
            .env("NOLA_PDF_MAX_PAGES", max_pages.to_string())
            .output()
        {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Ok(val) = serde_json::from_str::<Value>(stdout.trim()) {
                    if val.get("ok").and_then(Value::as_bool) == Some(true) {
                        let total = val
                            .get("total_pages")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as usize;
                        let pages = val
                            .get("pages")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| {
                                        let pn = item.get("page")?.as_u64()? as u32;
                                        let text = item.get("text")?.as_str()?.to_string();
                                        Some((pn, text))
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        return Some((total, pages));
                    }
                }
            }
        }
    }

    // Cross-platform fallback via poppler `pdftotext` when installed
    if let Ok(out) = std::process::Command::new("pdftotext")
        .args(["-l", &max_pages.to_string(), "-layout"])
        .arg(path)
        .arg("-")
        .output()
    {
        if out.status.success() {
            let full = String::from_utf8_lossy(&out.stdout);
            let pages: Vec<(u32, String)> = full
                .split('\u{000c}')
                .enumerate()
                .map(|(idx, p)| ((idx + 1) as u32, p.trim().to_string()))
                .filter(|(_, t)| !t.is_empty())
                .collect();
            if !pages.is_empty() {
                let total = pages.len();
                return Some((total, pages));
            }
        }
    }

    None
}

fn extract_spreadsheet_text_from_bytes(bytes: &[u8], max_rows: usize) -> Result<String, String> {
    if bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return Err(format!(
            "spreadsheet exceeds {} MiB size limit ({} bytes)",
            MAX_BINARY_DOCUMENT_BYTES / (1024 * 1024),
            bytes.len()
        ));
    }
    if is_zip_magic(bytes) {
        validate_zip_office_entries(Cursor::new(bytes), "spreadsheet")?;
    }
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| format!("failed to open spreadsheet: {e}"))?;
    let names = wb.sheet_names().to_vec();
    let mut out = String::new();
    let row_cap = max_rows.clamp(1, 500);
    for name in &names {
        if let Ok(range) = wb.worksheet_range(name) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("# Sheet: {name}\n"));
            for row in range.rows().take(row_cap) {
                let cells: Vec<String> = row.iter().map(|c| c.to_string()).collect();
                out.push_str(&cells.join("\t"));
                out.push('\n');
            }
        }
    }
    Ok(out.trim_end().to_string())
}

fn read_docx(path: &Path) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "docx_read_error", "docx") {
        return err;
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "docx_read_error",
                format!("cannot read docx file: {e}"),
                None,
            )
        }
    };
    let digest = sha256_hex(&bytes);
    match extract_docx_text_from_bytes(&bytes) {
        Ok(text) => {
            let lines = text.lines().count();
            ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(),
                    "format": "docx",
                    "sha256": digest,
                    "lines": lines,
                    "chars": text.chars().count(),
                    "content": text
                }),
                format!(
                    "Read DOCX {} ({lines} lines, {} chars)",
                    path.display(),
                    text.chars().count()
                ),
            )
        }
        Err(e) => ToolExecutionResult::err_structured("docx_parse_error", e, None),
    }
}

fn read_spreadsheet(path: &Path, max_rows: usize) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "spreadsheet_read_error", "spreadsheet") {
        return err;
    }
    let mut header = [0u8; 4];
    let header_len = fs::File::open(path)
        .ok()
        .and_then(|mut f| f.read(&mut header).ok())
        .unwrap_or(0);
    if is_zip_magic(&header[..header_len]) {
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "spreadsheet_read_error",
                    format!("failed to open spreadsheet: {e}"),
                    None,
                )
            }
        };
        if let Err(e) = validate_zip_office_entries(file, "spreadsheet") {
            return ToolExecutionResult::err_structured("spreadsheet_read_error", e, None);
        }
    }
    let mut wb = match open_workbook_auto(path) {
        Ok(w) => w,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "spreadsheet_read_error",
                format!("failed to open spreadsheet: {e}"),
                None,
            )
        }
    };
    let names = wb.sheet_names().to_vec();
    let mut sheets_out = Vec::new();
    for name in &names {
        if let Ok(range) = wb.worksheet_range(name) {
            let (total_rows, total_cols) = range.get_size();
            let rows: Vec<Vec<String>> = range
                .rows()
                .take(max_rows.clamp(1, 500))
                .map(|r| r.iter().map(|c| c.to_string()).collect())
                .collect();
            sheets_out.push(json!({
                "name": name,
                "total_rows": total_rows,
                "total_cols": total_cols,
                "preview_rows": rows
            }));
        }
    }
    ToolExecutionResult::ok_structured(
        json!({
            "path": path.display().to_string(),
            "format": "spreadsheet",
            "sheets": sheets_out
        }),
        format!("Read spreadsheet {} ({} sheets)", path.display(), names.len()),
    )
}

fn read_pdf(path: &Path, page: Option<usize>) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "pdf_read_error", "pdf") {
        return err;
    }
    let (mut total_pages, mut page_numbers, mut pages_text) = match lopdf::Document::load(path) {
        Ok(doc) => {
            let total = doc.get_pages().len();
            let nums: Vec<u32> = match page {
                Some(p) if p >= 1 && p <= total => vec![p as u32],
                _ => (1..=(total.min(10) as u32)).collect(),
            };
            let mut extracted = Vec::new();
            for pn in &nums {
                let text = doc.extract_text(&[*pn]).unwrap_or_default();
                extracted.push(json!({"page": pn, "text": text.trim()}));
            }
            (total, nums, extracted)
        }
        Err(e) => {
            let max_p = page.unwrap_or(10).max(10);
            if let Some((total, fallback_pages)) = extract_pdf_pages_fallback(path, max_p) {
                let filtered: Vec<(u32, String)> = match page {
                    Some(p) => fallback_pages
                        .into_iter()
                        .filter(|(pn, _)| *pn as usize == p)
                        .collect(),
                    None => fallback_pages.into_iter().take(10).collect(),
                };
                let nums = filtered.iter().map(|(pn, _)| *pn).collect::<Vec<_>>();
                let extracted = filtered
                    .into_iter()
                    .map(|(pn, text)| json!({"page": pn, "text": text.trim()}))
                    .collect::<Vec<_>>();
                (total, nums, extracted)
            } else {
                return ToolExecutionResult::err_structured(
                    "pdf_read_error",
                    format!("failed to parse PDF: {e}"),
                    None,
                );
            }
        }
    };

    let needs_fallback = pages_text.iter().all(|item| {
        let t = item.get("text").and_then(Value::as_str).unwrap_or("");
        t.is_empty() || is_fragmented_pdf_text(t)
    });
    if needs_fallback {
        let max_p = page.unwrap_or(10).max(10);
        if let Some((total, fallback_pages)) = extract_pdf_pages_fallback(path, max_p) {
            total_pages = total.max(total_pages);
            let filtered: Vec<(u32, String)> = match page {
                Some(p) => fallback_pages
                    .into_iter()
                    .filter(|(pn, _)| *pn as usize == p)
                    .collect(),
                None => fallback_pages.into_iter().take(10).collect(),
            };
            if !filtered.is_empty() {
                page_numbers = filtered.iter().map(|(pn, _)| *pn).collect();
                pages_text = filtered
                    .into_iter()
                    .map(|(pn, text)| json!({"page": pn, "text": text.trim()}))
                    .collect();
            }
        }
    }

    // Best-effort render requested page (or page 1 when single-page / sparse-text PDF)
    // to a PNG attachment using pdftoppm, gs, or python3 PyMuPDF when installed.
    let total_extracted_chars: usize = pages_text
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .map(|s| s.trim().chars().count())
        .sum();
    let render_page = page
        .filter(|&p| p >= 1 && p <= total_pages)
        .or_else(|| (total_pages >= 1 && (total_pages == 1 || total_extracted_chars < 120)).then_some(1));
    let mut media = Vec::new();
    if let Some(p) = render_page {
        if let Some(att) = try_render_pdf_page_png(path, p) {
            media.push(att);
        }
    }

    let page_summary = match (page_numbers.first(), page_numbers.last()) {
        (Some(first), Some(last)) if first == last => {
            format!("page {first} of {total_pages}")
        }
        (Some(first), Some(last)) => {
            format!("pages {first}-{last} of {total_pages}")
        }
        _ => format!("{total_pages} pages"),
    };

    let mut payload = json!({
        "path": path.display().to_string(),
        "format": "pdf",
        "total_pages": total_pages,
        "extracted_pages": pages_text,
        "rendered_page_images": media.len()
    });
    if media.is_empty() && total_extracted_chars < 120 {
        payload["visual_hint"] = json!(
            "PDF has sparse/no embedded text and no system PDF renderer (pdftoppm/gs/pymupdf) was found. Render page(s) to PNG and call read_file on the PNG to inspect visually."
        );
    }

    ToolExecutionResult::ok_structured(
        payload,
        format!("Read PDF {} ({page_summary})", path.display()),
    )
    .with_media(media)
}

fn try_render_pdf_page_png(path: &Path, page: usize) -> Option<MediaAttachment> {
    let tmp = std::env::temp_dir().join(format!(
        "nola-pdf-{}-p{page}",
        nola_types::new_id()
    ));
    let prefix = tmp.to_string_lossy().into_owned();
    let png_path = format!("{prefix}.png");

    let mut rendered = Command::new("pdftoppm")
        .args([
            "-png",
            "-r",
            "144",
            "-f",
            &page.to_string(),
            "-l",
            &page.to_string(),
            "-singlefile",
        ])
        .arg(path)
        .arg(&prefix)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !rendered {
        // Fallback 1: Ghostscript (`gs`)
        rendered = Command::new("gs")
            .args([
                "-q",
                "-dSAFER",
                "-dBATCH",
                "-dNOPAUSE",
                "-sDEVICE=png16m",
                "-r144",
                &format!("-dFirstPage={page}"),
                &format!("-dLastPage={page}"),
                &format!("-sOutputFile={png_path}"),
            ])
            .arg(path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    }

    if !rendered {
        // Fallback 2: Python PyMuPDF (`fitz`) if installed in the environment
        rendered = Command::new("python3")
            .args([
                "-c",
                "import sys,fitz; d=fitz.open(sys.argv[1]); d[int(sys.argv[2])-1].get_pixmap(dpi=144).save(sys.argv[3])",
            ])
            .arg(path)
            .arg(page.to_string())
            .arg(&png_path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    }

    if !rendered {
        return None;
    }
    let bytes = fs::read(&png_path).ok()?;
    let _ = fs::remove_file(&png_path);
    Some(MediaAttachment {
        mime_type: "image/png".into(),
        filename: format!("page_{page}.png"),
        sha256: sha256_hex(&bytes),
        raw_bytes_len: bytes.len(),
        bytes_base64: B64.encode(&bytes),
    })
}

fn read_audio(path: &Path, sniffed_ext: &str) -> ToolExecutionResult {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "audio_open_error",
                format!("cannot open audio file: {e}"),
                None,
            )
        }
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    } else if !sniffed_ext.is_empty() {
        hint.with_extension(sniffed_ext);
    }
    let probed = match symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) {
        Ok(p) => p,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "audio_probe_error",
                format!("unsupported audio format: {e}"),
                None,
            )
        }
    };
    let mut format = probed.format;
    let Some(track) = format.default_track() else {
        return ToolExecutionResult::err_structured("audio_no_track", "no audio track found", None);
    };
    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
    let channels = track.codec_params.channels.map(|c| c.count()).unwrap_or(1);

    let mut decoder = match symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
    {
        Ok(d) => d,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "audio_decoder_error",
                format!("decoder init failed: {e}"),
                None,
            )
        }
    };

    let mut mono: Vec<f32> = Vec::new();
    let max_samples = (sample_rate as usize).saturating_mul(10); // cap 10s for spectral summary
    let mut total_frames: u64 = 0;

    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track_id {
            continue;
        }
        if let Ok(decoded) = decoder.decode(&packet) {
            let frames = decoded.frames() as u64;
            total_frames += frames;
            if mono.len() < max_samples {
                let ch = decoded.spec().channels.count().max(1);
                let mut sbuf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                sbuf.copy_interleaved_ref(decoded);
                for frame in sbuf.samples().chunks(ch) {
                    if mono.len() >= max_samples {
                        break;
                    }
                    let sum: f32 = frame.iter().copied().sum();
                    mono.push(sum / ch as f32);
                }
            }
        }
    }

    let duration_secs = if sample_rate > 0 {
        total_frames as f64 / sample_rate as f64
    } else {
        0.0
    };
    let rms = if mono.is_empty() {
        0.0
    } else {
        (mono.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / mono.len() as f64).sqrt()
    };

    // Compute dominant frequency via FFT on up to 4096 samples
    let dominant_hz = if mono.len() >= 256 {
        let n = mono.len().min(4096).next_power_of_two().min(4096);
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let mut buf: Vec<Complex<f32>> = mono
            .iter()
            .take(n)
            .map(|&s| Complex::new(s, 0.0))
            .collect();
        buf.resize(n, Complex::new(0.0, 0.0));
        fft.process(&mut buf);
        let (peak_bin, _) = buf
            .iter()
            .take(n / 2)
            .enumerate()
            .skip(1)
            .max_by(|a, b| a.1.norm().total_cmp(&b.1.norm()))
            .unwrap_or((0, &Complex::new(0.0, 0.0)));
        peak_bin as f64 * sample_rate as f64 / n as f64
    } else {
        0.0
    };

    ToolExecutionResult::ok_structured(
        json!({
            "path": path.display().to_string(),
            "format": "audio",
            "sample_rate_hz": sample_rate,
            "channels": channels,
            "duration_secs": (duration_secs * 1000.0).round() / 1000.0,
            "rms_amplitude": (rms * 10_000.0).round() / 10_000.0,
            "dominant_frequency_hz": (dominant_hz * 10.0).round() / 10.0,
        }),
        format!(
            "Analyzed audio {} ({:.2}s, {} Hz, {} ch)",
            path.display(),
            duration_secs,
            sample_rate,
            channels
        ),
    )
}

fn read_image(path: &Path, mime: &str) -> ToolExecutionResult {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > 20 * 1024 * 1024 {
            return ToolExecutionResult::err_structured(
                "image_too_large",
                format!("image exceeds 20 MiB limit ({} bytes)", meta.len()),
                None,
            );
        }
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return ToolExecutionResult::err_structured(
                "image_read_error",
                format!("cannot read image: {e}"),
                None,
            )
        }
    };
    let dims: Value = match image::load_from_memory(&bytes) {
        Ok(img) => json!({"width": img.width(), "height": img.height()}),
        Err(_) => Value::Null,
    };
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image.png")
        .to_string();
    let att = MediaAttachment {
        mime_type: mime.into(),
        filename: filename.clone(),
        sha256: sha256_hex(&bytes),
        raw_bytes_len: bytes.len(),
        bytes_base64: B64.encode(&bytes),
    };
    ToolExecutionResult::ok_structured(
        json!({
            "path": path.display().to_string(),
            "format": "image",
            "mime_type": mime,
            "bytes": bytes.len(),
            "dimensions": dims
        }),
        format!("Loaded image {} ({} bytes)", filename, bytes.len()),
    )
    .with_media(vec![att])
}

#[cfg(test)]
mod binary_docs_office_tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default();
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start_file");
                writer.write_all(data).expect("write_all");
            }
            writer.finish().expect("finish");
        }
        cursor.into_inner()
    }

    #[test]
    fn extracts_pptx_slides_and_notes_in_numeric_order() {
        let slide2 = br#"<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second Slide Summary</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let slide1 = r#"<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Q4 汇报</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#.as_bytes();
        let note1 = br#"<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Speaker note for Q4</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#;
        let bytes = build_zip(&[
            ("ppt/presentation.xml", b"<p:presentation/>"),
            ("ppt/slides/slide2.xml", slide2),
            ("ppt/slides/slide1.xml", slide1),
            ("ppt/notesSlides/notesSlide1.xml", note1),
        ]);

        let text = extract_document_text_from_bytes("deck.pptx", "", &bytes).expect("pptx text");
        let idx1 = text.find("[Slide 1]\nQ4 汇报").expect("slide 1");
        let idx2 = text.find("[Slide 2]\nSecond Slide Summary").expect("slide 2");
        assert!(idx1 < idx2, "slides should be ordered numerically");
        assert!(text.contains("[Slide 1 Notes]\nSpeaker note for Q4"));
    }

    #[test]
    fn extracts_odt_and_rtf_documents() {
        let odt_bytes = build_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            (
                "content.xml",
                br#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:h>Project Plan</text:h><text:p>Launch in Q2</text:p></office:text></office:body></office:document-content>"#,
            ),
        ]);
        let odt_text =
            extract_document_text_from_bytes("plan.odt", "", &odt_bytes).expect("odt text");
        assert!(odt_text.contains("Project Plan"));
        assert!(odt_text.contains("Launch in Q2"));

        let rtf = br#"{\rtf1\ansi{\fonttbl{\f0 Helvetica;}}Hello \b World\b0\par Second line}"#;
        let rtf_text = extract_document_text_from_bytes("memo.rtf", "", rtf).expect("rtf text");
        assert!(rtf_text.contains("Hello"));
        assert!(rtf_text.contains("Second line"));
        assert!(!rtf_text.contains("\\fonttbl"));
    }

    fn build_deflated_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, data) in entries {
                writer.start_file(*name, options).expect("start_file");
                writer.write_all(data).expect("write_all");
            }
            writer.finish().expect("finish");
        }
        cursor.into_inner()
    }

    #[test]
    fn rejects_oversized_binary_documents_before_reading() {
        let dir = std::env::temp_dir().join(format!("nola-bin-oversize-{}", nola_types::new_id()));
        fs::create_dir_all(&dir).expect("create temp dir");

        let cases = [
            ("huge.pdf", b"%PDF-1.7\n".as_slice()),
            ("huge.docx", b"PK\x03\x04".as_slice()),
            ("huge.pptx", b"PK\x03\x04".as_slice()),
            ("huge.xlsx", b"PK\x03\x04".as_slice()),
            ("huge.rtf", b"{\\rtf1".as_slice()),
        ];

        for (filename, header) in cases {
            let path = dir.join(filename);
            let mut f = fs::File::create(&path).expect("create sparse file");
            f.write_all(header).expect("write header");
            f.set_len(MAX_BINARY_DOCUMENT_BYTES + 1)
                .expect("extend sparse file beyond 50 MiB limit");
            drop(f);

            let res = try_read_binary_document(&path, None, 50)
                .expect("should dispatch binary format");
            assert!(
                res.is_error,
                "{filename} exceeding 50 MiB must be rejected as error"
            );
            let model_str = res.payload.to_model_string();
            assert!(
                model_str.contains("document_too_large") && model_str.contains("50 MiB"),
                "expected document_too_large 50 MiB error for {filename}, got: {model_str}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_zip_bomb_office_xml_entries() {
        // 17 MiB of spaces compresses to ~17 KiB with Deflate, exceeding the 16 MiB XML entry cap.
        let oversized_len = (MAX_OFFICE_XML_ENTRY_BYTES as usize) + 64 * 1024;
        let mut bomb_xml = Vec::with_capacity(oversized_len + 32);
        bomb_xml.extend_from_slice(b"<root>");
        bomb_xml.resize(oversized_len, b' ');
        bomb_xml.extend_from_slice(b"</root>");

        // 1. DOCX ZIP bomb
        let docx_bomb = build_deflated_zip(&[("word/document.xml", &bomb_xml)]);
        assert!(docx_bomb.len() < 100 * 1024, "compressed bomb should be tiny");
        let docx_err = extract_docx_text_from_bytes(&docx_bomb)
            .expect_err("docx ZIP bomb must be rejected");
        assert!(
            docx_err.contains("uncompressed limit"),
            "unexpected docx error: {docx_err}"
        );

        // 2. PPTX ZIP bomb
        let pptx_bomb = build_deflated_zip(&[
            ("ppt/presentation.xml", b"<p:presentation/>"),
            ("ppt/slides/slide1.xml", &bomb_xml),
        ]);
        let pptx_err = extract_pptx_text_from_bytes(&pptx_bomb)
            .expect_err("pptx ZIP bomb must be rejected");
        assert!(
            pptx_err.contains("uncompressed limit"),
            "unexpected pptx error: {pptx_err}"
        );

        // 3. ODT ZIP bomb
        let odt_bomb = build_deflated_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", &bomb_xml),
        ]);
        let odt_err = extract_rich_document_text_from_bytes("bomb.odt", &odt_bomb)
            .expect_err("odt ZIP bomb must be rejected");
        assert!(
            odt_err.contains("uncompressed limit"),
            "unexpected odt error: {odt_err}"
        );

        // 4. XLSX ZIP bomb (both in-memory and file-based read_spreadsheet)
        let xlsx_bomb = build_deflated_zip(&[
            ("xl/workbook.xml", b"<workbook/>"),
            ("xl/worksheets/sheet1.xml", &bomb_xml),
        ]);
        let xlsx_err = extract_spreadsheet_text_from_bytes(&xlsx_bomb, 50)
            .expect_err("xlsx ZIP bomb must be rejected");
        assert!(
            xlsx_err.contains("uncompressed limit"),
            "unexpected xlsx error: {xlsx_err}"
        );

        let dir = std::env::temp_dir().join(format!("nola-xlsx-bomb-{}", nola_types::new_id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let xlsx_path = dir.join("bomb.xlsx");
        fs::write(&xlsx_path, &xlsx_bomb).expect("write bomb.xlsx");
        let sheet_res = read_spreadsheet(&xlsx_path, 50);
        assert!(sheet_res.is_error, "read_spreadsheet must reject ZIP bomb");
        assert!(
            sheet_res.payload.to_model_string().contains("uncompressed limit"),
            "unexpected read_spreadsheet error: {}",
            sheet_res.payload.to_model_string()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_corrupted_pdf_and_xlsx_gracefully() {
        let dir = std::env::temp_dir().join(format!("nola-bin-corrupt-{}", nola_types::new_id()));
        fs::create_dir_all(&dir).expect("create temp dir");

        let corrupt_pdf = dir.join("corrupt.pdf");
        fs::write(&corrupt_pdf, b"%PDF-1.7\n\x00\xFFnot-a-valid-xref-table%%EOF")
            .expect("write corrupt.pdf");
        let pdf_res = read_pdf(&corrupt_pdf, None);
        assert!(pdf_res.is_error, "corrupted PDF must return structured error");
        assert!(
            pdf_res.payload.to_model_string().contains("pdf_read_error"),
            "expected pdf_read_error, got: {}",
            pdf_res.payload.to_model_string()
        );

        let corrupt_xlsx = dir.join("corrupt.xlsx");
        fs::write(&corrupt_xlsx, b"PK\x03\x04corrupted_zip_central_directory")
            .expect("write corrupt.xlsx");
        let xlsx_res = read_spreadsheet(&corrupt_xlsx, 50);
        assert!(xlsx_res.is_error, "corrupted XLSX must return structured error");
        assert!(
            xlsx_res
                .payload
                .to_model_string()
                .contains("spreadsheet_read_error"),
            "expected spreadsheet_read_error, got: {}",
            xlsx_res.payload.to_model_string()
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
