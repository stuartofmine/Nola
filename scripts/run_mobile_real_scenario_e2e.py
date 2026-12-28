#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""
Real-scenario, zero-mock mobile E2E harness for iOS and Android:
1. Generates real complex binary fixtures:
   - Real Apple HEIC image (`sips -s format heic` from a real multi-color PNG)
   - Real 12-sheet Chinese/English OpenXML `.xlsx` with `sharedStrings.xml`
   - Real 6-slide Chinese/English OpenXML `.pptx`
   - Real multi-page `.pdf`
   - Real oversized multi-sheet `.xlsx` exceeding the cumulative decompressed byte budget
2. Starts a strict OpenAI-compatible Vision + Tool-Calling Model Server that:
   - Rejects `image/heic` with HTTP 400 (mirroring OpenAI / Anthropic / Gemini)
   - Validates real JPEG vision payloads & document content
   - Drives real multi-turn SSE streaming (`reasoning_content`, `content`, `tool_calls`, `usage`)
   - Supports a slow-stream trigger (`[E2E_SLOW_STREAM]`) for real mid-stream cancellation tests
   (Or uses a live external model when `NOLA_LIVE_MODEL_URL` is configured.)
3. Boots a real `nola web` Host binary against an isolated SQLite v2 store + workspace.
4. Executes:
   - iOS Simulator real-Host + real-HEIC XCTest (`IOSRealHostComplexScenarioTests`)
   - Android real-Host + real-XLSX/PPTX JVM integration test (`RealHostComplexScenarioE2ETest`)

