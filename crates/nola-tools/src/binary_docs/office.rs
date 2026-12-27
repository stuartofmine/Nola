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

// Read only relationships actually used by the current slide or the Word body.
// A linked chart may point at an external workbook. Only its in-package cache is read.
#[derive(Default)]
pub(super) struct Assets {
    list_images: bool,
    images: Vec<String>,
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

    pub(super) fn describe(
        &mut self,
        part: &str,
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
        while let Ok(event) = reader.read_event() {
            let e = match event {
                Event::Empty(e) | Event::Start(e) => e,
                Event::Eof => break,
                _ => continue,
            };
            match e.local_name().as_ref() {
                b"blip" if self.list_images => {
                    if let Some(path) = xml_attr(&e, b"embed").and_then(|id| images.remove(&id)) {
                        if self.images.len() < MAX_OFFICE_ZIP_ENTRIES
                            && (path.starts_with("word/media/") || path.starts_with("ppt/media/"))
                        {
                            self.images.push(path);
                            out.push_str(&format!("\n[Embedded image {}]", self.images.len()));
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
        let Some(path) = self.images.get(index.saturating_sub(1)) else {
            return ToolExecutionResult::err_structured(
                "image_read_error",
                "No such embedded image",
                Some(json!({"image_count":self.images.len()})),
            );
        };
        let result = (|| -> Option<MediaAttachment> {
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
            let entry = archive.by_name(path).ok()?;
            let data = read_zip_entry_bounded(entry, 8 * 1024 * 1024, path).ok()?;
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
            if u64::from(w) * u64::from(h) > 24_000_000 {
                return None;
            }
            Some(MediaAttachment {
                mime_type: format.to_mime_type().to_string(),
                filename: format!("image-{index}.{}", format.extensions_str()[0]),
                sha256: sha256_hex(&data),
                raw_bytes_len: data.len(),
                bytes_base64: B64.encode(data),
            })
        })();
        match result {
            Some(media) => ToolExecutionResult::ok_structured(
                json!({"image_index":index,"image_count":self.images.len()}),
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
