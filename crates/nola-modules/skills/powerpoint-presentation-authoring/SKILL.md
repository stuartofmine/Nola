---
name: powerpoint-presentation-authoring
description: Create or edit polished, editable PowerPoint presentations (.pptx) with a coherent narrative, reusable layouts, charts, visuals, and speaker notes. Use when the requested deliverable is a presentation file, not for a plain-text outline alone.
---

# Create PowerPoint Presentation

## Nola runtime contract

- `skill_load` returned these instructions together with `manifest`, `workspace_root` and `base_directory`. The scripts and references of this Skill lie in `base_directory`. Check the tools and programs that `manifest` names before expensive work.
- All files come with Nola. Never download a replacement Skill, run a package installer, or silently substitute an unavailable tool.
- Remove temporary helper files before the final validation. After the last successful validation, do not mutate the workspace again; report the validated artifact directly.
- Keep tool results, user-visible progress, and final claims distinct. A draft, preview, local artifact, or advisory report is not evidence of an external write.

## Skill coordination

- Use `nature-paper2ppt` for a scientific paper-to-deck workflow and use data analysis for nontrivial calculations. This Skill remains responsible for the final editable package and slide-level validation.
- Load only the smallest set of Skills needed. Pass verified artifacts, identifiers, source anchors, and unresolved constraints across a handoff; do not replay the same discovery or computation.


## Activation boundary

Use this workflow for a requested `.pptx` deliverable or an explicit presentation edit. Preserve the original deck, master, theme, notes, animations, and unrelated slides unless the user requests changes. Never overwrite the source deck without explicit approval.

## Operating modes

- **Create**: develop narrative, slide architecture, visuals, and speaker support from source material.
- **Edit**: change selected slides while preserving theme and neighboring narrative.
- **Template fill**: use existing layouts and placeholders without rebuilding the visual system.
- **Executive distill**: reduce a larger source into a decision-oriented deck with traceable evidence.

## Readiness

- Determine audience, presentation setting, duration, slide count, decision sought, language, aspect ratio, brand assets, and whether speaker notes or handouts are required.
- Inspect every source and, for an existing deck, inventory masters, layouts, theme fonts, colors, placeholders, notes, charts, images, and slide sizes.
- For new 16:9 decks use the bundled standard-library generator when it covers the requested objects. Write the spec into the workspace with `write_file`, as JSON text in `content`. Run `python3 "<base_directory>/scripts/create_presentation.py" --spec "<spec>.json" --output "<deck>.pptx"` from the workspace with the actual paths.
- For template edits, media outside the supported PNG format or linked charts, use an available compatible editor that preserves the requested objects. The generator creates new slides. Do not rewrite an existing deck as a bullet summary, install new packages or patch the ZIP.

## Plan the slide before choosing its layout

Use a short sentence that says what the audience should learn. Put the evidence in the largest space. Use `notes` for the reasoning, source detail, caveats and the transition. Keep a necessary qualifier, denominator or time period visible. For a one-slide deliverable, open with evidence. Skip an unnecessary cover.

The JSON object has `title`, optional `theme` and non-empty `slides`. Each slide has a unique `title`, optional `kicker` (section), `subtitle`, `source` (visible footer), `notes` and a `layout`. Choose by content.

| Layout | Evidence and fields |
| --- | --- |
| `cover` / `section` | One opening statement or a genuine change of subject. Use a one-line subtitle and at most two short points. |
| `metric` | One decisive `metric` string with its unit, a `metric_label` naming the population and period, and up to three supporting `bullets`. |
| `bars` | Compare 1–6 categories from zero. Supply `bars` with `label`, finite nonnegative `value`, optional boolean `highlight`, and one slide-level `unit`. At least one value must be positive. No bullets. These are editable shapes. Use an actual chart editor if data links are required. |
| `figure` | Use `figures` for one plot, a pair of screenshots or up to three simple panels. Every item needs a spec-relative PNG `path` and meaningful `alt` text. A short `caption` is optional. Only a single figure can share space with `bullets` (up to three). |
| `compare` | Exactly two `labels` and two `bullets`, in matching order and on the same basis. |
| `points` | A sequence of actions, arguments or decisions. Aim for three. Use fewer words or split the slide when fit fails. |

