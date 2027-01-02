#!/usr/bin/env python3
"""Create a small, editable XLSX workbook using only the Python standard library."""

import argparse
import ast
import json
import math
import operator
import re
import tempfile
import unicodedata
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr
from xml.etree import ElementTree


BINARY_OPERATORS = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
}
UNARY_OPERATORS = {ast.UAdd: operator.pos, ast.USub: operator.neg}


def column_name(index):
    value = ""
    while index:
        index, remainder = divmod(index - 1, 26)
        value = chr(65 + remainder) + value
    return value


def column_index(name):
    value = 0
    for character in name.upper():
        value = value * 26 + ord(character) - 64
    return value


def safe_sheet_name(value):
    cleaned = re.sub(r"[\[\]:*?/\\]", " ", str(value)).strip() or "Sheet1"
    return cleaned[:31].strip("'").strip() or "Sheet1"


def cell_xml(reference, value, style, cached_formula_value=None):
    if value is None:
        return f'<c r="{reference}" s="{style}"/>'
    if isinstance(value, bool):
        return f'<c r="{reference}" s="{style}" t="b"><v>{1 if value else 0}</v></c>'
    if isinstance(value, (int, float)):
        return f'<c r="{reference}" s="{style}"><v>{value}</v></c>'
    text = str(value)
    if text.startswith("="):
        formula = escape(text[1:])
        if isinstance(cached_formula_value, float) and cached_formula_value.is_integer():
            cached_formula_value = int(cached_formula_value)
        cached = "" if cached_formula_value is None else f"<v>{cached_formula_value}</v>"
        return f'<c r="{reference}" s="{style}"><f>{formula}</f>{cached}</c>'
    return (
        f'<c r="{reference}" s="{style}" t="inlineStr">'
        f'<is><t xml:space="preserve">{escape(text)}</t></is></c>'
    )


def evaluate_numeric_expression(node):
    if isinstance(node, ast.Expression):
        return evaluate_numeric_expression(node.body)
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        return node.value
    if isinstance(node, ast.BinOp) and type(node.op) in BINARY_OPERATORS:
        return BINARY_OPERATORS[type(node.op)](
            evaluate_numeric_expression(node.left),
            evaluate_numeric_expression(node.right),
        )
    if isinstance(node, ast.UnaryOp) and type(node.op) in UNARY_OPERATORS:
        return UNARY_OPERATORS[type(node.op)](evaluate_numeric_expression(node.operand))
    raise ValueError("unsupported formula expression")


def cached_cell_value(reference, all_rows, cache, visiting):
    reference = reference.upper()
    if reference in cache:
        return cache[reference]
    if reference in visiting:
        raise ValueError("circular formula reference")
    match = re.fullmatch(r"([A-Z]+)(\d+)", reference)
    if not match:
        raise ValueError("invalid cell reference")
    row_index = int(match.group(2)) - 1
    if row_index < 0 or len(visiting) >= 80:
        raise ValueError("invalid cell reference or excessively deep dependency chain")
    column = column_index(match.group(1)) - 1
    try:
        value = all_rows[row_index][column]
    except IndexError as error:
        raise ValueError("cell reference outside used range") from error
    visiting.add(reference)
    try:
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            if not str(value).startswith("="):
                raise ValueError("formula references a non-numeric cell")
            resolved = formula_cache(value, all_rows, cache, visiting)
            if resolved is None:
                raise ValueError("formula could not be cached")
        else:
            resolved = value
        cache[reference] = resolved
        return resolved
    finally:
        visiting.remove(reference)


def formula_cache(value, all_rows, cache, visiting=None):
    text = str(value)
    if not text.startswith("="):
        return None
    visiting = visiting or set()
    expression = text[1:].strip()
    if len(expression) > 2048 or not re.fullmatch(r"[.A-Za-z0-9+*/:()\s-]+", expression):
        raise ValueError("unsupported characters or oversized formula")

    def replace_sum(match):
        start_column, start_row, end_column, end_row = match.groups()
        if not (1 <= int(start_row) <= int(end_row) <= len(all_rows)
                and 1 <= column_index(start_column) <= column_index(end_column) <= len(all_rows[0])):
            raise ValueError("SUM range outside worksheet")
        values = [
            cached_cell_value(f"{column_name(column)}{row}", all_rows, cache, visiting)
            for row in range(int(start_row), int(end_row) + 1)
            for column in range(
                column_index(start_column),
                column_index(end_column) + 1,
            )
        ]
        return str(sum(values))

    try:
        expression = re.sub(
            r"SUM\(([A-Z]+)(\d+):([A-Z]+)(\d+)\)",
            replace_sum,
            expression,
            flags=re.IGNORECASE,
        )
        expression = re.sub(
            r"\b([A-Z]+\d+)\b",
            lambda match: str(cached_cell_value(match.group(1), all_rows, cache, visiting)),
            expression,
            flags=re.IGNORECASE,
        )
        return evaluate_numeric_expression(ast.parse(expression, mode="eval"))
    except (SyntaxError, ValueError, ArithmeticError, RecursionError) as error:
        raise ValueError(f"cannot calculate formula: {error}") from error


