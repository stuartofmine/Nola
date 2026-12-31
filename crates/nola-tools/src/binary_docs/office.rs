// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use std::collections::{BTreeMap, HashMap};

pub(super) const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

pub(super) fn legacy_slides(bytes: &[u8], page: Option<usize>) -> Result<String, String> {
    use office_oxide::ppt::{PptDocument, TextType};
    let doc = PptDocument::from_reader(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if page.is_some_and(|p| p == 0 || p > doc.slides.len()) {
        return Err(format!(
            "Requested slide outside presentation ({} slides)",
            doc.slides.len()
        ));
    }
    let mut output = String::new();
    for (i, slide) in doc.slides.iter().enumerate() {
        let n = i + 1;
        if page.is_some_and(|p| p != n) {
            continue;
        }
        let mut body = Vec::new();
        let mut notes = Vec::new();
        for run in &slide.text_runs {
            let text = run.text.trim().replace(['\r', '\u{b}'], "\n");
            if !text.is_empty() {
                if run.text_type == TextType::Notes {
                    notes.push(text);
                } else {
                    body.push(text);
                }
            }
        }
        for table in &slide.tables {
            for row in &table.rows {
                body.push(
                    row.iter()
                        .map(|cell| {
                            cell.iter()
                                .map(|r| r.text.trim())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect::<Vec<_>>()
                        .join(" | "),
                );
            }
        }
        if !notes.is_empty() {
            body.push(format!("[Slide {n} Notes]\n{}", notes.join("\n")));
        }
        if !body.is_empty() {
            output.push_str(&format!("[Slide {n}]\n{}\n\n", body.join("\n")));
        }
        if output.len() > MAX_DOCUMENT_CHARS * 4 {
            break;
        }
    }
    if output.is_empty() {
        return Err("No extractable slide text".into());
    }
    truncate_text(&mut output, MAX_DOCUMENT_CHARS + 1);
    Ok(output)
}

/// Model input from an in-memory Office document. Locations are
/// display hints, not file paths. Indices start at 1 and can have gaps.
pub struct OfficeImage {
    pub image_index: usize,
    pub location: String,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
// Bound work independently of the compressed bytes ultimately sent to a model.
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_UPLOAD_IMAGES: usize = 12;
pub const MAX_UPLOAD_IMAGE_BYTES: usize = 16 * 1024 * 1024;

struct ImageSource {
    path: String,
    location: String,
}

impl ImageSource {
    fn read(
        &self,
        archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
        remaining: &mut u64,
    ) -> Option<(image::ImageFormat, Vec<u8>)> {
        let entry = archive.by_name(&self.path).ok()?;
        let budget = MAX_SOURCE_BYTES.min(*remaining);
        if entry.size() > budget {
            return None;
        }
        *remaining -= budget;
        let data = read_zip_entry_bounded(entry, budget, &self.path).ok()?;
        *remaining += budget - data.len() as u64;
        let format = image::guess_format(&data).ok()?;
        if !matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::WebP
                | image::ImageFormat::Gif
        ) {
            return None;
        }
        let (w, h) = image::ImageReader::with_format(Cursor::new(&data), format)
            .into_dimensions()
            .ok()?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 24_000_000 {
            return None;
        }
        Some((format, data))
    }
}

/// Extract referenced JPEG/PNG images in memory only. Keep the original bytes
/// when possible and make a bounded copy for oversized sources. Never fetch URLs.
/// Up to 12 images, 16 MiB total and 8 MiB each. Skips preserve source indices.
pub fn extract_office_images(
    name_or_format: &str,
    bytes: &[u8],
    max_images: usize,
    max_total_bytes: usize,
) -> Vec<OfficeImage> {
    let limit = max_images.min(MAX_UPLOAD_IMAGES);
    let available = max_total_bytes.min(MAX_UPLOAD_IMAGE_BYTES);
    if limit == 0
        || available == 0
        || bytes.len() as u64 > MAX_BINARY_DOCUMENT_BYTES
        || !is_zip_magic(bytes)
    {
        return Vec::new();
    }
    let ext = name_or_format.rsplit('.').next();
    let kind = sniff_binary_format(bytes, ext, Some(name_or_format));
    let mut assets = Assets::for_tool();
    match kind {
        Some(BinaryFormat::Docx) => {
            if extract_word(bytes, &mut assets, MAX_DOCUMENT_CHARS).is_err() {
                return Vec::new();
            }
        }
        Some(BinaryFormat::Pptx) => {
            let _ = extract_slides(bytes, None, &mut assets, MAX_DOCUMENT_CHARS, &mut false);
        }
        Some(BinaryFormat::Spreadsheet) => {
            let Ok(mut sheets) = spreadsheet_preview(bytes, 500) else {
                return Vec::new();
            };
            assets.workbook_images(bytes, &mut sheets);
        }
        _ => return Vec::new(),
    }
    assets.model_images(bytes, limit, available)
}

impl Assets {
    fn model_images(self, bytes: &[u8], limit: usize, mut available: usize) -> Vec<OfficeImage> {
        let Ok(mut archive) = open_office_zip(bytes, "office") else {
            return Vec::new();
        };
        let mut output = Vec::new();
        let mut remaining = MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES;
        let mut decoded = 0;
        for (i, source) in self.images.into_iter().enumerate() {
            if output.len() == limit || available == 0 || remaining == 0 {
                break;
            }
            let Some((format, data)) = source.read(&mut archive, &mut remaining) else {
                continue;
            };
            if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
                continue;
            }
            if decoded >= MAX_UPLOAD_IMAGES {
                break;
            }
            decoded += 1;
            let Some((format, data)) = model_image(data, format, available) else {
                continue;
            };
            available -= data.len();
            output.push(OfficeImage {
                image_index: i + 1,
                location: source.location,
                mime_type: format.to_mime_type(),
                bytes: data,
            });
        }
        output
    }
}

fn image_ref(e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let attr = if e.local_name().as_ref() == b"imagedata" {
        b"id".as_slice()
    } else {
        b"embed"
    };
    xml_attr(e, attr)
}

// Read only relationships actually used by the current document part.
// A linked chart may point at an external workbook. Only its in-package cache is read.
#[derive(Default)]
pub(super) struct Assets {
    list_images: bool,
    images: Vec<ImageSource>,
    word_inline: HashMap<String, (usize, bool)>,
    chart_bytes: u64,
}
impl Assets {
    // Embedded image IDs are meaningful only when the original file remains
    // accessible via read_file. Do not report markers as extracted user text.
    pub(super) fn for_tool() -> Self {
        Self {
            list_images: true,
            ..Self::default()
        }
    }

    pub(super) fn image_count(&self) -> usize {
        self.images.len()
    }

    fn register_image(&mut self, path: String, location: String) -> Option<usize> {
        if self.images.len() >= MAX_OFFICE_ZIP_ENTRIES
            || !["word/media/", "ppt/media/", "xl/media/"]
                .iter()
                .any(|prefix| path.starts_with(prefix))
        {
            return None;
        }
        self.images.push(ImageSource { path, location });
        Some(self.images.len())
    }

    pub(super) fn inline_image(
        &mut self,
        e: &quick_xml::events::BytesStart<'_>,
        section: &str,
    ) -> Option<usize> {
        let (index, seen) = self.word_inline.get_mut(&image_ref(e)?)?;
        // Match the first paragraph registered for this relationship, even if
        // the same image is repeated under subsequent headings.
        if !*seen && !section.is_empty() {
            self.images
                .get_mut(*index - 1)?
                .location
                .push_str(&format!(", heading {section}"));
        }
        *seen = true;
        Some(*index)
    }

    pub(super) fn describe(
        &mut self,
        part: &str,
        slide: Option<usize>,
        xml: &str,
        rels: &str,
        mut read: impl FnMut(&str, u64) -> Option<String>,
    ) -> String {
        let Some((dir, _)) = part.rsplit_once('/') else {
            return String::new();
        };
        let mut images: HashMap<_, _> = package_relations(rels, dir, "image").into_iter().collect();
        let mut charts: HashMap<_, _> = package_relations(rels, dir, "chart").into_iter().collect();
        if images.is_empty() && charts.is_empty() {
            return String::new();
        }
        let mut reader = XmlReader::from_str(xml);
        let mut out = String::new();
        let (mut page, mut paragraph) = (1usize, 0usize);
        let body_tag = match part {
            "word/document.xml" => Some(b"body".as_slice()),
            _ if slide.is_some() => Some(b"spTree".as_slice()),
            _ => None,
        };
        let mut in_body = body_tag.is_none();
        while let Ok(event) = reader.read_event() {
            let e = match event {
                Event::Start(e) if Some(e.local_name().as_ref()) == body_tag => {
                    in_body = true;
                    continue;
                }
                Event::End(e) if Some(e.local_name().as_ref()) == body_tag => {
                    in_body = false;
                    continue;
                }
                Event::Empty(e) | Event::Start(e) => e,
                Event::Eof => break,
                _ => continue,
            };
            match e.local_name().as_ref() {
                b"p" if part == "word/document.xml" => paragraph += 1,
                b"br"
                    if part == "word/document.xml"
                        && xml_attr(&e, b"type").as_deref() == Some("page") =>
                {
                    page += 1
                }
                b"blip" | b"imagedata" if in_body => {
                    let Some(id) = image_ref(&e) else { continue };
                    let Some(path) = images.remove(&id) else {
                        continue;
                    };
                    let location = match slide {
                        Some(number) => format!("Slide {number}"),
                        None if part == "word/document.xml" => {
                            format!("Word paragraph {paragraph} (explicit page {page})")
                        }
                        None if part.starts_with("word/header") => "Word header".into(),
                        None => "Word footer".into(),
                    };
                    let Some(index) = self.register_image(path, location) else {
                        continue;
                    };
                    if self.list_images {
                        if part == "word/document.xml" {
                            self.word_inline.insert(id, (index, false));
                        } else {
                            out.push_str(&format!("\n[Embedded image {index}]"));
                        }
                    }
                }
                b"chart" => {
                    let Some(path) = xml_attr(&e, b"id").and_then(|id| charts.remove(&id)) else {
                        continue;
                    };
                    if !(path.starts_with("word/charts/") || path.starts_with("ppt/charts/")) {
                        continue;
                    }
                    let remaining = MAX_OFFICE_XML_ENTRY_BYTES - self.chart_bytes;
                    if remaining == 0 {
                        continue;
                    }
                    if let Some(cache) = read(&path, remaining) {
                        self.chart_bytes += cache.len() as u64;
                        out.push_str(&chart_series(&cache));
                    }
                }
                _ => {}
            }
            if out.len() > MAX_DOCUMENT_CHARS {
                break;
            }
        }
        out
    }

    pub(super) fn image(&self, bytes: &[u8], index: usize) -> ToolExecutionResult {
        let Some(source) = index.checked_sub(1).and_then(|i| self.images.get(i)) else {
            return ToolExecutionResult::err_structured(
                "image_read_error",
                "No such embedded image",
                Some(json!({"image_count":self.images.len()})),
            );
        };
        let result = (|| -> Option<MediaAttachment> {
            let mut archive = open_office_zip(bytes, "office").ok()?;
            let mut remaining = MAX_SOURCE_BYTES;
            let (format, data) = source.read(&mut archive, &mut remaining)?;
            let (format, data) = if data.len() > MAX_IMAGE_BYTES {
                model_image(data, format, MAX_IMAGE_BYTES)?
            } else {
                (format, data)
            };
            Some(make_media_attachment(
                format.to_mime_type(),
                format!("image-{index}.{}", format.extensions_str()[0]),
                &data,
            ))
        })();
        match result {
            Some(media) => ToolExecutionResult::ok_structured(
                json!({"image_index":index,"image_count":self.images.len(),"location":source.location}),
                format!("Embedded image {index}"),
            )
            .with_media(vec![media]),
            None => ToolExecutionResult::err_structured(
                "image_read_error",
                "Embedded image is missing, unsupported or too large",
                None,
            ),
        }
    }
}

// Pair category and value by point index. Sparse series must not shift later values.
fn chart_series(xml: &str) -> String {
    let mut reader = XmlReader::from_str(xml);
    let mut series = false;
    let mut field = 0;
    let mut index = None;
    let mut value = false;
    let mut title = String::new();
    let mut points: BTreeMap<u32, [String; 2]> = BTreeMap::new();
    let mut result = String::new();
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(e) => match e.local_name().as_ref() {
                b"ser" => {
                    series = true;
                    title.clear();
                    points.clear();
                }
                b"tx" if series => field = 1,
                b"cat" | b"xVal" if series => field = 2,
                b"val" | b"yVal" if series => field = 3,
                b"pt" => index = xml_attr(&e, b"idx").and_then(|s| s.parse().ok()),
                b"v" if field > 0 => value = true,
                _ => {}
            },
            Event::Text(_) | Event::GeneralRef(_) if value => {
                let dst = if field == 1 {
                    &mut title
                } else if let Some(i) = index {
                    if points.len() >= 4096 && !points.contains_key(&i) {
                        continue;
                    }
                    &mut points.entry(i).or_default()[field - 2]
                } else {
                    continue;
                };
                if let Event::Text(t) = event {
                    if let Ok(s) = t.decode() {
                        dst.push_str(&s);
                    }
                } else if let Event::GeneralRef(r) = event {
                    push_xml_general_ref(dst, &r);
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"v" => value = false,
                b"pt" => index = None,
                b"tx" | b"cat" | b"xVal" | b"val" | b"yVal" => {
                    field = 0;
                    value = false;
                }
                b"ser" => {
                    series = false;
                    if !points.is_empty() {
                        result.push_str(&format!("\n[Chart series: {title}]"));
                        for (i, [category, v]) in &points {
                            result.push_str(&format!("\n{i} | {category} | {v}"));
                            if result.len() > MAX_DOCUMENT_CHARS {
                                return result;
                            }
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    result
}

// Walk OPC links in document order. Never enumerate media folders: unused files
// can survive editing and do not belong in a model request.
struct Parts<'a> {
    archive: zip::ZipArchive<Cursor<&'a [u8]>>,
    remaining: u64,
}

impl<'a> Parts<'a> {
    fn open(bytes: &'a [u8], used: usize) -> Option<Self> {
        Some(Self {
            archive: open_office_zip(bytes, "office").ok()?,
            remaining: MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES.checked_sub(used as u64)?,
        })
    }

    fn read(&mut self, path: &str, limit: u64) -> Option<String> {
        let entry = self.archive.by_name(path).ok()?;
        let budget = limit.min(MAX_OFFICE_XML_ENTRY_BYTES).min(self.remaining);
        if entry.size() > budget {
            return None;
        }
        // Debit before reading: a broken CRC must not allow unbounded retries.
        self.remaining -= budget;
        let bytes = read_zip_entry_bounded(entry, budget, path).ok()?;
        self.remaining += budget - bytes.len() as u64;
        String::from_utf8(bytes).ok()
    }

    fn rels(&mut self, part: &str) -> Option<String> {
        let (dir, file) = part.rsplit_once('/')?;
        self.read(
            &format!("{dir}/_rels/{file}.rels"),
            MAX_OFFICE_XML_ENTRY_BYTES,
        )
    }
}

fn linked_parts(xml: &str, rels: &str, dir: &str, tag: &[u8], kind: &str) -> Vec<(String, String)> {
    let mut paths: HashMap<_, _> = package_relations(rels, dir, kind).into_iter().collect();
    let mut reader = XmlReader::from_str(xml);
    let mut links = Vec::new();
    while !paths.is_empty() {
        match reader.read_event() {
            Ok(Event::Empty(e) | Event::Start(e)) if e.local_name().as_ref() == tag => {
                if let Some(path) = xml_attr(&e, b"id").and_then(|id| paths.remove(&id)) {
                    links.push((xml_attr(&e, b"name").unwrap_or_default(), path));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    links
}

impl Assets {
    pub(super) fn word_parts(&mut self, bytes: &[u8], xml: &str) -> Option<String> {
        let mut parts = Parts::open(bytes, xml.len())?;
        let rels = parts.rels("word/document.xml")?;
        let mut tail = self.describe("word/document.xml", None, xml, &rels, |p, limit| {
            parts.read(p, limit)
        });
        if self.list_images {
            // Preserve existing body image numbers, even when sections reuse a header.
            for kind in ["header", "footer"] {
                let tag = format!("{kind}Reference");
                for (_, path) in linked_parts(xml, &rels, "word", tag.as_bytes(), kind) {
                    let Some(links) = parts.rels(&path) else {
                        continue;
                    };
                    let Some(content) = parts.read(&path, MAX_OFFICE_XML_ENTRY_BYTES) else {
                        continue;
                    };
                    let images = self.describe(&path, None, &content, &links, |_, _| None);
                    if !images.is_empty() {
                        tail.push_str(&format!("\n[{path}]{images}"));
                    }
                }
            }
        }
        Some(tail)
    }

    pub(super) fn workbook_images(&mut self, bytes: &[u8], sheets: &mut [SheetPreview]) {
        let Some(mut parts) = Parts::open(bytes, 0) else {
            return;
        };
        let Some(rels) = parts.rels("xl/workbook.xml") else {
            return;
        };
        let Some(xml) = parts.read("xl/workbook.xml", MAX_OFFICE_XML_ENTRY_BYTES) else {
            return;
        };
        let mut paths: HashMap<_, _> = linked_parts(&xml, &rels, "xl", b"sheet", "worksheet")
            .into_iter()
            .collect();
        for sheet in sheets {
            let Some(path) = paths.remove(&sheet.name) else {
                continue;
            };
            let Some(rels) = parts.rels(&path) else {
                continue;
            };
            let Some(xml) = parts.read(&path, MAX_OFFICE_XML_ENTRY_BYTES) else {
                continue;
            };
            let Some((dir, _)) = path.rsplit_once('/') else {
                continue;
            };
            for (_, drawing) in linked_parts(&xml, &rels, dir, b"drawing", "drawing") {
                let Some(links) = parts.rels(&drawing) else {
                    continue;
                };
                let Some(content) = parts.read(&drawing, MAX_OFFICE_XML_ENTRY_BYTES) else {
                    continue;
                };
                let Some((dir, _)) = drawing.rsplit_once('/') else {
                    continue;
                };
                self.sheet_drawing(sheet, &content, &links, dir);
            }
        }
    }

    fn sheet_drawing(&mut self, sheet: &mut SheetPreview, xml: &str, rels: &str, dir: &str) {
        let mut paths: HashMap<_, _> = package_relations(rels, dir, "image").into_iter().collect();
        let mut reader = XmlReader::from_str(xml);
        let (mut from, mut row, mut col) = (false, None, None);
        let mut anchored = false;
        while !paths.is_empty() {
            match reader.read_event() {
                Ok(Event::Start(e))
                    if matches!(
                        e.local_name().as_ref(),
                        b"oneCellAnchor" | b"twoCellAnchor" | b"absoluteAnchor"
                    ) =>
                {
                    anchored = true
                }
                Ok(Event::Start(e)) if e.local_name().as_ref() == b"from" => from = true,
                Ok(Event::End(e)) if e.local_name().as_ref() == b"from" => from = false,
                Ok(Event::Start(e)) if from => {
                    let value = reader
                        .read_text(e.name())
                        .ok()
                        .and_then(|text| text.decode().ok()?.trim().parse::<u32>().ok());
                    match e.local_name().as_ref() {
                        b"row" => row = value,
                        b"col" => col = value,
                        _ => {}
                    }
                }
                Ok(Event::Empty(e) | Event::Start(e))
                    if anchored && e.local_name().as_ref() == b"blip" =>
                {
                    let Some(path) = image_ref(&e).and_then(|id| paths.remove(&id)) else {
                        continue;
                    };
                    let cell = row.zip(col).map(|(r, c)| cell_address(r, c));
                    let name: String = sheet
                        .name
                        .chars()
                        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
                        .take(31)
                        .collect();
                    let location = match &cell {
                        Some(cell) => format!("Sheet {name}!{cell}"),
                        None => format!("Sheet {name}"),
                    };
                    let Some(index) = self.register_image(path, location) else {
                        break;
                    };
                    // The preview limit must not make an image-only workbook
                    // look like it has lost cell text during attachment parsing.
                    if !self.list_images {
                        continue;
                    }
                    if index <= 128 {
                        let mut marker = json!({"image_index":index});
                        if let Some(cell) = cell {
                            marker["cell"] = json!(cell);
                        }
                        sheet.images.push(marker);
                    } else {
                        sheet.truncated = true;
                    }
                }
                Ok(Event::End(e))
                    if matches!(
                        e.local_name().as_ref(),
                        b"oneCellAnchor" | b"twoCellAnchor" | b"absoluteAnchor"
                    ) =>
                {
                    anchored = false;
                    (row, col) = (None, None);
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
}

// A fallback directory must not promote an incomplete document or an image
// whose dimensions happen to be readable but whose pixel data is corrupt.
fn intact_package(bytes: &[u8], format: &str) -> Option<()> {
    let main = match format {
        "docx" => "word/document.xml",
        "pptx" => "ppt/presentation.xml",
        "spreadsheet" => "xl/workbook.xml",
        _ => return None,
    };
    let mut archive = open_office_zip(bytes, format).ok()?;
    let mut remaining = MAX_OFFICE_TOTAL_DECOMPRESSED_BYTES;
    let (mut types, mut linked, mut found) = (false, false, false);
    for i in 0..archive.len() {
        let entry = archive.by_index(i).ok()?;
        let name = entry.name().to_owned();
        if entry.size() > MAX_OFFICE_XML_ENTRY_BYTES {
            return None;
        }
        remaining = remaining.checked_sub(entry.size())?;
        if !name.ends_with(".xml") && !name.ends_with(".rels") {
            continue;
        }
        let size = entry.size();
        let data = read_zip_entry_bounded(entry, size, &name).ok()?;
        let mut reader = XmlReader::from_str(std::str::from_utf8(&data).ok()?);
        let (mut depth, mut root) = (0usize, false);
        loop {
            let event = reader.read_event().ok()?;
            match &event {
                Event::Start(e) | Event::Empty(e) => {
                    if depth == 0 {
                        if root {
                            return None;
                        }
                        root = true;
                        let tag = e.local_name();
                        if name == "[Content_Types].xml" {
                            types = tag.as_ref() == b"Types";
                        }
                        if name == main {
                            found = matches!(
                                (format, tag.as_ref()),
                                ("docx", b"document")
                                    | ("pptx", b"presentation")
                                    | ("spreadsheet", b"workbook")
                            );
                        }
                    }
                    if name == "_rels/.rels"
                        && depth == 1
                        && e.local_name().as_ref() == b"Relationship"
                        && xml_attr(e, b"Type").is_some_and(|s| s.ends_with("/officeDocument"))
                        && xml_attr(e, b"TargetMode").is_none_or(|s| s == "Internal")
                        && xml_attr(e, b"Target").is_some_and(|s| s.trim_start_matches('/') == main)
                    {
                        linked = true;
                    }
                    if matches!(event, Event::Start(_)) {
                        depth += 1;
                    }
                }
                Event::End(_) => depth = depth.checked_sub(1)?,
                Event::Eof if root && depth == 0 => break,
                Event::Eof | Event::DocType(_) => return None,
                _ => {}
            }
        }
    }
    (found && types && linked).then_some(())
}

fn model_image(
    data: Vec<u8>,
    format: image::ImageFormat,
    available: usize,
) -> Option<(image::ImageFormat, Vec<u8>)> {
    let end: &[u8] = match format {
        image::ImageFormat::Png => b"IEND\xaeB\x60\x82",
        image::ImageFormat::Jpeg => b"\xff\xd9",
        _ => return None,
    };
    if !data.ends_with(end) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(&data), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let budget = available.min(MAX_IMAGE_BYTES);
    if data.len() <= budget {
        return Some((format, data));
    }
    drop(data);
    let image = if image.width().max(image.height()) > 2048 {
        image.thumbnail(2048, 2048)
    } else {
        image
    };
    // Flatten transparency on white so black text on a transparent slide stays readable.
    let rgb = if image.color().has_alpha() {
        let mut white =
            image::RgbaImage::from_pixel(image.width(), image.height(), image::Rgba([255; 4]));
        image::imageops::overlay(&mut white, &image.into_rgba8(), 0, 0);
        image::DynamicImage::ImageRgba8(white).into_rgb8()
    } else {
        image.into_rgb8()
    };
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88)
        .encode_image(&rgb)
        .ok()?;
    (bytes.len() <= budget).then_some((image::ImageFormat::Jpeg, bytes))
}

impl Assets {
    pub(super) fn image_directory(self, bytes: &[u8], format: &str) -> Option<(String, bool)> {
        if self.images.is_empty() {
            return None;
        }
        intact_package(bytes, format)?;
        let total = self.images.len();
        let images = self.model_images(bytes, MAX_UPLOAD_IMAGES, MAX_UPLOAD_IMAGE_BYTES);
        if images.is_empty() {
            return None;
        }
        let mut directory = String::new();
        for image in &images {
            if !directory.is_empty() {
                directory.push('\n');
            }
            directory.push_str(&format!(
                "[Embedded image {}] {}",
                image.image_index, image.location
            ));
        }
        Some((directory, images.len() < total))
    }
}
