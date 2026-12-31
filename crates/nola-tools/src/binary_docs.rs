// SPDX-License-Identifier: AGPL-3.0-only
//! Native binary document readers for `read_file` and attachment parsing:
//! magic-byte sniffing, DOCX/PPTX/PPT/ODT/RTF/DOC, spreadsheets (XLSX/XLS/ODS),
//! PDFs (`lopdf` + `PDFKit`/`pdftotext` + `pdftoppm`/`gs`/`fitz`), audio, and images.

mod office;
pub use office::{extract_office_images, OfficeImage, MAX_UPLOAD_IMAGES, MAX_UPLOAD_IMAGE_BYTES};
mod pdf_pages;
pub(crate) mod search;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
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

use crate::file_pipeline::err_res;

const MAX_SNIFF_READ_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BINARY_DOCUMENT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_OFFICE_XML_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_OFFICE_ZIP_ENTRIES: usize = 4_096;
// Exported to client-side PDF/OCR fallbacks by generate_document_limits.py.
pub const MAX_PDF_ATTACHMENT_PAGES: usize = 500;
pub const MAX_PDF_OCR_PAGES: usize = 12;
pub const MAX_DOCUMENT_CHARS: usize = 200_000;

fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (bytes.starts_with(b"PK\x03\x04")
            || bytes.starts_with(b"PK\x05\x06")
            || bytes.starts_with(b"PK\x07\x08"))
}

fn check_binary_document_size(path: &Path, error_code: &str, label: &str) -> Result<u64, ToolExecutionResult> {
    match crate::file_pipeline::open_regular_file_bounded(path, MAX_BINARY_DOCUMENT_BYTES) {
        Ok((meta, _)) => Ok(meta.len()),
        Err(crate::file_pipeline::BoundedReadError::TooLarge(m)) => Err(err_res("document_too_large", m)),
        Err(err) => Err(err_res(error_code, format!("cannot inspect {label}: {}", err.into_message()))),
    }
}

fn read_binary_document_bytes(path: &Path, error_code: &str, label: &str) -> Result<Vec<u8>, ToolExecutionResult> {
    match crate::file_pipeline::read_regular_file_bounded(path, MAX_BINARY_DOCUMENT_BYTES) {
        Ok((_, bytes)) => Ok(bytes),
        Err(crate::file_pipeline::BoundedReadError::TooLarge(m)) => Err(err_res("document_too_large", m)),
        Err(err) => Err(err_res(error_code, format!("cannot read {label}: {}", err.into_message()))),
    }
}

fn open_office_zip<'a>(bytes: &'a [u8], label: &str) -> Result<zip::ZipArchive<Cursor<&'a [u8]>>, String> {
    let archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open {label} zip archive: {e}"))?;
    if archive.len() > MAX_OFFICE_ZIP_ENTRIES {
        return Err(format!("{label} zip archive exceeds maximum entry limit ({} > {MAX_OFFICE_ZIP_ENTRIES})", archive.len()));
    }
    Ok(archive)
}

fn read_zip_xml_entry(bytes: &[u8], format_label: &str, entry_name: &str, entry_label: &str) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("failed to open {format_label} zip archive: {e}"))?;
    let entry = archive
        .by_name(entry_name)
        .map_err(|e| format!("{format_label} missing {entry_name}: {e}"))?;
    let xml_bytes = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, entry_label)?;
    String::from_utf8(xml_bytes).map_err(|e| format!("{entry_label} is not valid UTF-8: {e}"))
}

fn push_xml_general_ref(dst: &mut String, e: &quick_xml::events::BytesRef<'_>) {
    let Ok(name) = e.decode() else { return };
    match name.as_ref() {
        "amp" => dst.push('&'),
        "lt" => dst.push('<'),
        "gt" => dst.push('>'),
        "quot" => dst.push('"'),
        "apos" => dst.push('\''),
        other => match e.resolve_char_ref() {
            Ok(Some(ch)) => dst.push(ch),
            _ => {
                dst.push('&');
                dst.push_str(other);
                dst.push(';');
            }
        },
    }
}

fn read_zip_entry_bounded<R: Read>(entry: zip::read::ZipFile<'_, R>, max_bytes: u64, label: &str) -> Result<Vec<u8>, String> {
    let mib = max_bytes / (1024 * 1024);
    if entry.size() > max_bytes {
        return Err(format!("{label} exceeds {mib} MiB uncompressed limit ({} bytes)", entry.size()));
    }
    let mut buf = Vec::new();
    entry
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {label}: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("{label} exceeds {mib} MiB uncompressed limit"));
    }
    Ok(buf)
}

fn validate_zip_office_entries<R: Read + std::io::Seek>(reader: R, format_label: &str) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|e| format!("failed to open {format_label} zip archive: {e}"))?;
    if archive.len() > MAX_OFFICE_ZIP_ENTRIES {
        return Err(format!("{format_label} zip archive exceeds maximum entry limit ({} > {MAX_OFFICE_ZIP_ENTRIES})", archive.len()));
    }
    let entry_mib = MAX_OFFICE_XML_ENTRY_BYTES / (1024 * 1024);
    let total_mib = MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES / (1024 * 1024);
    let (mut total_decompressed, mut scratch) = (0u64, [0u8; 8192]);
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| format!("failed to inspect {format_label} zip entry {i}: {e}"))?;
        let name = entry.name().to_string();
        if entry.size() > MAX_OFFICE_XML_ENTRY_BYTES {
            return Err(format!("{format_label} entry '{name}' exceeds {entry_mib} MiB uncompressed limit ({} bytes)", entry.size()));
        }
        let mut limited = entry.take(MAX_OFFICE_XML_ENTRY_BYTES + 1);
        let mut entry_bytes = 0u64;
        loop {
            let n = limited.read(&mut scratch).map_err(|e| format!("failed to decompress {format_label} entry '{name}': {e}"))?;
            if n == 0 {
                break;
            }
            entry_bytes = entry_bytes.saturating_add(n as u64);
            if entry_bytes > MAX_OFFICE_XML_ENTRY_BYTES {
                return Err(format!("{format_label} entry '{name}' exceeds {entry_mib} MiB uncompressed limit"));
            }
            total_decompressed = total_decompressed.saturating_add(n as u64);
            if total_decompressed > MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES {
                return Err(format!("{format_label} archive exceeds {total_mib} MiB total uncompressed limit"));
            }
        }
    }
    Ok(())
}