# Built-in Excel formats stay locale-sensitive. Custom formats keep explicit
# currency units and use parentheses for negative amounts.
FORMATS = {"general": 0, "integer": 3, "decimal": 4, "percent": 164,
           "date": 165, "time": 166, "cny": 167, "usd": 168, "eur": 169}
PATTERNS = {
    164: '0.0%;(0.0%);0.0%', 165: 'yyyy-mm-dd', 166: 'hh:mm',
    167: '"¥"#,##0.00;("¥"#,##0.00);"-"', 168: '"$"#,##0.00;("$"#,##0.00);"-"',
    169: '"€"#,##0.00;("€"#,##0.00);"-"',
}


def display_width(text):
    return sum(2 if unicodedata.east_asian_width(ch) in {"W", "F"} else 1
               for ch in text if not unicodedata.combining(ch))


def worksheet_xml(columns, rows, has_drawing=False, formats=None, total_rows=None):
    all_rows = [columns] + rows
    formats = formats or ["general"] * len(columns)
    if len(formats) != len(columns) or any(fmt not in FORMATS for fmt in formats):
        raise ValueError("provide one supported number format per column")
    totals = set(total_rows or [])
    if any(type(i) is not int or not 2 <= i <= len(all_rows) for i in totals):
        raise ValueError("total_rows must reference existing body rows")
    formula_values = {}
    widths = [max(12, min(48, display_width(label) + 6)) for label in columns]
    numeric_styles = [5 + list(FORMATS).index(fmt) for fmt in formats]
    # Widths follow displayed values, even for long formulas.
    for row_no, row in enumerate(all_rows, 1):
        for i, value in enumerate(row):
            fmt = formats[i]
            if isinstance(value, str) and value.startswith("="):
                if row_no == 1:
                    raise ValueError("column labels must be literal text")
                ref = column_name(i + 1) + str(row_no)
                value = cached_cell_value(ref, all_rows, formula_values, set())
            if type(value) in (int, float):
                if not math.isfinite(value):
                    raise ValueError(f"non-finite value in row {row_no}")
                length = max(len(f"{value:,.2f}") + 1, 12 if fmt in {"date", "cny", "usd", "eur"} else 0)
            else:
                length = max(map(display_width, str(value).split("\n")))
            widths[i] = min(48, max(widths[i], length + 4))

    row_parts = []
    for row_no, row in enumerate(all_rows, 1):
        total = row_no in totals or (row_no > 1 and str(row[0]).strip().casefold() in {
            "total", "subtotal", "合计", "总计", "合計", "總計", "gesamt", "итого", "합계",
        })
        lines = 1
        cells = []
        for i, value in enumerate(row):
            ref = column_name(i + 1) + str(row_no)
            numeric = type(value) in (int, float) or ref in formula_values
            if row_no == 1:
                style = 1
            else:
                band = 2 if total else 1 if row_no % 2 == 1 else 0
                if numeric:
                    style = numeric_styles[i] + band * len(FORMATS)
                else:
                    style = 2 + band
            if not numeric:
                usable = max(6, widths[i] - (6 if row_no == 1 else 3))
                lines = max(lines, sum(max(1, math.ceil(display_width(t) / usable)) for t in str(value).split("\n")))
            cells.append(cell_xml(ref, value, style, formula_values.get(ref)))
        height = (32 if row_no == 1 else 27 if total else 24) + 16 * (lines - 1)
        if height > 409:
            raise ValueError(f"row {row_no} exceeds Excel's display height; split the text across rows")
        row_parts.append(f'<row r="{row_no}" ht="{height}" customHeight="1">{"".join(cells)}</row>')
    last_column, last_row = column_name(len(columns)), len(all_rows)
    col_xml = "".join(f'<col min="{i}" max="{i}" width="{width}" customWidth="1"/>'
                      for i, width in enumerate(widths, 1))
    drawing = '<drawing r:id="rId1"/>' if has_drawing else ""
    landscape = sum(widths) > 98
    orientation = "landscape" if landscape else "portrait"
    # Keep an explicit grand total out of the sortable/filterable range.
    filter_end = last_row - 1 if last_row in totals and last_row > 2 else last_row
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheetPr><tabColor rgb="FF00695E"/><pageSetUpPr fitToPage="1"/></sheetPr>
  <dimension ref="A1:{last_column}{last_row}"/>
  <sheetViews><sheetView showGridLines="0" workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>
  <sheetFormatPr defaultRowHeight="17"/>
  <cols>{col_xml}</cols>
  <sheetData>{"".join(row_parts)}</sheetData>
  <autoFilter ref="A1:{last_column}{filter_end}"/>
  <printOptions horizontalCentered="1" gridLines="0"/>
  <pageMargins left="0.48" right="0.48" top="0.65" bottom="0.65" header="0.3" footer="0.3"/>
  <pageSetup paperSize="9" orientation="{orientation}" fitToWidth="1" fitToHeight="0"/>
  <headerFooter><oddFooter>&amp;L&amp;A&amp;R&amp;P / &amp;N</oddFooter></headerFooter>
  {drawing}
