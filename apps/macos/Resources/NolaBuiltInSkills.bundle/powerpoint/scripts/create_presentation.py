#!/usr/bin/env python3
"""Create an editable PPTX presentation using only the Python standard library."""

import argparse
import json
import math
import re
import struct
import tempfile
import unicodedata
import zipfile
import zlib
from pathlib import Path
from urllib.parse import urlsplit
from xml.sax.saxutils import escape, quoteattr
from xml.etree import ElementTree


# Coordinates are points on a 960 × 540 canvas. Text and figures are
# separate native objects, in reading order, on a 52 pt inset grid.
REL_NS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
THEMES = {
    "tide": ("112D38", "00695E", "92E7CE", "F7FAF9", "47616A", "CADBD9"),
    "clay": ("372721", "A34428", "FFC4A5", "FDF9F4", "685447", "E3D5C8"),
    "indigo": ("1F2245", "4546AC", "B9C7FF", "F8F8FD", "545975", "D8D9E8"),
}
EMU = 12700


def type_width(text):
    """Conservative Latin and CJK measure in ems, without a font dependency."""
    def width(char):
        if unicodedata.combining(char):
            return 0
        if unicodedata.east_asian_width(char) in {"W", "F"}:
            return 1.04
        if char in " .,:;'|i!jl()[]":
            return 0.34
        return 0.86 if char.isupper() or char in "wm@#%&" else 0.62

    return sum(map(width, text))


def fit(text, width, height, preferred, minimum, field):
    # Avoid leaving a short CJK tail alone on a second line.
    measure = type_width(text)
    if "\n" not in text and measure and re.search(r"[\u3400-\u9fff]", text):
        compact = math.floor(width * 0.94 / measure)
        if minimum <= compact < preferred:
            preferred = compact
    for size in range(preferred, minimum - 1, -1):
        lines = 0
        for paragraph in text.split("\n"):
            # Leave headroom for PowerPoint's word wrap and font substitution.
            lines += max(1, math.ceil(type_width(paragraph) * size / (width * 0.87)))
        if lines * 1.34 * size <= height:
            return size
    raise ValueError(f"{field} does not fit at {minimum} pt. Shorten it or split the slide.")


def text_run(value, size, color, bold=False, link=None):
    decoration = ' u="sng"' if link else ""
    hyperlink = f'<a:hlinkClick r:id="{link}"/>' if link else ""
    latin = "Arial"
    lang = "zh-CN" if re.search(r"[\u3400-\u9fff]", value) else "en-US"
    return (
        f'<a:r><a:rPr lang="{lang}" sz="{size * 100}" b="{int(bold)}"{decoration}>'
        f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>'
        f'<a:latin typeface="{latin}"/><a:ea typeface="PingFang SC"/><a:cs typeface="Arial"/>'
        f'{hyperlink}</a:rPr><a:t>{escape(value)}</a:t></a:r>'
    )


def frame(x, y, width, height):
    return (
        f'<a:xfrm><a:off x="{round(x * EMU)}" y="{round(y * EMU)}"/>'
        f'<a:ext cx="{round(width * EMU)}" cy="{round(height * EMU)}"/></a:xfrm>'
    )


def shape(shape_id, name, bounds, runs, fill=None, align="l", anchor="ctr", placeholder=None):
    background = f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>' if fill else "<a:noFill/>"
    ph = f'<p:ph type="{placeholder}"/>' if placeholder else ""
    paragraphs = "".join(f'<a:p><a:pPr algn="{align}"><a:buNone/></a:pPr>{run}</a:p>' for run in runs)
    body = (
        f'<p:txBody><a:bodyPr wrap="square" anchor="{anchor}" lIns="0" rIns="0" tIns="0" bIns="0">'
        f'<a:noAutofit/></a:bodyPr><a:lstStyle/>{paragraphs}</p:txBody>' if paragraphs else ""
    )
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{shape_id}" name={quoteattr(name)}/>'
        f'<p:cNvSpPr txBox="{int(bool(runs))}"/><p:nvPr>{ph}</p:nvPr></p:nvSpPr>'
        f'<p:spPr>{frame(*bounds)}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
        f'{background}<a:ln><a:noFill/></a:ln></p:spPr>{body}</p:sp>'
    )


