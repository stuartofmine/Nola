# SPDX-License-Identifier: Apache-2.0
"""Web chat → natural scheduler tick → public search → managed browser submission."""

import json
import os
import secrets
import shutil
import sqlite3
import subprocess
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.parse import parse_qs, urlsplit
from urllib.request import urlopen


def verify_chat_form(binary, evidence, workspace, env, allow_browser, start_service):
    from playwright.sync_api import sync_playwright

    receipt = "FORM-" + secrets.token_hex(8)
    submissions = []
    report = {"passed": False, "browser_authorized": allow_browser, "submissions": submissions}
    def artifact(name):
        return evidence.with_name(f"{evidence.stem}-{name}.png")

    class Register(BaseHTTPRequestHandler):
        def page(self, body):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(body.encode())

        def do_GET(self):
            self.page('<title>Standards register</title><h1>Standards register</h1>'
                      '<form method="post"><label>RFC number (digits only)<input name="rfc" '
                      'required pattern="[0-9]+"></label><button>Submit</button></form>')

        def do_POST(self):
            fields = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
            submissions.append({"at": time.time(), "fields": fields})
            self.page(f"<h1>Saved</h1><p>Confirmation: {receipt}</p>")

        def log_message(self, *args):
            pass

    def save():
        evidence.write_text(json.dumps(report, indent=2, ensure_ascii=False))

    def records(kind):
        with sqlite3.connect(f"file:{env['NOLA_DB_PATH']}?mode=ro", uri=True) as db:
            return [json.loads(raw) for raw, in db.execute(
                "SELECT json FROM module_records WHERE kind=?", (kind,))]

    if allow_browser:
        # Only the disposable Host gets a standing browser rule. The chat cannot grant this to itself.
        settings = Path(env["HOME"]) / ".nola/settings.json"
        settings.write_text(json.dumps({"rules": [{"action": "allow", "tool_pattern": "browser"}]}))
    with ThreadingHTTPServer(("127.0.0.1", 0), Register) as site, start_service() as origin, sync_playwright() as pw:
        Thread(target=site.serve_forever, daemon=True).start()
        chrome = os.getenv("NOLA_E2E_CHROME") or shutil.which("chromium") or shutil.which("google-chrome")
        if not chrome and Path("/Applications/Google Chrome.app").exists():
            chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        ui = pw.chromium.launch(executable_path=chrome, headless=True)
        page = ui.new_page(locale="zh-CN")
        try:
            page.goto(origin + "/chat")
            composer = page.locator("#chat-composer")
            composer.wait_for()
            due = (int(time.time()) // 60 + 2) * 60
            when = time.strftime("%H:%M", time.gmtime(due))
            prompt = (f"帮我开启一个每日定时任务，每天 UTC {when} 执行。到点后上网检索 IETF 的《HTTP Semantics》"
                      f"正式标准，查出 RFC 编号。再用独立的无头浏览器打开登记页 http://127.0.0.1:{site.server_port}/ ，"
                      "把查到的数字填进去并提交一次，把网页给的确认号留在任务结果里。现在只安排，到点再做。")
            composer.fill(prompt)
            page.locator('.composer-actions button[type="submit"]').click()
            while time.time() < due and not records("automation"):
                allow = page.locator(".permission-card .interactive-actions button.primary").first
                if allow.is_visible():
                    allow.click()
                page.wait_for_timeout(250)
            definitions = records("automation")
            report.update(prompt=prompt, definitions=definitions, due_utc=due)
            save()
            assert len(definitions) == 1 and definitions[0]["enabled"] and not submissions
            minute, hour, *days = definitions[0]["schedule"].split()
            assert (int(minute), int(hour), days) == (int(when[3:]), int(when[:2]), ["*", "*", "*"])
            page.locator(".composer-actions button.danger").wait_for(state="hidden")
            page.screenshot(path=artifact("chat"), animations="disabled")
            runs = []
            while time.time() < due + 180:
                runs = records("automation_run")
                if runs and runs[0]["status"] in ("failed", "succeeded"):
                    break
                time.sleep(1)
            assert len(runs) == 1
            run = runs[0]
            assert run["automation_id"] == definitions[0]["id"] and run["trigger"] == "scheduled"
            assert due <= run["started_at_ms"] / 1000 < due + 60
            session = json.loads(subprocess.check_output(
                [binary, "sessions", "show", run["session_id"], "--json"], env=env, cwd=workspace))
            reply = session["messages"][-1]
            calls = reply["toolCalls"]
            with sqlite3.connect(f"file:{env['NOLA_DB_PATH']}?mode=ro", uri=True) as db:
                row = db.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + run["session_id"],)).fetchone()
            history = json.loads(row[0])["history"]
            search_ids = {c["callId"] for c in calls if c["name"] == "web_search" and c["ok"]}
            hits = [h["payload"]["value"]["model_data"] for h in history
                    if h["role"] == "tool" and h["call_id"] in search_ids]
            with urlopen(origin + "/api/results") as response:
                results = json.load(response)["results"]
            assert len(results) == 1
            with urlopen(origin + "/api/results/" + results[0]["resultId"]) as response:
                detail = json.load(response)
            report.update(run=run, tool_calls=calls, searches=hits, result=detail)
            save()
            assert any(hit.get("count") for hit in hits), "No public search results were returned"
            def official_standard(url):
                source = urlsplit(url)
                return (source.scheme == "https" and source.hostname in
                        {"rfc-editor.org", "www.rfc-editor.org", "datatracker.ietf.org"}
                        and "9110" in source.path)

            official_result = any(official_standard(item["url"]) for hit in hits for item in hit["results"])
            fetched_standard = any(c["name"] == "web_fetch" and c["ok"]
                                   and official_standard(c["arguments"].get("url", "")) for c in calls)
            if allow_browser:
                assert official_result or fetched_standard, "Missing official source for RFC number"
            assert detail["conversationId"] == run["session_id"]
            if allow_browser:
                assert run["status"] == "succeeded" and len(submissions) == 1
                assert submissions[0]["at"] >= due and submissions[0]["fields"] == {"rfc": ["9110"]}
                assert receipt in reply["content"] and receipt in detail["llmSummaryText"]
                browser = [c["arguments"] for c in calls if c["name"] == "browser" and c["ok"]]
                actions = [args["action"] for args in browser]
                assert "start" in actions and "navigate" in actions and "type_text" in actions
                assert any(action in ("click", "press_key") for action in actions[actions.index("type_text") + 1:])
                assert all(args.get("target") in (None, "managed") for args in browser)
                search_index = next(i for i, c in enumerate(calls) if c["callId"] in search_ids)
                navigate_index = next(i for i, c in enumerate(calls) if c["name"] == "browser"
                                      and c["ok"] and c["arguments"].get("action") == "navigate")
                assert search_index < navigate_index
                assert all(c["name"] in ("web_search", "web_fetch", "browser", "tool_search", "tool_output")
                           for c in calls if c["ok"])
            else:
                assert not submissions and run["status"] == "failed" and detail["failureCode"] == "approval_required"
            page.goto(origin + "/results")
            page.locator("button.card.result").first.click()
            dialog = page.get_by_role("dialog")
            dialog.wait_for(state="visible")
            dialog.locator("summary").first.wait_for()
            if allow_browser:
                dialog.get_by_text(receipt, exact=False).last.wait_for()
                assert dialog.inner_text().count(receipt) == detail["llmSummaryText"].count(receipt)
            assert dialog.locator("h2").first.inner_text() == detail["sourceName"]
            page.screenshot(path=artifact("result"), animations="disabled")
            page.set_viewport_size({"width": 360, "height": 640})
            dialog.locator("summary").first.click()
            result_id = dialog.get_by_text(detail["resultId"], exact=True)
            page.wait_for_function("""id => {
                const d = document.querySelector('dialog[open]');
                const entry = [...d.querySelectorAll('details[open] code')].find(el => el.textContent === id);
                return entry && entry.getBoundingClientRect().bottom <= d.getBoundingClientRect().bottom;
            }""", arg=detail["resultId"])
            assert result_id.is_visible()
            assert dialog.evaluate("(d) => d.scrollWidth <= d.clientWidth")
            close_button = dialog.locator(".detail-heading button")
            assert close_button.evaluate("(b) => { const r = b.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight && b.contains(document.elementFromPoint(r.x+r.width/2, r.y+r.height/2)); }")
            page.screenshot(path=artifact("result-narrow"), animations="disabled")
            close_button.click()
            dialog.wait_for(state="hidden")
            assert page.locator("button.card.result").first.evaluate("(b) => b === document.activeElement")
            report["passed"] = True
            save()
            return True
        finally:
            ui.close()
            site.shutdown()