Optional paid Android queue check: --android-openai-queue. Requires a current
target/debug/nola and OPENAI_API_KEY. Runs only the JVM client and the isolated
Host, without the fixture server, a local model, or an Android emulator.
"""

import argparse
import base64
import contextlib
import http.server
import hashlib
import json
import os
import re
import secrets
import shutil
import socket
import socketserver
import sqlite3
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
import zlib
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parent.parent


def find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_real_png(width: int = 320, height: int = 240) -> bytes:
    """Create a real valid RGB PNG image (no external Python image libs required)."""
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter type 0
        for x in range(width):
            raw.append((x * 255) // max(1, width - 1))
            raw.append((y * 255) // max(1, height - 1))
            raw.append(((x + y) * 127) // max(1, width + height - 2))

    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 6))
        + chunk(b"IEND", b"")
    )


def generate_real_fixtures(fixture_dir: Path) -> dict[str, Path]:
    fixture_dir.mkdir(parents=True, exist_ok=True)
    files: dict[str, Path] = {}

    # 1. Real PNG -> Real HEIC via macOS `sips`
    png_path = fixture_dir / "source_photo.png"
    png_path.write_bytes(make_real_png(320, 240))
    heic_path = fixture_dir / "iphone_photo.heic"
    subprocess.run(
        ["/usr/bin/sips", "-s", "format", "heic", str(png_path), "--out", str(heic_path)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    assert heic_path.exists() and heic_path.stat().st_size > 256, "Failed to generate real HEIC"
    files["heic"] = heic_path

    # 2. Real 12-sheet Chinese/English OpenXML `.xlsx`
    xlsx_path = fixture_dir / "quarterly_report.xlsx"
    shared_strings = [
        "季度财务汇总",
        "华东区营收",
        "Q4 净利润",
        "Nola-XLSX-Sentinel-2026",
        "移动端数据链路验收",
    ]
    ss_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        f'count="{len(shared_strings)}" uniqueCount="{len(shared_strings)}">'
        + "".join(f"<si><t>{s}</t></si>" for s in shared_strings)
        + "</sst>"
    )
    def workbook(zf, count):
        office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
        package = "http://schemas.openxmlformats.org/package/2006"
        sheet = "application/vnd.openxmlformats-officedocument.spreadsheetml"
        names, links, parts = [], [], []
        for index in range(1, count + 1):
            target = f"worksheets/sheet{index}.xml"
            names.append(f'<sheet name="Sheet-{index}" sheetId="{index}" r:id="rId{index}"/>')
            links.append(f'<Relationship Id="rId{index}" Type="{office}/worksheet" Target="{target}"/>')
            parts.append(f'<Override PartName="/xl/{target}" ContentType="{sheet}.worksheet+xml"/>')
        zf.writestr("_rels/.rels", f'<Relationships xmlns="{package}/relationships">'
                    f'<Relationship Id="rId1" Type="{office}/officeDocument" Target="xl/workbook.xml"/></Relationships>')
        zf.writestr("xl/workbook.xml", '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
                    f'xmlns:r="{office}"><sheets>{"".join(names)}</sheets></workbook>')
        zf.writestr("xl/_rels/workbook.xml.rels", f'<Relationships xmlns="{package}/relationships">'
                    f'<Relationship Id="strings" Type="{office}/sharedStrings" Target="sharedStrings.xml"/>'
                    + "".join(links) + "</Relationships>")
        zf.writestr("[Content_Types].xml", f'<Types xmlns="{package}/content-types">'
                    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                    f'<Override PartName="/xl/workbook.xml" ContentType="{sheet}.sheet.main+xml"/>'
                    f'<Override PartName="/xl/sharedStrings.xml" ContentType="{sheet}.sharedStrings+xml"/>'
                    + "".join(parts) + "</Types>")
        zf.writestr("xl/sharedStrings.xml", ss_xml)

    with zipfile.ZipFile(xlsx_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        workbook(zf, 12)
        for idx in range(1, 13):
            sheet_xml = (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
                "<sheetData>"
                f'<row r="1"><c r="A1" t="s"><v>{(idx - 1) % len(shared_strings)}</v></c>'
                f'<c r="B1"><v>{idx * 1024}</v></c></row>'
                f'<row r="2"><c r="A2" t="inlineStr"><is><t>Sheet-{idx}-Marker</t></is></c></row>'
                "</sheetData></worksheet>"
            )
            zf.writestr(f"xl/worksheets/sheet{idx}.xml", sheet_xml)
    files["xlsx"] = xlsx_path

    # 3. Real 6-slide Chinese/English OpenXML `.pptx`
    pptx_path = fixture_dir / "architecture_deck.pptx"
    with zipfile.ZipFile(pptx_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for idx in range(1, 7):
            slide_xml = (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
                'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">'
                "<p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r>"
                f"<a:t>第{idx}页：Nola-PPTX-Sentinel-{idx}</a:t>"
                "</a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"
            )
            zf.writestr(f"ppt/slides/slide{idx}.xml", slide_xml)
    files["pptx"] = pptx_path

    # 4. Real oversized multi-sheet `.xlsx` (72 sheets x ~1 MiB XML > 64 MiB cumulative budget)
    bomb_path = fixture_dir / "zip_bomb_oversized.xlsx"
    padding = "A" * 1024
    big_row = "".join(
        f'<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{padding}</t></is></c></row>'
        for r in range(1, 950)
    )
    big_sheet = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        f"<sheetData>{big_row}</sheetData></worksheet>"
    )
    with zipfile.ZipFile(bomb_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        workbook(zf, 72)
        for idx in range(1, 73):
            zf.writestr(f"xl/worksheets/sheet{idx}.xml", big_sheet)
    files["xlsx_oversized"] = bomb_path

    # 5. Real PDF binary
    pdf_path = fixture_dir / "spec_document.pdf"
    stream = b"BT /F1 12 Tf 72 720 Td (Nola PDF E2E) Tj ET\n"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R "
        b"/Resources << /Font << /F1 5 0 R >> >> >>",
        b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"endstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    pdf = bytearray(b"%PDF-1.4\n")
    offsets = []
    for index, obj in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf.extend(b"%d 0 obj\n" % index + obj + b"\nendobj\n")
    xref = len(pdf)
    pdf.extend(b"xref\n0 6\n0000000000 65535 f \n")
    for offset in offsets:
        pdf.extend(b"%010d 00000 n \n" % offset)
    pdf.extend(b"trailer << /Root 1 0 R /Size 6 >>\nstartxref\n%d\n%%%%EOF\n" % xref)
    pdf_path.write_bytes(pdf)
    files["pdf"] = pdf_path
    return files


class StrictVisionToolModelServer:
    """
    Real HTTP + SSE OpenAI-compatible server used by live `nola web`:
    - Strictly rejects `image/heic` with HTTP 400 (like OpenAI/Anthropic/Gemini).
    - Records every received request so tests can assert real vision/tool payloads.
    - Supports multi-turn scenarios:
      * `[E2E_VISION]` -> requires real `data:image/jpeg;base64,` part, verifies JPEG magic bytes.
      * `[E2E_TOOL_APPROVAL]` -> emits real `write_file` tool_call overwriting `e2e_target.txt`
        so `nola web` triggers real `permission_requested` -> `permission_resolved` -> tool exec!
      * `[E2E_SLOW_STREAM]` -> emits reasoning + partial text then trickles chunks for real cancel!
    """

    def __init__(self, port: int):
        self.port = port
        self.requests_log: list[dict] = []
        self.lock = threading.Lock()
        self.httpd: socketserver.ThreadingTCPServer | None = None
        self.thread: threading.Thread | None = None

    def start(self):
        parent = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt, *args):
                pass

            def do_GET(self):
                if self.path.rstrip("/").endswith("/models"):
                    body = json.dumps({
                        "object": "list",
                        "data": [{
                            "id": "e2e-vision-pro",
                            "object": "model",
                            "context_length": 131072,
                            "architecture": {"input_modalities": ["text", "image"]},
                            "supported_parameters": ["tools", "reasoning", "temperature"],
                        }],
                    }).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def _send_sse(self, chunks: list[dict], delay_after_first: float = 0.0):
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "close")
                self.end_headers()
                try:
                    for idx, ch in enumerate(chunks):
                        line = f"data: {json.dumps(ch, ensure_ascii=False)}\n\n".encode("utf-8")
                        self.wfile.write(line)
                        self.wfile.flush()
                        if delay_after_first > 0 and idx >= 1:
                            time.sleep(delay_after_first)
                    self.wfile.write(b"data: [DONE]\n\n")
                    self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError, OSError):
                    pass

            def do_POST(self):
                length = int(self.headers.get("Content-Length", "0"))
                raw = self.rfile.read(length)
                payload = json.loads(raw.decode("utf-8"))
                messages = payload.get("messages", [])

                # Strictly inspect all image_url / media parts for illegal HEIC
                seen_jpegs = 0
                for msg in messages:
                    content = msg.get("content")
                    if isinstance(content, list):
                        for part in content:
                            if not isinstance(part, dict):
                                continue
                            url = ""
                            if part.get("type") == "image_url":
                                url = (part.get("image_url") or {}).get("url", "")
                            if "image/heic" in url.lower() or "image/heif" in url.lower():
                                err = json.dumps({
                                    "error": {
                                        "message": "Invalid image format: image/heic is not supported by vision API",
                                        "type": "invalid_request_error",
                                    }
                                }).encode("utf-8")
                                self.send_response(400)
                                self.send_header("Content-Type", "application/json")
                                self.send_header("Content-Length", str(len(err)))
                                self.end_headers()
                                self.wfile.write(err)
                                return
                            if url.startswith("data:image/jpeg;base64,"):
                                b64 = url.split(",", 1)[1]
                                img_bytes = base64.b64decode(b64)
                                if img_bytes[:3] == b"\xff\xd8\xff":
                                    seen_jpegs += 1

                last_user_text = ""
                has_tool_result = False
                for msg in reversed(messages):
                    role = msg.get("role")
                    if role == "tool":
                        has_tool_result = True
                    if role == "user" and not last_user_text:
                        c = msg.get("content")
                        candidate_text = ""
                        if isinstance(c, str):
                            candidate_text = c
                        elif isinstance(c, list):
                            candidate_text = " ".join(
                                p.get("text", "") for p in c if isinstance(p, dict) and p.get("type") == "text"
                            )
                        cleaned_candidate = re.sub(
                            r"\s*<runtime_reminder\b[^>]*>.*?</runtime_reminder>\s*",
                            "",
                            candidate_text,
                            flags=re.S,
                        ).strip()
                        if not cleaned_candidate:
                            continue
                        last_user_text = cleaned_candidate

                with parent.lock:
                    parent.requests_log.append({
                        "model": payload.get("model"),
                        "seen_jpegs": seen_jpegs,
                        "last_user_text": last_user_text[:200],
                        "has_tool_result": has_tool_result,
                    })

                if last_user_text in {"[E2E_DIRECT_APPROVAL]", "[E2E_CUSTOM_READ]", "[E2E_DEVICE_READ]", "[E2E_SOURCE_OFF]", "[E2E_ANDROID_READ]", "[E2E_ANDROID_HEALTH]", "[E2E_ANDROID_QUESTION]"}:
                    offered = {t.get("function", {}).get("name") for t in payload.get("tools", [])}
                    native = ["device_search_contacts", "device_search_calendar_events", "device_search_reminders"]
                    last = max(i for i, m in enumerate(messages) if m.get("role") == "user" and last_user_text in str(m))
                    results = [m for m in messages[last + 1:] if m.get("role") == "tool"]
                    state = "unexpected"
                    calls = []
                    if last_user_text == "[E2E_DIRECT_APPROVAL]":
                        if results:
                            state = "reviewed"
                        else:
                            calls = [("write_file", {"path": "review.txt", "content": "new",
                                                     "expected_sha256": hashlib.sha256(b"old").hexdigest()})]
                    elif last_user_text == "[E2E_ANDROID_QUESTION]":
                        if not results and "request_user_input" in offered:
                            calls = [("request_user_input", {"question": "Select a report", "options": ["Sales", "Inventory"]})]
                        elif results and "Sales" in str(results[-1].get("content")):
                            state = "answered"
                    elif any(value in str(messages[:last + 1]) for value in (
                        "FixturePayload", "fixture@example.invalid", "NolaFixtureCalendar", "NolaFixtureReminder", '"weight_at"', '"failed_metrics"'
                    )):
                        state = "leaked"
                    elif last_user_text == "[E2E_SOURCE_OFF]":
                        state = "off" if not offered.intersection(native + ["data_source_query", "device_read_health"]) else "exposed"
                    elif last_user_text == "[E2E_CUSTOM_READ]" and "data_source_query" in offered:
                        if not results:
                            calls = [("data_source_query", {})]
                        elif len(results) == 1:
                            source = re.search(r"[A-Fa-f0-9-]{36}", str(results[0].get("content")))
                            if source and "FixtureFeed" in str(results[0]):
                                calls = [("data_source_query", {"source_id": source.group(), "query": "NolaFixture", "limit": 20})]
                            else:
                                state = "list_failed"
                        elif all(f"FixturePayload-{i} " in str(results[-1]) for i in range(20)):
                            state = "ok"
                        else:
                            state = "read_failed"
                    elif last_user_text in {"[E2E_ANDROID_READ]", "[E2E_ANDROID_HEALTH]"}:
                        health = last_user_text == "[E2E_ANDROID_HEALTH]"
                        if not offered.issuperset(native + ["data_source_query"] + (["device_read_health"] if health else [])):
                            state = "missing_tools"
                        elif not results:
                            calls = [(name, {"query": "NolaFixture", "limit": 2}) for name in native]
                            calls.append(("data_source_query", {"source_id": "81a97a1d-5267-4b34-914a-9815df9e0262"}))
                            if health:
                                calls.append(("device_read_health", {"metrics": ["steps", "weight"], "start_date": "-2d", "end_date": "-1d"}))
                        else:
                            values = ["fixture@example.invalid", "NolaFixtureCalendar", "minutes_before", "FixturePayload"]
                            missing = [str(i) for i, value in enumerate(values) if value not in str(results)]
                            if health:
                                raw = next((r["content"] for r in results if r.get("name") == "device_read_health"), "{}")
                                report = json.loads(raw)
                                days = report.get("days", [])
                                if ([(d.get("steps"), d.get("weight")) for d in days] != [(1232, 63), (1231, 62)]
                                        or days[0].get("date") == days[1].get("date")
                                        or report.get("units") != {"steps": "steps", "weight": "kg"}
                                        or report.get("failed_metrics") != []):
                                    missing.append("health")
                            state = "missing_results_" + "_".join(missing) if missing else "android"
                    elif last_user_text == "[E2E_DEVICE_READ]":
                        if not offered.issuperset(native):
                            state = "missing_" + "_".join(sorted(set(native) - offered))
                        elif not results:
                            calls = [(name, {"query": "NolaFixture", "limit": 2}) for name in native]
                        else:
                            values = ["fixture@example.invalid", "NolaFixtureCalendar", "NolaFixtureReminder"]
                            missing = [str(i) for i, value in enumerate(values) if value not in str(results)]
                            state = "missing_results_" + "_".join(missing) if missing else "device"
                    delta = {"content": f"SOURCE_{state}"}
                    if calls:
                        delta = {"tool_calls": [
                            {"index": i, "id": f"call_src_{len(results)}_{i}", "type": "function",
                             "function": {"name": name, "arguments": json.dumps(args)}}
                            for i, (name, args) in enumerate(calls)
                        ]}
                    self._send_sse([
                        {"id": "cmpl-source", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                        {"id": "cmpl-source", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls" if calls else "stop"}]},
                    ])
                    return

                if last_user_text in {"[E2E_HEALTH_IDLE]", "[E2E_HEALTH_READ]", "[E2E_HEALTH_DISABLED]"}:
                    tool_name = "device_read_health"
                    offered = any(t.get("function", {}).get("name") == tool_name for t in payload.get("tools", []))
                    last = max(i for i, m in enumerate(messages) if m.get("role") == "user" and last_user_text in str(m))
                    results = [m for m in messages[last + 1:] if m.get("role") == "tool"]
                    state = "unexpected"
                    if "6543" in str(messages[:last + 1]) or "[DataSource:" in str(messages[:last + 1]):
                        state = "leaked"
                    elif last_user_text == "[E2E_HEALTH_DISABLED]" and not offered:
                        state = "absent"
                    elif last_user_text == "[E2E_HEALTH_IDLE]" and offered:
                        state = "idle"
                    elif last_user_text == "[E2E_HEALTH_READ]" and offered:
                        if not results:
                            args = {"metrics": ["steps", "sleep", "distance"], "start_date": "-2d", "end_date": "today"}
                            call = {"index": 0, "id": "call_health", "type": "function",
                                    "function": {"name": tool_name, "arguments": json.dumps(args)}}
                            self._send_sse([
                                {"id": "cmpl-health", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": None}]},
                                {"id": "cmpl-health", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]},
                            ])
                            return
                        data = str(results[-1].get("content"))
                        if data.count("3210") == 2 and data.count("7.25") == 2 and "6543" in data and "distance" in data:
                            state = "sample"
                        else:
                            state = "invalid_result"
                    self._send_sse([
                        {"id": "cmpl-health", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "content": f"HEALTH_{state}"}, "finish_reason": None}]},
                        {"id": "cmpl-health", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]},
                    ])
                    return

                if "[E2E_VISION]" in last_user_text:
                    if seen_jpegs == 0:
                        err = json.dumps({
                            "error": {
                                "message": "Expected a real JPEG image attachment in vision request, got 0",
                                "type": "invalid_request_error",
                            }
                        }).encode("utf-8")
                        self.send_response(400)
                        self.send_header("Content-Type", "application/json")
                        self.send_header("Content-Length", str(len(err)))
                        self.end_headers()
                        self.wfile.write(err)
                        return
                    reply = f"VISION_JPEG_VERIFIED:{seen_jpegs}"
                    self._send_sse([
                        {"id": "cmpl-v1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "reasoning_content": "Inspecting uploaded JPEG image."}, "finish_reason": None}]},
                        {"id": "cmpl-v1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": reply}, "finish_reason": None}]},
                        {"id": "cmpl-v1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1200, "completion_tokens": 24, "total_tokens": 1224, "prompt_tokens_details": {"cached_tokens": 960}}},
                    ])
                    return

                if "[E2E_TOOL_APPROVAL]" in last_user_text and not has_tool_result:
                    args_json = json.dumps({
                        "command": "printf 'APPROVED_BY_MOBILE_E2E\\n' > e2e_target.txt",
                    })
                    self._send_sse([
                        {"id": "cmpl-t1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "reasoning_content": "Updating e2e_target.txt via bash requires approval under cautious mode."}, "finish_reason": None}]},
                        {"id": "cmpl-t1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": "call_e2e_bash_1", "type": "function", "function": {"name": "bash", "arguments": args_json}}]}, "finish_reason": None}]},
                        {"id": "cmpl-t1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 1400, "completion_tokens": 36, "total_tokens": 1436, "prompt_tokens_details": {"cached_tokens": 1120}}},
                    ])
                    return

                if "[E2E_TOOL_APPROVAL]" in last_user_text and has_tool_result:
                    self._send_sse([
                        {"id": "cmpl-t2", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "content": "TOOL_APPROVAL_FLOW_VERIFIED"}, "finish_reason": None}]},
                        {"id": "cmpl-t2", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1600, "completion_tokens": 18, "total_tokens": 1618, "prompt_tokens_details": {"cached_tokens": 1360}}},
                    ])
                    return

                if "[E2E_SCROLL_STREAM]" in last_user_text:
                    chunks = [
                        {"id": "cmpl-scroll", "object": "chat.completion.chunk",
                         "choices": [{"index": 0, "delta": {"content": f"**Section {i}** — 滚动阅读与内容更新。\n\n"},
                                      "finish_reason": None}]} for i in range(400)
                    ]
                    chunks.append({"id": "cmpl-scroll", "object": "chat.completion.chunk",
                                   "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})
                    self._send_sse(chunks, delay_after_first=0.02)
                    return

                if "[E2E_SLOW_STREAM]" in last_user_text:
                    chunks = [
                        {"id": "cmpl-s1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "reasoning_content": "SLOW_REASONING_PARTIAL"}, "finish_reason": None}]},
                        {"id": "cmpl-s1", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"content": "SLOW_TEXT_PARTIAL_START "}, "finish_reason": None}]},
                    ]
                    for i in range(40):
                        chunks.append({
                            "id": "cmpl-s1",
                            "object": "chat.completion.chunk",
                            "choices": [{"index": 0, "delta": {"content": f"chunk-{i} "}, "finish_reason": None}],
                        })
                    chunks.append({
                        "id": "cmpl-s1",
                        "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 500, "completion_tokens": 80, "total_tokens": 580},
                    })
                    self._send_sse(chunks, delay_after_first=0.18)
                    return

                self._send_sse([
                    {"id": "cmpl-ok", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {"role": "assistant", "content": f"ECHO_OK:{last_user_text[:60]}"}, "finish_reason": None}]},
                    {"id": "cmpl-ok", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 400, "completion_tokens": 16, "total_tokens": 416, "prompt_tokens_details": {"cached_tokens": 300}}},
                ])

        socketserver.ThreadingTCPServer.allow_reuse_address = True
        self.httpd = socketserver.ThreadingTCPServer(("127.0.0.1", self.port), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()


def ensure_nola_binary() -> Path:
    debug_bin = ROOT_DIR / "target" / "debug" / "nola"
    # An existing executable may predate the Core being built into the apps.
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "nola-app", "--bin", "nola"],
        cwd=str(ROOT_DIR), stdin=subprocess.DEVNULL, check=True,
    )
    return debug_bin


def wait_for_health(url: str, timeout_secs: float = 20.0):
    deadline = time.time() + timeout_secs
    last_err = None
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=1.5) as resp:
                if resp.status == 200:
                    return
        except Exception as e:
            last_err = e
        time.sleep(0.15)
    raise RuntimeError(f"nola web failed to become healthy at {url}: {last_err}")


@contextlib.contextmanager
def ios_reconnect_host(binary: Path, fixtures: Path, token: str):
    """Use a closed loopback port, then bring a real Host up on the same port."""
    stop = threading.Event()
    with tempfile.TemporaryDirectory(prefix="nola-reconnect-") as home:
        # On Darwin an open socket bound without listen() can time out instead
        # of returning ECONNREFUSED. Release it before the simulator connects.
        port = find_free_port()

        def run():
            while not stop.wait(0.05):
                if (fixtures / "reconnect-start").exists():
                    break
            else:
                return
            env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=home, NOLA_HOME=home,
                       NOLA_DB_PATH=str(Path(home) / "reconnect.db"), NOLA_WEB_ACCESS_TOKEN=token,
                       NOLA_PROJECT_ROOT=home, NOLA_CLI_PROJECT_ROOT=home)
            with subprocess.Popen(
                [str(binary), "web", "--host", "127.0.0.1", "--port", str(port),
                 "--web-root", str(ROOT_DIR / "apps/web")],
                cwd=home, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            ) as server:
                try:
                    wait_for_health(f"http://127.0.0.1:{port}/api/health", timeout_secs=10)
                    (fixtures / "reconnect-ready").touch()
                    stop.wait()
                finally:
                    server.terminate()
                    try:
                        server.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        server.kill()

        worker = threading.Thread(target=run, daemon=True)
        worker.start()
        try:
            yield str(port)
        finally:
            stop.set()
            worker.join()


def find_available_ios_simulator() -> str | None:
    try:
        out = subprocess.check_output(
            ["xcrun", "simctl", "list", "devices", "available", "-j"],
            text=True,
        )
        data = json.loads(out)
    except Exception:
        return None
    for runtime, devices in data.get("devices", {}).items():
        if "iOS" not in runtime:
            continue
        for d in devices:
            if os.getenv("NOLA_DATA_TOOLS_SIMULATOR") == d.get("udid") and d.get("name") == "Nola-Data-Tools-E2E":
                return d["udid"]
            if not d.get("isAvailable") or os.getenv("NOLA_DATA_TOOLS_SIMULATOR"):
                continue
            if d.get("name") == "Nola-Visual-iPhone16Pro":
                return d["udid"]
    if os.getenv("NOLA_DATA_TOOLS_SIMULATOR"):
        raise RuntimeError("Expected an isolated Nola-Data-Tools-E2E simulator")
    from run_mobile_visual_e2e import find_or_create_ios_simulator
    return find_or_create_ios_simulator()[0]


def run_android_history_ui(adb, run_id: str, avd: str, out: Path, scheme: str) -> None:
    # A separate instrumentation process lets SQLite prepare its isolated journal
    # before the app opens the Core connection.
    result = subprocess.run([
        *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
        "com.nola.RealModelE2EAndroidTest#automationActivityReadsWithoutComposer",
        "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
        "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
    ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=120)
    if result.returncode or "OK (1 test)" not in result.stdout:
        failure = subprocess.run(
            [*adb, "exec-out", "run-as", "com.nola", "cat", "files/e2e-screenshots/android-source-failure.png"],
            capture_output=True, timeout=10,
        )
        if failure.stdout.startswith(b"\x89PNG"):
            (out / f"android-source-failure_{scheme}.png").write_bytes(failure.stdout)
        raise RuntimeError(f"Android run history failed ({scheme})\n" + result.stdout[:3500])
    for name in ("android-run-detail-0", "android-run-detail-1", "android-run-history-0", "android-run-history-1", "android-source-empty",
                 "android-source-manage", "android-source-choices", "android-source-selected", "android-source-revoked",
                 "android-webhook-guide"):
        data = subprocess.check_output([*adb, "exec-out", "run-as", "com.nola", "cat", f"files/e2e-screenshots/{name}.png"])
        if not data.startswith(b"\x89PNG"):
            raise RuntimeError(f"Missing {name} screenshot")
        (out / f"{name}_{scheme}.png").write_bytes(data)
    print(f"==> Android read-only activity history and automation sources passed in {scheme} mode")


def verify_android_permission_retry(adb, port: int, run_id: str, avd: str, out: Path, scheme: str, token: str) -> None:
    """Start offline, then restore only this fixture's reverse mapping while the draft is open."""
    from run_mobile_visual_e2e import adb_screencap

    route = f"tcp:{port}"
    cmd = [
        *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
        "com.nola.RealModelE2EAndroidTest#pairedPermissionRetryRetainsDraft",
        "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
        "-e", "testPermissionRetry", "true", "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
    ]
    with subprocess.Popen(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        restored = False
        deadline = time.monotonic() + 110
        try:
            while True:
                try:
                    output, _ = process.communicate(timeout=1)
                    break
                except subprocess.TimeoutExpired:
                    if time.monotonic() > deadline:
                        raise RuntimeError(f"Timed out waiting for Android permission retry ({scheme})")
                    if restored:
                        continue
                    ready = subprocess.run([
                        *adb, "shell", "run-as", "com.nola", "test", "-s",
                        "files/e2e-screenshots/android-permission-failed.png",
                    ], capture_output=True, timeout=5)
                    if ready.returncode == 0:
                        subprocess.run([*adb, "reverse", route, route], check=True, timeout=10)
                        restored = True
                        subprocess.run([*adb, "shell", "run-as", "com.nola", "touch",
                                        "files/nola-host-e2e-permission-online"], check=True, timeout=5)
            if process.returncode or not restored or "OK (1 test)" not in output:
                adb_screencap(adb, out / f"android-permission-error_{scheme}.png")
                raise RuntimeError(f"Android permission retry failed ({scheme})\n" + output.replace(token, "<redacted>")[:3500])
        finally:
            if process.poll() is None:
                process.kill()
                process.communicate()
            if restored:
                subprocess.run([*adb, "reverse", "--remove", route], check=True, timeout=10)
    for state in ("failed", "restored"):
        name = f"android-permission-{state}"
        screenshot = subprocess.check_output([
            *adb, "exec-out", "run-as", "com.nola", "cat", f"files/e2e-screenshots/{name}.png",
        ], timeout=10)
        if not screenshot.startswith(b"\x89PNG"):
            raise RuntimeError(f"Missing {name} screenshot")
        (out / f"{name}_{scheme}.png").write_bytes(screenshot)
    print(f"==> Android permission failed offline, blocked send and recovered with draft in {scheme} mode")


def verify_android_tool_activity(adb, run_id: str, avd: str, out: Path, scheme: str, model_port: int) -> None:
    """Approve a real on-device file change and inspect the resulting conversation history."""
    from run_mobile_visual_e2e import adb_screencap

    route = f"tcp:{model_port}"
    subprocess.run([*adb, "reverse", route, route], check=True, timeout=10)
    try:
        result = subprocess.run([
            *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
            "com.nola.RealModelE2EAndroidTest#directApprovalScope",
            "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
            "-e", "dataToolFixturePort", str(model_port), "-e", "realLlmToolCalls", "true",
            "-e", "testToolCancellation", "true",
            "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
        ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=240)
        failed = result.returncode or "OK (1 test)" not in result.stdout
        if failed:
            snapshot = subprocess.run([
                *adb, "exec-out", "run-as", "com.nola", "cat", "files/e2e-screenshots/android-tool-failure.png",
            ], capture_output=True, timeout=10)
            failure = out / f"android-tool-error_{scheme}.png"
            if snapshot.stdout.startswith(b"\x89PNG"):
                failure.write_bytes(snapshot.stdout)
            else:
                adb_screencap(adb, failure)
        for name in ("android-direct-approval", "android-tool-activity", "android-tool-result", "android-tool-parameters",
                     "android-tool-cancelled", "android-queue-running", "android-queue-paused", "android-queue-text-only"):
            data = subprocess.run([
                *adb, "exec-out", "run-as", "com.nola", "cat", f"files/e2e-screenshots/{name}.png",
            ], capture_output=True, timeout=10).stdout
            if not data.startswith(b"\x89PNG"):
                if failed:
                    continue
                raise RuntimeError(f"Missing {name} screenshot")
            (out / f"{name}_{scheme}.png").write_bytes(data)
        if failed:
            raise RuntimeError(f"Android direct approval failed ({scheme})\n" + result.stdout[:3000])
        print(f"==> Android cautious send, file change, tool activity, cancellation and queue order passed in {scheme} mode")
    finally:
        subprocess.run([*adb, "reverse", "--remove", route], check=True, timeout=10)


@contextlib.contextmanager
def android_test_overlay(apk: Path, avd: str, mode: str, offset: int):
    """Install against a new read-only emulator overlay with this run's ownership marker."""
    import uuid
    from run_mobile_visual_e2e import disposable_android

    with disposable_android(avd, port_offset=offset) as adb:
        for package in ("debug/app-debug.apk", "androidTest/debug/app-debug-androidTest.apk"):
            subprocess.run([*adb, "install", "-r", "-t", str(apk / package)], check=True)
        run_id = str(uuid.uuid4())
        marker = json.dumps({"disposable": True, "run_uuid": run_id, "avd_name": avd, "user_id": 0})

        def stage(name, content):
            subprocess.run(
                [*adb, "shell", f"run-as com.nola sh -c 'mkdir -p files && cat > files/{name}'"],
                input=content.encode(), check=True, timeout=20,
            )

        stage("nola-owned-test-avd.json", marker)
        subprocess.run([*adb, "shell", "cmd", "uimode", "night", mode], check=True)
        yield adb, run_id, stage


def prepare_expired_chatgpt_fixture(fixture_dir: Path) -> Path:
    """Use a disposable, encrypted Core vault with no working credentials."""
    destination = fixture_dir / "chatgpt-expired"
    subprocess.run(
        ["cargo", "test", "--locked", "-p", "nola-app", "--test", "real_runtime_e2e",
         "real_chatgpt_plan_saved_selection_and_expired_session"],
        cwd=ROOT_DIR, stdin=subprocess.DEVNULL, check=True,
        env={**os.environ, "NOLA_REAL_E2E_CHATGPT_FIXTURE": str(destination)},
    )
    return destination


def verify_android_chatgpt_account(apk: Path, avd: str, fixture: Path, mode: str, offset: int, out: Path) -> None:
    with android_test_overlay(apk, avd, mode, offset) as (adb, run_id, stage):
        for name in ("vault.chatgpt-plan.json", "vault.chatgpt-plan.json.key"):
            stage(name + ".b64", base64.b64encode((fixture / name).read_bytes()).decode("ascii"))
        for case, suffix in (("chatGptSignInLoopbackAndCancellation", "declined"),
                             ("chatGptAccountSelectionReopensWithoutAnApiKey", "selected")):
            result = subprocess.run([
                *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class", f"com.nola.RealModelE2EAndroidTest#{case}",
                "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
                "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
            ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180)
            if result.returncode or "OK (1 test)" not in result.stdout:
                raise RuntimeError(f"Android {case} failed\n" + result.stdout[:3000])
            image = subprocess.check_output([*adb, "exec-out", "run-as", "com.nola", "cat",
                                             f"files/e2e-screenshots/android-chatgpt-{suffix}.png"])
            if not image.startswith(b"\x89PNG"):
                raise RuntimeError(f"Missing Android {case} screenshot")
            (out / f"android-chatgpt-{suffix}-{'dark' if mode == 'yes' else 'light'}.png").write_bytes(image)
            print(f"==> Android {case} passed")


def run_android_host_ui(port: int, token: str, out: Path, avd: str, photo: Path, repo: Path, model_port: int) -> None:
    """Open the actual Host form and nodes sheet on a disposable emulator overlay."""
    from run_mobile_visual_e2e import adb_screencap

    android = ROOT_DIR / "apps/android"
    subprocess.run(["./gradlew", "assembleDebug", "assembleDebugAndroidTest"], cwd=android, check=True)
    apk = android / "app/build/outputs/apk"
    out.mkdir(parents=True, exist_ok=True)
    for scheme, mode, offset in (("light", "no", 0), ("dark", "yes", 2)):
        verify_android_chatgpt_account(apk, avd, photo.parent / "chatgpt-expired", mode, offset + 8, out)
        # Never let an active paired route, an existing grant or an old draft change
        # which Core executes the local first-turn approval and cancellation cases.
        with android_test_overlay(apk, avd, mode, offset + 4) as (adb, run_id, _):
            subprocess.run([
                *adb, "shell", "cmd", "locale", "set-app-locales", "com.nola",
                "--user", "0", "--locales", "zh-Hans",
            ], check=True)
            verify_android_tool_activity(adb, run_id, avd, out, scheme, model_port)
        with android_test_overlay(apk, avd, mode, offset) as (adb, run_id, stage):
            subprocess.run([*adb, "reverse", f"tcp:{port}", f"tcp:{port}"], check=True)
            stage("nola-host-e2e-token", token)
            stage("nola-host-e2e-project", str(repo.resolve()))
            stage("nola-host-e2e-photo", base64.b64encode(photo.read_bytes()).decode("ascii"))
            result = subprocess.run([
                *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
                "com.nola.RealModelE2EAndroidTest#conversationAccessAndHostRecovery",
                "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
                "-e", "testHostUrl", f"http://127.0.0.1:{port}",
                "-e", "testPermissionRetry", "true",
                "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
            ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=330)
            if result.returncode or "OK (1 test)" not in result.stdout:
                failure = subprocess.run(
                    [*adb, "exec-out", "run-as", "com.nola", "cat", "files/e2e-screenshots/android-host-failure.png"],
                    capture_output=True, timeout=10,
                )
                target = out / f"android_host-failure_{scheme}.png"
                if failure.stdout.startswith(b"\x89PNG"):
                    target.write_bytes(failure.stdout)
                else:
                    adb_screencap(adb, target)
                message = result.stdout.replace(token, "<redacted>")
                if len(message) > 7000:
                    message = message[:4000] + "\n…\n" + message[-3000:]
                raise RuntimeError(f"Paired Host UI failed ({scheme})\n" + message)
            for name in ("host-checks", "worker-pairing", "worker-task", "worker-confirm", "worker-result", "worker-approval", "host-verified", "workspace", "chat-returned", "access-host", "host-rejected", "bots", "bot-editor",
                         "bot-docs", "bot-crop", "bot-conflict", "bot-settings-conflict", "bot-host-chat",
                         "goal-inspector", "goal-schedule", "model-key-cleared", "model-committed",
                         "composer-command", "composer-help", "workspace-choose"):
                file_name = f"files/e2e-screenshots/android-{name}.png"
                data = subprocess.check_output([*adb, "exec-out", "run-as", "com.nola", "cat", file_name])
                if not data.startswith(b"\x89PNG"):
                    raise RuntimeError(f"Missing {name} screenshot")
                (out / f"android_{name}_{scheme}.png").write_bytes(data)
            print(f"==> Android paired Host UI passed in {scheme} mode")
            subprocess.run([*adb, "reverse", "--remove", f"tcp:{port}"], check=True)
            verify_android_permission_retry(adb, port, run_id, avd, out, scheme, token)
            offline = subprocess.run([
                *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
                "com.nola.RealModelE2EAndroidTest#pairedHostOfflineKeepsDeviceRouting",
                "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", run_id, "-e", "isolatedAvdName", avd,
                "-e", "offlineHost", "true", "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
            ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
            if offline.returncode or "OK (1 test)" not in offline.stdout:
                adb_screencap(adb, out / f"android-routing-failure_{scheme}.png")
                raise RuntimeError(f"Android offline routing failed ({scheme})\n" + offline.stdout.replace(token, "<redacted>")[:3500])
            for state in ("offline", "device"):
                name = f"android-routing-{state}"
                screenshot = subprocess.check_output([
                    *adb, "exec-out", "run-as", "com.nola", "cat", f"files/e2e-screenshots/{name}.png",
                ])
                if not screenshot.startswith(b"\x89PNG"):
                    raise RuntimeError(f"Missing {name} screenshot")
                (out / f"{name}_{scheme}.png").write_bytes(screenshot)
            print(f"==> Android offline Host routing passed in {scheme} mode")
            run_android_history_ui(adb, run_id, avd, out, scheme)


def run_android_openai_queue() -> int:
    """One text-only OpenAI turn. Only the isolated Host receives the provider key."""
    key = os.environ.pop("OPENAI_API_KEY", "").strip()
    if not key:
        raise SystemExit("--android-openai-queue requires OPENAI_API_KEY")
    nola = ROOT_DIR / "target" / "debug" / "nola"
    if not nola.is_file() or not os.access(nola, os.X_OK):
        raise SystemExit("Build the current Host first with cargo build --locked -p nola-app --bin nola")

    with tempfile.TemporaryDirectory(prefix="nola-android-openai-") as home:
        workspace = Path(home) / "workspace"
        workspace.mkdir()
        config = Path(home) / ".nola" / "config.jsonc"
        config.parent.mkdir()
        model = "gpt-4.1-mini"
        config.write_text(json.dumps({"llm": {
            "default_model": {"connection": "openai", "model": model},
            "connections": [{
                "id": "openai", "endpoint": "https://api.openai.com/v1", "protocol": "chat_completions",
                # The runtime manager removes NOLA_* before spawning tool processes.
                "api_key_env": "NOLA_E2E_OPENAI_KEY",
                "models": [{"id": model, "max_output_tokens": 64, "capabilities": {"toolCalls": False}}],
            }],
        }}), encoding="utf-8")
        port = find_free_port()
        base_url = f"http://127.0.0.1:{port}"
        token = secrets.token_hex(32)
        with subprocess.Popen(
            [str(nola), "web", "--host", "127.0.0.1", "--port", str(port)],
            cwd=workspace,
            env={"PATH": os.defpath, "HOME": home, "NOLA_HOME": home,
                 "NOLA_E2E_OPENAI_KEY": key, "NOLA_WEB_ACCESS_TOKEN": token},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ) as host:
            del key
            try:
                wait_for_health(f"{base_url}/api/health")
                env = {name: os.environ[name] for name in (
                    "HOME", "PATH", "USER", "TMPDIR", "LANG", "JAVA_HOME", "GRADLE_USER_HOME",
                    "ANDROID_HOME", "ANDROID_SDK_ROOT",
                ) if name in os.environ}
                env.update(NOLA_REAL_E2E_HOST_URL=base_url, NOLA_REAL_E2E_TOKEN=token,
                           NOLA_REAL_E2E_OPENAI_QUEUE=model)
                # This client uses the paired HTTP transport. No device, JNI build or llama runtime.
                subprocess.run([
                    "./gradlew", "--no-daemon", "--no-parallel", "--max-workers=1",
                    "-Pkotlin.compiler.execution.strategy=in-process",
                    "-Dorg.gradle.jvmargs=-Xmx2048m -XX:MaxMetaspaceSize=384m -XX:ActiveProcessorCount=2 "
                    "-XX:+UseSerialGC -Dfile.encoding=UTF-8",
                    "-x", ":app:buildJvmModelPrivacyAdapter", "-x", ":app:buildRustCore",
                    "-x", ":app:fetchLlamaAndroidRelease", ":app:testDebugUnitTest", "--rerun",
                    "--tests", "com.nola.RealOpenAiQueueE2ETest",
                ], cwd=ROOT_DIR / "apps" / "android", env=env, stdin=subprocess.DEVNULL, check=True)
                results = ROOT_DIR / "apps/android/app/build/test-results/testDebugUnitTest"
                report = ET.parse(results / "TEST-com.nola.RealOpenAiQueueE2ETest.xml").getroot()
                if report.get("tests") != "1" or report.get("skipped") != "0":
                    raise RuntimeError("The OpenAI queue check did not run")
            finally:
                host.terminate()
                try:
                    host.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    host.kill()
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=["all", "ios", "android"], default="all")
    parser.add_argument("--android-openai-queue", action="store_true",
                        help="Run only the Android JVM queue check with OpenAI gpt-4.1-mini (billable)")
    parser.add_argument("--android-host-ui", action="store_true", help="Open the paired Host and checks on a disposable Android emulator")
    parser.add_argument("--avd", default="NolaVisualAudit_API35")
    args = parser.parse_args()

    if args.android_openai_queue:
        if args.platform == "ios" or args.android_host_ui:
            parser.error("--android-openai-queue runs only the Android JVM check")
        return run_android_openai_queue()

    # The ordinary mobile suite must not pass an ambient OpenAI credential to build tools.
    os.environ.pop("OPENAI_API_KEY", None)
    os.environ.pop("NOLA_E2E_OPENAI_KEY", None)
    nola_bin = ensure_nola_binary()
    tmpdir = Path(tempfile.mkdtemp(prefix="nola-mobile-real-e2e-"))
    model_server: StrictVisionToolModelServer | None = None
    web_proc: subprocess.Popen | None = None
    worker_proc: subprocess.Popen | None = None

    try:
        fixture_dir = tmpdir / "fixtures"
        fixtures = generate_real_fixtures(fixture_dir)
        print(f"==> Generated real binary fixtures in {fixture_dir}:")
        for k, p in fixtures.items():
            print(f"    - {k}: {p.name} ({p.stat().st_size} bytes)")

        ws_dir = tmpdir / "workspace"
        ws_dir.mkdir(parents=True, exist_ok=True)
        # Pre-create e2e_target.txt so overwriting it under `cautious` mode triggers a real approval!
        (ws_dir / "e2e_target.txt").write_text("ORIGINAL_CONTENT\n", encoding="utf-8")

        model_port = find_free_port()
        model_server = StrictVisionToolModelServer(model_port)
        model_server.start()
        model_url = os.environ.get("NOLA_LIVE_MODEL_URL", f"http://127.0.0.1:{model_port}/v1")
        model_key = os.environ.get("NOLA_LIVE_MODEL_KEY", "e2e-local-key")
        model_id = os.environ.get("NOLA_LIVE_MODEL_ID", "e2e-vision-pro")

        # Write isolated nola config pointing to our strict vision+tool model server
        nola_home = tmpdir / "nola_home"
        nola_home.mkdir(parents=True, exist_ok=True)
        db_path = nola_home / "nola-e2e.db"
        cfg_path = nola_home / "config.json"
        cfg_path.write_text(
            json.dumps({
                "default_model": f"e2e_conn:{model_id}",
                "connections": {
                    "e2e_conn": {
                        "protocol": "openai_chat",
                        "endpoint": model_url,
                        "api_key": model_key,
                        "models": [model_id],
                    }
                },
            }, indent=2),
            encoding="utf-8",
        )

        web_port = find_free_port()
        web_env = os.environ.copy()
        web_env["NOLA_HOME"] = str(nola_home)
        web_env["HOME"] = str(nola_home)
        web_env["NOLA_DB_PATH"] = str(db_path)
        web_env["NOLA_CONFIG"] = str(cfg_path)
        web_env["NOLA_ALLOW_LOOPBACK_ENDPOINTS"] = "1"
        web_proc = subprocess.Popen(
            [
                str(nola_bin),
                "web",
                "--host", "127.0.0.1",
                "--port", str(web_port),
                "--web-root", str(ROOT_DIR / "apps" / "web"),
            ],
            cwd=str(ws_dir),
            env=web_env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        base_url = f"http://127.0.0.1:{web_port}"
        try:
            wait_for_health(f"{base_url}/api/health")
        except Exception:
            if web_proc.poll() is not None and web_proc.stdout:
                print("nola web output:\n" + web_proc.stdout.read())
            raise
        token_path = nola_home / "web" / "mobile-access-token"
        mobile_token = token_path.read_text(encoding="utf-8").strip() if token_path.exists() else ""
        assert mobile_token, f"Expected live nola web to create {token_path}"
        print(f"==> Live `nola web` Host ready at {base_url} (model={model_id}, mobile_token_len={len(mobile_token)})")

        # Register and select the strict-vision connection + imageGeneration capability override via real `/api/model-connections` API
        for body in (
            {
                "id": "e2e_conn",
                "name": "E2E Strict Vision",
                "protocol": "openai_chat",
                "endpoint": model_url,
                "api_key": model_key,
            },
            {
                "type": "configure_connection_models",
                "connection_id": "e2e_conn",
                "enabled_model_ids": [model_id],
                "selected_model_id": model_id,
            },
            {
                "type": "set_connection_capability_override",
                "connection_id": "e2e_conn",
                "model_id": model_id,
                "protocol": "openai_chat",
                "capabilities": {
                    "imageGeneration": True,
                },
            },
        ):
            conn_req = urllib.request.Request(
                f"{base_url}/api/model-connections",
                data=json.dumps(body).encode("utf-8"),
                headers={
                    "Content-Type": "application/json",
                    "Origin": base_url,
                    "Authorization": f"Bearer {mobile_token}",
                },
                method="POST",
            )
            with urllib.request.urlopen(conn_req, timeout=5) as resp:
                assert resp.status in (200, 201), f"model-connections failed: {resp.status}"
                _ = resp.read()

        # Keep the repository independent of files modified by the chat scenarios.
        # The host makes real Git bundles for two distinct conversation owners.
        repo = ws_dir / "checks"
        repo.mkdir()
        (repo / "sample.txt").write_text("Nola mobile checks\n", encoding="utf-8")
        for git_args in (["init", "-q"], ["add", "sample.txt"], [
            "-c", "user.name=Nola E2E", "-c", "user.email=mobile@example.invalid",
            "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null", "commit", "-qm", "Mobile checks"
        ]):
            subprocess.run(
                ["git", *git_args], cwd=repo, check=True, stdin=subprocess.DEVNULL,
                env={**os.environ, "GIT_AUTHOR_DATE": "2026-01-01T12:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T12:00:00Z"},
            )
        for path, body in (
            ("bots", {"id": "bot-mobile-partner", "name": "Mobile Partner", "description": "For mobile", "mobile_accessible": True, "permission_profile": "cautious"}),
            ("bots", {"name": "Desktop Only", "description": "Private", "mobile_accessible": False}),
            ("bots/bot-mobile-partner/conversations", {"conversation_id": "mobile +协作?region=a#1"}),
            ("verify/runs", {"conversation_id": "mobile-scope-a", "repo_root": str(repo), "specs": []}),
            ("verify/runs", {"conversation_id": "mobile-scope-b", "repo_root": str(repo), "specs": []}),
            ("chat/conversations/mobile-scope-a/resources", {
                "resourceId": "mobile-photo", "displayName": "mobile.png", "mimeType": "image/png",
                "dataBase64": base64.b64encode((fixture_dir / "source_photo.png").read_bytes()).decode("ascii"),
            }),
        ):
            req = urllib.request.Request(
                f"{base_url}/api/{path}", data=json.dumps(body).encode("utf-8"),
                headers={"Content-Type": "application/json", "Origin": base_url, "Authorization": f"Bearer {mobile_token}"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=10) as resp:
                result = json.load(resp)
                assert resp.status in (200, 201) and result.get("ok") is not False, f"seeding {path} failed"

        # Give mobile a conversation bound to a different directory from the
        # Host default and a real command-only node, with no model credentials.
        headers = {"Content-Type": "application/json", "Origin": base_url, "Authorization": f"Bearer {mobile_token}"}
        def worker_api(path, payload=None):
            req = urllib.request.Request(
                f"{base_url}/api/{path}", headers=headers, method="GET" if payload is None else "POST",
                data=None if payload is None else json.dumps(payload).encode("utf-8"),
            )
            with urllib.request.urlopen(req, timeout=10) as resp:
                return json.load(resp)
        worker_owner = worker_api("chat/conversations", {
            "title": "Mobile worker", "workspace_root": str(repo),
        })["conversationId"]
        (fixture_dir / "worker-owner.txt").write_text(worker_owner, encoding="utf-8")
        worker_token = worker_api("verify/tokens", {
            "node_id": "mobile-worker", "os": "macos" if sys.platform == "darwin" else "linux",
            "allowed_caps": ["default"],
        })["token"]
        worker_dir = tmpdir / "worker"
        worker_dir.mkdir(mode=0o700)
        worker_proc = subprocess.Popen(
            [str(nola_bin), "worker", "--host", base_url, "--tasks", "commands", "--poll-ms", "600",
             "--work-dir", str(worker_dir / "slots")],
            cwd=worker_dir, env={"HOME": str(worker_dir), "PATH": os.environ["PATH"], "NOLA_WORKER_TOKEN": worker_token},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        for _ in range(60):
            if worker_proc.poll() is not None:
                raise RuntimeError("The mobile scenario's isolated worker exited")
            if any(node["node_id"] == "mobile-worker" and node["online"] and node["task_scope"] == "commands"
                   for node in worker_api("verify/nodes")["nodes"]):
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("The mobile scenario's worker did not come online")
        print("==> Isolated mobile command worker ready")

        # Exercise a real multi-packet /tasks/events response after a cold
        # connection. Seed only this run's disposable v2 store, using the
        # persisted format written by update_agent_todos.
        create_task_owner = urllib.request.Request(
            f"{base_url}/api/chat/conversations",
            data=json.dumps({"title": "Mobile task stream"}).encode("utf-8"),
            headers={"Content-Type": "application/json", "Origin": base_url, "Authorization": f"Bearer {mobile_token}"},
            method="POST",
        )
        with urllib.request.urlopen(create_task_owner, timeout=10) as resp:
            owner = json.load(resp)["conversationId"]
        stamp = int(time.time() * 1000)
        todo_list = {"session_id": owner, "updated_at_ms": stamp, "todos": [
            {"id": f"mobile-{i}", "title": f"任务 {i} " + "复核图像和工具回执🌍" * 24,
             "status": "done" if i < 95 else "in_progress"} for i in range(96)
        ]}
        with contextlib.closing(sqlite3.connect(db_path.as_uri() + "?mode=rw", uri=True)) as db, db:
            assert db.execute("PRAGMA user_version").fetchone()[0] == 2
            db.execute("INSERT INTO kv(key, value_json, updated_at_ms) VALUES (?, ?, ?)",
                       (f"todos:{owner}", json.dumps(todo_list, ensure_ascii=False), stamp))
            source = {key: json.loads(value) for key, value in db.execute(
                "SELECT key, value_json FROM kv WHERE key IN ('host_id','source_store_epoch')"
            )}
        (fixture_dir / "task-owner.txt").write_text(owner, encoding="utf-8")
        (fixture_dir / "task-host.txt").write_text(source["host_id"], encoding="utf-8")
        (fixture_dir / "task-epoch.txt").write_text(source["source_store_epoch"], encoding="utf-8")

        # Seed a real Stdio MCP server (url: null, protocolVersion: 2025-03-26) so mobile DTO decoders
        # exercise non-empty Stdio MCP entries with null endpoints against the live Host.
        mcp_req = urllib.request.Request(
            f"{base_url}/api/mcp",
            data=json.dumps({
                "id": "e2e_stdio_mcp",
                "name": "E2E Stdio Echo",
                "transport": "stdio",
                "command": "echo",
                "args": ["nola-e2e"],
                "url": None,
                "protocolVersion": "2025-03-26",
                "enabled": True,
            }).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "Origin": base_url,
                "Authorization": f"Bearer {mobile_token}",
            },
            method="POST",
        )
        with urllib.request.urlopen(mcp_req, timeout=5) as resp:
            assert resp.status in (200, 201), f"mcp seeding failed: {resp.status}"
            _ = resp.read()

        e2e_env = os.environ.copy()
        e2e_env["NOLA_REAL_E2E_HOST_URL"] = base_url
        e2e_env["NOLA_REAL_E2E_TOKEN"] = mobile_token
        e2e_env["NOLA_REAL_E2E_FIXTURE_DIR"] = str(fixture_dir)
        e2e_env["NOLA_REAL_E2E_WORKSPACE_DIR"] = str(ws_dir)
        e2e_env["NOLA_REAL_E2E_MODEL_URL"] = model_url
        e2e_env["NOLA_REAL_E2E_MODEL_ID"] = model_id

        if args.platform in ("all", "ios") or args.android_host_ui:
            prepare_expired_chatgpt_fixture(fixture_dir)

        if args.platform in ("all", "android"):
            print("==> Running Android Real-Host Complex Scenario E2E...")
            subprocess.run(
                [
                    "./gradlew",
                    "testDebugUnitTest",
                    "--rerun",
                    "--tests",
                    "com.nola.RealHostComplexScenarioE2ETest",
                ],
                cwd=str(ROOT_DIR / "apps" / "android"),
                env=e2e_env,
                check=True,
            )

            if args.android_host_ui:
                evidence = Path(os.getenv("NOLA_E2E_EVIDENCE_DIR", str(tmpdir))) / "mobile"
                run_android_host_ui(web_port, mobile_token, evidence, args.avd, fixture_dir / "source_photo.png", repo, model_port)

        if args.platform in ("all", "ios"):
            sim_id = find_available_ios_simulator()
            if sim_id:
                print(f"==> Running iOS Simulator ({sim_id}) Real-Host Complex Scenario E2E...")
                ios_env = e2e_env.copy()
                if evidence_dir := os.getenv("NOLA_E2E_EVIDENCE_DIR"):
                    mobile_dir = Path(evidence_dir).resolve() / "mobile"
                    mobile_dir.mkdir(parents=True, exist_ok=True)
                    ios_env["TEST_RUNNER_NOLA_MOBILE_VISUAL_AUDIT_DIR"] = str(mobile_dir)
                if os.getenv("NOLA_DATA_TOOLS_SIMULATOR") == sim_id:
                    ios_env["TEST_RUNNER_NOLA_DATA_TOOLS_SIMULATOR"] = sim_id
                # Pass environment variables into the iOS Simulator test runner process
                for k in (
                    "NOLA_REAL_E2E_HOST_URL",
                    "NOLA_REAL_E2E_TOKEN",
                    "NOLA_REAL_E2E_FIXTURE_DIR",
                    "NOLA_REAL_E2E_WORKSPACE_DIR",
                    "NOLA_REAL_E2E_MODEL_URL",
                    "NOLA_REAL_E2E_MODEL_ID",
                ):
                    ios_env[f"TEST_RUNNER_{k}"] = e2e_env[k]
                # Keep credentials within this test process. A shared /tmp bootstrap
                # can be picked up by a different test or an overlapping run.
                with ios_reconnect_host(nola_bin, fixture_dir, mobile_token) as port:
                    ios_env["TEST_RUNNER_NOLA_REAL_E2E_RECONNECT_PORT"] = port
                    subprocess.run(
                        [
                            "xcodebuild",
                            "test",
                            "-project", str(ROOT_DIR / "apple" / "Nola.xcodeproj"),
                            "-scheme", "Nola",
                            "-configuration", "Test",
                            "-destination", f"platform=iOS Simulator,id={sim_id}",
                            "-parallel-testing-enabled", "NO",
                            "-collect-test-diagnostics", "on-failure" if os.getenv("NOLA_E2E_FULL_DIAGNOSTICS") == "1" else "never",
                            "-testLanguage", "zh-Hans", "-testRegion", "CN",
                            "-only-testing:NolaTests/IOSRealHostComplexScenarioTests",
                            # The Test host must have an application identifier to use its
                            # own simulator Keychain. Leave NolaCore's signing switch alone.
                            "CODE_SIGN_IDENTITY=-",
                        ],
                        cwd=str(ROOT_DIR),
                        env=ios_env,
                        check=True,
                    )
                if os.getenv("NOLA_DATA_TOOLS_SIMULATOR"):
                    if not any(req["last_user_text"] == "[E2E_DEVICE_READ]" and req["has_tool_result"]
                               for req in model_server.requests_log):
                        raise RuntimeError("The dedicated simulator did not complete the device data tool scenario")
                    print("==> Contacts, calendar and reminders reached the isolated model endpoint.")
            else:
                raise RuntimeError("The mobile scenario requires a dedicated iOS simulator")

        print("==> MOBILE REAL-SCENARIO COMPLEX E2E PASSED!")
        return 0
    finally:
        if worker_proc:
            worker_proc.terminate()
            try:
                worker_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                worker_proc.kill()
                worker_proc.wait()
        if web_proc:
            web_proc.terminate()
            try:
                web_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                web_proc.kill()
        if model_server:
            model_server.stop()
        shutil.rmtree(tmpdir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