pub fn make_media_attachment(mime_type: &str, filename: String, bytes: &[u8]) -> MediaAttachment {
    MediaAttachment {
        mime_type: mime_type.into(),
        filename,
        sha256: sha256_hex(bytes),
        raw_bytes_len: bytes.len(),
        document: None,
        bytes_base64: B64.encode(bytes),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinaryFormat {
    Pdf,
    Docx,
    Pptx,
    Ppt,
    Spreadsheet,
    RichDocument,
    Audio(&'static str),
    Image(&'static str),
    Video(&'static str),
}

fn sniff_zip_mime(bytes: &[u8]) -> Option<&'static str> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut od_kind = None;
    for i in 0..archive.len().min(MAX_OFFICE_ZIP_ENTRIES) {
        let Ok(entry) = archive.by_index(i) else { continue };
        match entry.name() {
            "word/document.xml" => return Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            n if n == "ppt/presentation.xml" || n.starts_with("ppt/slides/slide") => return Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            "xl/workbook.xml" => return Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "mimetype" => {
                let mut mt = String::new();
                if entry.take(256).read_to_string(&mut mt).is_ok() {
                    if mt.contains("opendocument.spreadsheet") {
                        od_kind = Some("application/vnd.oasis.opendocument.spreadsheet");
                    } else if mt.contains("opendocument.text") {
                        od_kind = Some("application/vnd.oasis.opendocument.text");
                    }
                }
            }
            _ => {}
        }
    }
    od_kind
}

/// Type hint only. The package may have no supported embedded images.
pub fn supports_office_images(name: &str, mime: &str) -> bool {
    let ext = Path::new(name).extension().and_then(|s| s.to_str());
    matches!(
        sniff_binary_format(&[], ext, Some(mime)),
        Some(BinaryFormat::Docx | BinaryFormat::Pptx | BinaryFormat::Spreadsheet)
    )
}

pub fn needs_content_type(mime: &str) -> bool {
    matches!(mime, "" | "application/octet-stream" | "application/zip" | "application/x-zip-compressed")
}

/// Resolve missing upload metadata with the same format detector as `read_file`.
pub fn attachment_mime(name: &str, declared: &str, bytes: &[u8]) -> String {
    let mime = declared.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if is_zip_magic(bytes) && needs_content_type(&mime) {
        return sniff_zip_mime(bytes).map(str::to_owned).unwrap_or_else(|| {
            if mime.is_empty() { "application/octet-stream".to_owned() } else { mime }
        });
    }
    if !mime.is_empty() && mime != "application/octet-stream" {
        return mime;
    }
    match sniff_binary_format(bytes, name.rsplit_once('.').map(|(_, ext)| ext), None) {
        Some(BinaryFormat::Image(kind)) => kind.to_owned(),
        Some(BinaryFormat::Video(kind)) => kind.to_owned(),
        Some(BinaryFormat::Pdf) => "application/pdf".to_owned(),
        Some(BinaryFormat::Audio("mp3")) => "audio/mpeg".to_owned(),
        Some(BinaryFormat::Audio("m4a")) => "audio/mp4".to_owned(),
        Some(BinaryFormat::Audio(kind)) => format!("audio/{kind}"),
        _ => "application/octet-stream".to_owned(),
    }
}

/// Sniff binary format from magic bytes first, then fall back to file extension / MIME type.
pub(crate) fn sniff_binary_format(bytes: &[u8], ext_hint: Option<&str>, mime_hint: Option<&str>) -> Option<BinaryFormat> {
    // 1. Magic bytes
    if bytes.starts_with(b"%PDF-") { return Some(BinaryFormat::Pdf); }
    if bytes.starts_with(b"{\\rtf") { return Some(BinaryFormat::RichDocument); }
    if is_zip_magic(bytes) {
        if let Some(mime) = sniff_zip_mime(bytes) { return format_from_mime(mime); }
    }
    if let Some(kind) = nola_types::media::image_mime(bytes) { return Some(BinaryFormat::Image(kind)); }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") { return Some(BinaryFormat::Audio("wav")); }
    if bytes.starts_with(b"fLaC") { return Some(BinaryFormat::Audio("flac")); }
    if bytes.starts_with(b"OggS") { return Some(BinaryFormat::Audio("ogg")); }
    if !has_utf16_bom(bytes)
        && (bytes.starts_with(b"ID3")
            || (bytes.len() >= 4 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0
                && (bytes[1] & 0x06) != 0x00 && (bytes[2] & 0xF0) != 0xF0))
    {
        return Some(BinaryFormat::Audio("mp3"));
    }
    // The brand is often a general one. The name knows better.
    match (nola_types::media::video_mime(bytes), ext_hint.map(str::to_ascii_lowercase).as_deref()) {
        (Some("video/mp4" | "video/quicktime"), Some("m4a")) => return Some(BinaryFormat::Audio("m4a")),
        (Some("video/mp4"), Some("mov")) => return Some(BinaryFormat::Video("video/quicktime")),
        (Some(kind), _) => return Some(BinaryFormat::Video(kind)),
        (None, _) if bytes.get(4..8) == Some(b"ftyp") => return Some(BinaryFormat::Audio("m4a")),
        _ => {}
    }

    // 2. Extension hint
    if let Some(ext) = ext_hint.map(str::to_ascii_lowercase) {
        let matched = match ext.as_str() {
            "pdf" => Some(BinaryFormat::Pdf),
            "docx" | "docm" | "dotx" => Some(BinaryFormat::Docx),
            "ppt" | "pps" => Some(BinaryFormat::Ppt),
            "pptx" | "pptm" | "ppsx" => Some(BinaryFormat::Pptx),
            "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" => Some(BinaryFormat::Spreadsheet),
            "rtf" | "doc" | "odt" => Some(BinaryFormat::RichDocument),
            "wav" => Some(BinaryFormat::Audio("wav")),
            "mp3" => Some(BinaryFormat::Audio("mp3")),
            "flac" => Some(BinaryFormat::Audio("flac")),
            "ogg" => Some(BinaryFormat::Audio("ogg")),
            "m4a" => Some(BinaryFormat::Audio("m4a")),
            "mp4" | "m4v" => Some(BinaryFormat::Video("video/mp4")),
            "webm" => Some(BinaryFormat::Video("video/webm")),
            "mov" => Some(BinaryFormat::Video("video/quicktime")),
            "aac" => Some(BinaryFormat::Audio("aac")),
            "png" => Some(BinaryFormat::Image("image/png")),
            "jpg" | "jpeg" => Some(BinaryFormat::Image("image/jpeg")),
            "gif" => Some(BinaryFormat::Image("image/gif")),
            "webp" => Some(BinaryFormat::Image("image/webp")),
            _ => None,
        };
        if matched.is_some() { return matched; }
    }

    // 3. MIME hint
    format_from_mime(mime_hint?)
}

fn format_from_mime(mime: &str) -> Option<BinaryFormat> {
    let mime = mime.split(';').next()?.trim().to_ascii_lowercase();
    match mime.as_str() {
        "application/pdf" => Some(BinaryFormat::Pdf),
        "application/docx" => Some(BinaryFormat::Docx),
        "application/vnd.ms-powerpoint" => Some(BinaryFormat::Ppt),
        "application/pptx" => Some(BinaryFormat::Pptx),
        "application/vnd.ms-excel" => Some(BinaryFormat::Spreadsheet),
        "application/rtf" | "text/rtf" | "application/msword" => Some(BinaryFormat::RichDocument),
        "image/png" => Some(BinaryFormat::Image("image/png")),
        "image/jpeg" | "image/jpg" => Some(BinaryFormat::Image("image/jpeg")),
        "image/gif" => Some(BinaryFormat::Image("image/gif")),
        "image/webp" => Some(BinaryFormat::Image("image/webp")),
        "video/mp4" => Some(BinaryFormat::Video("video/mp4")),
        "video/webm" => Some(BinaryFormat::Video("video/webm")),
        "video/quicktime" => Some(BinaryFormat::Video("video/quicktime")),
        m if m.starts_with("video/") => Some(BinaryFormat::Video("video/mp4")),
        m if m.contains("wordprocessingml.document") => Some(BinaryFormat::Docx),
        m if m.contains("presentationml.presentation") => Some(BinaryFormat::Pptx),
        m if m.contains("spreadsheetml.sheet") || m.contains("opendocument.spreadsheet") => Some(BinaryFormat::Spreadsheet),
        m if m.contains("opendocument.text") => Some(BinaryFormat::RichDocument),
        m if m.starts_with("audio/") => Some(BinaryFormat::Audio("wav")),
        _ => None,
    }
}

pub(crate) fn read_with_options(
    path: &Path, page: Option<usize>, max_rows: usize, query: &str, image: Option<usize>,
) -> Option<ToolExecutionResult> {
    let ext = path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase);
    let mut header = [0u8; 16];
    let (header_len, sniff_slice) = match crate::file_pipeline::open_regular_file_bounded(path, u64::MAX) {
        Ok((meta, mut f)) => {
            let n = f.read(&mut header).unwrap_or(0);
            let mut slice = header[..n].to_vec();
            if is_zip_magic(&header[..n]) && meta.len() <= MAX_SNIFF_READ_BYTES {
                let mut rest = Vec::new();
                if f.take(MAX_SNIFF_READ_BYTES.saturating_sub(n as u64)).read_to_end(&mut rest).is_ok() {
                    slice.extend_from_slice(&rest);
                }
            }
            (n, slice)
        }
        Err(_) => (0, Vec::new()),
    };
    let _ = header_len;

    let fmt = sniff_binary_format(&sniff_slice, ext.as_deref(), None)?;
    let search = if query.trim().is_empty() {
        None
    } else {
        match search::Search::new(query.trim()) {
            Ok(s) => Some(s),
            Err(err) => return Some(err),
        }
    };
    if image.is_some() && (search.is_some() || !matches!(fmt, BinaryFormat::Pptx | BinaryFormat::Docx | BinaryFormat::Spreadsheet)) {
        return Some(err_res("invalid_arguments", "Use image_index only for DOCX/PPTX/XLSX without query"));
    }
    Some(match fmt {
        BinaryFormat::Spreadsheet => read_spreadsheet(path, max_rows, image),
        BinaryFormat::Docx => read_office_doc(path, OfficeDocKind::Docx, None, search, image),
        BinaryFormat::Pptx => read_office_doc(path, OfficeDocKind::Pptx, page, search, image),
        BinaryFormat::Ppt => read_office_doc(path, OfficeDocKind::Ppt, page, search, None),
        BinaryFormat::RichDocument => read_office_doc(path, OfficeDocKind::RichDocument, None, search, None),
        BinaryFormat::Pdf => match search {
            Some(search) => search.pdf(path, page.unwrap_or(1)),
            None => read_pdf(path, page),
        },
        BinaryFormat::Audio(audio_ext) => read_audio(path, audio_ext),
        BinaryFormat::Image(mime) => read_image(path, mime),
        BinaryFormat::Video(mime) => read_video(path, mime),
    })
}

fn has_utf16_bom(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])
}

/// Decode only unambiguous text. Never guess a legacy encoding for binary input.
pub(crate) fn decode_document_text(bytes: &[u8]) -> Option<Cow<'_, str>> {
    let text = if has_utf16_bom(bytes) {
        let pairs = bytes[2..].chunks_exact(2);
        if !pairs.remainder().is_empty() {
            return None;
        }
        let little = bytes[0] == 0xff;
        let units = pairs.map(|p| if little { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) });
        Cow::Owned(char::decode_utf16(units).collect::<Result<String, _>>().ok()?)
    } else {
        Cow::Borrowed(std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).ok()?)
    };
    (!text.bytes().any(|b| matches!(b, 0..=8 | 14..=26 | 28..=31))).then_some(text)
}