</worksheet>"""


def chart_cache(reference, rows, *, numeric):
    match = re.fullmatch(r"([A-Za-z]+)(\d+):([A-Za-z]+)(\d+)", str(reference).strip())
    if not match:
        raise ValueError(f"invalid chart range: {reference}")
    a, top, b, bottom = match.groups()
    c1, c2 = column_index(a), column_index(b)
    top, bottom = int(top), int(bottom)
    if not (1 <= top <= bottom <= len(rows) and 1 <= c1 <= c2 <= len(rows[0])):
        raise ValueError("chart source exceeds the worksheet")
    if c1 != c2 and top != bottom:
        raise ValueError("each chart series needs one row or one column")
    cache, parts = {}, []
    for row in range(top, bottom + 1):
        for col in range(c1, c2 + 1):
            raw = rows[row - 1][col - 1]
            if numeric or str(raw).startswith("="):
                raw = cached_cell_value(column_name(col) + str(row), rows, cache, set())
            parts.append(f'<c:pt idx="{len(parts)}"><c:v>{escape(str(raw))}</c:v></c:pt>')
    tag = "numCache" if numeric else "strCache"
    fmt = "<c:formatCode>General</c:formatCode>" if numeric else ""
    return len(parts), f'<c:{tag}>{fmt}<c:ptCount val="{len(parts)}"/>{"".join(parts)}</c:{tag}>'


def quote_sheet(name):
    return "'" + name.replace("'", "''") + "'"


def chart_range_formula(sheet_name, reference):
    match = re.fullmatch(r"([A-Za-z]+)(\d+):([A-Za-z]+)(\d+)", str(reference).strip())
    if not match:
        raise ValueError(f"invalid chart range: {reference}")
    start_column, start_row, end_column, end_row = match.groups()
    if int(start_row) > int(end_row) or column_index(start_column) > column_index(end_column):
        raise ValueError(f"reversed chart range: {reference}")
    return (
        f"{quote_sheet(sheet_name)}!${start_column.upper()}${start_row}:"
        f"${end_column.upper()}${end_row}"
    )


def chart_xml(sheet_name, chart, chart_index, rows):
    chart_type = str(chart.get("type") or "column").lower()
    if chart_type not in {"column", "bar", "line"}:
        raise ValueError(f"unsupported chart type: {chart_type}")
    title = escape(str(chart.get("title") or "Summary"))
    categories = chart_range_formula(sheet_name, chart.get("categories") or "A2:A2")
    series = chart.get("series") or []
    if not isinstance(series, list) or not series:
        raise ValueError("each chart requires at least one series")
    count, labels_xml = chart_cache(chart.get("categories") or "A2:A2", rows, numeric=False)
    colors = ["00695E", "516E8E", "AC522C", "705A96", "825264"]
    series_xml = []
    for index, item in enumerate(series):
        if not isinstance(item, dict):
            raise ValueError("chart series must contain objects")
        name = escape(str(item.get("name") or f"Series {index + 1}"))
        values = chart_range_formula(sheet_name, item.get("values") or "B2:B2")
        size, values_xml = chart_cache(item.get("values") or "B2:B2", rows, numeric=True)
        if size != count:
            raise ValueError("series and category ranges must contain the same number of data points")
        color = colors[index % len(colors)]
        marker = '<c:marker><c:symbol val="circle"/><c:size val="5"/></c:marker>' if chart_type == "line" else ""
        series_xml.append(
            f'<c:ser><c:idx val="{index}"/><c:order val="{index}"/>'
            f'<c:tx><c:v>{name}</c:v></c:tx>'
            f'<c:spPr><a:solidFill><a:srgbClr val="{color}"/></a:solidFill>'
            f'<a:ln><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:ln></c:spPr>'
            f'{marker}<c:cat><c:strRef><c:f>{escape(categories)}</c:f>{labels_xml}</c:strRef></c:cat>'
            f'<c:val><c:numRef><c:f>{escape(values)}</c:f>{values_xml}</c:numRef></c:val></c:ser>'
        )
    legend = ('<c:legend><c:legendPos val="b"/><c:layout/><c:overlay val="0"/></c:legend>'
              if len(series) > 1 else "")
    category_position, value_position = ("l", "b") if chart_type == "bar" else ("b", "l")
    category_axis = 41000000 + chart_index * 2
    value_axis = category_axis + 1
    if chart_type == "line":
        plot = (
            '<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>'
            + "".join(series_xml)
            + f'<c:smooth val="0"/><c:axId val="{category_axis}"/><c:axId val="{value_axis}"/></c:lineChart>'
        )
    else:
        direction = "bar" if chart_type == "bar" else "col"
        plot = (
            f'<c:barChart><c:barDir val="{direction}"/><c:grouping val="clustered"/><c:varyColors val="0"/>'
            + "".join(series_xml)
            + f'<c:gapWidth val="70"/><c:axId val="{category_axis}"/><c:axId val="{value_axis}"/></c:barChart>'
        )
    return f'''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr sz="1350" b="1"><a:solidFill><a:srgbClr val="112D38"/></a:solidFill><a:latin typeface="Arial"/><a:ea typeface="PingFang SC"/></a:rPr><a:t>{title}</a:t></a:r></a:p></c:rich></c:tx><c:layout/><c:overlay val="0"/></c:title>
    <c:autoTitleDeleted val="0"/><c:plotArea><c:layout/>{plot}
      <c:catAx><c:axId val="{category_axis}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="{category_position}"/><c:tickLblPos val="nextTo"/><c:crossAx val="{value_axis}"/><c:crosses val="autoZero"/><c:auto val="1"/><c:lblAlgn val="ctr"/><c:lblOffset val="100"/></c:catAx>
      <c:valAx><c:axId val="{value_axis}"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="{value_position}"/><c:majorGridlines><c:spPr><a:ln w="6350"><a:solidFill><a:srgbClr val="DEE9E7"/></a:solidFill></a:ln></c:spPr></c:majorGridlines><c:numFmt formatCode="General" sourceLinked="1"/><c:tickLblPos val="nextTo"/><c:crossAx val="{category_axis}"/><c:crosses val="autoZero"/><c:crossBetween val="between"/></c:valAx>
    </c:plotArea>{legend}<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart>
</c:chartSpace>'''


def drawing_parts(charts, first_chart_index, column_count, row_count):
    anchors = []
    occupied = [(0, 0, column_count, row_count)]
    next_row = row_count + 1
    relationships = []
    for offset, chart in enumerate(charts):
        anchor = str(chart.get("anchor") or f"A{next_row + 1}").upper()
        match = re.fullmatch(r"([A-Z]+)(\d+)", anchor)
        if not match:
            raise ValueError(f"invalid chart anchor: {anchor}")
        column = column_index(match.group(1)) - 1
        row = int(match.group(2)) - 1
        width = max(4, min(16, int(chart.get("width_columns") or min(7, column_count))))
        height = max(8, min(30, int(chart.get("height_rows") or 13)))
        if row < 0 or row + height > 1048576 or column + width > 16384:
            raise ValueError("chart exceeds worksheet bounds")
        if any(column < right and column + width > left and row < bottom and row + height > top
               for left, top, right, bottom in occupied):
            raise ValueError(f"chart at {anchor} would cover cells or another chart")
        occupied.append((column, row, column + width, row + height))
        next_row = max(next_row, row + height + 1)
        alt = quoteattr(str(chart.get("description") or chart.get("title") or "Chart"))
        relationship_id = f"rId{offset + 1}"
        chart_index = first_chart_index + offset
        anchors.append(f'''<xdr:twoCellAnchor><xdr:from><xdr:col>{column}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{column + width}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row + height}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{offset + 2}" name="Chart {chart_index}" descr={alt}/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="{relationship_id}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>''')
        relationships.append(f'<Relationship Id="{relationship_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart{chart_index}.xml"/>')
    drawing = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">' + "".join(anchors) + '</xdr:wsDr>'
    rels = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join(relationships) + '</Relationships>'
    return drawing, rels


def styles_xml():
    def xf(font=0, fill=0, border=1, numeric=None):
        fmt = 0 if numeric is None else numeric
        position = "left" if numeric is None else "right"
        return (
            f'<xf numFmtId="{fmt}" fontId="{font}" fillId="{fill}" borderId="{border}" xfId="0" '
            'applyAlignment="1" applyFont="1" applyBorder="1" applyFill="1" applyNumberFormat="1">'
            f'<alignment horizontal="{position}" vertical="center" wrapText="1" indent="1"/></xf>'
        )

    styles = [xf(border=0), xf(1, 2, 0)]
    variants = [(0, 0, 1), (0, 3, 1), (2, 4, 2)]
    styles += [xf(*variant) for variant in variants]
    styles += [xf(*variant, numeric=fmt) for variant in variants for fmt in FORMATS.values()]
    formats = "".join(f'<numFmt numFmtId="{n}" formatCode={quoteattr(pattern)}/>'
                      for n, pattern in PATTERNS.items())
    fills = "".join(f'<fill><patternFill patternType="solid"><fgColor rgb="FF{c}"/>'
                    '<bgColor indexed="64"/></patternFill></fill>' for c in ("112D38", "F1F6F5", "D7EEE9"))
    return f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="{len(PATTERNS)}">{formats}</numFmts>
  <fonts count="3">
    <font><sz val="11"/><color rgb="FF182E36"/><name val="Arial"/></font>
    <font><b/><sz val="11"/><color rgb="FFFFFFFF"/><name val="Arial"/></font>
    <font><b/><sz val="11"/><color rgb="FF00594F"/><name val="Arial"/></font>
  </fonts>
  <fills count="5">
    <fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>{fills}
  </fills>
  <borders count="3">
    <border><left/><right/><top/><bottom/><diagonal/></border>
    <border><left/><right/><top/><bottom style="thin"><color rgb="FFE0EAE8"/></bottom><diagonal/></border>
    <border><left/><right/><top style="thin"><color rgb="FF00695E"/></top><bottom/><diagonal/></border>
  </borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="{len(styles)}">{''.join(styles)}</cellXfs>
  <cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>
</styleSheet>"""


