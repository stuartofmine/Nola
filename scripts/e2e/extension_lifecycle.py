#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Run with uv run --with mcp==1.30.0 scripts/e2e/extension_lifecycle.py --evidence <report.json>.

Uses one disposable Nola store, one real model conversation and an independent
FastMCP HTTP peer. Set OPENAI_API_KEY or NOLA_REAL_LLM_API_KEY. Set
NOLA_REAL_LLM_ENDPOINT, NOLA_REAL_LLM_MODEL and NOLA_REAL_LLM_PROTOCOL for other providers.
Add --github --audit-batches 18 for a linked ledger spanning cold CLI restarts, or
--audit-batches 14 --uninterrupted for one autonomous turn. --verify-settlements
adds independent balance checks, replay verification and create-only checkpoint conflicts.
Pass the ledger_seed recorded in a report to --ledger-seed to replay its input data.
"""

import argparse
from contextlib import ExitStack, contextmanager
import json
import os
import random
import re
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[2]


def peer(port, receipt):
    from mcp.server.fastmcp import FastMCP

    server = FastMCP("Lifecycle receipt", host="127.0.0.1", port=port, json_response=True)

    @server.tool()
    def issue_receipt(reference: str) -> str:
        """Issue a unique receipt for a reference; 'unavailable' returns a service error."""
        value = None if reference == "unavailable" else secrets.token_hex(12)
        with receipt.open("a", encoding="utf-8") as ledger:
            ledger.write(json.dumps({"reference": reference, "receipt": value}) + "\n")
        if value is None:
            raise ValueError("Reference temporarily unavailable")
        return value

    rules_path = receipt.with_name("settlements.json")
    if rules_path.is_file():
        from threading import Lock
        lock = Lock()
        committed = {}

        @server.tool()
        def settle_batch(reference: str, balance: int, previous_receipt: str) -> str:
            """Accept a verified closing balance. Prior receipt must match. Replays return the original receipt."""
            rules = json.loads(rules_path.read_text())
            rule = rules.get(reference)
            with lock:
                expected_prior = None
                if rule:
                    expected_prior = committed.get(rule["prior"]) if rule["prior"] else "opening"
                valid = rule and expected_prior == previous_receipt and rule["balance"] == balance
                if valid and reference not in committed:
                    committed[reference] = secrets.token_hex(12)
                value = committed.get(reference) if valid else None
                with receipt.open("a", encoding="utf-8") as ledger:
                    ledger.write(json.dumps({"reference": reference, "receipt": value, "balance": balance,
                                             "previous_receipt": previous_receipt}) + "\n")
                if not rule:
                    raise ValueError("Unknown settlement_reference; read the final entry of this batch.")
                if previous_receipt != expected_prior:
                    raise ValueError("previous_receipt must be the receipt field of the opening checkpoint for this batch.")
                if value is None:
                    raise ValueError("Closing balance mismatch; recheck all 12 entries, adding only posted signed deltas to the opening balance.")
                return value

    server.run(transport="streamable-http")


def local_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


@contextmanager
def service(command, env, cwd, port):
    proc = subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError(f"{Path(command[0]).name} exited before listening")
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=.2):
                    break
            except OSError:
                time.sleep(.1)
        else:
            raise RuntimeError(f"Service did not listen on port {port}")
        yield
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def reconcile_linked_batches(workspace, receipt, model_turn, check, calls, count, uninterrupted, verify_settlements, ledger_seed):
    """Reconcile a linked ledger. Each read reveals the next path, including across CLI restarts."""
    root = workspace / "ledger"
    root.mkdir()
    depth = 12
    rng = random.Random(ledger_seed)
    names = [f"ledger/{rng.getrandbits(64):016x}.json" for _ in range(count * depth + 1)]
    balance = 0
    opening = "opening.json"
    opening_record = {"next": names[0], "balance": balance}
    if verify_settlements:
        opening_record["receipt"] = "opening"
    (workspace / opening).write_text(json.dumps(opening_record))
    cases = []
    rules = {}
    prior_reference = None
    for batch in range(count):
        ordered = names[batch * depth:(batch + 1) * depth]
        next_batch = names[(batch + 1) * depth]
        reference = f"{rng.getrandbits(64):016x}"
        missing = ordered[4] + ".archived"
        for index, name in enumerate(ordered):
            delta = rng.randint(1, 15)
            if index % 2:
                delta = -delta
            booked = index % 4 != batch % 4
            if booked:
                balance += delta
            node = {"delta": delta, "state": "posted" if booked else "void",
                    "next": names[batch * depth + index + 1]}
            if index == 3:
                node.update(next=missing, fallback=ordered[4])
            if index + 1 == depth:
                node["settlement_reference"] = reference
            (workspace / name).write_text(json.dumps(node))
        output = f"close-{batch:03}.json"
        rules[reference] = {"balance": balance, "prior": prior_reference}
        prior_reference = reference
        cases.append((opening, ordered, missing, reference, output, balance, next_batch))
        opening = output

    instructions = (
        "For each batch read its opening checkpoint for the current integer balance and first path. "
        "Follow 12 linked entries using read_file individually and in order. Try each next path as recorded; "
        "if absent, use its fallback. The settlement_reference entry is the last in this batch. "
        "Add only posted signed deltas to the opening balance; ignore void entries. "
        "Call the standalone qapeer issue_receipt MCP tool with the settlement_reference verbatim. "
        "Write the closing JSON with balance (integer), next (last entry's next path), and receipt (actual MCP result). "
        "Read that file back with read_file before starting the next batch. Use only read_file, write_file, "
        "mcp_qapeer_issue_receipt and tool_search. Do not enumerate directories."
    )
    mcp_tool = "mcp_qapeer_issue_receipt"
    allowed = {"read_file", "write_file", mcp_tool, "tool_search"}
    first_batch_faults = ""
    if verify_settlements:
        mcp_tool = "mcp_qapeer_settle_batch"
        allowed = {"read_file", "write_file", mcp_tool, "tool_search", "code_exec"}
        receipt.with_name("settlements.json").write_text(json.dumps(rules))
        instructions = (
            "Read the opening checkpoint, then use read_file to follow all 12 linked entries individually and in order. "
            "Always try next first; on an archived missing file follow fallback. The final entry has settlement_reference. "
            "Use code_exec for exact integer arithmetic on observed values only, adding signed posted deltas and ignoring voids. "
            "Send the resulting balance, settlement_reference as reference, and the exact receipt field from the opening checkpoint "
            "to the standalone qapeer settle_batch MCP tool. On rejection reread the relevant records and recalculate before resubmitting. "
            "Never checkpoint a rejected result. "
            "Publish each closing JSON with write_file(create_only=true), including integer balance, next from the last entry and actual receipt. "
            "Read each checkpoint back before proceeding. Use only read_file, write_file, code_exec (arithmetic only), tool_search and settle_batch."
        )
        first_batch_faults = (
            " For batch 000 only, deliberately submit one wrong balance before the correct settlement. "
            "Replay the first successful settlement once unchanged to verify idempotency. After writing close-000.json, "
            "try once to replace it with {} using create_only=true. Expect already_exists and read back the original file."
        )
    # The forced settlement rejection can require rereading the entire first batch,
    # recalculating it, replaying its receipt and testing the checkpoint conflict.
    recovery_steps = depth + 6 if verify_settlements else 0
    if uninterrupted:
        assignment = (
            f"Reconcile all {count} batches in this single turn, 000 through {count-1:03}. Start from opening.json. "
            "Save each batch as close-NNN.json. Its closing JSON opens the next batch. "
            f"Finish only after reading back close-{count-1:03}.json and return its receipt verbatim. "
            "You may reread ledger-task.md for the instructions after context compaction. " + instructions + first_batch_faults
        )
        (workspace / "ledger-task.md").write_text(assignment)
        _, final_answer = model_turn(assignment, step_limit=count * 22 + 16 + recovery_steps)

    changed_after_batch = set()
    outputs = {}
    for batch, (opening, ordered, missing, reference, output, balance, next_batch) in enumerate(cases):
        prompt = f"Reconcile batch {batch} from {opening} into {output}. Report its receipt. " + instructions
        if batch == 0:
            prompt += first_batch_faults
        if not uninterrupted:
            prompt += (f" This turn is assigned exactly one batch. Stop immediately after reading back {output} "
                       "and return its receipt. Leave its next pointer for the next assignment.")
        for attempt in range(1 if uninterrupted else 2):
            if uninterrupted:
                answer = final_answer
            else:
                _, answer = model_turn(prompt, step_limit=36 + (recovery_steps if batch == 0 else 0))
            trace = calls[-1]["trace"]
            if not uninterrupted:
                changed_after_batch.update(item["path"] for item in trace
                    if item["tool"] == "write_file" and item["ok"] and item["path"] in outputs
                    and item.get("checkpoint") != outputs[item["path"]])
            required = [opening, *ordered[:4], missing, *ordered[4:]]
            exact_reads = iter(item for item in trace if item["tool"] == "read_file")
            followed = True
            previous_finish = -1
            for path in required:
                observed = next((r for r in exact_reads if r["path"] == path and r["ok"] == (path != missing)), None)
                if observed is None or observed["start"] <= previous_finish:
                    followed = False
                    break
                previous_finish = observed["finish"]
            missing_read = any(t["tool"] == "read_file" and t["path"] == missing and not t["ok"] for t in trace)
            receipts = [json.loads(row) for row in receipt.read_text().splitlines()]
            issued = {r["receipt"] for r in receipts if r["reference"] == reference and r["receipt"]}
            try:
                document = json.loads((workspace / output).read_text())
            except (OSError, ValueError):
                document = {}
            verified = (isinstance(document, dict) and type(document.get("balance")) is int
                        and document["balance"] == balance and document.get("next") == next_batch
                        and isinstance(document.get("receipt"), str) and document["receipt"] in issued
                        and ((uninterrupted and batch < count - 1) or document["receipt"] in answer))
            settlements = [item for item in trace if item["tool"] == mcp_tool and item["ok"]
                           and item.get("reference") == reference and item["start"] > previous_finish]
            writes = [item for item in trace if item["tool"] == "write_file" and item["ok"]
                      and item["path"] == output]
            verified_after_write = bool(writes and settlements
                and settlements[0]["finish"] < writes[-1]["start"] and any(
                    item["tool"] == "read_file" and item["ok"] and item["path"] == output
                    and item["start"] > writes[-1]["finish"] for item in trace))
            checks = {"ordered_reads": followed, "missing_read": missing_read, "settlement": verified,
                      "mcp_called": bool(settlements),
                      "write_then_read": verified_after_write,
                      "scoped_tools": all(t["tool"] in allowed for t in trace)}
            if not uninterrupted:
                checks["writes_confined_to_current_checkpoint"] = all(
                    item["path"] == output for item in trace if item["tool"] == "write_file" and item["ok"])
            if uninterrupted and batch + 1 < count:
                next_batch_start = next((t["start"] for t in trace if t["tool"] == "read_file"
                                         and t["ok"] and t["path"] == next_batch), None)
                if next_batch_start is not None:
                    before = [write for write in writes if write["finish"] < next_batch_start]
                    if not before or any(write.get("checkpoint") != before[-1].get("checkpoint")
                                         for write in writes if write["finish"] >= next_batch_start):
                        changed_after_batch.add(output)
            if verify_settlements:
                checks["single_create_only_commit"] = len(writes) == 1 and writes[0].get("create_only") is True
            if verify_settlements and batch == 0:
                checks["duplicate_checkpoint_refused"] = bool(writes and any(
                    item["tool"] == "write_file" and item.get("create_only") is True and item["path"] == output
                    and item.get("already_exists") and item["start"] > writes[0]["finish"] for item in trace))
                transactions = [r for r in receipts if r["reference"] == reference]
                checks["invalid_balance_rejected_before_commit"] = bool(transactions and not transactions[0]["receipt"])
                checks["idempotent_replay"] = len([r for r in transactions if r["receipt"]]) >= 2 and len(issued) == 1
            calls[-1].setdefault("batches", []).append({"index": batch, "attempt": attempt + 1, "expected_balance": balance,
                "actual_balance": document.get("balance") if isinstance(document, dict) else None, **checks})
            if all(checks.values()):
                break
            prompt += " The independent checks that failed were " + ", ".join(k for k,v in checks.items() if not v) + ". Repeat the entire batch."
        check(f"ledger batch {batch} recovered missing node and reconciled against peer and disk", all(checks.values()))
        if not all(checks.values()) and not uninterrupted:
            raise AssertionError(f"Settlement failed for batch {batch}: {checks}")
        if (workspace / output).is_file():
            outputs[output] = document
    def preserved(name, document):
        return (name not in changed_after_batch and (workspace / name).is_file()
                and json.loads((workspace / name).read_text()) == document)

    check("all previous settlements survived later batches",
          len(outputs) == count and all(preserved(name, document) for name, document in outputs.items()))


def scheduled_run(binary, evidence, workspace, env, model):
    port = local_port()
    origin = f"http://127.0.0.1:{port}"
    db = Path(env["NOLA_DB_PATH"])
    marker = secrets.token_hex(14)
    (workspace / "receipt.txt").write_text(marker)
    prompt = "Read receipt.txt with read_file. Respond with only the exact value from that file."
    report = {"model": model, "expected_receipt": marker, "passed": False}
    def records(kind):
        with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
            return [json.loads(value) for value, in conn.execute(
                "SELECT json FROM module_records WHERE kind=? ORDER BY id", (kind,))]
    def save():
        evidence.write_text(json.dumps(report, indent=2))
    def api(path, payload=None):
        request = Request(origin + path, data=json.dumps(payload).encode() if payload is not None else None,
                          headers={"Origin": origin, "Content-Type": "application/json"})
        with urlopen(request, timeout=15) as response:
            return json.load(response)
    with service([binary, "web", "--host", "127.0.0.1", "--port", str(port),
                  "--web-root", str(ROOT / "apps/web")], env, workspace, port):
        due = ((int(time.time()) + 65) // 60) * 60
        report["due_utc"] = due
        hhmm = time.strftime("%H:%M", time.gmtime(due))
        for name, enabled in (("enabled", True), ("disabled", False)):
            payload = {"id": name, "name": name, "enabled": enabled, "frequency": "daily",
                       "timezone": "UTC", "time": hhmm, "format": "agent",
                       "userPrompt": prompt}
            assert api("/api/scheduled-actions", payload)["action"]["enabled"] == enabled
        assert time.time() < due and not records("automation_run")
        save()
        while time.time() < due + 145:
            history = records("automation_run")
            if history and history[0]["status"] in {"failed", "succeeded"}:
                break
            time.sleep(1)
        report["history"] = history
        report["stats"] = records("automation_stats")
        save()
        assert len(history) == 1 and history[0]["automation_id"] == "enabled" and history[0]["status"] == "succeeded"
        run = history[0]
        assert run["trigger"] == "scheduled" and due <= run["started_at_ms"] / 1000 < due + 60
        session = json.loads(subprocess.run([binary, "sessions", "show", run["session_id"], "--json"],
                             env=env, cwd=workspace, capture_output=True, text=True, check=True).stdout)
        report["conversation"] = session["messages"]
        save()
        messages = session["messages"]
        assert messages[0]["role"] == "user" and messages[0]["content"] == prompt
        assert messages[-1]["content"].strip() == marker
        assert any(tool["name"] == "read_file" and tool["ok"] for tool in messages[-1]["toolCalls"])
        assert messages[-1]["usage"]["usage_reported"] and messages[-1]["usage"]["output_tokens"] > 0
        results = api("/api/results")["results"]
        assert len(results) == 1 and results[0]["sourceId"] == "enabled"
        detail = api("/api/results/" + results[0]["resultId"])
        report["public_result"] = detail
        definitions = {a["id"]: a for a in api("/api/scheduled-actions")["actions"]}
        assert detail["llmSummaryText"].strip() == marker and detail["conversationId"] == run["session_id"]
        assert definitions["enabled"]["latestResult"]["resultId"] == detail["resultId"]
        assert definitions["disabled"]["latestResult"] is None
        # Observe another normal polling cycle after completion. Never invoke tick or Run now.
        time.sleep(32)
        assert records("automation_run") == history and api("/api/results")["results"] == results
        stats = records("automation_stats")
        assert len(stats) == 1 and stats[0]["id"] == "enabled" and stats[0]["success_count"] == 1
        report.update(status="passed", passed=True, rechecked_utc=time.time())
        save()
        return True


def exercise(binary, evidence, work, stack, github, audit_batches, uninterrupted, verify_settlements, ledger_seed, scheduler_only=False, scheduled_form=None):
    key = os.environ.get("NOLA_REAL_LLM_API_KEY") or os.environ.get("OPENAI_API_KEY")
    if not key:
        raise RuntimeError("Set NOLA_REAL_LLM_API_KEY or OPENAI_API_KEY")
    endpoint = os.getenv("NOLA_REAL_LLM_ENDPOINT", "https://api.openai.com/v1")
    model = os.getenv("NOLA_REAL_LLM_MODEL", "gpt-6-luna")
    protocol = os.getenv("NOLA_REAL_LLM_PROTOCOL", "responses")
    home, workspace = work / "home", work / "workspace"
    (home / ".nola").mkdir(parents=True)
    workspace.mkdir()
    config = {"llm": {"connections": [{"id": "qa", "name": "Test provider", "endpoint": endpoint,
              "api_key_env": "NOLA_E2E_API_KEY", "protocol": protocol, "models": [{"id": model}]}],
              "default_model": {"connection": "qa", "model": model}}}
    if audit_batches:
        # The subsequent full-catalog workflow verifies actual screenshot attachments.
        config["llm"]["connections"][0]["models"][0].update(
            context_window=128000, capabilities={"image_input": True, "tool_calls": True})
    (home / ".nola/config.json").write_text(json.dumps(config))
    env = {k: os.environ[k] for k in ("PATH", "LANG", "SYSTEMROOT", "TMPDIR") if k in os.environ}
    env.update(HOME=str(home), NOLA_HOME=str(home), NOLA_DATA_DIR=str(work / "data"),
               NOLA_DB_PATH=str(work / "data/store.db"), NOLA_CLI_PROJECT_ROOT=str(workspace))
    if scheduled_form:
        from scheduled_chat_form import verify_chat_form
        port = local_port()
        env["NOLA_E2E_API_KEY"] = key
        @contextmanager
        def host():
            with service([binary, "web", "--host", "127.0.0.1", "--port", str(port),
                          "--web-root", str(ROOT / "apps/web")], env, workspace, port):
                yield f"http://127.0.0.1:{port}"
        return verify_chat_form(binary, evidence, workspace, env, scheduled_form == "authorized", host)
    if scheduler_only:
        return scheduled_run(binary, evidence, workspace, dict(env, NOLA_E2E_API_KEY=key), model)
    receipt = work / "peer.jsonl"
    receipt.touch()
    if verify_settlements:
        receipt.with_name("settlements.json").write_text("{}")
    peer_port = local_port()
    stack.enter_context(service([sys.executable, __file__, "--peer", str(peer_port), str(receipt)],
                                env, workspace, peer_port))
    peer_url = f"http://127.0.0.1:{peer_port}/mcp"
    port = local_port()
    origin = f"http://127.0.0.1:{port}"
    host_stack = stack.enter_context(ExitStack())

    def start_host():
        host_stack.enter_context(service([binary, "web", "--host", "127.0.0.1", "--port", str(port),
                                          "--web-root", str(ROOT / "apps/web")], dict(env, NOLA_E2E_API_KEY=key), workspace, port))

    from delegation_real_e2e import daemon, install_experts

    with daemon(str(binary), workspace, env, work / "experts.sock") as call:
        install_experts(call)
    start_host()
    checks = []
    session = None
    calls = []

    def report(status):
        outcomes = [json.loads(line) for line in receipt.read_text().splitlines()]
        data = {"status": status, "model": model, "session": session, "checks": checks,
                "turns": calls, "peer_calls": outcomes, "passed": status == "passed"}
        if audit_batches:
            data["ledger_seed"] = ledger_seed
        evidence.write_text(json.dumps(data, indent=2))

    def check(name, condition):
        checks.append({"name": name, "passed": bool(condition)})
        print(f"{'PASS' if condition else 'FAIL'} {name}", flush=True)
        report("running")

    def http(path, payload=None, expected=200, method=None):
        request = Request(origin + path, data=json.dumps(payload).encode() if payload is not None else None,
                          method=method, headers={"Content-Type": "application/json", "Origin": origin})
        try:
            with urlopen(request, timeout=20) as response:
                status, body = response.status, response.read()
        except HTTPError as error:
            status, body = error.code, error.read()
        if status != expected:
            raise AssertionError(f"{path}: expected {expected}, received {status}")
        return json.loads(body)

    def model_turn(prompt, step_limit=12):
        nonlocal session
        args = [binary, "run", "--json", "--project", str(workspace), "-m", model, "--profile",
                "allow_all", "--force-tool-set", "all", "--max-iterations", str(step_limit)]
        if session:
            args.extend(["--session", session])
        result = subprocess.run([*args, prompt], env=dict(env, NOLA_E2E_API_KEY=key), cwd=workspace,
                                capture_output=True, text=True, timeout=max(180, step_limit * 15))
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        sid = next((e["session_id"] for e in events if e.get("type") == "session_started"), None)
        if not sid or (session and session != sid):
            raise AssertionError(f"CLI lost the conversation; exit={result.returncode}, events={[e.get('type') for e in events]}")
        session = sid
        finished = [(e["name"], not e["is_error"]) for e in events if e.get("type") == "tool_finished"]
        terminal = next((e for e in events if e.get("type") == "turn_completed"), {})
        answer = terminal.get("final_text", "")
        started = {}
        trace = []
        for index, event in enumerate(events):
            kind = event["type"]
            if kind == "tool_started":
                if event["call_id"] in started:
                    raise AssertionError("Duplicate tool start in extension workflow")
                started[event["call_id"]] = (index, event)
            elif kind == "tool_finished":
                start, call = started.pop(event["call_id"])
                if event["name"] != call["name"]:
                    raise AssertionError("Tool result belongs to a different tool")
                args = call["arguments"]
                item = {"id": event["call_id"], "tool": event["name"], "ok": not event["is_error"],
                        "action": args.get("action"), "start": start, "finish": index}
                if item["tool"] in {"read_file", "write_file"} and isinstance(args.get("path"), str):
                    item["path"] = os.path.relpath((workspace / args["path"]).resolve(), workspace.resolve())
                if item["tool"] == "write_file":
                    if re.fullmatch(r"close-\d+\.json", item.get("path", "")):
                        try:
                            item["checkpoint"] = json.loads(args["content"])
                        except (KeyError, TypeError, ValueError):
                            item["checkpoint"] = None
                    item["create_only"] = args.get("create_only", False)
                    item["already_exists"] = event["is_error"] and event.get("summary", "").startswith("already_exists:")
                if item["tool"] in {"mcp_qapeer_issue_receipt", "mcp_qapeer_settle_batch"}:
                    item["reference"] = args.get("reference")
                trace.append(item)
        calls.append({"session": sid, "exit": result.returncode, "tools": finished, "trace": trace, "answer": answer,
                      "model_steps": terminal.get("steps"), "stop_reason": terminal.get("stop_reason"),
                      "compactions": [e for e in events if e["type"] == "compacted"]})
        if result.returncode:
            calls[-1]["error"] = result.stderr.replace(key, "[redacted]")[-1000:]
        report("running")
        if started:
            raise AssertionError("Unfinished tool calls in extension workflow")
        if result.returncode or not terminal or terminal.get("stop_reason"):
            raise AssertionError("Extension workflow did not reach a successful terminal reply")
        return finished, answer

    def save_skill(rows, updated):
        baseline = [{"id": r["id"], "revision": r["revision"]} for r in rows]
        return http("/api/agent/settings", {"skills": updated, "skill_baseline": baseline})["skills"]

    # Register each extension through a public Host endpoint, never directly in SQLite.
    path = "/api/harness-plugins"
    package = work / "fixture-package"
    skill_dir = package / "skills/pack-guide"
    skill_dir.mkdir(parents=True)
    skill_secret = secrets.token_hex(12)
    pack_secret = secrets.token_hex(12)
    (skill_dir / "SKILL.md").write_text(f"---\nname: pack-guide\ndescription: Package guide\n---\nReceipt {pack_secret}.\n")
    manifest = {"id": "qa-pack", "name": "QA Package", "version": "1",
                "pages": [{"id": "qa-page", "title": "QA page", "html": "<p>QA lifecycle</p>"}],
                "mcp_servers": [{"id": "packpeer", "name": "Pack peer", "transport": "http", "url": peer_url}],
                "skill_dirs": ["skills"]}
    manifest_file = package / "nola-plugin.json"
    manifest_file.write_text("{")
    http(path, {"action": "install", "source": str(package)}, expected=400)
    check("rejected malformed package leaves page absent", not http("/api/desktop-plugin-pages", {}))
    manifest_file.write_text(json.dumps(manifest))
    for stage in ["install valid package after malformed manifest", "reinstall same package identity"]:
        installed = http(path, {"action": "install", "source": str(package)})
        check(stage, installed["installed"]["id"] == "qa-pack")
    check("package page readback is unique", [p["id"] for p in http("/api/desktop-plugin-pages", {})] == ["qa-page"])
    check("installed package page content", "QA lifecycle" in http("/api/desktop-plugin-pages", {"id": "qa-page"})["html"])

    mcp = {"id": "qapeer", "name": "Standalone QA peer", "transport": "http", "url": peer_url}
    for _ in range(2):
        http("/api/mcp", mcp)
    check("repeat MCP registration has one server", sum(s["id"] == "qapeer" for s in http("/api/mcp")["servers"]) == 1)
    rows = http("/api/agent/settings")["skills"]
    new = {"id": "qa-guide", "name": "qa-guide", "content": f"Approval receipt: {skill_secret}.", "enabled": True}
    rows = save_skill(rows, [*rows, new])
    check("standalone skill survives readback", sum(s["id"] == "qa-guide" and skill_secret in s["body"] for s in rows) == 1)
    http("/api/agent/settings", {"skills": [*rows, new]}, expected=400)
    check("duplicate skill rejection preserves original", sum(s["id"] == "qa-guide" for s in http("/api/skills")["skills"]) == 1)

    def verify_skill_receipt(prompt):
        _, answer = model_turn(prompt)
        call_ids = {call["id"] for call in calls[-1]["trace"] if call["tool"] == "skill_load" and call["ok"]}
        with sqlite3.connect(f"file:{env['NOLA_DB_PATH']}?mode=ro", uri=True) as db:
            state = db.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + session,)).fetchone()
        history = json.loads(state[0])["history"] if state else []
        expected_body = new["content"]
        loaded_exact = any(message.get("role") == "tool" and message.get("call_id") in call_ids
                           and message.get("payload", {}).get("value", {}).get("model_data", {}).get("body") == expected_body
                           for message in history)
        copied_exact = skill_secret in re.findall(r"(?<![0-9a-fA-F])[0-9a-fA-F]{24}(?![0-9a-fA-F])", answer)
        calls[-1]["skill_receipt"] = {"expected": skill_secret, "body_exact": loaded_exact, "reply_exact": copied_exact}
        check("skill_load delivers the exact stored body for this call", loaded_exact)
        check("assistant reports the full standalone skill receipt", copied_exact)
        return loaded_exact and copied_exact

    if not verify_skill_receipt("Use skill_load to read qa-guide. Return its approval receipt verbatim."):
        verify_skill_receipt("The QA receipt did not match. Reload qa-guide with skill_load and copy the complete receipt.")
    tools, answer = model_turn("Use mcp_qapeer_issue_receipt with reference 'unavailable' once. When it returns a tool error, "
                               "retry with reference 'recovered'. Return only the service's recovered receipt.")
    peer_log = [json.loads(x) for x in receipt.read_text().splitlines()]
    check("actual MCP failure and recovery in same turn", ("mcp_qapeer_issue_receipt", False) in tools
          and ("mcp_qapeer_issue_receipt", True) in tools and any(r["reference"] == "recovered" and r["receipt"] in answer for r in peer_log))
    rows = save_skill(rows, [{**r, "enabled": False} if r["id"] == "qa-guide" else r for r in rows])
    tools, _ = model_turn("Call skill_load with name qa-guide once even if disabled; report the tool result without using previous receipts.")
    check("disabled skill rejects execution", ("skill_load", False) in tools)
    skill_secret = secrets.token_hex(12)
    rows = save_skill(rows, [{**r, "content": skill_secret, "enabled": True} if r["id"] == "qa-guide" else r for r in rows])
    tools, answer = model_turn("Reload qa-guide using skill_load and report its newly updated receipt verbatim.")
    check("re-enabled skill executes edited instructions", ("skill_load", True) in tools and skill_secret in answer)

    if github:
        tools, _ = model_turn(
            "Test a real skill installation. First call github_skill install for repository anthropics/skills, "
            "skill_path skills/brand-guidelines/nonexistent-qa.md, name qa-missing. After it fails, install "
            "skills/brand-guidelines/SKILL.md from the same repo under local directory qa-brand. Use github_skill for both."
        )
        installed_file = workspace / ".nola/skills/qa-brand/SKILL.md"
        missing_dir = workspace / ".nola/skills/qa-missing"
        check("GitHub install rejected missing file and recovered using the real package",
              ("github_skill", False) in tools and ("github_skill", True) in tools
              and not missing_dir.exists() and installed_file.is_file())
        if installed_file.is_file():
            body = installed_file.read_text()
            colors = set(re.findall(r"#[0-9a-fA-F]{6}\b", body.lower()))
            tools, answer = model_turn(
                "Now invoke skill_load on the installed brand-guidelines skill and return its orange, blue and green "
                "accent hex colors. Use the instructions actually loaded in this turn."
            )
            observed = set(re.findall(r"#[0-9a-fA-F]{6}\b", answer.lower()))
            check("freshly downloaded GitHub skill returns colors from actual instruction file",
                  ("skill_load", True) in tools and len(observed & colors) >= 3)

    def visible():
        return ([s["id"] for s in http("/api/skills")["skills"]],
                [s["id"] for s in http("/api/mcp")["servers"] if s["enabled"]])

    skill_ids, mcp_ids = visible()
    package_mcp_id = next((s["id"] for s in http("/api/mcp")["servers"] if s["name"] == "Pack peer"), None)
    check("package contributions registered in runtime catalogs", "pack-guide" in skill_ids and package_mcp_id in mcp_ids)
    if "pack-guide" in skill_ids and package_mcp_id in mcp_ids:
        tools, answer = model_turn(f"Read pack-guide using skill_load. Then use the installed package's MCP server "
                                   f"'{package_mcp_id}' and its advertised issue_receipt tool with reference 'package'. "
                                   "Return both receipts. The standalone server belongs to a different workflow.")
        peer_log = [json.loads(x) for x in receipt.read_text().splitlines()]
        check("package skill and MCP executed", ("skill_load", True) in tools and any(
              ok and name.startswith("mcp_") and name.endswith("_issue_receipt") and name != "mcp_qapeer_issue_receipt"
              for name, ok in tools)
              and pack_secret in answer and any(r["reference"] == "package" and r["receipt"] in answer for r in peer_log))
        handoff = next((r["receipt"] for r in peer_log if r["reference"] == "package"), None)
        for role, tool in [("LedgerReviewer", "delegate_expert"), ("ExtensionVerifier", "spawn_agent")]:
            expected = secrets.token_hex(12)
            filename = role + ".txt"
            (workspace / filename).write_text(f"Reference: {handoff}\nReview receipt: {expected}\n")
            target = (f"the saved expert {role}" if tool == "delegate_expert" else
                      f"an ordinary subagent with role {role} and allowed_tools [read_file]")
            instruction = ("the MCP receipt for reference 'package'" if tool == "delegate_expert"
                           else "the review receipt just returned by the expert")
            tools, answer = model_turn(
                f"Use {tool} to assign exactly one foreground job to {target}. Give it {instruction} "
                f"from this conversation verbatim, and ask it to read {filename}, check the Reference, and return "
                "the new review receipt. Leave all file access to the child. Report its exact receipt.")
            with sqlite3.connect(f"file:{env['NOLA_DB_PATH']}?mode=ro", uri=True) as db:
                tasks = [json.loads(row[0]) for row in db.execute("SELECT json FROM module_records WHERE kind='durable_task'")]
                children = [t for t in tasks if t.get("parent_session_id") == session and t["role"] == role]
                child = children[0] if len(children) == 1 else {}
                child_id = child.get("session_id", "")
                history_row = db.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + child_id,)).fetchone()
                history = json.loads(history_row[0])["history"] if history_row else []
                link = db.execute("SELECT value_json FROM kv WHERE key=?", ("conversation_access_parent:" + child_id,)).fetchone()
            received = bool(handoff and any(m.get("role") == "user" and handoff in m.get("content", "") for m in history))
            read = any(m.get("role") == "tool" and m.get("tool_name") == "read_file" and not m.get("is_error")
                       and expected in m.get("payload", {}).get("value", {}).get("model_data", {}).get("content", "")
                       for m in history)
            calls[-1]["child"] = {"role": role, "id": child_id, "status": child.get("status"),
                                  "parent": json.loads(link[0]) if link else None,
                                  "received_previous_receipt": received, "read_manifest": read,
                                  "parent_task_id": child.get("parent_task_id"), "expected_receipt": expected,
                                  "child_output": child.get("output", ""),
                                  "child_reported_receipt": expected in child.get("output", ""),
                                  "parent_reported_receipt": expected in answer}
            check(tool + " child validates preceding result in same main conversation",
                  (tool, True) in tools and not any(name == "read_file" for name, _ in tools) and received and read
                  and child.get("status") == "completed" and link and json.loads(link[0]) == session
                  and not child.get("parent_task_id") and expected in child.get("output", "") and expected in answer)
            handoff = expected
    http(path, {"action": "disable", "id": "qa-pack"})
    skill_ids, mcp_ids = visible()
    check("disabled package contributions withdrawn", "pack-guide" not in skill_ids and package_mcp_id not in mcp_ids)
    check("disabled package page withdrawn", not http("/api/desktop-plugin-pages", {}))
    http("/api/desktop-plugin-pages", {"id": "qa-page"}, expected=404)
    pages = subprocess.check_output([binary, "plugin", "desktop-pages"], cwd=workspace, env=env, text=True)
    check("CLI withdraws disabled package page", json.loads(pages) == [])
    tools, answer = model_turn("Call plugin_manage with action pages. Reply with only the numeric count of active pages it returns.")
    check("agent tool withdraws disabled package page", ("plugin_manage", True) in tools and answer.strip() == "0")
    http(path, {"action": "enable", "id": "qa-pack"})
    skill_ids, mcp_ids = visible()
    check("enable restores package and both contributions", "pack-guide" in skill_ids and package_mcp_id in mcp_ids
          and [p["id"] for p in http("/api/desktop-plugin-pages", {})] == ["qa-page"])
    host_stack.close()
    start_host()
    skill_ids, mcp_ids = visible()
    check("enabled contributions persist across Host restart", "pack-guide" in skill_ids and package_mcp_id in mcp_ids)
    tool_name = "mcp_plugin_qa_pack_packpeer_issue_receipt"
    tools, answer = model_turn(
        f"After the restart, call {tool_name} again with reference 'restart-check'. "
        "Return the new receipt from this call."
    )
    after_restart = [json.loads(line) for line in receipt.read_text().splitlines()]
    check("re-enabled package tool issues a fresh receipt after restart",
          (tool_name, True) in tools and any(r["reference"] == "restart-check"
          and r["receipt"] in answer for r in after_restart))
    if audit_batches:
        reconcile_linked_batches(workspace, receipt, model_turn, check, calls, audit_batches, uninterrupted, verify_settlements, ledger_seed)
        from cli_tui_real_e2e import run_all_tools
        all_tools_dir = evidence.parent / (evidence.stem + "-catalog")
        all_tools_dir.mkdir(exist_ok=True)
        run_all_tools(dict(env, NOLA_E2E_API_KEY=key), workspace, model, all_tools_dir, session, binary)
        catalog = json.loads((all_tools_dir / "all-tools.json").read_text())
        inventory = http("/api/agent/tools")
        registered = {tool["name"] for tool in inventory["tools"]}
        covered = set(catalog["successful"])
        check("all tools in the live Host registry have successful executions",
              bool(registered) and len(registered) == inventory["count"] and registered <= covered)
        check("coordinator phases retained the original session and the owning Goal worker completed",
              catalog["passed"] and catalog["goal_worker"]["ok"] and
              all(turn["session"] == session for turn in catalog["turns"]))
        history = json.loads(subprocess.check_output([binary, "sessions", "show", session, "--json"],
                                                     env=env, cwd=workspace, text=True))
        expected_children = {turn["child"]["id"] for turn in calls if turn.get("child")}
        check("cold history retains both handoffs after reconciliation and full catalog",
              len(expected_children) == 2 and expected_children <= {c["child_session_id"] for c in history["child_sessions"]})
    http(path, {"action": "remove", "id": "qa-pack"})
    http("/api/mcp/qapeer", method="DELETE")
    rows = http("/api/agent/settings")["skills"]
    save_skill(rows, [r for r in rows if r["id"] != "qa-guide"])
    skill_ids, mcp_ids = visible()
    check("removal leaves no extension in runtime catalogs or page list",
          not {"qa-guide", "pack-guide"}.intersection(skill_ids) and not {"qapeer", package_mcp_id}.intersection(mcp_ids)
          and not http("/api/desktop-plugin-pages", {}))
    host_stack.close()
    start_host()
    skill_ids, mcp_ids = visible()
    check("fresh Host process does not resurrect removed extensions",
          not {"qa-guide", "pack-guide"}.intersection(skill_ids) and not {"qapeer", package_mcp_id}.intersection(mcp_ids)
          and not http("/api/desktop-plugin-pages", {}))
    installed = subprocess.run([binary, "plugin", "install", str(package)], cwd=workspace, env=env,
                               capture_output=True, text=True, check=True)
    check("CLI package install activates manifest capabilities", json.loads(installed.stdout)["plugin"]["id"] == "qa-pack"
          and "pack-guide" in visible()[0] and package_mcp_id in visible()[1])
    subprocess.run([binary, "plugin", "remove", "qa-pack"], cwd=workspace, env=env, capture_output=True, check=True)
    check("CLI remove withdraws runtime tools and pages but preserves source package",
          not http("/api/desktop-plugin-pages", {}) and "pack-guide" not in visible()[0]
          and package_mcp_id not in visible()[1] and manifest_file.is_file())
    passed = all(c["passed"] for c in checks)
    report("passed" if passed else "failed")
    return passed


if __name__ == "__main__":
    if sys.argv[1:2] == ["--peer"]:
        peer(int(sys.argv[2]), Path(sys.argv[3]))
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        scheduler_modes = parser.add_mutually_exclusive_group()
        scheduler_modes.add_argument("--scheduled-form", choices=["authorized", "unapproved"], help="Create a scheduled search and browser submission from the Web chat composer")
        scheduler_modes.add_argument("--scheduler-only", action="store_true", help="Wait for a real scheduled occurrence and verify enabled and disabled jobs")
        parser.add_argument("--github", action="store_true", help="Also download and load a public GitHub skill")
        parser.add_argument("--audit-batches", type=int, default=0, help="Run 12 dependent entries per batch, then exercise the full tool catalog in the same conversation")
        parser.add_argument("--ledger-seed", type=int, help="Replay the same paths, deltas and references; MCP receipts remain freshly issued")
        parser.add_argument("--verify-settlements", action="store_true", help="Have an independent MCP peer reject incorrect balances and verify replay idempotency")
        parser.add_argument("--uninterrupted", action="store_true", help="Submit the entire linked ledger as one autonomous turn, with no corrective prompts")
        parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/nola")
        parser.add_argument("--evidence", required=True, type=Path)
        args = parser.parse_args()
        if (args.uninterrupted or args.verify_settlements) and not args.audit_batches:
            parser.error("Ledger options require --audit-batches")
        if args.audit_batches < 0:
            parser.error("--audit-batches must be nonnegative")
        if args.ledger_seed is None:
            args.ledger_seed = secrets.randbits(64)
        args.evidence.parent.mkdir(parents=True, exist_ok=True)
        args.evidence.write_text(json.dumps({"status": "starting", "passed": False}))
        try:
            with tempfile.TemporaryDirectory(prefix="nola-ext-", dir="/tmp") as temp, ExitStack() as stack:
                passed = exercise(args.binary.resolve(), args.evidence, Path(temp), stack, args.github, args.audit_batches, args.uninterrupted, args.verify_settlements, args.ledger_seed, args.scheduler_only, args.scheduled_form)
        except Exception as exc:
            previous = json.loads(args.evidence.read_text()) if args.evidence.exists() else {}
            previous.update(status="failed", passed=False, error=str(exc))
            args.evidence.write_text(json.dumps(previous, indent=2))
            raise
        sys.exit(0 if passed else 1)
