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
use calamine::{open_workbook_auto_from_rs, Reader};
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
const MAX_DOCUMENT_CHARS: usize = 200_000;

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

fn read_binary_document_bytes(
    path: &Path,
    error_code: &str,
    label: &str,
) -> Result<Vec<u8>, ToolExecutionResult> {
    check_binary_document_size(path, error_code, label)?;
    fs::read(path).map_err(|e| {
        ToolExecutionResult::err_structured(error_code, format!("cannot read {label}: {e}"), None)
    })
}

fn read_zip_xml_entry(
    bytes: &[u8],
    format_label: &str,
    entry_name: &str,
    entry_label: &str,
) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open {format_label} zip archive: {e}"))?;
    let entry = archive
        .by_name(entry_name)
        .map_err(|e| format!("{format_label} missing {entry_name}: {e}"))?;
    let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, entry_label)?;
    String::from_utf8(xml_bytes).map_err(|e| format!("{entry_label} is not valid UTF-8: {e}"))
}

fn push_xml_general_ref(dst: &mut String, e: &quick_xml::events::BytesRef<'_>) {
    if let Ok(name) = e.decode() {
        match name.as_ref() {
            "amp" => dst.push('&'),
            "lt" => dst.push('<'),
            "gt" => dst.push('>'),
            "quot" => dst.push('"'),
            "apos" => dst.push('\''),
            other => {
                if let Ok(Some(ch)) = e.resolve_char_ref() {
                    dst.push(ch);
                } else {
                    dst.push('&');
                    dst.push_str(other);
                    dst.push(';');
                }
            }
        }
    }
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
    let mut od_kind = None;
    for i in 0..archive.len().min(MAX_OFFICE_ZIP_ENTRIES) {
        let Ok(entry) = archive.by_index(i) else { continue };
        match entry.name() {
            "word/document.xml" => return Some(BinaryFormat::Docx),
            n if n == "ppt/presentation.xml" || n.starts_with("ppt/slides/slide") => {
                return Some(BinaryFormat::Pptx);
            }
            "xl/workbook.xml" => return Some(BinaryFormat::Spreadsheet),
            "mimetype" => {
                let mut mt = String::new();
                if entry.take(256).read_to_string(&mut mt).is_ok() {
                    if mt.contains("opendocument.spreadsheet") {
                        od_kind = Some(BinaryFormat::Spreadsheet);
                    } else if mt.contains("opendocument.text") {
                        od_kind = Some(BinaryFormat::RichDocument);
                    }
                }
            }
            _ => {}
        }
    }
    od_kind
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
    if is_zip_magic(bytes) {
        if let Some(kind) = sniff_zip_kind(bytes) {
            return Some(kind);
        }
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(BinaryFormat::Image("image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(BinaryFormat::Image("image/jpeg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(BinaryFormat::Image("image/gif"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" {
        if &bytes[8..12] == b"WEBP" {
            return Some(BinaryFormat::Image("image/webp"));
        }
        if &bytes[8..12] == b"WAVE" {
            return Some(BinaryFormat::Audio("wav"));
        }
    }
    if bytes.starts_with(b"fLaC") {
        return Some(BinaryFormat::Audio("flac"));
    }
    if bytes.starts_with(b"OggS") {
        return Some(BinaryFormat::Audio("ogg"));
    }
    if !has_utf16_bom(bytes)
        && (bytes.starts_with(b"ID3")
            || (bytes.len() >= 4
                && bytes[0] == 0xFF
                && (bytes[1] & 0xE0) == 0xE0
                && (bytes[1] & 0x06) != 0x00
                && (bytes[2] & 0xF0) != 0xF0))
    {
        return Some(BinaryFormat::Audio("mp3"));
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(BinaryFormat::Audio("m4a"));
    }

    // 2. Fallback to extension hint
    if let Some(ext) = ext_hint.map(str::to_ascii_lowercase) {
        let matched = match ext.as_str() {
            "pdf" => Some(BinaryFormat::Pdf),
            "docx" | "docm" | "dotx" => Some(BinaryFormat::Docx),
            "pptx" | "pptm" | "ppsx" => Some(BinaryFormat::Pptx),
            "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" => Some(BinaryFormat::Spreadsheet),
            "rtf" | "doc" | "odt" => Some(BinaryFormat::RichDocument),
            "wav" => Some(BinaryFormat::Audio("wav")),
            "mp3" => Some(BinaryFormat::Audio("mp3")),
            "flac" => Some(BinaryFormat::Audio("flac")),
            "ogg" => Some(BinaryFormat::Audio("ogg")),
            "m4a" | "mp4" => Some(BinaryFormat::Audio("m4a")),
            "aac" => Some(BinaryFormat::Audio("aac")),
            "png" => Some(BinaryFormat::Image("image/png")),
            "jpg" | "jpeg" => Some(BinaryFormat::Image("image/jpeg")),
            "gif" => Some(BinaryFormat::Image("image/gif")),
            "webp" => Some(BinaryFormat::Image("image/webp")),
            _ => None,
        };
        if matched.is_some() {
            return matched;
        }
    }

    // 3. Fallback to MIME hint
    let mime = mime_hint?.split(';').next()?.trim().to_ascii_lowercase();
    match mime.as_str() {
        "application/pdf" => Some(BinaryFormat::Pdf),
        "application/docx" => Some(BinaryFormat::Docx),
        "application/pptx" => Some(BinaryFormat::Pptx),
        "application/vnd.ms-excel" => Some(BinaryFormat::Spreadsheet),
        "application/rtf" | "text/rtf" | "application/msword" => Some(BinaryFormat::RichDocument),
        "image/png" => Some(BinaryFormat::Image("image/png")),
        "image/jpeg" | "image/jpg" => Some(BinaryFormat::Image("image/jpeg")),
        "image/gif" => Some(BinaryFormat::Image("image/gif")),
        "image/webp" => Some(BinaryFormat::Image("image/webp")),
        m if m.contains("wordprocessingml.document") => Some(BinaryFormat::Docx),
        m if m.contains("presentationml.presentation") => Some(BinaryFormat::Pptx),
        m if m.contains("spreadsheetml.sheet") || m.contains("opendocument.spreadsheet") => {
            Some(BinaryFormat::Spreadsheet)
        }
        m if m.contains("opendocument.text") => Some(BinaryFormat::RichDocument),
        m if m.starts_with("audio/") => Some(BinaryFormat::Audio("wav")),
        _ => None,
    }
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
        .map(str::to_ascii_lowercase);

    // Read file header (or full bytes if ZIP-based and reasonably sized) for magic-byte sniffing.
    let mut header = [0u8; 16];
    let header_len = fs::File::open(path)
        .ok()
        .and_then(|mut f| f.read(&mut header).ok())
        .unwrap_or(0);
    let sniff_slice: Vec<u8> = if is_zip_magic(&header[..header_len])
        && fs::metadata(path)
            .map(|m| m.len() <= MAX_SNIFF_READ_BYTES)
            .unwrap_or(false)
    {
        fs::read(path).unwrap_or_else(|_| header[..header_len].to_vec())
    } else {
        header[..header_len].to_vec()
    };

    let fmt = sniff_binary_format(&sniff_slice, ext.as_deref(), None)?;
    Some(match fmt {
        BinaryFormat::Spreadsheet => read_spreadsheet(path, max_rows),
        BinaryFormat::Docx => read_office_doc(path, OfficeDocKind::Docx),
        BinaryFormat::Pptx => read_office_doc(path, OfficeDocKind::Pptx),
        BinaryFormat::RichDocument => read_office_doc(path, OfficeDocKind::RichDocument),
        BinaryFormat::Pdf => read_pdf(path, page),
        BinaryFormat::Audio(audio_ext) => read_audio(path, audio_ext),
        BinaryFormat::Image(mime) => read_image(path, mime),
    })
}

fn has_utf16_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])
}

/// Decode only unambiguous text. Never guess a legacy encoding for binary input.
pub(crate) fn decode_document_text(bytes: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    let text = if has_utf16_bom(bytes) {
        let pairs = bytes[2..].chunks_exact(2);
        if !pairs.remainder().is_empty() {
            return None;
        }
        let little = bytes[0] == 0xff;
        let units = pairs.map(|p| {
            if little {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        });
        Cow::Owned(
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .ok()?,
        )
    } else {
        let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        Cow::Borrowed(std::str::from_utf8(raw).ok()?)
    };
    if text.bytes().any(|b| matches!(b, 0..=8 | 14..=26 | 28..=31)) {
        return None;
    }
    Some(text)
}

// Recover individual Office parts when the main package index is damaged.
// Iterate actual cells, never allocate a matrix from untrusted coordinates.
fn recover_office_parts(bytes: &[u8], format: &str, max_rows: usize) -> Option<String> {
    if !is_zip_magic(bytes) {
        // Some exporters emit HTML tables with an .xls or .doc extension.
        let text = decode_document_text(bytes)?;
        let head = text
            .trim_start()
            .chars()
            .take(256)
            .collect::<String>()
            .to_ascii_lowercase();
        return (["<html", "<!doctype html", "<table"]
            .iter()
            .any(|p| head.starts_with(p)))
        .then(|| crate::web::extract_html_text(&text))
        .filter(|s| !s.trim().is_empty());
    }
    validate_zip_office_entries(Cursor::new(bytes), format).ok()?;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut parts: Vec<_> = zip
        .file_names()
        .filter(|name| {
            let prefix = match format {
                "spreadsheet" => "xl/worksheets/sheet",
                "pptx" => "ppt/slides/slide",
                "docx" => return *name == "word/document.xml",
                _ => return false,
            };
            name.strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(".xml"))
                .is_some_and(|s| s.parse::<u32>().is_ok())
        })
        .map(str::to_owned)
        .collect();
    parts.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
    let mut shared = Vec::new();
    if format == "spreadsheet" {
        if let Ok(entry) = zip.by_name("xl/sharedStrings.xml") {
            let data =
                read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, "shared strings").ok()?;
            let mut reader = XmlReader::from_str(std::str::from_utf8(&data).ok()?);
            let mut value = String::new();
            let mut in_text = false;
            while shared.len() < MAX_DOCUMENT_CHARS {
                match reader.read_event().ok()? {
                    Event::Start(e) if e.local_name().as_ref() == b"t" => in_text = true,
                    Event::Text(e) if in_text => value.push_str(&e.decode().ok()?),
                    Event::GeneralRef(e) if in_text => push_xml_general_ref(&mut value, &e),
                    Event::End(e) if e.local_name().as_ref() == b"t" => in_text = false,
                    Event::End(e) if e.local_name().as_ref() == b"si" => {
                        shared.push(std::mem::take(&mut value))
                    }
                    Event::Empty(e) if e.local_name().as_ref() == b"si" => {
                        shared.push(String::new())
                    }
                    Event::Eof => break,
                    _ => {}
                }
            }
        }
    }
    let mut out = String::new();
    for name in parts {
        let data =
            read_zip_entry_bounded(zip.by_name(&name).ok()?, MAX_OFFICE_XML_ENTRY_BYTES, &name)
                .ok()?;
        let Ok(xml) = std::str::from_utf8(&data) else {
            continue;
        };
        let mut reader = XmlReader::from_str(xml);
        let mut field = false;
        let mut address = String::new();
        let mut indexed = false;
        let mut first = true;
        let mut rows = 0;
        while out.len() < MAX_DOCUMENT_CHARS {
            match reader.read_event() {
                Ok(Event::Start(e)) => match e.local_name().as_ref() {
                    b"row" => {
                        rows += 1;
                        if rows > max_rows {
                            break;
                        }
                    }
                    b"c" => {
                        indexed = false;
                        address.clear();
                        for a in e.attributes().flatten() {
                            match a.key.as_ref() {
                                b"r" if a.value.len() <= 16 => {
                                    address = String::from_utf8_lossy(&a.value).into_owned()
                                }
                                b"t" => indexed = a.value.as_ref() == b"s",
                                _ => {}
                            }
                        }
                    }
                    b"v" | b"t" => field = true,
                    _ => {}
                },
                Ok(Event::Text(e)) if field => {
                    let Ok(raw) = e.decode() else { continue };
                    let value = if indexed {
                        let Some(s) = raw.trim().parse::<usize>().ok().and_then(|i| shared.get(i))
                        else {
                            continue;
                        };
                        s.as_str()
                    } else {
                        raw.as_ref()
                    };
                    if value.trim().is_empty() {
                        continue;
                    }
                    if first {
                        out.push_str(&format!("\n[{name}]\n"));
                        first = false;
                    }
                    if !address.is_empty() {
                        out.push_str(&address);
                        out.push_str(": ");
                    }
                    out.push_str(value);
                }
                Ok(Event::GeneralRef(e)) if field => push_xml_general_ref(&mut out, &e),
                Ok(Event::End(e)) => match e.local_name().as_ref() {
                    b"v" | b"t" => field = false,
                    b"c" | b"p" if !first => out.push('\n'),
                    _ => {}
                },
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
        if out.len() >= MAX_DOCUMENT_CHARS {
            break;
        }
    }
    truncate_text(&mut out, MAX_DOCUMENT_CHARS);
    (!out.trim().is_empty()).then_some(out)
}

/// Shared local entry point for native clients, Web, CLI and data sources.
/// The status distinguishes unsupported media from a recognized but unreadable file.
pub fn parse_document(name: &str, mime: &str, bytes: &[u8]) -> DocumentExtraction {
    if bytes.is_empty() || bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return DocumentExtraction::empty(if bytes.is_empty() {
            "empty"
        } else {
            "too_large"
        });
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let mut partial = false;
    let mut ocr_pages = Vec::new();
    let (format, content) = match sniff_binary_format(bytes, Some(&ext), Some(mime)) {
        Some(BinaryFormat::Pdf) => (
            "pdf",
            extract_pdf_text_from_bytes(bytes, &mut partial, &mut ocr_pages).ok(),
        ),
        Some(BinaryFormat::Docx) => ("docx", extract_docx_text_from_bytes(bytes).ok()),
        Some(BinaryFormat::Pptx) => ("pptx", extract_pptx_text_from_bytes(bytes).ok()),
        Some(BinaryFormat::Spreadsheet) => (
            "spreadsheet",
            extract_spreadsheet_text_from_bytes(bytes, 500, &mut partial).ok(),
        ),
        Some(BinaryFormat::RichDocument) => (
            "rich_text",
            extract_rich_document_text_from_bytes(name, bytes).ok(),
        ),
        Some(BinaryFormat::Image(_) | BinaryFormat::Audio(_)) => {
            return DocumentExtraction::empty("media")
        }
        None => {
            let Some(decoded) = decode_document_text(bytes) else {
                return DocumentExtraction::empty("unsupported");
            };
            if matches!(ext.as_str(), "html" | "htm" | "xhtml")
                || mime.eq_ignore_ascii_case("text/html")
            {
                ("html", Some(crate::web::extract_html_text(&decoded)))
            } else {
                ("text", Some(decoded.into_owned()))
            }
        }
    };
    let content = content.filter(|s| !s.trim().is_empty()).or_else(|| {
        if !matches!(format, "docx" | "pptx" | "spreadsheet" | "rich_text") { return None; }
        partial = true;
        recover_office_parts(bytes, format, 500)
    });
    let Some(mut text) = content else {
        return DocumentExtraction {
            format,
            ocr_pages,
            ..DocumentExtraction::empty("unreadable")
        };
    };
    let truncated = truncate_text(&mut text, MAX_DOCUMENT_CHARS) || partial;
    DocumentExtraction {
        format,
        text,
        truncated,
        ocr_pages,
        status: "ok",
    }
}

pub struct DocumentExtraction {
    pub format: &'static str,
    pub text: String,
    pub truncated: bool,
    pub status: &'static str,
    /// One-based page numbers with no selectable text, in document order.
    pub ocr_pages: Vec<u32>,
}

fn truncate_text(text: &mut String, max_chars: usize) -> bool {
    if let Some((end, _)) = text.char_indices().nth(max_chars) {
        text.truncate(end);
        true
    } else {
        false
    }
}

impl DocumentExtraction {
    fn empty(status: &'static str) -> Self {
        Self {
            format: "unknown",
            ocr_pages: Vec::new(),
            text: String::new(),
            truncated: false,
            status,
        }
    }

    pub fn into_json(self) -> Value {
        json!({
            "format": self.format, "status": self.status, "text": self.text,
            "extracted": self.status == "ok", "truncated": self.truncated,
            "ocr_pages": self.ocr_pages,
        })
    }
}

pub fn extract_document_text_from_bytes(name: &str, mime: &str, bytes: &[u8]) -> Option<String> {
    let parsed = parse_document(name, mime, bytes);
    (parsed.status == "ok").then_some(parsed.text)
}

pub fn extract_docx_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let xml = read_zip_xml_entry(bytes, "docx", "word/document.xml", "word/document.xml")?;
    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);

    let mut out = String::new();
    let mut in_cell = false;
    let mut current_row_cells: Vec<String> = Vec::new();
    let mut current_cell_buf = String::new();
    let mut current_para_buf = String::new();
    let mut in_text = false;

    let mut remaining = MAX_DOCUMENT_CHARS + 1;
    let mut push_capped = |dst: &mut String, s: &str| {
        if remaining > 0 {
            let fragment = s.chars().take(remaining);
            for ch in fragment {
                dst.push(ch);
                remaining -= 1;
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"tr" => current_row_cells.clear(),
                b"tc" => {
                    in_cell = true;
                    current_cell_buf.clear();
                }
                b"p" => current_para_buf.clear(),
                b"t" => in_text = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                b"tab" => current_para_buf.push('\t'),
                b"br" | b"cr" => current_para_buf.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text => {
                if let Ok(decoded) = e.decode() {
                    let unescaped = quick_xml::escape::unescape(&decoded)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| decoded.into_owned());
                    current_para_buf.push_str(&unescaped);
                }
            }
            Ok(Event::GeneralRef(e)) if in_text => push_xml_general_ref(&mut current_para_buf, &e),
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" => in_text = false,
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
                    if current_row_cells.iter().any(|c| !c.is_empty()) {
                        if !out.is_empty() {
                            push_capped(&mut out, "\n");
                        }
                        push_capped(&mut out, &current_row_cells.join(" | "));
                    }
                    current_row_cells.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("failed to parse word/document.xml: {e}")),
            _ => {}
        }
    }
    Ok(out)
}