def build_workbook(spec, output):
    title = str(spec.get("title") or "Nola Workbook")
    sheets = spec.get("sheets") or []
    if not isinstance(sheets, list) or not sheets:
        raise ValueError("spec must contain at least one sheet")

    sheet_names = [safe_sheet_name(sheet.get("name", f"Sheet{index}")) for index, sheet in enumerate(sheets, 1)]
    if len({name.casefold() for name in sheet_names}) != len(sheet_names):
        raise ValueError("sheet names must remain unique after Excel normalization")
    print_titles = "".join(
        f'<definedName name="_xlnm.Print_Titles" localSheetId="{i}">{escape(quote_sheet(name))}!$1:$1</definedName>'
        for i, name in enumerate(sheet_names)
    )
    sheet_overrides = "\n".join(
        f'  <Override PartName="/xl/worksheets/sheet{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        for index in range(1, len(sheets) + 1)
    )
    total_charts = sum(len(sheet.get("charts") or []) for sheet in sheets)
    chart_overrides = "\n".join(
        f'  <Override PartName="/xl/charts/chart{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/>'
        for index in range(1, total_charts + 1)
    )
    drawing_overrides = "\n".join(
        f'  <Override PartName="/xl/drawings/drawing{index}.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>'
        for index, sheet in enumerate(sheets, 1) if sheet.get("charts")
    )
    workbook_sheets = "".join(
        f'<sheet name={quoteattr(name)} sheetId="{index}" r:id="rId{index}"/>'
        for index, name in enumerate(sheet_names, 1)
    )
    workbook_relationships = "".join(
        f'<Relationship Id="rId{index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{index}.xml"/>'
        for index in range(1, len(sheets) + 1)
    )
    workbook_relationships += (
        f'<Relationship Id="rId{len(sheets) + 1}" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" '
        'Target="styles.xml"/>'
    )

    with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as package:
        package.writestr(
            "[Content_Types].xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
{sheet_overrides}
{chart_overrides}
{drawing_overrides}
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
  <Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>
</Types>""",
        )
        package.writestr(
            "_rels/.rels",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>
</Relationships>""",
        )
        package.writestr(
            "docProps/core.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{escape(title)}</dc:title><dc:creator>Nola</dc:creator></cp:coreProperties>""",
        )
        package.writestr(
            "docProps/app.xml",
            """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>Nola</Application></Properties>""",
        )
        package.writestr(
            "xl/workbook.xml",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{workbook_sheets}</sheets><definedNames>{print_titles}</definedNames><calcPr calcId="191029" fullCalcOnLoad="1" forceFullCalc="1"/></workbook>""",
        )
        package.writestr(
            "xl/_rels/workbook.xml.rels",
            f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{workbook_relationships}</Relationships>""",
        )
        package.writestr("xl/styles.xml", styles_xml())
        next_chart_index = 1
        for index, sheet in enumerate(sheets, 1):
            columns = [str(value) for value in (sheet.get("columns") or [])]
            rows = sheet.get("rows") or []
            if not columns:
                raise ValueError(f"sheet {index} has no columns")
            if len(columns) > 16384 or len(rows) > 1048575:
                raise ValueError(f"sheet {index} exceeds Excel dimensions")
            if any(not isinstance(row, list) or len(row) != len(columns) for row in rows):
                raise ValueError(f"sheet {index} row width does not match columns")
            charts = sheet.get("charts") or []
            if not isinstance(charts, list):
                raise ValueError(f"sheet {index} charts must be a list")
            package.writestr(
                f"xl/worksheets/sheet{index}.xml",
                worksheet_xml(columns, rows, has_drawing=bool(charts),
                              formats=sheet.get("formats"), total_rows=sheet.get("total_rows")),
            )
            if charts:
                package.writestr(
                    f"xl/worksheets/_rels/sheet{index}.xml.rels",
                    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing%d.xml"/></Relationships>' % index,
                )
                drawing, relationships = drawing_parts(charts, next_chart_index, len(columns), len(rows) + 1)
                package.writestr(f"xl/drawings/drawing{index}.xml", drawing)
                package.writestr(f"xl/drawings/_rels/drawing{index}.xml.rels", relationships)
                for offset, chart in enumerate(charts):
                    chart_index = next_chart_index + offset
                    package.writestr(
                        f"xl/charts/chart{chart_index}.xml",
                        chart_xml(sheet_names[index - 1], chart, chart_index, [columns] + rows),
                    )
                next_chart_index += len(charts)