Illustrative input, never a source of facts for a user deck

```json
{"title":"Transfer survey","theme":"tide","slides":[
  {"layout":"metric","title":"38% of riders transfer to the metro","metric":"38%","metric_label":"76 of 200 riders","bullets":["Surveyed on the first weekday ferry."],"source":"Illustrative survey","notes":"Limit the inference to this route and departure."},
  {"layout":"compare","title":"An earlier departure leaves a six-minute margin","labels":["Today","Trial"],"bullets":["Reach the platform at 07:36.","Arrive at 07:24 for a 07:30 train."],"notes":"The current service misses the connection by six minutes."}
]}
```

- For visual evidence, use original, approved images in the workspace. For example, `{"layout":"figure","title":"Queue time fell after the timetable change","figures":[{"path":"figures/wait.png","alt":"Median wait decreased from 12 to 7 minutes."}],"source":"Pilot, figure 2"}`. Replace the illustrative facts with verified ones. The generator embeds the complete PNG as a native picture, keeping it editable without cropping. No links, parent paths, symlinks or animated PNGs. Limits are 12 MiB and 40 megapixels per picture, 64 MiB per deck. If axes, a scale bar or a legend would be unreadable, dedicate a whole slide to that figure.
- A bullet is a string or `{"text":"Source label","url":"https://example.org/report"}`. Keep titles within 90 characters, each point within 180 and at most five points. These limits do not guarantee a fit.
- Keep one theme throughout. Use `tide` (ink and teal), `clay` (warm editorial) or `indigo` (cool technical) unless a user brand takes priority. Use color to support a visible label. Avoid filling empty space with icons or boxes.
- Aim for 28 pt or larger titles and 18 pt or larger body text. Break long CJK titles at meaning boundaries. Keep figures with their units. Use high-resolution visuals with clear provenance and preserve aspect ratios.

## Progress contract

Publish stage changes only: extracting evidence, shaping the story, composing slides, checking overflow, rendering, and validating. Do not narrate every shape insertion.

## Workflow

1. Create a story spine: context, tension, evidence, options, recommendation, action, and appendix as appropriate.
2. Produce a slide plan with purpose, title assertion, evidence, visual form, and speaker note for each slide.
3. Select existing layouts or define a small repeatable layout set. Align all objects to a grid and use consistent spacing tokens.
4. Build charts from verified values and label units, periods, sources, and assumptions. Simplify visuals without changing meaning.
5. Add speaker notes for nuance, transitions, sources, and talking points rather than duplicating slide text.
6. Save to a new filename. Use an available faithful renderer before the final gate. Repair and recheck every affected slide. A single deck thumbnail covers only the opening slide.

## Validation gate

- Validate the `.pptx` package, slide order, dimensions, layouts, relationships, notes, images, charts, and required content.
- When an existing faithful per-slide renderer is available, render every slide and inspect for overflow, clipping, off-canvas objects, missing fonts, low contrast, inconsistent alignment, accidental overlap, and unreadable charts. Do not build a renderer or OCR pipeline during ordinary deck creation.
- Compare all names, dates, figures, claims, citations, and chart values with the source material.
- Check narrative continuity, repeated slide titles, appendix references, and that notes match the correct slides.
- If faithful rendering is unavailable, report that visual validation is incomplete.

- For the bundled generator, run `python3 "<base_directory>/scripts/create_presentation.py" --validate-only --output "<deck>.pptx"` last. The receipt checks package structure, notes, links and slide bounds. Distinguish these checks from visual review. Report the validated artifact directly.

## Completion contract

Report audience, narrative structure, slide count, editable elements, validation performed, rendering limitations, and the final absolute file path. Never claim completion unless the deck exists, reopens, and passes content checks.

## Safety and quality rules

- Never overwrite an existing deck without explicit approval.
- Never fabricate metrics, quotations, logos, customer claims, or source attribution.
- Do not convert the entire presentation to slide images to hide layout defects.
- Keep confidential source material and brand assets inside the approved workspace.
