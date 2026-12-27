// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

// Leave space for escaped JSON below the tool-output spill threshold.
const MAX_HITS: usize = 10;
const PAGE_BATCH: usize = 100;

pub(crate) struct Search {
    pattern: regex::Regex,
    hits: Vec<Value>,
}

impl Search {
    pub(crate) fn new(query: &str) -> Result<Self, ToolExecutionResult> {
        if query.len() > 512 {
            return Err(ToolExecutionResult::err_structured(
                "invalid_arguments",
                "Document query exceeds 512 bytes",
                None,
            ));
        }
        regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
            .map(|pattern| Self {
                pattern,
                hits: Vec::new(),
            })
            .map_err(|e| {
                ToolExecutionResult::err_structured("invalid_arguments", e.to_string(), None)
            })
    }

    fn visit(&mut self, text: &str, location: Value) {
        for m in self
            .pattern
            .find_iter(text)
            .take(MAX_HITS - self.hits.len())
        {
            let start = text[..m.start()]
                .char_indices()
                .rev()
                .nth(89)
                .map_or(0, |(i, _)| i);
            let end = m.end()
                + text[m.end()..]
                    .char_indices()
                    .nth(130)
                    .map_or(text.len() - m.end(), |(i, _)| i);
            self.hits
                .push(json!({"location":location,"excerpt":&text[start..end]}));
        }
    }

    pub(crate) fn office(mut self, text: &str, fmt: &str, truncated: bool) -> ToolExecutionResult {
        let mut slide = None;
        let mut page = None;
        for (i, line) in text.lines().enumerate() {
            if fmt == "attachment" {
                if let Some(n) = line
                    .strip_prefix("[Page ")
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    page = Some(n);
                }
            }
            if matches!(fmt, "ppt" | "pptx" | "attachment") {
                if let Some(id) = line
                    .strip_prefix("[Slide ")
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    slide = Some(id);
                }
            }
            if !self.pattern.is_match(line) {
                continue;
            }
            let mut location = json!({"line":i+1});
            if let Some(n) = slide {
                location["slide"] = json!(n);
            }
            if let Some(n) = page {
                location["page"] = json!(n);
            }
            self.visit(line, location);
            if self.hits.len() == MAX_HITS {
                break;
            }
        }
        let count = self.hits.len();
        ToolExecutionResult::ok_structured(
            json!({"format":fmt,"matches":self.hits,"truncated":truncated || count==MAX_HITS}),
            format!("{count} matches in {fmt}"),
        )
    }

    pub(super) fn pdf(mut self, path: &Path, first: usize) -> ToolExecutionResult {
        if let Err(e) = check_binary_document_size(path, "pdf_read_error", "pdf") {
            return e;
        }
        let doc = match lopdf::Document::load(path).map(prepare_pdf_for_text) {
            Ok(doc) => doc,
            Err(e) => {
                return ToolExecutionResult::err_structured("pdf_read_error", e.to_string(), None)
            }
        };
        let total = doc.get_pages().len();
        if first == 0 || first > total {
            return ToolExecutionResult::err_structured(
                "pdf_read_error",
                format!("Requested page {first} outside PDF ({total} pages)"),
                None,
            );
        }
        let mut unreadable = Vec::new();
        let mut last = first;
        for n in first..=total.min(first + PAGE_BATCH - 1) {
            last = n;
            let text = pdf_page_text(&doc, n as u32, &mut unreadable);
            if pdf_needs_repair(&text) && unreadable.last() != Some(&(n as u32)) {
                unreadable.push(n as u32);
            }
            self.visit(&text, json!({"page":n}));
            if self.hits.len() == MAX_HITS {
                break;
            }
        }
        let count = self.hits.len();
        ToolExecutionResult::ok_structured(
            json!({"format":"pdf","total_pages":total,"first_page":first,"last_page":last,"next_page":(last<total).then_some(last+1),"matches":self.hits,"match_limit_reached":count==MAX_HITS,"pages_needing_visual_review":unreadable}),
            format!("{count} matches on pages {first}–{last}"),
        )
    }
}

pub(crate) fn read_attachment(
    text: &str,
    args: &Value,
) -> Result<ToolExecutionResult, ToolExecutionResult> {
    let query = args["query"].as_str().unwrap_or_default().trim();
    if !query.is_empty() {
        return Ok(Search::new(query)?.office(text, "attachment", false));
    }
    let start = args["start_line"].as_u64().unwrap_or(1).max(1) as usize;
    let end = args["end_line"]
        .as_u64()
        .filter(|&n| n > 0)
        .map(|n| n as usize)
        .unwrap_or_else(|| start.saturating_add(199));
    let total = text.lines().count();
    if start > total || end < start {
        return Err(ToolExecutionResult::err_structured(
            "invalid_arguments",
            "Line range outside attachment",
            Some(json!({"total_lines":total})),
        ));
    }
    let mut chunk = String::new();
    let mut last = start;
    for (i, line) in text
        .lines()
        .enumerate()
        .skip(start - 1)
        .take(end.min(total) - start + 1)
    {
        if chunk.len() + line.len() > 10_000 && i >= start {
            break;
        }
        if i >= start {
            chunk.push('\n');
        }
        chunk.push_str(line);
        last = i + 1;
    }
    Ok(ToolExecutionResult::ok_structured(
        json!({"content":chunk,"start_line":start,"end_line":last,"total_lines":total,"next_line":(last<total).then_some(last+1)}),
        format!("Attachment lines {start}–{last}"),
    ))
}