def validate_workbook(output):
    required = {"[Content_Types].xml", "xl/workbook.xml", "xl/styles.xml"}
    if not output.is_file():
        raise ValueError("the output must be a regular file")
    with zipfile.ZipFile(output) as package:
        names = set(package.namelist())
        missing = sorted(required - names)
        if missing:
            raise ValueError(f"workbook is missing required parts: {', '.join(missing)}")
        sheets = sorted(name for name in names if re.fullmatch(r"xl/worksheets/sheet\d+\.xml", name))
        if not sheets:
            raise ValueError("workbook has no worksheets")
        charts = sorted(name for name in names if re.fullmatch(r"xl/charts/chart\d+\.xml", name))
        formulas = 0
        ns = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
        for name in names:
            if not name.endswith((".xml", ".rels")):
                continue
            if name not in sheets:
                ElementTree.fromstring(package.read(name))
                continue
            with package.open(name) as stream:
                for _, cell in ElementTree.iterparse(stream):
                    if cell.tag == ns + "row":
                        cell.clear()
                    elif cell.tag == ns + "c" and cell.find(ns + "f") is not None:
                        formulas += 1
                        if not cell.findtext(ns + "v") or cell.get("t") == "e":
                            raise ValueError(f"{name} {cell.get('r')} has no usable cached formula value")
    return {
        "bytes": output.stat().st_size,
        "formulas": formulas,
        "charts": len(charts),
        "sheets": len(sheets),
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
        receipt = validate_workbook(output)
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
            build_workbook(spec, candidate)
            receipt = validate_workbook(candidate)
            candidate.replace(output)
    print(json.dumps(receipt, ensure_ascii=False, sort_keys=True))



if __name__ == "__main__":
    main()
