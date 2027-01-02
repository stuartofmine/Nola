---
name: nature-paper2ppt
description: "Build a complete Nature-style Chinese PPTX presentation from a scientific paper, preprint, PDF, article text, figure legends, or reading notes. Use for journal club, group meeting, thesis seminar, paper sharing, conference or defense decks, and Chinese requests such as 论文做PPT、论文汇报、组会PPT、文献汇报、学术汇报、做幻灯片、读书报告PPT. It classifies paper type, builds an evidence-led story, selects key figures, writes Chinese slide content and speaker notes, creates the actual .pptx, and runs corrective QA for complete figure crops, stable alignment, text overflow, and de-templated Chinese academic expression. Also trigger when improving weak paper-to-PPT output with cropped figures, loose alignment, obvious AI-style wording, or heavy manual rework."
---

# Paper-to-PPTX — Router

## Nola runtime contract

- `skill_load` returned these instructions together with `manifest`, `workspace_root` and `base_directory`. The scripts and references of this Skill lie in `base_directory`. Check the tools and programs that `manifest` names before expensive work.
- All files come with Nola. Never download a replacement Skill, run a package installer, or silently substitute an unavailable tool.
- Load only the references selected by this task. Ask before external writes or private-source access, and stop at readiness if a required capability is unavailable.
- Never bypass authentication, paywalls, robots restrictions, CAPTCHAs, or browser security controls.
- Use only the bundled `scripts/create_paper_presentation.py` entry point. It delegates to Nola's bundled standard-library PPTX generator; never check for `python-pptx`, run `pip`, install packages, download templates, or write a replacement generator.
- Read only the user-designated paper source. Do not inspect unrelated Markdown files in the workspace to fill gaps.
- Resolve the shared terminology ledger from the sibling built-in directory: `../nature-shared/core/terminology-ledger.md` relative to this Skill's base directory.
- Create a compact temporary JSON spec named `.paper-deck-spec.tmp.json` with `write_file`, as JSON text in `content`. Use 5–8 slides, no more than five concise bullets per slide, and evidence-bearing speaker notes.
- Run `python3 "<base_directory>/scripts/create_paper_presentation.py" --spec .paper-deck-spec.tmp.json --output <exact-requested-output.pptx>` from the task workspace.
- Remove the temporary spec before the final audit, then run `python3 "<base_directory>/scripts/audit_pptx_quality.py" <exact-requested-output.pptx>`. Do not mutate the deck after its final successful audit.


This skill is split into two layers:

- A **static layer** under `static/` that holds versioned, reusable content fragments (core principles, toolchain policy, the 9-step workflow, output/quality rules, and per-paper-type presentation arcs).
- A **dynamic layer** (this file plus `manifest.yaml`) that detects the paper type and loads only the fragments needed for the current job. Deep design, figure, and self-review material lives in on-demand references.

Do not try to apply the deck-building logic from memory or from this router. Always load fragments from disk as described below.

## Routing protocol

Follow these five steps every time the skill is invoked.

### 1. Load the manifest and the core layer

Read [manifest.yaml](manifest.yaml). It declares the `paper_type` axis, the allowed values, and the file paths each value maps to.

Read the local principles, workflow, and output/quality files listed under `always_load`. The bundled execution contract above is authoritative for dependencies and generation; do not perform dependency discovery from generic toolchain guidance. Load the shared Terminology Ledger from its sibling built-in directory.

### 2. Classify the paper type

Decide the `paper_type` value using the manifest's `detect:` hint and the source:

- `discovery` — discovery / mechanism papers (question-to-evidence arc). Default.
- `methods` — methods / AI / tool / algorithm papers (problem-to-solution arc).
- `resource` — resource / dataset / atlas / omics / benchmark papers (workflow-to-validation arc).
- `clinical` — clinical / population / intervention studies (design-to-inference arc).
- `materials` — materials / chemistry / physics / engineering papers (property-to-mechanism / design-to-performance arc).
- `review` — reviews / perspectives / commentaries / meta-analyses (evidence-map arc).

State the detected value in one short line to the user before designing slides, so they can correct you cheaply.

### 3. Load the matching fragment

Read the file mapped for the detected `paper_type`. It gives the presentation arc and how to adapt the default slide structure for this type. Do **not** read every fragment in `static/`.

### 4. Build the deck using the loaded material

Apply the loaded fragments in this priority order:

1. Core principles (`core/principles.md`) — the argument is the spine; lean operating mode; accepted inputs; Chinese-by-default language rule.
2. Bundled execution path in this `SKILL.md` — the local standard-library generator is the only supported creation path.
3. Paper-type arc (the loaded `paper_type` fragment) — narrative order and slide structure for this paper.
4. Workflow (`core/workflow.md`) — run the 9 steps end to end.
5. Output and quality rules (`core/output-and-quality.md`) — deliverables, quality gates, fallbacks.

Build the Terminology Ledger (`../nature-shared/core/terminology-ledger.md`) while reading the source, so model names, gene/protein names, datasets, metrics, and abbreviations stay identical across every slide and speaker note.

The end product is a real `.pptx` deck, not an outline or script. Do not fabricate results, numbers, or figure details.

### 5. Reach for references only when needed

The files under `references/` are deep references, not defaults. Open them on demand per the `references.on_demand` table in the manifest:

- composing/auditing slide layout, visual rhythm, typography, anti-template design, archetypes, on-slide text budget → `references/design-and-layout.md`.
- selecting, extracting, cropping, and quality-checking figure/table assets → `references/figure-assets.md`.
- running the self-review/corrective revision loop, severity grading, programmatic PPTX checks, rendered-preview policy, and final verification → `references/self-review.md`.

When a real PPTX has been generated, run `scripts/audit_pptx_quality.py` unless the file is unavailable. Treat high-severity findings as blockers, revise the deck, then re-run the audit and record the final result in `output/qa_report.md`.

## Why this split

- The static layer is versioned and reviewable. Adding a new paper-type arc is one new fragment plus one manifest line.
- The dynamic layer keeps each invocation cheap: only the arc for this paper enters context up front; heavy design and QA material loads only when that step runs.
- The router itself is short on purpose. Update fragments, not this file, when adding scope.
- This structure mirrors `nature-writing`, `nature-polishing`, and `nature-reader` so shared content lives in `nature-shared/`.

## Readiness

- Confirm that the requested source material, output goal, audience, and constraints are available before substantive work begins.
- State any missing evidence, inaccessible source, or assumption that could materially change the result.

## Workflow

1. Preserve the user's original request and identify the smallest set of relevant source material.
2. Apply this Skill's domain workflow and load only the shared references explicitly needed for the current step.
3. Keep claims, transformations, and intermediate decisions traceable to their source evidence.
4. Produce the requested deliverable in the user's language and requested format.

## User control

- Keep analysis and drafts non-destructive by default.
- Confirm with the user before an external publication, submission, overwrite, or other consequential side effect.
- Never silently broaden the task, invent missing evidence, or replace an unresolved fact with a confident assertion.

## Validation

- Check completeness, internal consistency, evidence traceability, terminology, and output-format validity.
- Mark unresolved items and uncertainty explicitly instead of treating them as verified.
- Re-open or re-render generated artifacts when the format supports deterministic validation.

## Completion

- Return the finished result, the validation status, material limitations, and any unresolved items.
- When an artifact is created, include its exact path and a concise description of what was produced.


## Nola built-in execution path

1. Read the source paper and build an evidence-backed slide outline before creating files.
2. Write a JSON specification with a deck `title` and a `slides` array. Give each slide a finding as its `title`, a visible `source` (figure, table or page), and speaker `notes` covering the method and limits. Use `layout: "compare"` with two `labels` and two `bullets` for a matched comparison, or `layout: "metric"` with `metric`, `metric_label` and short points for a single result. Keep uncertainty and the population visible. Use `bars` only for directly reported comparable nonnegative values. Use `layout: "figure"` and `figures: [{"path":"figures/panel.png","alt":"…","caption":"…"}]` for approved static PNGs within the spec directory. Prefer one complete figure per slide, preserving labels, units, legend and scale bars. Never infer data from a graphic or replace a required paper figure with invented shapes. Use up to five bullets on a text slide.
3. Run `scripts/create_paper_presentation.py --spec <spec.json> --output <deck.pptx>`. This is the supported creation entry point and produces an editable native PPTX.
4. Inspect `scripts/audit_pptx_quality.py --help`, then run the audit against the generated deck. Resolve structural, density, bounds, cropping, and templated-language findings.
5. Render every slide and perform a visual review. A successful package audit alone is not delivery evidence.
6. Return the PPTX as an artifact and summarize the source coverage, omitted material, audit result, and visual-review result.