fn slide_index_from_path(name: &str, prefix: &str) -> Option<usize> {
    name.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()
}

fn extract_xml_paragraphs(xml: &str, require_t: bool, err_label: &str) -> Result<String, String> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut out = String::new();
    let mut para = String::new();
    let mut in_para = false;
    let mut in_text = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"p" => {
                    in_para = true;
                    para.clear();
                }
                b"h" if !require_t => {
                    in_para = true;
                    para.clear();
                }
                b"t" if require_t => in_text = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if require_t && e.local_name().as_ref() == b"br" => {
                para.push('\n');
            }
            Ok(Event::Text(e)) if (require_t && in_text) || (!require_t && in_para) => {
                if let Ok(t) = e.decode() {
                    para.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(e)) if (require_t && in_text) || (!require_t && in_para) => {
                push_xml_general_ref(&mut para, &e);
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"t" if require_t => in_text = false,
                b"p" | b"h" if require_t && e.local_name().as_ref() == b"h" => {}
                b"p" | b"h" => {
                    in_para = false;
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
            Err(e) => return Err(format!("failed to parse {err_label}: {e}")),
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

    for (entries, suffix) in [(&slide_entries, ""), (&note_entries, " Notes")] {
        for (idx, name) in entries {
            if total_chars >= MAX_DOCUMENT_CHARS {
                break;
            }
            let entry = archive.by_name(name).map_err(|e| format!("{name}: {e}"))?;
            let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, name)?;
            total_decompressed = total_decompressed.saturating_add(xml_bytes.len() as u64);
            if total_decompressed > MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES {
                return Err(format!(
                    "pptx archive exceeds {} MiB total uncompressed limit",
                    MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES / (1024 * 1024)
                ));
            }
            let xml = String::from_utf8(xml_bytes).map_err(|e| format!("{name}: {e}"))?;
            {
                let text = extract_xml_paragraphs(&xml, true, "presentation XML")?;
                if !text.trim().is_empty() {
                    let block = format!("[Slide {idx}{suffix}]\n{}", text.trim());
                    total_chars += block.chars().count();
                    sections.push(block);
                }
            }
        }
    }

    let joined: String = sections
        .join("\n\n")
        .chars()
        .take(MAX_DOCUMENT_CHARS)
        .collect();
    if joined.trim().is_empty() {
        return Err("pptx does not contain extractable slide text".into());
    }
    Ok(joined)
}

fn extract_odt_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let xml = read_zip_xml_entry(bytes, "odt", "content.xml", "odt content.xml")?;
    let out = extract_xml_paragraphs(&xml, false, "odt content.xml")?;
    let trimmed: String = out.trim().chars().take(MAX_DOCUMENT_CHARS).collect();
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
    out.trim().chars().take(MAX_DOCUMENT_CHARS).collect()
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
        Some(text.chars().take(MAX_DOCUMENT_CHARS).collect())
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

#[derive(Clone, Copy)]
enum OfficeDocKind {
    Docx,
    Pptx,
    RichDocument,
}

fn read_office_doc(path: &Path, kind: OfficeDocKind) -> ToolExecutionResult {
    let (read_err, parse_err, label, fmt) = match kind {
        OfficeDocKind::Docx => ("docx_read_error", "docx_parse_error", "docx file", "docx"),
        OfficeDocKind::Pptx => ("pptx_read_error", "pptx_parse_error", "pptx", "pptx"),
        OfficeDocKind::RichDocument => ("doc_read_error", "doc_parse_error", "document", "document"),
    };
    let bytes = match read_binary_document_bytes(path, read_err, label) {
        Ok(b) => b,
        Err(err) => return err,
    };
    let extracted = match kind {
        OfficeDocKind::Docx => extract_docx_text_from_bytes(&bytes),
        OfficeDocKind::Pptx => extract_pptx_text_from_bytes(&bytes),
        OfficeDocKind::RichDocument => {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("document");
            extract_rich_document_text_from_bytes(name, &bytes)
        }
    };
    let text = match extracted {
        Ok(t) if !t.trim().is_empty() => t,
        result => {
            if let Some(text) = recover_office_parts(&bytes, fmt, 500) {
                return recovered_document(path, fmt, text);
            }
            return ToolExecutionResult::err_structured(parse_err, result.err().unwrap_or_default(), None);
        }
    };
    match kind {
        OfficeDocKind::Docx => {
            let lines = text.lines().count();
            let char_count = text.chars().count();
            ToolExecutionResult::ok_structured(
                json!({
                    "path": path.display().to_string(),
                    "format": fmt,
                    "sha256": sha256_hex(&bytes),
                    "lines": lines,
                    "chars": char_count,
                    "content": text,
                }),
                format!("Read DOCX {} ({lines} lines, {char_count} chars)", path.display()),
            )
        }
        OfficeDocKind::Pptx | OfficeDocKind::RichDocument => ToolExecutionResult::ok_structured(
            json!({
                "path": path.display().to_string(),
                "format": fmt,
                "chars": text.len(),
                "text": text,
            }),
            format!("Extracted {} chars from {}", text.len(), path.display()),
        ),
    }
}

// Chromium can emit Type 3 fonts whose Encoding names glyphs, not characters.
// lopdf tries Encoding first. Prefer a valid ToUnicode map for text extraction
// only, leaving the source PDF and fonts without a usable map unchanged.
fn prepare_pdf_for_text(mut doc: lopdf::Document) -> lopdf::Document {
    let mut mapped = Vec::new();
    for (&id, object) in &doc.objects {
        let Ok(font) = object.as_dict() else {
            continue;
        };
        if !font.has_type(b"Font")
            || font.get(b"Subtype").and_then(lopdf::Object::as_name).ok() != Some(b"Type3")
            || !font.has(b"Encoding")
            || !font.has(b"ToUnicode")
        {
            continue;
        }
        let mut candidate = lopdf::Dictionary::new();
        candidate.set("Type", lopdf::Object::Name(b"Font".to_vec()));
        if let Ok(mapping) = font.get(b"ToUnicode") {
            candidate.set("ToUnicode", mapping.clone());
        }
        if matches!(
            candidate.get_font_encoding(&doc),
            Ok(lopdf::Encoding::UnicodeMapEncoding(_))
        ) {
            mapped.push(id);
        }
    }
    for id in mapped {
        if let Ok(font) = doc.get_object_mut(id).and_then(lopdf::Object::as_dict_mut) {
            font.remove(b"Encoding");
        }
    }
    doc
}

fn extract_pdf_text_from_bytes(
    bytes: &[u8],
    partial: &mut bool,
    ocr_pages: &mut Vec<u32>,
) -> Result<String, String> {
    let mut pages = std::collections::BTreeMap::new();
    let mut count = 0;
    if let Ok(doc) = lopdf::Document::load_mem(bytes).map(prepare_pdf_for_text) {
        count = doc.get_pages().len();
        let mut remaining = MAX_DOCUMENT_CHARS + 1;
        for pn in 1..=count.min(50) as u32 {
            let mut text = doc.extract_text(&[pn]).unwrap_or_default();
            *partial |= truncate_text(&mut text, remaining);
            remaining = remaining.saturating_sub(text.chars().count());
            pages.insert(pn, text);
            if remaining == 0 {
                *partial = true;
                break;
            }
        }
    }
    if pages.is_empty() || pages.values().any(|s| pdf_needs_repair(s)) {
        let tmp =
            std::env::temp_dir().join(format!("nola-pdf-extract-{}.pdf", nola_types::new_id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        if let Ok(mut file) = options.open(&tmp) {
            let written = std::io::Write::write_all(&mut file, bytes).is_ok();
            drop(file);
            let fallback = written
                .then(|| extract_pdf_pages_fallback(&tmp, 50))
                .flatten();
            let _ = fs::remove_file(&tmp);
            if let Some((total, recovered)) = fallback {
                count = count.max(total);
                for (pn, text) in recovered {
                    let old = pages.entry(pn).or_default();
                    if prefer_pdf_replacement(old, &text) {
                        *old = text;
                    }
                }
            }
        }
    }
    *partial |= count > 50;
    let mut out = String::new();
    for pn in 1..=count.min(50) as u32 {
        let text = pages.get(&pn).map_or("", |s| s.trim());
        if text.is_empty() {
            *partial = true;
            ocr_pages.push(pn);
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("[Page {pn}]\n"));
        out.push_str(text);
        if out.len() > MAX_DOCUMENT_CHARS && truncate_text(&mut out, MAX_DOCUMENT_CHARS) {
            *partial = true;
            break;
        }
    }
    if out.is_empty() {
        return Err("PDF contains no selectable text or could not be decoded".into());
    }
    Ok(out)
}

fn pdf_needs_repair(text: &str) -> bool {
    text.trim().is_empty() || is_fragmented_pdf_text(text)
}

fn prefer_pdf_replacement(original: &str, candidate: &str) -> bool {
    !candidate.trim().is_empty()
        && (original.trim().is_empty()
            || (is_fragmented_pdf_text(original) && !is_fragmented_pdf_text(candidate)))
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
                let total = full.trim_end_matches('\u{000c}').split('\u{000c}').count();
                return Some((total, pages));
            }
        }
    }

    None
}

