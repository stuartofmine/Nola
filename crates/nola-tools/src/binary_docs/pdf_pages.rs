// SPDX-License-Identifier: AGPL-3.0-only
//! The initial PDF read and device-assisted recovery use the same page order,
//! character budget and completeness rules. Never infer page boundaries from prose.
use super::{truncate_text, DocumentExtraction, MAX_DOCUMENT_CHARS, MAX_PDF_ATTACHMENT_PAGES};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct PdfPages {
    pub pages: Vec<String>,
    pub limited: bool,
}

#[derive(Deserialize)]
struct Supplement {
    page: usize,
    text: String,
}

#[derive(Deserialize)]
struct Recovery {
    plan: PdfPages,
    supplements: Vec<Supplement>,
}

pub(super) fn recover(data: &[u8]) -> DocumentExtraction {
    // Escaped Unicode and both the original and repaired page text fit here.
    if data.len() > MAX_DOCUMENT_CHARS * 16 {
        return DocumentExtraction::empty("too_large");
    }
    let Ok(Recovery {
        mut plan,
        supplements,
    }) = serde_json::from_slice(data)
    else {
        return DocumentExtraction::empty("unreadable");
    };
    if plan.pages.is_empty()
        || plan.pages.len() > MAX_PDF_ATTACHMENT_PAGES
        || supplements.len() > MAX_PDF_ATTACHMENT_PAGES
    {
        return DocumentExtraction::empty("unreadable");
    }
    for item in supplements {
        let Some(slot) = item.page.checked_sub(1).and_then(|i| plan.pages.get_mut(i)) else {
            return DocumentExtraction::empty("unreadable");
        };
        if slot.trim().is_empty() && !item.text.trim().is_empty() {
            *slot = item.text;
        }
    }
    plan.finish()
}

impl PdfPages {
    pub fn finish(mut self) -> DocumentExtraction {
        let mut text = String::new();
        let mut missing = Vec::new();
        let mut remaining = MAX_DOCUMENT_CHARS;
        let mut retained = 0;
        for (index, page) in self.pages.iter_mut().enumerate() {
            let number = index + 1;
            if page.trim().is_empty() {
                page.clear();
                missing.push(number as u32);
                retained = number;
                continue;
            }
            let separator = if text.is_empty() { "" } else { "\n\n" };
            let header = format!("{separator}[Page {number}]\n");
            if remaining <= header.len() {
                self.limited = true;
                break;
            }
            remaining -= header.len();
            *page = page.trim().to_owned();
            let clipped = truncate_text(page, remaining);
            remaining -= page.chars().count();
            text.push_str(&header);
            text.push_str(page);
            retained = number;
            if clipped {
                self.limited = true;
                break;
            }
        }
        self.pages.truncate(retained);
        DocumentExtraction {
            format: "pdf",
            status: if text.is_empty() { "unreadable" } else { "ok" },
            text,
            truncated: self.limited || !missing.is_empty(),
            pdf_plan: (!missing.is_empty()).then_some(self),
            ocr_pages: missing,
        }
    }
}

// lopdf extracts text operators on the page itself, not the content drawn by
// Form XObjects. Even a nonempty page may consist of a footer and a placed PDF.
fn contains_form(doc: &lopdf::Document, id: lopdf::ObjectId) -> bool {
    let Ok((direct, inherited)) = doc.get_page_resources(id) else {
        return false;
    };
    direct
        .into_iter()
        .chain(
            inherited
                .into_iter()
                .filter_map(|id| doc.get_dictionary(id).ok()),
        )
        .filter_map(|resources| doc.get_dict_in_dict(resources, b"XObject").ok())
        .any(|objects| {
            objects.iter().any(|(_, object)| {
                doc.dereference(object)
                    .and_then(|(_, obj)| obj.as_stream())
                    .and_then(|stream| stream.dict.get(b"Subtype"))
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|name| name == b"Form")
            })
        })
}

#[derive(Default)]
pub(super) struct PageText {
    pub text: String,
    damaged: bool,
    form: bool,
}

impl PageText {
    pub fn extract(doc: &lopdf::Document, page: u32, id: lopdf::ObjectId) -> Self {
        let chunks = doc.extract_text_chunks(&[page]);
        Self {
            damaged: chunks.iter().any(Result::is_err),
            text: chunks.into_iter().flatten().collect(),
            form: contains_form(doc, id),
        }
    }

