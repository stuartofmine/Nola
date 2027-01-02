---
name: excel-workbook-authoring
description: Create or edit reliable, editable Excel workbooks (.xlsx) with structured tables, formulas, validation, charts, and documented assumptions. Use when the requested deliverable is an Excel workbook; do not use merely because source data happens to be tabular.
---

# Create Excel Workbook

## Nola runtime contract

- `skill_load` returned these instructions together with `manifest`, `workspace_root` and `base_directory`. The scripts and references of this Skill lie in `base_directory`. Check the tools and programs that `manifest` names before expensive work.
- All files come with Nola. Never download a replacement Skill, run a package installer, or silently substitute an unavailable tool.
- Remove disposable helper files before the final validation. The workbook JSON specification is validation provenance, not a disposable helper: keep it through completion. After the last successful validation, do not mutate the workspace again; report the validated artifact directly.
- Keep tool results, user-visible progress, and final claims distinct. A draft, preview, local artifact, or advisory report is not evidence of an external write.

## Skill coordination

- Use `analyze-data` for nontrivial statistical or data-quality reasoning, then consume its verified tables. Do not duplicate analytical calculations while laying out the workbook.
- Load only the smallest set of Skills needed. Pass verified artifacts, identifiers, source anchors, and unresolved constraints across a handoff; do not replay the same discovery or computation.


## Activation boundary

Use this workflow for a requested `.xlsx` deliverable or an explicit workbook edit. Preserve original workbooks and unrelated sheets, formulas, names, styles, and metadata unless the user requests changes. Never overwrite the source file without explicit approval.

## Operating modes

- **Model**: build a calculation, forecast, budget, tracker, or scenario workbook.
- **Report**: present cleaned data, pivots, summaries, and charts for a defined audience.
- **Template**: create reusable input sheets with instructions and validation.
- **Edit**: make scoped changes while preserving formulas, references, and workbook behavior.

## Readiness

- Define the grain, units, currency, timezone, reporting period, business rules, expected inputs, and authoritative totals.
- Inspect source files for schemas, row counts, missing values, duplicates, formulas, merged cells, named ranges, hidden sheets, and external links.
- For new workbooks use the bundled standard-library generator when the fields below meet the request. Write the spec into the workspace with `write_file`, as JSON text in `content`. Run `python3 "<base_directory>/scripts/create_workbook.py" --spec "<spec>.json" --output "<book>.xlsx"` from the workspace, with the actual paths.
- For existing files, pivots, complex formulas, protected cells or input validation, use a compatible available editor. Check that it preserves those features. Do not install packages or replace an existing workbook with a flattened export.
- Resolve ambiguous denominators, fiscal periods, conversion rates and conflicting totals before calculating.

## Design around a question

Start with the comparison or decision. Keep the sheet useful on a laptop and on paper. Use short precise headers with units, one record per row, a visible reporting period and an identifiable source. Separate raw inputs, calculations and conclusions into named sheets only if that makes the work easier to follow. Preserve missing data as `null` where appropriate. Use real numeric values with formats. Do not turn missing observations into zeroes.

Illustrative spec for a weighted total

```json
{"title":"Transfers","sheets":[{"name":"Weekdays","columns":["Day","Riders","Transfers","Share"],
 "formats":["general","integer","integer","percent"],
 "rows":[["Mon",35,11,"=C2/B2"],["Tue",37,13,"=C3/B3"],["Total","=SUM(B2:B3)","=SUM(C2:C3)","=C4/B4"]],
 "total_rows":[4],"charts":[{"type":"column","title":"Transfers per day (people)","categories":"A2:A3","series":[{"name":"Transfers","values":"C2:C3"}],"description":"Tuesday had two more transfers than Monday."}]}]}
```

- Each named sheet needs `columns` and rectangular `rows`. Optional `formats` supplies one of `general`, `integer`, `decimal`, `percent`, `date`, `time`, `cny`, `usd` or `eur` per column. Percentages are fractions. Dates use Excel serial numbers and time uses a fraction of one day. `total_rows` uses Excel row numbers including the header at 1. A final explicit total stays outside filters.
- Strings starting with `=` become native formulas. Use only trusted same-sheet cell references, arithmetic (+ - * /), parentheses and rectangular `SUM(A2:A9)` in this generator. Never turn untrusted imported text into formulas. Compute rates from the underlying totals. Check denominators and units before writing.
- Use `column` or `bar` for categorical comparisons and `line` for ordered trends. Cite source and period in the sheet. Supply same-length one-dimensional ranges for categories and each numeric series. Exclude totals. Use a descriptive title including units and a concise `description` of the relationship. Avoid a legend for one series.
- Omit `anchor` for automatic placement below the data. An explicit cell address must leave the chart rectangle clear of the table and other charts. Use a simple grid and a single emphasis color for totals. Never encode meaning in color alone.

## Progress contract

Publish stage changes only: profiling inputs, designing the workbook, writing formulas, building visuals, recalculating, and validating. Let the tool trace carry file-level details without flooding the conversation.

## Workflow

1. Write a workbook specification listing sheets, table grain, columns, formulas, validations, named ranges, charts, and reconciliation totals.
2. Normalize source data into clean tabular regions with one header row, stable types, no decorative merged cells, and explicit missing-value handling.
3. Build formulas from cells or named ranges instead of embedding unexplained constants. Document assumptions beside inputs.
4. Add validation lists, bounds, conditional formatting, filters, freeze panes, and protected formula regions where appropriate.
5. Create charts only when they answer a question. Use clear titles, units, source ranges, accessible colors, and restrained series counts.
6. Save to a new filename, request recalculation from a compatible spreadsheet engine if available, reopen the Open XML package, and validate.

## Validation gate

- Validate the `.xlsx` package, sheet order, expected tables, used ranges, formulas, named ranges, validations, hyperlinks, filters, and charts.
- Reconcile source and output row counts, totals, dates, units, and a sample of transformed records.
- Scan formulas for `#REF!`, `#DIV/0!`, `#VALUE!`, unintended blanks, stale external links, circular references, and inconsistent copied ranges.
- Because authoring libraries may not calculate formulas, distinguish formula integrity from recalculation. If no calculation engine is available, report that cached results were not independently refreshed.
- Inspect representative rendered sheets for clipped headers, unreadable widths, hidden data, chart overlap, and print-area problems.
- Verify direct arithmetic and aggregate formulas both display cached values before Excel performs its own recalculation.

- Finish generated workbooks with `python3 "<base_directory>/scripts/create_workbook.py" --validate-only --output "<book>.xlsx"`. Check the sheet, formula and chart counts against the plan. Retain the JSON for audit. Return the validated artifact directly.

## Completion contract

Report workbook structure, input and formula conventions, reconciliations, recalculation status, known limitations, and the final absolute file path. Never claim completion unless the workbook exists and reopens successfully.

## Safety and quality rules

- Never overwrite an existing workbook without explicit approval.
- Never hide unexplained constants, silently discard rows, or present estimates as observed values.
- Preserve raw source data or a traceable import path. Do not embed credentials or sensitive source locations.
- Keep formulas editable and the main outputs understandable without reverse-engineering the workbook.