/// Notes and tables from older programs, such as GBK files from Windows. Only names that say
/// "text" are read this way: almost any bytes are writing in some old encoding.
pub(crate) fn decode_older_text(name: &str, bytes: &[u8]) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "txt" | "text" | "md" | "markdown" | "csv" | "tsv" | "log" | "ini" | "conf" | "cfg" | "srt" | "ass" | "lrc" | "tex" | "rst" | "nfo" | "sql")
        || bytes.iter().any(|b| matches!(b, 0..=8 | 14..=26 | 28..=31))
    { return None; }
    // UTF-8 with a few damaged characters stays UTF-8.
    let utf8 = String::from_utf8_lossy(bytes);
    let (damaged, foreign) = utf8.chars().filter(|c| !c.is_ascii()).fold((0, 0), |(d, f), c| if c == '\u{fffd}' { (d + 1, f) } else { (d, f + 1) });
    if damaged * 10 < foreign { return Some(utf8.into_owned()); }
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(&bytes[..bytes.len().min(1024 * 1024)], bytes.len() <= 1024 * 1024);
    let (text, _, failed) = detector.guess(None, chardetng::Utf8Detection::Deny).decode(bytes);
    (!failed).then(|| text.into_owned())
}

// Recover individual Office parts when the main package index is damaged.
fn recover_office_parts(bytes: &[u8], format: &str, max_rows: usize) -> Option<String> {
    if !is_zip_magic(bytes) {
        let text = decode_document_text(bytes)?;
        let head = text.trim_start().chars().take(256).collect::<String>().to_ascii_lowercase();
        return (["<html", "<!doctype html", "<table"].iter().any(|p| head.starts_with(p)))
            .then(|| crate::web::extract_html_text(&text))
            .filter(|s| !s.trim().is_empty());
    }
    validate_zip_office_entries(Cursor::new(bytes), format).ok()?;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut parts: Vec<String> = zip
        .file_names()
        .filter(|name| match format {
            "spreadsheet" => slide_index_from_path(name, "xl/worksheets/sheet").is_some(),
            "pptx" => slide_index_from_path(name, "ppt/slides/slide").is_some(),
            "docx" => *name == "word/document.xml",
            _ => false,
        })
        .map(str::to_owned)
        .collect();
    parts.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));

    let mut shared = Vec::new();
    if format == "spreadsheet" {
        if let Ok(entry) = zip.by_name("xl/sharedStrings.xml") {
            let data = read_zip_entry_bounded(entry, MAX_OFFICE_XML_ENTRY_BYTES, "shared strings").ok()?;
            let mut reader = XmlReader::from_str(std::str::from_utf8(&data).ok()?);
            let (mut value, mut in_text) = (String::new(), false);
            while shared.len() < MAX_DOCUMENT_CHARS {
                match reader.read_event().ok()? {
                    Event::Start(e) if e.local_name().as_ref() == b"t" => in_text = true,
                    Event::Text(e) if in_text => value.push_str(&e.decode().ok()?),
                    Event::GeneralRef(e) if in_text => push_xml_general_ref(&mut value, &e),
                    Event::End(e) if e.local_name().as_ref() == b"t" => in_text = false,
                    Event::End(e) if e.local_name().as_ref() == b"si" => shared.push(std::mem::take(&mut value)),
                    Event::Empty(e) if e.local_name().as_ref() == b"si" => shared.push(String::new()),
                    Event::Eof => break,
                    _ => {}
                }
            }
        }
    }

    let mut out = String::new();
    for name in parts {
        let data = read_zip_entry_bounded(zip.by_name(&name).ok()?, MAX_OFFICE_XML_ENTRY_BYTES, &name).ok()?;
        let Ok(xml) = std::str::from_utf8(&data) else { continue };
        let mut reader = XmlReader::from_str(xml);
        let (mut field, mut address, mut indexed, mut first, mut rows) = (false, String::new(), false, true, 0);
        while out.len() < MAX_DOCUMENT_CHARS {
            match reader.read_event() {
                Ok(Event::Start(e)) => match e.local_name().as_ref() {
                    b"row" => {
                        rows += 1;
                        if rows > max_rows { break; }
                    }
                    b"c" => {
                        indexed = false;
                        address.clear();
                        for a in e.attributes().flatten() {
                            match a.key.as_ref() {
                                b"r" if a.value.len() <= 16 => address = String::from_utf8_lossy(&a.value).into_owned(),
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
                        let Some(s) = raw.trim().parse::<usize>().ok().and_then(|i| shared.get(i)) else { continue };
                        s.as_str()
                    } else {
                        raw.as_ref()
                    };
                    if value.trim().is_empty() { continue; }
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
        if out.len() >= MAX_DOCUMENT_CHARS { break; }
    }
    truncate_text(&mut out, MAX_DOCUMENT_CHARS);
    (!out.trim().is_empty()).then_some(out)
}

/// The merge request carries only the bounded page plan and device results.
pub fn parse_document_input(name: &str, mime: &str, bytes: &[u8], operation: Option<&str>) -> DocumentExtraction {
    match operation {
        Some("merge_pdf_pages") => pdf_pages::recover(bytes),
        None => parse_document(name, mime, bytes),
        _ => DocumentExtraction::empty("unsupported"),
    }
}

/// Shared local entry point for native clients, Web, CLI and data sources.
pub fn parse_document(name: &str, mime: &str, bytes: &[u8]) -> DocumentExtraction {
    if bytes.is_empty() || bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return DocumentExtraction::empty(if bytes.is_empty() { "empty" } else { "too_large" });
    }
    let ext = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    let content_type = mime;
    let mime = mime.split(';').next().unwrap_or_default().trim();
    let mut partial = false;
    // Default assets exclude Word headers/footers and never insert markers in real text.
    let mut body = office::Assets::default();
    let (format, content) = match sniff_binary_format(bytes, Some(&ext), Some(mime)) {
        Some(BinaryFormat::Pdf) => return extract_pdf_text_from_bytes(bytes),
        Some(BinaryFormat::Docx) => ("docx", extract_word(bytes, &mut body, MAX_DOCUMENT_CHARS).ok()),
        Some(BinaryFormat::Ppt) => ("ppt", office::legacy_slides(bytes, None).ok()),
        Some(BinaryFormat::Pptx) => ("pptx", extract_slides(bytes, None, &mut body, MAX_DOCUMENT_CHARS, &mut partial).ok()),
        Some(BinaryFormat::Spreadsheet) => ("spreadsheet", extract_spreadsheet_text_from_bytes(bytes, 500, &mut partial, &mut body).ok()),
        Some(BinaryFormat::RichDocument) => ("rich_text", extract_rich_document_text_from_bytes(name, bytes).ok()),
        Some(BinaryFormat::Image(_) | BinaryFormat::Audio(_) | BinaryFormat::Video(_)) => return DocumentExtraction::empty("media"),
        None => {
            let html = matches!(ext.as_str(), "html" | "htm" | "xhtml")
                || mime.eq_ignore_ascii_case("text/html")
                || mime.eq_ignore_ascii_case("application/xhtml+xml");
            let decoded = if html { Some(crate::web::decode_web_text(bytes, content_type)) } else { decode_document_text(bytes).or_else(|| decode_older_text(name, bytes).map(Cow::Owned)) };
            let Some(decoded) = decoded else { return DocumentExtraction::empty("unsupported") };
            if html {
                ("html", Some(crate::web::extract_html_text(&decoded)))
            } else {
                ("text", Some(decoded.into_owned()))
            }
        }
    };
    let can_list_images = !partial && content.as_ref().is_some_and(|s| s.trim().is_empty());
    let content = content.filter(|s| !s.trim().is_empty()).or_else(|| {
        if !matches!(format, "docx" | "pptx" | "spreadsheet" | "rich_text") { return None; }
        partial = true;
        recover_office_parts(bytes, format, 500)
    }).or_else(|| {
        if !can_list_images { return None; }
        let (directory, limited) = body.image_directory(bytes, format)?;
        partial = limited;
        Some(directory)
    });
    let Some(mut text) = content else {
        return DocumentExtraction { format, ..DocumentExtraction::empty("unreadable") };
    };
    let truncated = truncate_text(&mut text, MAX_DOCUMENT_CHARS) || partial;
    DocumentExtraction { format, text, truncated, ocr_pages: Vec::new(), pdf_plan: None, status: "ok" }
}

pub struct DocumentExtraction {
    pub format: &'static str,
    pub text: String,
    pub truncated: bool,
    pub status: &'static str,
    /// One-based page numbers with no selectable text, in document order.
    pub ocr_pages: Vec<u32>,
    pdf_plan: Option<pdf_pages::PdfPages>,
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
        Self { format: "unknown", pdf_plan: None, ocr_pages: Vec::new(), text: String::new(), truncated: false, status }
    }

    pub fn into_json(self) -> Value {
        let mut result = json!({
            "format": self.format, "status": self.status, "text": self.text,
            "extracted": self.status == "ok", "truncated": self.truncated, "ocr_pages": self.ocr_pages,
        });
        if let Some(plan) = self.pdf_plan {
            result["pdf_plan"] = json!(plan);
        }
        result
    }
}

pub fn extract_document_text_from_bytes(name: &str, mime: &str, bytes: &[u8]) -> Option<String> {
    let parsed = parse_document(name, mime, bytes);
    (parsed.status == "ok").then_some(parsed.text)
}

pub fn extract_docx_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    extract_word(bytes, &mut office::Assets::default(), MAX_DOCUMENT_CHARS)
}

fn extract_word(bytes: &[u8], assets: &mut office::Assets, limit: usize) -> Result<String, String> {
    let xml = read_zip_xml_entry(bytes, "docx", "word/document.xml", "word/document.xml")?;
    let tail = assets.word_parts(bytes, &xml);
    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);

    let (mut out, mut current_row_cells, mut current_cell_buf, mut current_para_buf) =
        (String::new(), Vec::<String>::new(), String::new(), String::new());
    let (mut in_cell, mut span, mut heading, mut in_text) = (false, 1usize, 0usize, false);
    let mut section = String::new();

    let mut remaining = limit + 1;
    let mut push_capped = |dst: &mut String, s: &str| {
        for ch in s.chars().take(remaining) {
            dst.push(ch);
            remaining -= 1;
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) if matches!(e.local_name().as_ref(), b"blip" | b"imagedata") => {
                if let Some(index) = assets.inline_image(&e, &section) {
                    current_para_buf.push_str(&format!("[Embedded image {index}]"));
                }
            }
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"tr" => current_row_cells.clear(),
                b"tc" => { span = 1; in_cell = true; current_cell_buf.clear(); }
                b"p" => { heading = 0; current_para_buf.clear(); }
                b"t" => in_text = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                b"pStyle" => {
                    let style = xml_attr(&e, b"val").unwrap_or_default().to_ascii_lowercase();
                    heading = match style.as_str() {
                        "title" => 1,
                        _ => style.strip_prefix("heading").and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0).min(6),
                    };
                }
                b"outlineLvl" => {
                    if let Some(level) = xml_attr(&e, b"val").and_then(|s| s.parse::<usize>().ok()) {
                        heading = if level < 9 { (level + 1).min(6) } else { 0 };
                    }
                }
                b"gridSpan" if in_cell => {
                    span = xml_attr(&e, b"val").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).clamp(1, 64);
                }
                b"tab" => current_para_buf.push('\t'),
                b"br" | b"cr" => current_para_buf.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_text => {
                if let Ok(decoded) = e.decode() {
                    let unescaped = quick_xml::escape::unescape(&decoded).map(Cow::into_owned).unwrap_or_else(|_| decoded.into_owned());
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
                            if !current_cell_buf.is_empty() { current_cell_buf.push(' '); }
                            current_cell_buf.push_str(trimmed);
                        }
                    } else if !trimmed.is_empty() {
                        if !out.is_empty() { push_capped(&mut out, "\n"); }
                        if heading > 0 {
                            section = trimmed.chars().take(96).collect();
                            push_capped(&mut out, &"#".repeat(heading));
                            push_capped(&mut out, " ");
                        }
                        push_capped(&mut out, trimmed);
                    }
                    current_para_buf.clear();
                }
                b"tc" => {
                    if current_row_cells.len() + span > 4096 {
                        return Err("Word table row exceeds column budget".into());
                    }
                    current_row_cells.push(current_cell_buf.trim().to_string());
                    current_row_cells.resize(current_row_cells.len() + span - 1, String::new());
                    current_cell_buf.clear();
                    in_cell = false;
                }
                b"tr" => {
                    if current_row_cells.iter().any(|c| !c.is_empty()) {
                        if !out.is_empty() { push_capped(&mut out, "\n"); }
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
    if let Some(description) = tail {
        push_capped(&mut out, &description);
    }
    Ok(out)
}

fn slide_index_from_path(name: &str, prefix: &str) -> Option<usize> {
    name.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()
}

fn extract_xml_paragraphs(xml: &str, require_t: bool, err_label: &str) -> Result<(String, bool), String> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let (mut out, mut para, mut in_para, mut in_text) = (String::new(), String::new(), false, false);
    let (mut row, mut cell) = (Vec::<String>::new(), None::<String>);
    // quick-xml can reach EOF inside a truncated element without an error.
    let mut depth = 0usize;
    loop {
        let event = reader.read_event();
        match &event {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            _ => {}
        }
        match event {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"tr" if require_t => row.clear(),
                b"tc" if require_t => cell = Some(String::new()),
                b"p" => { in_para = true; para.clear(); }
                b"h" if !require_t => { in_para = true; para.clear(); }
                b"t" if require_t => in_text = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if require_t && e.local_name().as_ref() == b"tc" => row.push(String::new()),
            Ok(Event::Empty(e)) if require_t && e.local_name().as_ref() == b"br" => para.push('\n'),
            Ok(Event::Text(e)) if (require_t && in_text) || (!require_t && in_para) => {
                if let Ok(t) = e.decode() { para.push_str(&t); }
            }
            Ok(Event::GeneralRef(e)) if (require_t && in_text) || (!require_t && in_para) => {
                push_xml_general_ref(&mut para, &e);
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"tc" if require_t => row.push(cell.take().unwrap_or_default()),
                b"tr" if require_t => {
                    if row.iter().any(|s| !s.is_empty()) {
                        if !out.is_empty() { out.push('\n'); }
                        out.push_str(&row.join(" | "));
                    }
                    row.clear();
                }
                b"t" if require_t => in_text = false,
                b"h" if require_t => {}
                b"p" | b"h" => {
                    in_para = false;
                    let trimmed = para.trim();
                    if !trimmed.is_empty() {
                        if let Some(value) = cell.as_mut() {
                            if !value.is_empty() { value.push(' '); }
                            value.push_str(trimmed);
                        } else {
                            if !out.is_empty() { out.push('\n'); }
                            out.push_str(trimmed);
                        }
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
    Ok((out, depth != 0))
}

fn xml_attr(e: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> Option<String> {
    let attr = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name)?;
    quick_xml::escape::unescape(std::str::from_utf8(&attr.value).ok()?).ok().map(Cow::into_owned)
}

// Resolve OPC package paths only. Never open external targets or filesystem paths.
fn package_relations(xml: &str, base: &str, kind: &str) -> Vec<(String, String)> {
    let mut reader = XmlReader::from_str(xml);
    let mut result = Vec::new();
    while let Ok(event) = reader.read_event() {
        let e = match event {
            Event::Empty(e) | Event::Start(e) if e.local_name().as_ref() == b"Relationship" => e,
            Event::Eof => break,
            _ => continue,
        };
        if xml_attr(&e, b"TargetMode").is_some_and(|s| s != "Internal")
            || xml_attr(&e, b"Type").as_deref().and_then(|s| s.rsplit('/').next()) != Some(kind)
        {
            continue;
        }
        let (Some(id), Some(target)) = (xml_attr(&e, b"Id"), xml_attr(&e, b"Target")) else { continue };
        let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { base.split('/').collect() };
        for part in target.split('/') {
            match part {
                "." | "" => {}
                ".." => if parts.pop().is_none() { parts.clear(); break; },
                _ => parts.push(part),
            }
        }
        if parts.first().copied() == base.split('/').next() && result.len() < MAX_OFFICE_ZIP_ENTRIES {
            result.push((id, parts.join("/")));
        }
    }
    result
}

fn ordered_slides(xml: &str, rels: &str, partial: &mut bool) -> Vec<Option<String>> {
    let mut targets: HashMap<_, _> = package_relations(rels, "ppt", "slide").into_iter().collect();
    let (mut order, mut reader, mut in_list) = (Vec::new(), XmlReader::from_str(xml), false);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.local_name().as_ref() == b"sldIdLst" => in_list = true,
            Ok(Event::End(e)) if e.local_name().as_ref() == b"sldIdLst" => break,
            Ok(Event::Empty(e) | Event::Start(e)) if in_list && e.local_name().as_ref() == b"sldId" => {
                let id = e.attributes().flatten().find(|a| a.key.prefix().is_some() && a.key.local_name().as_ref() == b"id");
                // Keep a hole for an unresolved relationship. Physical ZIP names do
                // not encode display order after slides have been rearranged.
                let path = id.as_ref().and_then(|a| std::str::from_utf8(&a.value).ok()).and_then(|id| targets.remove(id));
                if order.len() >= MAX_OFFICE_ZIP_ENTRIES {
                    return Vec::new();
                }
                order.push(path);
            }
            Ok(Event::Eof) | Err(_) => {
                *partial = true;
                break;
            }
            _ => {}
        }
    }
    order
}

pub fn extract_pptx_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    extract_slides(bytes, None, &mut office::Assets::default(), MAX_DOCUMENT_CHARS, &mut false)
}

fn extract_slides(
    bytes: &[u8], page: Option<usize>, assets: &mut office::Assets, limit: usize, partial: &mut bool,
) -> Result<String, String> {
    let mut archive = open_office_zip(bytes, "pptx")?;
    let mut fallback: Vec<_> = archive
        .file_names()
        .filter_map(|s| slide_index_from_path(s, "ppt/slides/slide").map(|i| (i, s.to_owned())))
        .collect();
    let mut remaining = MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES;
    let mut read_part = |name: &str| -> Result<Option<String>, String> {
        let entry = match archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let budget = remaining.min(MAX_OFFICE_XML_ENTRY_BYTES);
        let declared = entry.size();
        let data = read_zip_entry_bounded(entry, budget, name).inspect_err(|_| {
            // A CRC/decompression failure may already have consumed the entire
            // allowance. Oversized entries are rejected before any bytes are read.
            if declared <= budget { remaining -= budget; }
        })?;
        remaining -= data.len() as u64;
        String::from_utf8(data).map(Some).map_err(|e| e.to_string())
    };
    let mut slides = match (read_part("ppt/presentation.xml")?, read_part("ppt/_rels/presentation.xml.rels")?) {
        (Some(xml), Some(rels)) => ordered_slides(&xml, &rels, partial),
        _ => Vec::new(),
    };
    if slides.iter().all(Option::is_none) {
        *partial = true;
        fallback.sort_by_key(|(i, _)| *i);
        slides = fallback.into_iter().map(|(_, path)| Some(path)).collect();
    }
    if page.is_some_and(|p| p == 0 || p > slides.len()) {
        return Err(format!("Requested slide outside presentation ({} slides)", slides.len()));
    }
    let (mut sections, mut chars) = (Vec::new(), 0usize);
    let mut image_only_slide = false;
    for (i, path) in slides.iter().enumerate() {
        let position = i + 1;
        if page.is_some_and(|p| p != position) {
            continue;
        }
        let slide = (|| {
            let path = path.as_deref().ok_or_else(|| format!("Missing ppt/presentation.xml#sldIdLst/sldId[{position}]"))?;
            let xml = read_part(path)?.ok_or_else(|| format!("Missing {path}"))?;
            let (body, incomplete) = extract_xml_paragraphs(&xml, true, "presentation XML")?;
            *partial |= incomplete;
            Ok::<_, String>((path, xml, body))
        })();
        let (path, xml, mut body) = match slide {
            Ok(parts) => parts,
            Err(_) if page.is_none() => {
                *partial = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        let (dir, file) = path.rsplit_once('/').ok_or("Invalid slide path")?;
        let images_before = assets.image_count();
        let rels = read_part(&format!("{dir}/_rels/{file}.rels")).unwrap_or_else(|_| {
            *partial = true;
            None
        });
        let notes = rels.and_then(|rels| {
            body.push_str(&assets.describe(path, Some(position), &xml, &rels, |p, budget| {
                read_part(p).ok().flatten().filter(|s| s.len() as u64 <= budget)
            }));
            package_relations(&rels, dir, "notesSlide").into_iter().next().map(|(_, name)| name)
        });
        let mut has_text = !body.trim().is_empty();
        // Image-only pages must not pass as a complete text extraction.
        image_only_slide |= !has_text && assets.image_count() > images_before;
        let mut block = format!("[Slide {position}]\n{}", body.trim());
        if let Some(notes_path) = notes {
            let notes_text = read_part(&notes_path).ok().flatten()
                .and_then(|xml| extract_xml_paragraphs(&xml, true, "speaker notes").ok());
            if let Some((text, incomplete)) = notes_text {
                *partial |= incomplete;
                if !text.trim().is_empty() {
                    has_text = true;
                    block.push_str(&format!("\n[Slide {position} Notes]\n{}", text.trim()));
                }
            } else {
                *partial = true;
            }
        }
        if has_text {
            chars += block.chars().count();
            sections.push(block);
            if chars > limit { break; }
        }
    }
    if sections.is_empty() && assets.image_count() == 0 {
        return Err("No extractable slide text".into());
    }
    *partial |= image_only_slide && !sections.is_empty();
    let mut text = sections.join("\n\n");
    *partial |= truncate_text(&mut text, limit);
    Ok(text)
}

fn extract_odt_text_from_bytes(bytes: &[u8]) -> Result<String, String> {
    let xml = read_zip_xml_entry(bytes, "odt", "content.xml", "odt content.xml")?;
    let trimmed: String = extract_xml_paragraphs(&xml, false, "odt content.xml")?.0.trim().chars().take(MAX_DOCUMENT_CHARS).collect();
    if trimmed.is_empty() {
        return Err("odt does not contain extractable text".into());
    }
    Ok(trimmed)
}

fn strip_rtf_plain_text(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let (mut out, mut i, mut skip_depth, mut depth) = (String::new(), 0usize, None::<usize>, 0usize);
    while i < chars.len() {
        match chars[i] {
            '{' => {
                depth += 1;
                i += 1;
                if skip_depth.is_none() && i < chars.len() && chars[i] == '\\' {
                    let rest: String = chars[i..chars.len().min(i + 20)].iter().collect();
                    if ["\\fonttbl", "\\colortbl", "\\stylesheet", "\\info", "\\*"].iter().any(|p| rest.starts_with(p)) {
                        skip_depth = Some(depth);
                    }
                }
            }
            '}' => {
                if skip_depth == Some(depth) { skip_depth = None; }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() { break; }
                let next = chars[i];
                if matches!(next, '\\' | '{' | '}') {
                    if skip_depth.is_none() { out.push(next); }
                    i += 1;
                } else if next == '\'' && i + 2 < chars.len() {
                    let hex: String = chars[i + 1..i + 3].iter().collect();
                    if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                        if skip_depth.is_none() && (0x20..0x7f).contains(&byte) { out.push(byte as char); }
                    }
                    i += 3;
                } else {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() { i += 1; }
                    let word: String = chars[start..i].iter().collect();
                    let num_start = i;
                    if i < chars.len() && chars[i] == '-' { i += 1; }
                    while i < chars.len() && chars[i].is_ascii_digit() { i += 1; }
                    let num_str: String = chars[num_start..i].iter().collect();
                    if i < chars.len() && chars[i] == ' ' { i += 1; }
                    if skip_depth.is_none() {
                        match word.as_str() {
                            "par" | "line" => out.push('\n'),
                            "tab" => out.push('\t'),
                            "u" => {
                                if let Ok(code) = num_str.parse::<i32>() {
                                    let cp = if code < 0 { (code + 65536) as u32 } else { code as u32 };
                                    if let Some(ch) = char::from_u32(cp) { out.push(ch); }
                                }
                                if i < chars.len() && chars[i] == '?' { i += 1; }
                            }
                            _ => {}
                        }
                    }
                }
            }
            '\r' | '\n' => i += 1,
            c => {
                if skip_depth.is_none() { out.push(c); }
                i += 1;
            }
        }
    }
    out.trim().chars().take(MAX_DOCUMENT_CHARS).collect()
}

#[cfg(target_os = "macos")]
fn extract_via_macos_textutil(ext: &str, bytes: &[u8]) -> Option<String> {
    use std::io::Write;
    let suffix = if matches!(ext, "doc" | "rtf" | "odt") { ext } else { "rtf" };
    let mut tmp = tempfile::Builder::new().suffix(&format!(".{suffix}")).tempfile().ok()?;
    tmp.write_all(bytes).ok()?;
    let out = Command::new("/usr/bin/textutil").args(["-convert", "txt", "-stdout"]).arg(tmp.path()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then(|| text.chars().take(MAX_DOCUMENT_CHARS).collect())
}

fn extract_rich_document_text_from_bytes(name: &str, bytes: &[u8]) -> Result<String, String> {
    let ext = Path::new(name).extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if bytes.starts_with(office::OLE) {
        if let Ok(doc) = office_oxide::doc::DocDocument::from_reader(Cursor::new(bytes)) {
            let mut text = doc.to_markdown();
            if !text.trim().is_empty() {
                truncate_text(&mut text, MAX_DOCUMENT_CHARS + 1);
                return Ok(text);
            }
        }
    }
    if is_zip_magic(bytes) || ext == "odt" {
        match extract_odt_text_from_bytes(bytes) {
            Ok(text) => return Ok(text),
            Err(e) if e.contains("uncompressed limit") => return Err(e),
            Err(_) => {}
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(text) = extract_via_macos_textutil(&ext, bytes) {
        return Ok(text);
    }
    if bytes.starts_with(b"{\\rtf") || ext == "rtf" {
        let text = strip_rtf_plain_text(&String::from_utf8_lossy(bytes));
        if !text.is_empty() {
            return Ok(text);
        }
    }
    Err(format!("unable to extract readable text from rich document '{name}'"))
}

#[derive(Clone, Copy)]
enum OfficeDocKind {
    Docx,
    Pptx,
    Ppt,
    RichDocument,
}

fn read_office_doc(
    path: &Path, kind: OfficeDocKind, page: Option<usize>,
    search: Option<search::Search>, image: Option<usize>,
) -> ToolExecutionResult {
    let (read_err, parse_err, label, fmt) = match kind {
        OfficeDocKind::Docx => ("docx_read_error", "docx_parse_error", "docx file", "docx"),
        OfficeDocKind::Ppt => ("pptx_read_error", "pptx_parse_error", "ppt", "ppt"),
        OfficeDocKind::Pptx => ("pptx_read_error", "pptx_parse_error", "pptx", "pptx"),
        OfficeDocKind::RichDocument => ("doc_read_error", "doc_parse_error", "document", "document"),
    };
    let bytes = match read_binary_document_bytes(path, read_err, label) {
        Ok(b) => b,
        Err(err) => return err,
    };
    let mut assets = office::Assets::for_tool();
    let mut partial = false;
    let limit = if search.is_some() { MAX_OFFICE_XML_ENTRY_BYTES as usize } else { MAX_DOCUMENT_CHARS };
    let extracted = match kind {
        OfficeDocKind::Docx => extract_word(&bytes, &mut assets, limit),
        OfficeDocKind::Pptx => extract_slides(&bytes, page, &mut assets, limit, &mut partial),
        OfficeDocKind::Ppt => office::legacy_slides(&bytes, page),
        OfficeDocKind::RichDocument => {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("document");
            extract_rich_document_text_from_bytes(name, &bytes)
        }
    };
    if let Some(index) = image {
        if extracted.is_ok() {
            return assets.image(&bytes, index);
        }
    }
    let text = match extracted {
        Ok(t) if !t.trim().is_empty() => t,
        result => {
            if page.is_none() && image.is_none() && search.is_none() {
                if let Some(text) = recover_office_parts(&bytes, fmt, 500) {
                    return recovered_document(path, fmt, text);
                }
            }
            return err_res(parse_err, result.err().unwrap_or_default());
        }
    };
    if let Some(search) = search {
        let bound = if matches!(kind, OfficeDocKind::Docx | OfficeDocKind::Pptx) { limit } else { MAX_DOCUMENT_CHARS };
        return search.office(&text, fmt, partial || text.chars().count() > bound);
    }
    if partial {
        return recovered_document(path, fmt, text);
    }
    match kind {
        OfficeDocKind::Docx => {
            let (lines, char_count) = (text.lines().count(), text.chars().count());
            ToolExecutionResult::ok_structured(
                json!({"path": path.display().to_string(), "format": fmt, "sha256": sha256_hex(&bytes), "lines": lines, "chars": char_count, "content": text}),
                format!("Read DOCX {} ({lines} lines, {char_count} chars)", path.display()),
            )
        }
        OfficeDocKind::Pptx | OfficeDocKind::Ppt | OfficeDocKind::RichDocument => ToolExecutionResult::ok_structured(
            json!({"path": path.display().to_string(), "format": fmt, "chars": text.len(), "text": text}),
            format!("Extracted {} chars from {}", text.len(), path.display()),
        ),
    }
}

// Prefer a valid ToUnicode map on Type 3 fonts whose Encoding names glyphs rather than characters.
fn prepare_pdf_for_text(mut doc: lopdf::Document) -> lopdf::Document {
    let mut mapped = Vec::new();
    for (&id, object) in &doc.objects {
        let Ok(font) = object.as_dict() else { continue };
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
        if matches!(candidate.get_font_encoding(&doc), Ok(lopdf::Encoding::UnicodeMapEncoding(_))) {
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

fn extract_pdf_text_from_bytes(bytes: &[u8]) -> DocumentExtraction {
    let (mut partial, mut pages, mut count) = (false, BTreeMap::new(), 0usize);
    if let Ok(doc) = lopdf::Document::load_mem(bytes).map(prepare_pdf_for_text) {
        let ids = doc.get_pages();
        count = ids.len();
        let mut remaining = MAX_DOCUMENT_CHARS + 1;
        for (pn, id) in ids.into_iter().take(MAX_PDF_ATTACHMENT_PAGES) {
            let mut page = pdf_pages::PageText::extract(&doc, pn, id);
            partial |= truncate_text(&mut page.text, remaining);
            remaining = remaining.saturating_sub(page.text.chars().count());
            pages.insert(pn, page);
            if remaining == 0 {
                partial = true;
                break;
            }
        }
    }
    if pages.is_empty() || pages.values().any(pdf_pages::PageText::needs_fallback) {
        let tmp = std::env::temp_dir().join(format!("nola-pdf-extract-{}.pdf", nola_types::new_id()));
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
            let fallback = written.then(|| extract_pdf_pages_fallback(&tmp, 1, MAX_PDF_ATTACHMENT_PAGES)).flatten();
            let _ = fs::remove_file(&tmp);
            if let Some((total, recovered)) = fallback {
                count = count.max(total);
                for (pn, text) in recovered {
                    pages.entry(pn).or_default().repair(text);
                }
            }
        }
    }
    pdf_pages::PdfPages {
        pages: (1..=count.min(MAX_PDF_ATTACHMENT_PAGES) as u32)
            .map(|pn| pages.remove(&pn).unwrap_or_default().text)
            .collect(),
        limited: partial || count > MAX_PDF_ATTACHMENT_PAGES,
    }
    .finish()
}

fn pdf_needs_repair(text: &str) -> bool {
    text.trim().is_empty() || is_fragmented_pdf_text(text)
}

fn prefer_pdf_replacement(original: &str, candidate: &str, damaged: bool) -> bool {
    !candidate.trim().is_empty()
        && (original.trim().is_empty()
            || ((is_fragmented_pdf_text(original) || (damaged && candidate.len() >= original.len()))
                && !is_fragmented_pdf_text(candidate)))
}

/// Detect broken CJK/CIDFont glyph-run output from `lopdf` so native `PDFKit`/`pdftotext` can recover.
fn is_fragmented_pdf_text(text: &str) -> bool {
    if text.chars().any(|c| ('\u{2F00}'..='\u{2FDF}').contains(&c) || c == '\u{FFFD}') {
        return true;
    }
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.len() >= 6 && lines.iter().filter(|l| l.chars().count() <= 2).count() * 100 / lines.len() >= 40
}

fn extract_pdf_pages_fallback(path: &Path, first: usize, max_pages: usize) -> Option<(usize, Vec<(u32, String)>)> {
    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import("Foundation");
ObjC.import("PDFKit");
const env = $.NSProcessInfo.processInfo.environment;
const pdfPath = ObjC.unwrap(env.objectForKey("NOLA_PDF_PATH"));
const maxPages = parseInt(ObjC.unwrap(env.objectForKey("NOLA_PDF_MAX_PAGES")) || "50", 10);
const doc = $.PDFDocument.alloc.initWithURL($.NSURL.fileURLWithPath(pdfPath));
if (!doc || doc.isNil()) {
    JSON.stringify({ ok: false });
} else {
    const total = Number(doc.pageCount);
    const limit = Math.min(total, maxPages);
    const pages = [];
    const first = Number(ObjC.unwrap(env.objectForKey("NOLA_PDF_FIRST_PAGE")));
    let remaining = 200001;
    for (let i = first - 1; i < limit && remaining > 0; i++) {
        const page = doc.pageAtIndex(i);
        const raw = page && !page.isNil() ? ObjC.unwrap(page.string) : "";
        const text = (raw || "").trim().slice(0, remaining);
        remaining -= text.length;
        pages.push({ page: i + 1, text });
    }
    JSON.stringify({ ok: true, total_pages: total, pages });
}
"#;
        if let Ok(out) = Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", script])
            .env("NOLA_PDF_PATH", path)
            .env("NOLA_PDF_FIRST_PAGE", first.to_string())
            .env("NOLA_PDF_MAX_PAGES", max_pages.to_string())
            .output()
        {
            if out.status.success() {
                if let Ok(val) = serde_json::from_str::<Value>(String::from_utf8_lossy(&out.stdout).trim()) {
                    if val.get("ok").and_then(Value::as_bool) == Some(true) {
                        let total = val.get("total_pages").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let pages = val
                            .get("pages")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| Some((item.get("page")?.as_u64()? as u32, item.get("text")?.as_str()?.to_string())))
                                    .collect()
                            })
                            .unwrap_or_default();
                        return Some((total, pages));
                    }
                }
            }
        }
    }

    if let Ok(out) = Command::new("pdftotext")
        .args(["-f", &first.to_string(), "-l", &max_pages.to_string(), "-layout"])
        .arg(path)
        .arg("-")
        .output()
    {
        if out.status.success() {
            let full = String::from_utf8_lossy(&out.stdout);
            let pages: Vec<(u32, String)> = full
                .split('\u{000c}')
                .enumerate()
                .map(|(idx, p)| ((idx + first) as u32, p.trim().to_string()))
                .filter(|(_, t)| !t.is_empty())
                .collect();
            if !pages.is_empty() {
                let total = first - 1 + full.trim_end_matches('\u{000c}').split('\u{000c}').count();
                return Some((total, pages));
            }
        }
    }
    None
}

fn cell_address(row: u32, col: u32) -> String {
    let (mut column, mut letters) = (u64::from(col) + 1, String::new());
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
    images: Vec<Value>,
}

fn spreadsheet_preview(bytes: &[u8], max_rows: usize) -> Result<Vec<SheetPreview>, String> {
    if bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES {
        return Err("spreadsheet exceeds the document size limit".into());
    }
    if is_zip_magic(bytes) {
        validate_zip_office_entries(Cursor::new(bytes), "spreadsheet")?;
    }
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| format!("failed to open spreadsheet: {e}"))?;
    let (mut sheets, mut remaining, mut cells_left) = (Vec::<SheetPreview>::new(), MAX_DOCUMENT_CHARS, MAX_DOCUMENT_CHARS);
    for name in wb.sheet_names() {
        if remaining == 0 || cells_left == 0 {
            if let Some(last) = sheets.last_mut() { last.truncated = true; }
            break;
        }
        let mut truncated = false;
        let range = wb.worksheet_range(&name).map_err(|e| format!("{name}: {e}"))?;
        let formulas = wb.worksheet_formula(&name).ok();
        let mut bounds = range.start().zip(range.end());
        if let Some((start, end)) = formulas.as_ref().and_then(|r| r.start().zip(r.end())) {
            bounds = Some(match bounds {
                Some((a, b)) => ((a.0.min(start.0), a.1.min(start.1)), (b.0.max(end.0), b.1.max(end.1))),
                None => (start, end),
            });
        }
        let (mut rows, mut total_rows, mut total_cols) = (Vec::new(), 0, 0);
        if let Some(((r0, c0), (r1, c1))) = bounds {
            total_rows = (r1 - r0) as usize + 1;
            total_cols = (c1 - c0) as usize + 1;
            for row in (r0..=r1).take(max_rows.clamp(1, 500)) {
                if remaining == 0 || cells_left == 0 { break; }
                let mut cells = Vec::new();
                for col in c0..=c1 {
                    if remaining == 0 || cells_left == 0 { break; }
                    let pos = (row, col);
                    let mut cell = range.get_value(pos).map(ToString::to_string).unwrap_or_default();
                    if cell.is_empty() {
                        if let Some(formula) = formulas.as_ref().and_then(|f| f.get_value(pos)).filter(|v| !v.is_empty()) {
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
        sheets.push(SheetPreview { origin: bounds.map(|(start, _)| start), truncated, name, total_rows, total_cols, rows, images: Vec::new() });
    }
    Ok(sheets)
}

fn extract_spreadsheet_text_from_bytes(
    bytes: &[u8], max_rows: usize, partial: &mut bool, assets: &mut office::Assets,
) -> Result<String, String> {
    let mut out = String::new();
    let mut sheets = spreadsheet_preview(bytes, max_rows)?;
    if !sheets.iter().any(|s| s.rows.iter().flatten().any(|v| !v.trim().is_empty())) {
        assets.workbook_images(bytes, &mut sheets);
    }
    for sheet in sheets {
        *partial |= sheet.truncated;
        if !sheet.rows.iter().flatten().any(|c| !c.trim().is_empty()) {
            continue;
        }
        if !out.is_empty() { out.push('\n'); }
        out.push_str(&format!("# Sheet: {}\n", sheet.name));
        let Some((r0, c0)) = sheet.origin else { continue };
        for (r, row) in sheet.rows.into_iter().enumerate() {
            let mut first = true;
            for (c, value) in row.into_iter().enumerate() {
                if value.is_empty() { continue; }
                if !first { out.push('\t'); }
                first = false;
                out.push_str(&cell_address(r0 + r as u32, c0 + c as u32));
                out.push_str(": ");
                out.push_str(&value);
            }
            if !first { out.push('\n'); }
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

fn read_spreadsheet(path: &Path, max_rows: usize, image: Option<usize>) -> ToolExecutionResult {
    let bytes = match read_binary_document_bytes(path, "spreadsheet_read_error", "spreadsheet") {
        Ok(b) => b,
        Err(err) => return err,
    };
    let mut preview = spreadsheet_preview(&bytes, max_rows);
    let mut assets = office::Assets::for_tool();
    if let Ok(sheets) = &mut preview {
        if is_zip_magic(&bytes) {
            assets.workbook_images(&bytes, sheets);
        }
        if let Some(index) = image {
            return assets.image(&bytes, index);
        }
    }
    let sheets = match preview {
        Ok(sheets) if assets.image_count() != 0 || sheets.iter().any(|s| s.rows.iter().flatten().any(|v| !v.trim().is_empty())) => sheets,
        result => {
            if image.is_none() {
                if let Some(text) = recover_office_parts(&bytes, "spreadsheet", max_rows) {
                    return recovered_document(path, "spreadsheet", text);
                }
            }
            return err_res("spreadsheet_read_error", result.err().unwrap_or_default());
        }
    };
    let sheets_out: Vec<_> = sheets
        .iter()
        .map(|s| {
            let mut sheet = json!({
                "name": s.name, "total_rows": s.total_rows, "total_cols": s.total_cols,
                "origin": s.origin.map(|(r, c)| cell_address(r, c)), "truncated": s.truncated, "preview_rows": s.rows
            });
            if !s.images.is_empty() {
                sheet["images"] = json!(s.images);
            }
            sheet
        })
        .collect();
    ToolExecutionResult::ok_structured(
        json!({"path": path.display().to_string(), "format": "spreadsheet", "sheets": sheets_out}),
        format!("Read spreadsheet {} ({} sheets)", path.display(), sheets.len()),
    )
}

fn read_pdf(path: &Path, page: Option<usize>) -> ToolExecutionResult {
    let (first, last) = (page.unwrap_or(1), page.unwrap_or(10));
    let mut pages_text = Vec::new();
    let mut page_numbers = Vec::new();
    let total_pages = match pdf_pages::visit(path, first, last, |pn, text, _| {
        page_numbers.push(pn);
        pages_text.push(json!({"page": pn, "text": text}));
        true
    }) {
        Ok(total) => total,
        Err(err) => return err,
    };

    let total_extracted_chars: usize = pages_text
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .map(|s| s.trim().chars().count())
        .sum();
    let render_page = page
        .filter(|&p| p >= 1 && p <= total_pages)
        .or_else(|| (total_pages >= 1 && (total_pages == 1 || total_extracted_chars < 120)).then_some(1));
    let media: Vec<MediaAttachment> = render_page.and_then(|p| try_render_pdf_page_png(path, p)).into_iter().collect();

    let page_summary = match (page_numbers.first(), page_numbers.last()) {
        (Some(f), Some(l)) if f == l => format!("page {f} of {total_pages}"),
        (Some(f), Some(l)) => format!("pages {f}-{l} of {total_pages}"),
        _ => format!("{total_pages} pages"),
    };
    let mut payload = json!({
        "path": path.display().to_string(), "format": "pdf", "total_pages": total_pages,
        "extracted_pages": pages_text, "rendered_page_images": media.len()
    });
    if media.is_empty() && total_extracted_chars < 120 {
        payload["visual_hint"] = json!(
            "PDF has sparse/no embedded text and no system PDF renderer (pdftoppm/gs/pymupdf) was found. Render page(s) to PNG and call read_file on the PNG to inspect visually."
        );
    }
    ToolExecutionResult::ok_structured(payload, format!("Read PDF {} ({page_summary})", path.display())).with_media(media)
}

fn try_render_pdf_page_png(path: &Path, page: usize) -> Option<MediaAttachment> {
    #[cfg(target_os = "macos")]
    if let Some(bytes) = pdf_pages::render_png(path, page) {
        return Some(make_media_attachment("image/png", format!("page_{page}.png"), &bytes));
    }
    let prefix = std::env::temp_dir()
        .join(format!("nola-pdf-{}-p{page}", nola_types::new_id()))
        .to_string_lossy()
        .into_owned();
    let png_path = format!("{prefix}.png");
    let page_s = page.to_string();
    let run_ok = |bin: &str, pre: &[&str], post: &[&str]| {
        Command::new(bin).args(pre).arg(path).args(post).output().map(|o| o.status.success()).unwrap_or(false)
    };
    let rendered = run_ok("pdftoppm", &["-png", "-r", "144", "-f", &page_s, "-l", &page_s, "-singlefile"], &[&prefix])
        || run_ok(
            "gs",
            &[
                "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=png16m", "-r144",
                &format!("-dFirstPage={page}"), &format!("-dLastPage={page}"), &format!("-sOutputFile={png_path}"),
            ],
            &[],
        )
        || run_ok(
            "python3",
            &["-c", "import sys,fitz; d=fitz.open(sys.argv[1]); d[int(sys.argv[2])-1].get_pixmap(dpi=144).save(sys.argv[3])"],
            &[&page_s, &png_path],
        );
    if !rendered {
        return None;
    }
    let bytes = fs::read(&png_path).ok()?;
    let _ = fs::remove_file(&png_path);
    Some(make_media_attachment("image/png", format!("page_{page}.png"), &bytes))
}

fn read_audio(path: &Path, sniffed_ext: &str) -> ToolExecutionResult {
    let (_, file) = match crate::file_pipeline::open_regular_file_bounded(path, MAX_BINARY_DOCUMENT_BYTES) {
        Ok(pair) => pair,
        Err(crate::file_pipeline::BoundedReadError::TooLarge(m)) => return err_res("document_too_large", m),
        Err(e) => return err_res("audio_open_error", format!("cannot open audio file: {}", e.into_message())),
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()).or_else(|| (!sniffed_ext.is_empty()).then_some(sniffed_ext)) {
        hint.with_extension(ext);
    }
    let mut format = match symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()) {
        Ok(p) => p.format,
        Err(e) => return err_res("audio_probe_error", format!("unsupported audio format: {e}")),
    };
    let Some(track) = format.default_track() else {
        return err_res("audio_no_track", "no audio track found");
    };
    let (track_id, sample_rate, channels) = (
        track.id,
        track.codec_params.sample_rate.unwrap_or(44_100),
        track.codec_params.channels.map(|c| c.count()).unwrap_or(1),
    );
    let mut decoder = match symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()) {
        Ok(d) => d,
        Err(e) => return err_res("audio_decoder_error", format!("decoder init failed: {e}")),
    };

    const MAX_AUDIO_PACKETS: usize = 200_000;
    let (mut mono, max_samples, mut total_frames, mut packets_read) = (
        Vec::<f32>::new(),
        (sample_rate as usize).saturating_mul(10),
        0u64,
        0usize,
    );
    while packets_read < MAX_AUDIO_PACKETS {
        let Ok(packet) = format.next_packet() else { break; };
        packets_read += 1;
        if packet.track_id() != track_id { continue; }
        if let Ok(decoded) = decoder.decode(&packet) {
            total_frames += decoded.frames() as u64;
            if mono.len() < max_samples {
                let ch = decoded.spec().channels.count().max(1);
                let mut sbuf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                sbuf.copy_interleaved_ref(decoded);
                for frame in sbuf.samples().chunks(ch) {
                    if mono.len() >= max_samples { break; }
                    mono.push(frame.iter().copied().sum::<f32>() / ch as f32);
                }
            }
        }
    }

    let duration_secs = if sample_rate > 0 { total_frames as f64 / sample_rate as f64 } else { 0.0 };
    let rms = if mono.is_empty() {
        0.0
    } else {
        (mono.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / mono.len() as f64).sqrt()
    };
    let dominant_hz = if mono.len() >= 256 {
        let n = mono.len().min(4096).next_power_of_two().min(4096);
        let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
        let mut buf: Vec<Complex<f32>> = mono.iter().take(n).map(|&s| Complex::new(s, 0.0)).collect();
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
            "path": path.display().to_string(), "format": "audio", "sample_rate_hz": sample_rate,
            "channels": channels, "duration_secs": (duration_secs * 1000.0).round() / 1000.0,
            "rms_amplitude": (rms * 10_000.0).round() / 10_000.0,
            "dominant_frequency_hz": (dominant_hz * 10.0).round() / 10.0,
        }),
        format!("Analyzed audio {} ({duration_secs:.2}s, {sample_rate} Hz, {channels} ch)", path.display()),
    )
}

fn read_image(path: &Path, mime: &str) -> ToolExecutionResult {
    const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
    let (_, bytes) = match crate::file_pipeline::read_regular_file_bounded(path, MAX_IMAGE_BYTES) {
        Ok(pair) => pair,
        Err(crate::file_pipeline::BoundedReadError::TooLarge(m)) => return err_res("image_too_large", m),
        Err(e) => return err_res("image_read_error", format!("cannot read image: {}", e.into_message())),
    };
    // Parse dimensions from image headers only (zero pixel allocation, preventing decompression bombs).
    let dims = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map(|(w, h)| json!({"width": w, "height": h}))
        .unwrap_or(Value::Null);
    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("image.png").to_string();
    let att = make_media_attachment(mime, filename.clone(), &bytes);
    ToolExecutionResult::ok_structured(
        json!({"path": path.display().to_string(), "format": "image", "mime_type": mime, "bytes": bytes.len(), "dimensions": dims}),
        format!("Loaded image {filename} ({} bytes)", bytes.len()),
    )
    .with_media(vec![att])
}

fn read_video(path: &Path, mime: &str) -> ToolExecutionResult {
    const MAX_VIDEO_INLINE_BYTES: u64 = 20 * 1024 * 1024;
    let (meta, _) = match crate::file_pipeline::open_regular_file_bounded(path, u64::MAX) {
        Ok(pair) => pair,
        Err(e) => return err_res("video_read_error", format!("cannot inspect video: {}", e.into_message())),
    };
    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("video.mp4").to_string();
    let payload = json!({
        "path": path.display().to_string(),
        "format": "video",
        "mime_type": mime,
        "bytes": meta.len(),
    });
    if meta.len() <= MAX_VIDEO_INLINE_BYTES {
        if let Ok((_, bytes)) = crate::file_pipeline::read_regular_file_bounded(path, MAX_VIDEO_INLINE_BYTES) {
            let att = make_media_attachment(mime, filename.clone(), &bytes);
            return ToolExecutionResult::ok_structured(
                payload,
                format!("Loaded video {filename} ({mime}, {} bytes)", bytes.len()),
            )
            .with_media(vec![att]);
        }
    }
    ToolExecutionResult::ok_structured(
        payload,
        format!("Video file {filename} ({mime}, {} bytes; exceeds inline 20 MiB preview limit)", meta.len()),
    )
}