    pub fn needs_fallback(&self) -> bool {
        self.damaged || self.form || super::pdf_needs_repair(&self.text)
    }

    pub fn repair(&mut self, candidate: String) {
        if super::prefer_pdf_replacement(&self.text, &candidate, self.damaged || self.form) {
            self.text = candidate;
            self.damaged = false;
        }
        self.form = false;
    }
}

// Search and normal reads must see the same selectable text. Stream the primary
// pages and run the bounded native fallback at most once for the remaining range.
pub(super) fn visit(
    path: &std::path::Path,
    first: usize,
    last: usize,
    mut visit_page: impl FnMut(usize, &str, bool) -> bool,
) -> Result<usize, nola_types::ToolExecutionResult> {
    use super::{
        check_binary_document_size, err_res, extract_pdf_pages_fallback, prepare_pdf_for_text,
    };
    use std::collections::BTreeMap;

    check_binary_document_size(path, "pdf_read_error", "pdf")?;
    let mut fallback = None;
    let (doc, mut total) = match lopdf::Document::load(path).map(prepare_pdf_for_text) {
        Ok(doc) => {
            let ids = doc.get_pages();
            let count = ids.len();
            (Some((doc, ids)), count)
        }
        Err(error) => {
            let (count, pages) =
                extract_pdf_pages_fallback(path, first, last).ok_or_else(|| {
                    err_res("pdf_read_error", format!("failed to parse PDF: {error}"))
                })?;
            fallback = Some(pages.into_iter().collect::<BTreeMap<_, _>>());
            (None, count)
        }
    };
    if first == 0 || first > total {
        return Err(err_res(
            "pdf_read_error",
            format!("Requested page {first} outside PDF ({total} pages)"),
        ));
    }
    for n in first..=last.min(total) {
        let pn = n as u32;
        let mut page = doc
            .as_ref()
            .and_then(|(doc, ids)| ids.get(&pn).map(|&id| PageText::extract(doc, pn, id)))
            .unwrap_or_default();
        if page.needs_fallback() {
            let pages = fallback.get_or_insert_with(|| {
                if let Some((count, pages)) = extract_pdf_pages_fallback(path, n, last) {
                    total = total.max(count);
                    pages.into_iter().collect()
                } else {
                    BTreeMap::new()
                }
            });
            if let Some(text) = pages.remove(&pn) {
                page.repair(text);
            }
        }
        if !visit_page(n, page.text.trim(), page.needs_fallback()) {
            break;
        }
    }
    Ok(total)
}

// GUI hosts may have only the system PATH. PDFKit can render the requested
// crop box without third-party binaries or a temporary image on disk.
#[cfg(target_os = "macos")]
pub(super) fn render_png(path: &std::path::Path, page: usize) -> Option<Vec<u8>> {
    const SCRIPT: &str = r#"
ObjC.import("AppKit");
ObjC.import("PDFKit");
const env = $.NSProcessInfo.processInfo.environment;
const url = $.NSURL.fileURLWithPath(env.objectForKey("NOLA_PDF_PATH"));
const doc = $.PDFDocument.alloc.initWithURL(url);
const index = Number(ObjC.unwrap(env.objectForKey("NOLA_PDF_PAGE"))) - 1;
if (doc && !doc.isNil() && index >= 0 && index < Number(doc.pageCount)) {
    const page = doc.pageAtIndex(index);
    const box = 1; // kPDFDisplayBoxCropBox
    const size = page.boundsForBox(box).size;
    const scale = Math.min(2, 1800 / Math.max(size.width, size.height));
    if (size.width > 0 && size.height > 0 && scale > 0) {
        const image = page.thumbnailOfSizeForBox($.NSMakeSize(size.width * scale, size.height * scale), box);
        const bitmap = $.NSBitmapImageRep.imageRepWithData(image.TIFFRepresentation);
        const png = bitmap.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $({}));
        if (png && !png.isNil() && png.length <= 8388608) {
            $.NSFileHandle.fileHandleWithStandardOutput.writeData(png);
        }
    }
}
"#;
    let output = std::process::Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", SCRIPT])
        .env("NOLA_PDF_PATH", path)
        .env("NOLA_PDF_PAGE", page.to_string())
        .output()
        .ok()?;
    (output.status.success() && output.stdout.starts_with(b"\x89PNG\r\n\x1a\n"))
        .then_some(output.stdout)
}