def normalized_bullets(slide, slide_index):
    bullets = []
    for item in slide.get("bullets") or []:
        text = str(item.get("text", "") if isinstance(item, dict) else item).strip()
        url = str(item.get("url") or "").strip() if isinstance(item, dict) else ""
        if not text:
            continue
        if url and (not re.fullmatch(r'https?://[^\s<>"\\]+', url) or not urlsplit(url).hostname):
            raise ValueError(f"slide {slide_index} contains an invalid hyperlink")
        bullets.append((text, url))
    return bullets


def read_figure(item, base, output):
    """Keep approved screenshots and plots intact. Never follow an external link."""
    if not isinstance(item, dict) or not isinstance(item.get("alt"), str) or not item["alt"].strip():
        raise ValueError("each figure needs an alt description")
    relative = Path(item.get("path") or "")
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError("figure paths must be relative to the specification")
    source = base / relative
    if source.resolve() != source or source == output.resolve() or not source.is_file():
        raise ValueError("figure must be a separate regular file within the specification directory")
    limit = 12 * 1024 * 1024
    with source.open("rb") as handle:
        data = handle.read(limit + 1)
    if not 33 <= len(data) <= limit or not data.startswith(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"):
        raise ValueError("use a PNG figure up to 12 MiB")
    width, height = struct.unpack_from(">II", data, 16)
    if not width or not height or width * height > 40_000_000 or max(width, height) > 16384:
        raise ValueError("invalid or oversized PNG dimensions")
    # Detect truncated exports without decompressing potentially large bitmaps.
    cursor, image_bytes = 8, 0
    while cursor + 12 <= len(data):
        length, kind = struct.unpack_from(">I4s", data, cursor)
        end = cursor + 8 + length
        if end + 4 > len(data) or zlib.crc32(data[cursor+4:end]) != struct.unpack_from(">I", data, end)[0]:
            raise ValueError("damaged PNG chunk")
        if kind == b"IDAT":
            image_bytes += length
        elif kind == b"IEND" and length == 0 and end + 4 == len(data) and image_bytes:
            return data, width, height
        elif kind == b"acTL":
            raise ValueError("please use a static PNG")
        cursor = end + 4
    raise ValueError("incomplete PNG file")


def picture(shape_id, index, item, pixels, bounds):
    x, y, width, height = bounds
    pw, ph = pixels
    scale = min(width / pw, height / ph)
    w, h = pw * scale, ph * scale
    transform = frame(x + (width - w) / 2, y + (height - h) / 2, w, h)
    return (
        f'<p:pic><p:nvPicPr><p:cNvPr id="{shape_id}" name="Figure {index}" descr={quoteattr(item["alt"])}/>'
        f'<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        f'<p:blipFill><a:blip r:embed="rIdFigure{index}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f'<p:spPr>{transform}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
    )


def slide_xml(slide, slide_index, slide_count, theme, pixels):
    title = str(slide.get("title") or "").strip()
    bullets = normalized_bullets(slide, slide_index)
    if not title or len(title) > 90:
        raise ValueError(f"slide {slide_index} needs a title of 1 to 90 characters")
    if len(bullets) > 5 or any(len(text) > 180 for text, _ in bullets):
        raise ValueError(f"slide {slide_index} needs at most five points of up to 180 characters")
    if theme not in THEMES:
        raise ValueError("theme must be tide, clay or indigo")
    ink, accent, bright, paper, muted, rule = THEMES[theme]
    metric = str(slide.get("metric", "")).strip()
    bars = slide.get("bars", [])
    subtitle = str(slide.get("subtitle") or "").strip()
    figures = slide.get("figures", [])
    preferred = ("figure" if figures else "bars" if bars else "metric" if metric else "cover" if (slide_index == 1 and len(bullets) <= 2)
                 else "section" if not bullets else "points")
    layout = slide.get("layout", preferred)
    if layout not in ("cover", "section", "points", "compare", "metric", "bars", "figure"):
        raise ValueError(f"slide {slide_index} has an unknown layout")
    if bool(metric) != (layout == "metric") or bool(bars) != (layout == "bars"):
        raise ValueError(f"slide {slide_index} must use a matching layout for its metric or bars")
    if bool(figures) != (layout == "figure"):
        raise ValueError(f"slide {slide_index} must use a matching layout for its figures")
    dark = layout in ("cover", "section")
    fg = "FFFFFF" if dark else ink
    key = bright if dark else accent
    secondary = paper if dark else muted
    background = ink if dark else paper
    parts = []

    def block(name, rect, value, preferred, minimum=18, color=None, bold=False, link=None, align="l", anchor="ctr"):
        text = str(value).strip()
        if not text:
            return
        size = fit(text, rect[2], rect[3], preferred, minimum, f"slide {slide_index} {name}")
        runs = [text_run(line, size, color or fg, bold, link) for line in text.split("\n")]
        parts.append(shape(len(parts)+2, name, rect, runs, align=align, anchor=anchor,
                           placeholder="title" if name == "Title" else None))

    def strip(name, rect, color):
        parts.append(shape(len(parts)+2, name, rect, [], fill=color))

    def point(i, rect, preferred, minimum=18, color=None, anchor="ctr"):
        value, url = bullets[i]
        block(f"Point {i+1}", rect, value, preferred, minimum, key if url else color,
              link=f"rIdLink{i+1}" if url else None, anchor=anchor)

    kicker = slide.get("kicker") or ""
    source = slide.get("source") or ""
    block("Section", (52, 26, 850, 25), kicker, 14, 12, key, True)
    if dark:
        if len(bullets) > 2:
            raise ValueError(f"slide {slide_index} cover or section supports up to two short points")
        strip("Opening rule", (52, 91, 76, 5), key)
        block("Title", (52, 116, 848, 174), title, 54, 30, bold=True)
        details = ([None] if subtitle else []) + list(range(len(bullets)))
        step = 146 / max(1, len(details))
        for i, item in enumerate(details):
            rect = (52, 308 + i * step, 844, step - 2)
            if item is None:
                block("Subtitle", rect, subtitle, 25, 18, bright)
            else:
                point(item, rect, 23, color=secondary)
    else:
        block("Title", (52, 54 if kicker else 32, 856, 94 if kicker else 116), title, 34, 28, bold=True)
        if subtitle:
            block("Subtitle", (52, 151, 856, 43), subtitle, 19, 16, muted)
        top = 210 if subtitle else 166
        space = 473 - top
        if layout == "figure":
            if not 1 <= len(figures) <= 3 or bullets and (len(figures) > 1 or len(bullets) > 3):
                raise ValueError(f"slide {slide_index} needs 1–3 figures, with points only for one figure")
            # Wide controls compare better in a vertical stack. Portrait
            # screenshots retain the full available height beside the text.
            stacked = len(figures) > 1 and all(w > 3 * h for w, h in pixels)
            columns, rows = (1, len(figures)) if stacked else (len(figures), 1)
            panel = (370 if pixels[0][0] < pixels[0][1] else 524) if bullets else 856
            width = (panel - 20 * (columns - 1)) / columns
            height = (space - 12 * (rows - 1)) / rows
            labels = 34 if any(item.get("caption") for item in figures) else 0
            for i, (item, size) in enumerate(zip(figures, pixels)):
                x = 52 + i % columns * (width + 20)
                y = top + i // columns * (height + 12)
                parts.append(picture(len(parts)+2, i+1, item, size, (x, y, width, height - labels)))
                if item.get("caption"):
                    block(f"Caption {i+1}", (x, y+height-labels+4, width, labels-4),
                          item["caption"], 16, 14, muted, align="ctr")
            if bullets:
                step = space / len(bullets)
                for i in range(len(bullets)):
                    x, y, width = 52 + panel + 40, top + i * step, 816 - panel
                    strip(f"Rule {i+1}", (x, y, width, 1), rule)
                    point(i, (x, y, width, step-4), 22)
        elif layout == "bars":
            if bullets or not 1 <= len(bars) <= 6:
                raise ValueError(f"slide {slide_index} needs one to six bars and no additional bullets")
            values = [row["value"] for row in bars]
            if not all(type(v) in (int, float) and math.isfinite(v) and v >= 0 for v in values) or max(values) <= 0:
                raise ValueError("bars require finite non-negative values and a nonzero maximum")
            step = space / len(bars)
            for i, row in enumerate(bars):
                label = str(row["label"]).strip()
                if not label:
                    raise ValueError("each bar needs a label")
                y = top + i * step
                fill = accent if row.get("highlight", values[i] == max(values)) else muted
                block(f"Category {i+1}", (52, y, 217, step), label, 20, 16, bold=True)
                length = 464 * values[i] / max(values)
                if length:
                    strip(f"Bar {i+1}", (285, y+step/2-10, length, 20), fill)
                block(f"Value {i+1}", (761, y, 147, step), f'{values[i]:,}{slide.get("unit", "")}',
                      23, 17, fill, True, align="r")
        elif layout == "compare":
            labels = slide.get("labels", [])
            if len(bullets) != 2 or len(labels) != 2:
                raise ValueError(f"slide {slide_index} needs two labels and two points for comparison")
            for i, label in enumerate(labels):
                x = 52 + i * 451
                strip(f"Rule {i+1}", (x, top+7, 404, 2), accent if i else muted)
                block(f"Heading {i+1}", (x, top+26, 404, 66), label, 25, 19, accent if i else muted, True)
                point(i, (x, top+108, 404, space-113), 23, anchor="t")
        else:
            left, width = 52, 856
            if layout == "metric":
                block("Metric", (52, top+14, 328, 139), metric, 76, 38, accent, True)
                block("Metric label", (52, top+156, 328, space-159),
                      slide.get("metric_label", ""), 21, 17, muted, anchor="t")
                left, width = 434, 474
            step = space / max(1, len(bullets))
            for i in range(len(bullets)):
                y = top + i * step
                strip(f"Rule {i+1}", (left, y, width, 1), rule)
                block(f"Index {i+1}", (left, y+2, 40, step-3), f"{i+1:02d}", 15, 12, accent, True)
                point(i, (left+54, y+2, width-54, step-3), 24 if len(bullets) < 4 else 20)
    block("Source", (52, 489, 729, 29), source, 12, 10, secondary)
    block("Page", (807, 489, 101, 29), f"{slide_index:02d} / {slide_count:02d}", 12, 11, secondary, align="r")

    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="{background}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>
    <p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
    <p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>
    {''.join(parts)}
  </p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>
</p:sld>"""


def notes_xml(notes):
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree>
    <p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
    <p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>
    {shape(2, "Notes", (40, 302, 458, 362), [text_run(line, 12, "112D38") for line in str(notes or "").split(chr(10))], anchor="t", placeholder="body")}
  </p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>
</p:notes>"""


def build_presentation(spec, output, source_dir, destination):
    slides = spec.get("slides") or []
    if not slides:
        raise ValueError("spec must contain at least one slide")
    theme = spec.get("theme", "tide")
    total_media = 0
    slide_overrides = "\n".join(
        f'  <Override PartName="/ppt/slides/slide{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>\n'
        f'  <Override PartName="/ppt/notesSlides/notesSlide{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>'
        for index in range(1, len(slides) + 1)
    )
    slide_ids = "".join(
        f'<p:sldId id="{255 + index}" r:id="rId{index + 1}"/>'
        for index in range(1, len(slides) + 1)
    )
    slide_relationships = "".join(
        f'<Relationship Id="rId{index + 1}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{index}.xml"/>'
        for index in range(1, len(slides) + 1)
    )
    with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as package:
        package.writestr(
            "[Content_Types].xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>
  <Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>
  <Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>
  <Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"/>
{slide_overrides}
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
  <Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>
</Types>""",
        )
        package.writestr(
            "_rels/.rels",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>
</Relationships>""",
        )
        title = escape(str(spec.get("title") or slides[0]["title"]))
        package.writestr(
            "docProps/core.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title><dc:creator>Nola</dc:creator></cp:coreProperties>""",
        )
        package.writestr(
            "docProps/app.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Nola</Application><Slides>{len(slides)}</Slides><Notes>{len(slides)}</Notes></Properties>""",
        )
        package.writestr(
            "ppt/presentation.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
  <p:notesMasterIdLst><p:notesMasterId r:id="rId{len(slides) + 2}"/></p:notesMasterIdLst>
  <p:sldIdLst>{slide_ids}</p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000" type="screen16x9"/><p:notesSz cx="6858000" cy="9144000"/>
</p:presentation>""",
        )
        package.writestr(
            "ppt/_rels/presentation.xml.rels",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>
  {slide_relationships}
  <Relationship Id="rId{len(slides) + 2}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="notesMasters/notesMaster1.xml"/>
</Relationships>""",
        )
        package.writestr(
            "ppt/slideMasters/slideMaster1.xml",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMap accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" bg1="lt1" bg2="lt2" folHlink="folHlink" hlink="hlink" tx1="dk1" tx2="dk2"/><p:sldLayoutIdLst><p:sldLayoutId id="1" r:id="rId1"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle/></p:txStyles></p:sldMaster>""",
        )
        package.writestr(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/></Relationships>""",
        )
        package.writestr(
            "ppt/slideLayouts/slideLayout1.xml",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1"><p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>""",
        )
        package.writestr(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/></Relationships>""",
        )
        ink, accent, bright, paper, muted, _ = THEMES[theme]
        package.writestr(
            "ppt/theme/theme1.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="{theme}"><a:themeElements><a:clrScheme name="{theme}"><a:dk1><a:srgbClr val="{ink}"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="{muted}"/></a:dk2><a:lt2><a:srgbClr val="{paper}"/></a:lt2><a:accent1><a:srgbClr val="{accent}"/></a:accent1><a:accent2><a:srgbClr val="{bright}"/></a:accent2><a:accent3><a:srgbClr val="F59E0B"/></a:accent3><a:accent4><a:srgbClr val="DB4B4B"/></a:accent4><a:accent5><a:srgbClr val="6B7280"/></a:accent5><a:accent6><a:srgbClr val="94A3B8"/></a:accent6><a:hlink><a:srgbClr val="{accent}"/></a:hlink><a:folHlink><a:srgbClr val="6B7280"/></a:folHlink></a:clrScheme><a:fontScheme name="{theme}"><a:majorFont><a:latin typeface="Arial"/><a:ea typeface="PingFang SC"/><a:cs typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Arial"/><a:ea typeface="PingFang SC"/><a:cs typeface="Arial"/></a:minorFont></a:fontScheme><a:fmtScheme name="{theme}"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln><a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>""",
        )
        package.writestr(
            "ppt/notesMasters/notesMaster1.xml",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:notesMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMap accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" bg1="lt1" bg2="lt2" folHlink="folHlink" hlink="hlink" tx1="dk1" tx2="dk2"/><p:hf hdr="0" ftr="0" dt="1" sldNum="1"/><p:notesStyle/></p:notesMaster>""",
        )
        package.writestr(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/></Relationships>""",
        )
        for index, slide in enumerate(slides, 1):
            figures = slide.get("figures", [])
            if not isinstance(figures, list) or len(figures) > 3:
                raise ValueError(f"slide {index} accepts up to three figures")
            pixels = []
            images = []
            for i, item in enumerate(figures, 1):
                data, width, height = read_figure(item, source_dir, destination)
                total_media += len(data)
                if total_media > 64 * 1024 * 1024:
                    raise ValueError("deck exceeds the 64 MiB image budget")
                filename = f"figure-{index}-{i}.png"
                package.writestr("ppt/media/" + filename, data)
                pixels.append((width, height))
                images.append(f'<Relationship Id="rIdFigure{i}" Type="{REL_NS}/image" Target="../media/{filename}"/>')
            page = slide_xml(slide, index, len(slides), theme, pixels)
            package.writestr(f"ppt/slides/slide{index}.xml", page)
            hyperlink_relationships = "".join(
                f'<Relationship Id="rIdLink{bullet_index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target={quoteattr(url)} TargetMode="External"/>'
                for bullet_index, (_, url) in enumerate(normalized_bullets(slide, index), 1)
                if url
            )
            package.writestr(
                f"ppt/slides/_rels/slide{index}.xml.rels",
                f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide{index}.xml"/>{hyperlink_relationships}{"".join(images)}</Relationships>""",
            )
            package.writestr(f"ppt/notesSlides/notesSlide{index}.xml", notes_xml(slide.get("notes", "")))
            package.writestr(
                f"ppt/notesSlides/_rels/notesSlide{index}.xml.rels",
                f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="../notesMasters/notesMaster1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide{index}.xml"/></Relationships>""",
            )


def validate_presentation(output):
    required = {
        "[Content_Types].xml",
        "ppt/presentation.xml",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/theme/theme1.xml",
    }
    namespaces = {
        "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
        "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        "pr": "http://schemas.openxmlformats.org/package/2006/relationships",
    }
    if not output.is_file():
        raise ValueError("the output must be a regular file")
    with zipfile.ZipFile(output) as package:
        names = set(package.namelist())
        missing = sorted(required - names)
        if missing:
            raise ValueError(f"presentation is missing required parts: {', '.join(missing)}")
        for name in names:
            if name.endswith((".xml", ".rels")):
                ElementTree.fromstring(package.read(name))
        slides = sorted(name for name in names if re.fullmatch(r"ppt/slides/slide\d+\.xml", name))
        notes = sorted(name for name in names if re.fullmatch(r"ppt/notesSlides/notesSlide\d+\.xml", name))
        if not slides or len(slides) != len(notes):
            raise ValueError("every slide must have exactly one notes page")
        shape_count = 0
        hyperlink_count = 0
        picture_count = 0
        for name in slides:
            root = ElementTree.fromstring(package.read(name))
            relationship_name = name.replace("ppt/slides/", "ppt/slides/_rels/") + ".rels"
            if relationship_name not in names:
                raise ValueError(f"{name} is missing its relationship part")
            relationship_root = ElementTree.fromstring(package.read(relationship_name))
            relationships = {
                relationship.attrib.get("Id"): relationship
                for relationship in relationship_root.findall("pr:Relationship", namespaces)
            }
            for image in root.findall(".//a:blip", namespaces):
                relationship = relationships.get(image.get(f"{{{REL_NS}}}embed"))
                if (relationship is None or relationship.get("Type") != REL_NS + "/image"
                        or relationship.get("TargetMode", "Internal") != "Internal"):
                    raise ValueError(f"{name} has a missing or external figure")
                target = relationship.get("Target", "")
                if not target.startswith("../media/") or "ppt/" + target[3:] not in names:
                    raise ValueError(f"{name} has a missing image resource")
                picture_count += 1
            for hyperlink in root.findall(".//a:hlinkClick", namespaces):
                relationship_id = hyperlink.attrib.get(
                    "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
                )
                relationship = relationships.get(relationship_id)
                if relationship is None:
                    raise ValueError(f"{name} contains an unresolved hyperlink relationship")
                if not relationship.attrib.get("Type", "").endswith("/hyperlink"):
                    raise ValueError(f"{name} hyperlink points to a non-hyperlink relationship")
                target = relationship.attrib.get("Target", "")
                if relationship.attrib.get("TargetMode") != "External" or not re.fullmatch(
                    r"https?://[^\s]+", target
                ):
                    raise ValueError(f"{name} contains an invalid external hyperlink target")
                hyperlink_count += 1
            transforms = root.findall(".//a:xfrm", namespaces)
            shape_count += len(transforms)
            for transform in transforms:
                offset = transform.find("a:off", namespaces)
                extent = transform.find("a:ext", namespaces)
                if offset is None or extent is None:
                    continue
                x = int(offset.attrib["x"])
                y = int(offset.attrib["y"])
                width = int(extent.attrib["cx"])
                height = int(extent.attrib["cy"])
                if x < 0 or y < 0 or width < 0 or height < 0 or x + width > 12192000 or y + height > 6858000:
                    raise ValueError(f"{name} contains an off-canvas shape")
    return {
        "bytes": output.stat().st_size,
        "hyperlinks": hyperlink_count,
        "pictures": picture_count,
        "notes": len(notes),
        "shapes": shape_count,
        "slides": len(slides),
        "validated": True,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--spec")
    parser.add_argument("--output", required=True)
    parser.add_argument("--validate-only", action="store_true")
    args = parser.parse_args()
    output = Path(args.output)
    if args.validate_only:
        receipt = validate_presentation(output)
    else:
        if not args.spec or not Path(args.spec).is_file():
            parser.error("--spec must be a regular file unless --validate-only is used")
        if Path(args.spec).resolve() == output.resolve():
            parser.error("the input and output must be different files")
        if output.is_symlink() or (output.exists() and not output.is_file()):
            parser.error("the output must be a regular file")
        spec = json.loads(Path(args.spec).read_text(encoding="utf-8"))
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output.parent) as staging:
            candidate = Path(staging) / output.name
            build_presentation(spec, candidate, Path(args.spec).resolve().parent, output)
            receipt = validate_presentation(candidate)
            candidate.replace(output)
    print(json.dumps(receipt, ensure_ascii=False, sort_keys=True))



if __name__ == "__main__":
    main()