fn cell_address(row: u32, col: u32) -> String {
    let mut column = u64::from(col) + 1;
    let mut letters = String::new();
    while column > 0 {
        column -= 1;
        letters.insert(0, (b'A' + (column % 26) as u8) as char);
        column /= 26;
    }
    format!("{letters}{}", u64::from(row) + 1)
}

struct SheetPreview {
    origin: Option<(u32, u32)>,
    truncated: bool,
    name: String,
    total_rows: usize,
    total_cols: usize,
    rows: Vec<Vec<String>>,
}

// Preserve empty cells and sheet order. Use cached values where available,
// and show the original formula when the workbook has no calculated value.
fn spreadsheet_preview(bytes: &[u8], max_rows: usize) -> Result<Vec<SheetPreview>, String> {
    if bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return Err("spreadsheet exceeds the document size limit".into());
    }
    if is_zip_magic(bytes) {
        validate_zip_office_entries(Cursor::new(bytes), "spreadsheet")?;
    }
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| format!("failed to open spreadsheet: {e}"))?;
    let mut sheets: Vec<SheetPreview> = Vec::new();
    let mut remaining = MAX_DOCUMENT_CHARS;
    let mut cells_left = MAX_DOCUMENT_CHARS;
    for name in wb.sheet_names() {
        if remaining == 0 || cells_left == 0 {
            if let Some(last) = sheets.last_mut() {
                last.truncated = true;
            }
            break;
        }
        let mut truncated = false;
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| format!("{name}: {e}"))?;
        let formulas = wb.worksheet_formula(&name).ok();
        let mut bounds = range.start().zip(range.end());
        if let Some((start, end)) = formulas.as_ref().and_then(|r| r.start().zip(r.end())) {
            bounds = Some(match bounds {
                Some((a, b)) => (
                    (a.0.min(start.0), a.1.min(start.1)),
                    (b.0.max(end.0), b.1.max(end.1)),
                ),
                None => (start, end),
            });
        }
        let mut rows = Vec::new();
        let mut total_rows = 0;
        let mut total_cols = 0;
        if let Some(((r0, c0), (r1, c1))) = bounds {
            total_rows = (r1 - r0) as usize + 1;
            total_cols = (c1 - c0) as usize + 1;
            for row in (r0..=r1).take(max_rows.clamp(1, 500)) {
                if remaining == 0 || cells_left == 0 {
                    break;
                }
                let mut cells = Vec::new();
                for col in c0..=c1 {
                    if remaining == 0 || cells_left == 0 {
                        break;
                    }
                    let pos = (row, col);
                    let mut cell = range
                        .get_value(pos)
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    if cell.is_empty() {
                        if let Some(formula) = formulas
                            .as_ref()
                            .and_then(|f| f.get_value(pos))
                            .filter(|v| !v.is_empty())
                        {
                            cell = format!("={}", formula.trim_start_matches('='));
                        }
                    }
                    truncated |= truncate_text(&mut cell, remaining);
                    remaining -= cell.chars().count();
                    cells_left -= 1;
                    cells.push(cell);
                }
                rows.push(cells);
            }
        }
        truncated |= rows.len() < total_rows || rows.iter().any(|row| row.len() < total_cols);
        sheets.push(SheetPreview {
            origin: bounds.map(|(start, _)| start),
            truncated,
            name,
            total_rows,
            total_cols,
            rows,
        });
    }
    Ok(sheets)
}

