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