fn extract_spreadsheet_text_from_bytes(
    bytes: &[u8],
    max_rows: usize,
    partial: &mut bool,
) -> Result<String, String> {
    let sheets = spreadsheet_preview(bytes, max_rows)?;
    let mut out = String::new();
    for sheet in sheets {
        *partial |= sheet.truncated;
        if !sheet.rows.iter().flatten().any(|c| !c.trim().is_empty()) {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("# Sheet: {}\n", sheet.name));
        // Explicit addresses keep sparse rows and formulas unambiguous even
        // when the sheet starts at a nonzero offset or whitespace is collapsed.
        let Some((r0, c0)) = sheet.origin else {
            continue;
        };
        for (r, row) in sheet.rows.into_iter().enumerate() {
            let mut first = true;
            for (c, value) in row.into_iter().enumerate() {
                if value.is_empty() {
                    continue;
                }
                if !first {
                    out.push('\t');
                }
                first = false;
                out.push_str(&cell_address(r0 + r as u32, c0 + c as u32));
                out.push_str(": ");
                out.push_str(&value);
            }
            if !first {
                out.push('\n');
            }
            if out.len() > MAX_DOCUMENT_CHARS && truncate_text(&mut out, MAX_DOCUMENT_CHARS) {
                *partial = true;
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn recovered_document(path: &Path, format: &str, text: String) -> ToolExecutionResult {
    ToolExecutionResult::ok_structured(
        json!({"path": path.display().to_string(), "format": format, "text": text, "truncated": true, "partial": true}),
        format!("{} (partial)", path.display()),
    )
}

fn read_spreadsheet(path: &Path, max_rows: usize) -> ToolExecutionResult {
    let bytes = match read_binary_document_bytes(path, "spreadsheet_read_error", "spreadsheet") {
        Ok(bytes) => bytes,
        Err(result) => return result,
    };
    let sheets = match spreadsheet_preview(&bytes, max_rows) {
        Ok(sheets) if sheets.iter().any(|s| s.rows.iter().flatten().any(|v| !v.trim().is_empty())) => sheets,
        result => {
            if let Some(text) = recover_office_parts(&bytes, "spreadsheet", max_rows) {
                return recovered_document(path, "spreadsheet", text);
            }
            let message = result.err().unwrap_or_default();
            return ToolExecutionResult::err_structured("spreadsheet_read_error", message, None)
        }
    };
    let sheets_out: Vec<_> = sheets
        .iter()
        .map(|sheet| {
            json!({
                "name": sheet.name,
                "total_rows": sheet.total_rows,
                "total_cols": sheet.total_cols,
                "origin": sheet.origin.map(|(row, col)| cell_address(row, col)),
                "truncated": sheet.truncated,
                "preview_rows": sheet.rows
            })
        })
        .collect();
    ToolExecutionResult::ok_structured(
        json!({"path": path.display().to_string(), "format": "spreadsheet", "sheets": sheets_out}),
        format!(
            "Read spreadsheet {} ({} sheets)",
            path.display(),
            sheets.len()
        ),
    )
}

fn filter_pdf_fallback_pages(
    fallback_pages: Vec<(u32, String)>,
    page: Option<usize>,
) -> (Vec<u32>, Vec<Value>) {
    let filtered: Vec<(u32, String)> = match page {
        Some(p) => fallback_pages.into_iter().filter(|(pn, _)| *pn as usize == p).collect(),
        None => fallback_pages.into_iter().take(10).collect(),
    };
    let nums = filtered.iter().map(|(pn, _)| *pn).collect();
    let extracted = filtered
        .into_iter()
        .map(|(pn, text)| json!({"page": pn, "text": text.trim()}))
        .collect();
    (nums, extracted)
}

fn read_pdf(path: &Path, page: Option<usize>) -> ToolExecutionResult {
    if let Err(err) = check_binary_document_size(path, "pdf_read_error", "pdf") {
        return err;
    }
    let max_p = page.unwrap_or(10).max(10);
    let document = lopdf::Document::load(path).map(prepare_pdf_for_text);
    let (mut total_pages, page_numbers, mut pages_text) = match document {
        Ok(doc) => {
            let total = doc.get_pages().len();
            let nums: Vec<u32> = match page {
                Some(p) if p >= 1 && p <= total => vec![p as u32],
                _ => (1..=(total.min(10) as u32)).collect(),
            };
            let extracted = nums
                .iter()
                .map(|pn| {
                    let text = doc.extract_text(&[*pn]).unwrap_or_default();
                    json!({"page": pn, "text": text.trim()})
                })
                .collect();
            (total, nums, extracted)
        }
        Err(e) => {
            if let Some((total, fallback_pages)) = extract_pdf_pages_fallback(path, max_p) {
                let (nums, extracted) = filter_pdf_fallback_pages(fallback_pages, page);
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

    let needs_fallback = pages_text.iter().any(|item| {
        let t = item.get("text").and_then(Value::as_str).unwrap_or("");
        t.is_empty() || is_fragmented_pdf_text(t)
    });
    if needs_fallback {
        if let Some((total, fallback_pages)) = extract_pdf_pages_fallback(path, max_p) {
            total_pages = total.max(total_pages);
            for (pn, item) in page_numbers.iter().zip(&mut pages_text) {
                if let Some((_, candidate)) = fallback_pages.iter().find(|(n, _)| n == pn) {
                    if prefer_pdf_replacement(item["text"].as_str().unwrap_or(""), candidate) {
                        item["text"] = json!(candidate);
                    }
                }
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
