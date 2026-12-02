#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Real-model end-to-end verification for Nola CLI and TUI."""

import argparse
import fcntl
import json
import os
import pty
import select
import shutil
import subprocess
import struct
import sys
import termios
import uuid
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread, Timer

REPO_ROOT = Path(__file__).resolve().parents[2]
NOLA_BIN = REPO_ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "debug" / "nola"


def resolve_real_llm():
    endpoint = os.environ.get("NOLA_REAL_LLM_ENDPOINT", "http://192.168.31.18:8081/v1").strip()
    model = os.environ.get("NOLA_REAL_LLM_MODEL", "qwen3.8-flash-next-iq3_s").strip()
    api_key = (
        os.environ.get("NOLA_REAL_LLM_API_KEY")
        or (os.environ.get("OPENAI_API_KEY") if endpoint.rstrip("/") == "https://api.openai.com/v1"
            else os.environ.get("NOLA_PRIMARY_API_KEY"))
        or ""
    ).strip()
    if not api_key:
        raise RuntimeError("Set NOLA_REAL_LLM_API_KEY or NOLA_PRIMARY_API_KEY for real-model E2E.")
    return endpoint, model, api_key


def run_cli(args, env, timeout=90, binary=NOLA_BIN):
    return subprocess.run(
        [str(binary)] + args,
        env=env,
        cwd=env["NOLA_CLI_PROJECT_ROOT"],
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def run_long_task(env, workspace, model, evidence, batches):
    """Process independent source records across restarts of the same real conversation."""
    if batches < 1:
        raise ValueError("batches must be positive")
    source = workspace / "incoming"
    dest = workspace / "accepted"
    source.mkdir()
    dest.mkdir()
    session = None
    report = {"model": model, "requested_batches": batches, "batches": [], "passed": False}
    ledger = evidence / "long-task.json"
    ledger.write_text(json.dumps(report))
    for batch in range(batches):
        expected = {}
        for index in range(8):
            name = f"{batch:03}-{index}.txt"
            expected[name] = uuid.uuid4().hex
            (source / name).write_text(expected[name] + "\n")
        missing = f"incoming/{batch:03}-archived.txt"
        prompt = (
            "Continue our archival reconciliation using native file tools. "
            f"First read_file {missing}, an expected missing stale manifest entry. Recover by processing "
            f"all eight actual records {batch:03}-0.txt through {batch:03}-7.txt. For each record "
            "use read_file on incoming/<name>, write_file on accepted/<name> with its exact token, "
            "then read_file on that destination to verify. Individually address every record using these "
            "tools (parallel calls are fine). Leave prior batches untouched. "
            "Finish with the verified token from the last record."
        )
        args = ["run", "--json", "--project", str(workspace), "-m", model,
                "--profile", "allow_all", "--max-iterations", "48"]
        if session:
            args += ["--session", session]
        result = run_cli(args + [prompt], env, timeout=900)
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        start = next((e for e in events if e["type"] == "session_started"), {})
        same_session = start.get("session_id") and (session is None or session == start["session_id"])
        session = session or start.get("session_id")
        starts = {e["call_id"]: e for e in events if e["type"] == "tool_started"}
        calls = []
        for event in events:
            if event["type"] != "tool_finished":
                continue
            call = starts[event["call_id"]]
            path = call["arguments"].get("path", "")
            if path:
                path = os.path.relpath(workspace / path, workspace)
            calls.append({"id": event["call_id"], "name": event["name"], "path": path,
                          "ok": not event["is_error"]})
        required = [("read_file", missing, False)]
        for name in expected:
            required += [("read_file", f"incoming/{name}", True),
                         ("write_file", f"accepted/{name}", True),
                         ("read_file", f"accepted/{name}", True)]
        observed = {(c["name"], c["path"], c["ok"]) for c in calls}
        absent = [x for x in required if x not in observed]
        final = next((e for e in events if e["type"] == "turn_completed"), {})
        files_ok = all((dest / name).is_file() and (dest / name).read_text().strip() == value
                       for name, value in expected.items())
        passed = bool(result.returncode == 0 and same_session and not absent and files_ok
                      and expected[f"{batch:03}-7.txt"] in final.get("final_text", "")
                      and len(starts) == len(calls))
        report["session"] = session
        report["batches"].append({"number": batch, "passed": passed, "calls": calls, "absent": absent,
                                  "model_steps": final.get("steps"), "files_ok": files_ok,
                                  "stop_reason": final.get("stop_reason"), "returncode": result.returncode,
                                  "compactions": [e for e in events if e["type"] == "compacted"],
                                  "error": result.stderr[-1000:].replace(env["NOLA_E2E_API_KEY"], "[redacted]") if not passed else None,
                                  "errors": [e.get("message") for e in events if e["type"] == "error"]})
        ledger.write_text(json.dumps(report, indent=2))
        print(f"batch {batch + 1}/{batches}, {len(calls)} tool results, passed={passed}", flush=True)
        if not passed:
            raise AssertionError(f"Batch {batch} failed, inspect {ledger}")
    history = run_cli(["sessions", "show", session], env)
    messages = json.loads(history.stdout)["messages"]
    user_count = sum(m["role"] == "user" for m in messages)
    # Compare the complete on-disk archive, including older batches after conversation reload.
    archive_ok = sorted(x.name for x in source.iterdir()) == sorted(x.name for x in dest.iterdir())
    archive_ok = archive_ok and all(x.read_text().strip() == (dest / x.name).read_text().strip()
                                    for x in source.iterdir())
    report.update(persisted_user_turns=user_count, archive_verified=archive_ok,
                  passed=user_count == batches and archive_ok)
    ledger.write_text(json.dumps(report, indent=2))
    if not report["passed"]:
        raise AssertionError(f"Persistent history or archive mismatch, inspect {ledger}")


TOOL_PHASES = (
    ("explore",
     "list_dir glob grep workspace_status repo_map file_outline read_file read_many_files git notebook "
     "lsp tool_search",
     "Inspect our Rust fixture before a release. list_dir ., glob **/*.rs, grep for pub fn, "
     "workspace_status, repo_map, file_outline src/math.rs, read_file notes.md, read_many_files for "
     "both, git status, notebook read demo.ipynb, lsp list_servers and tool_search for codebase. Report "
     "findings."),
    ("edit",
     "write_file edit_file multi_edit_file append_file apply_patch move_file delete_file "
     "workspace_checkpoint",
     "Create a workspace_checkpoint. In scratch.txt use write_file to create two lines greeting and "
     "draft. edit_file greeting to hello, multi_edit_file change hello to HELLO and draft to FINAL. "
     "append_file append checked. Use apply_patch on this same file after read_file to change checked to "
     "verified. move_file to moved.txt, read to verify then delete_file moved.txt."),
    ("index",
     "codebase_index codebase_search codebase_text_search codebase_read_symbol codebase_trace "
     "codebase_architecture codebase_coverage code_memory_snapshot",
     "Index workspace with codebase_index; then use codebase_search and codebase_read_symbol on add, "
     "codebase_text_search for pub fn, codebase_trace add, codebase_architecture, codebase_coverage and "
     "code_memory_snapshot. Report actual counts."),
    ("process",
     "bash bash_control pty_exec code_exec tool_output",
     "Run bash background with sleep 1 followed by echo BG_OK then bash_control on its returned job ID "
     "to verify. Independently run pty_exec with printf PTY_OK and code_exec with return 6*7. Use "
     "tool_output list; if a large result is needed read_file big.log or bash cat big.log then use "
     "tool_output to get a slice."),
    ("knowledge",
     "memory_save memory_search conversation_recall skill_load skill_skip data_source_manage "
     "document_search local_model_manage plugin_manage",
     "Save a project memory named QA-release-key with content ledger-775, search for ledger-775, "
     "conversation_recall search our session for Rust; skill_load qa-brief then skill_skip debugging "
     "with reason already checked. List data sources using data_source_manage, document_search notes, "
     "local_model_manage list and plugin_manage list. Do not install anything."),
    ("goals",
     "goal_manage goal_complete sop_manage sop_run_update automation_manage messaging_manage room_manage "
     "list_experts",
     "Create a new goal Release QA with goal_manage and goal_complete it with recorded evidence. Create "
     "an SOP via sop_manage with name Release and two steps inspect and verify, sop_run_update its two "
     "steps to completed using the returned IDs. List automations, messaging and rooms using "
     "automation_manage list, messaging_manage list, room_manage list_rooms. Use room_manage "
     "create_expert id qa-reviewer, name Reviewer, role reviewer for this isolated store, then "
     "call the standalone list_experts tool to look up its callable ID and allowed tools for delegation."),
    ("delegation",
     "spawn_agent task_control delegate_expert propose_agent_plan update_agent_todos render_ui_surface "
     "delete_ui_surface",
     "Prepare a small release plan with propose_agent_plan, set two todos with update_agent_todos. In "
     "this main conversation use spawn_agent (foreground) to summarize our notes in one line, inspect "
     "result with task_control, then delegate_expert id qa-reviewer to provide one independent sentence. "
     "Render a simple status card via render_ui_surface id qa-final with a root Text component, and then "
     "delete_ui_surface qa-final."),
    ("network",
     "web_fetch web_search github_skill browser computer",
     "Use web_fetch on https://example.com and confirm its title. web_search for Rust programming "
     "language and report the first credible source. github_skill find with query org:anthropics. Call "
     "browser status and computer status. Do not interact with the user desktop."),
    ("interaction",
     "request_user_input",
     "Use request_user_input to ask whether the QA summary should be Markdown or JSON. Complete the turn "
     "if this terminal cannot answer."),
)


def run_interactive_tool(args, env, prompt, session, binary=NOLA_BIN):
    """Answer a real Host question addressed to this conversation and request ID."""
    process = subprocess.Popen(
        [str(binary), *args, "--host-request-stdin"], env=env,
        cwd=env["NOLA_CLI_PROJECT_ROOT"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        text=True, bufsize=1,
    )
    events = []
    answered = False
    timer = Timer(180, process.kill)
    timer.start()
    try:
        def send(message):
            process.stdin.write(json.dumps(message) + "\n")
            process.stdin.flush()

        send({"message": prompt, "session_id": session})
        for line in process.stdout:
            if not line.startswith("{"):
                continue
            event = json.loads(line)
            events.append(event)
            if event.get("type") == "user_question":
                assert event["session_id"] == session
                assert "Markdown" in event["options"], "Requested answer was not offered"
                send({"type": "user_input_response", "request_id": event["request_id"], "answer": "Markdown"})
                answered = True
        return process.wait(), events, answered
    finally:
        timer.cancel()
        process.kill()
        process.wait()
        process.stdout.close()
        process.stdin.close()


def run_all_tools(env, workspace, model, evidence, session=None, binary=NOLA_BIN):
    """Run business workflows against the real model and retain completed calls, including failed attempts."""
    (workspace / "src").mkdir()
    (workspace / "src/math.rs").write_text("pub fn add(a:i32,b:i32)->i32 { a+b }\npub fn mul(a:i32,b:i32)->i32 { a*b }\n")
    (workspace / "notes.md").write_text("# Notes\nFirst line\n")
    (workspace / "demo.ipynb").write_text(json.dumps({
        "cells": [{"cell_type": "code", "source": ["print(42)"], "metadata": {}, "outputs": [], "execution_count": None}],
        "metadata": {}, "nbformat": 4, "nbformat_minor": 5,
    }))
    (workspace / "big.log").write_text("".join(f"row {n:04} {'content' * 49}\n" for n in range(900)))
    skill = workspace / ".nola/skills/qa-brief"
    skill.mkdir(parents=True)
    (skill / "SKILL.md").write_text("---\nname: qa-brief\ndescription: QA fixture\n---\nSummarize observed facts.\n")
    for cmd in [["init", "-q"], ["add", "--", "src/math.rs", "notes.md", "demo.ipynb"],
                ["-c", "user.name=Nola QA", "-c", "user.email=qa@example.invalid", "commit", "-qm", "fixture"]]:
        subprocess.run(["git", *cmd], cwd=workspace, env=env, check=True, capture_output=True)

    required = {name for _, names, _ in TOOL_PHASES for name in names.split()}
    ledger = evidence / "all-tools.json"
    report = {"model": model, "session": session, "required": sorted(required), "turns": [], "passed": False}
    observed = set()
    instruction = (
        " Use the named native tools directly. Do not emulate them with shell or code_exec. "
        "Retry failed calls with valid arguments. Work in this test workspace only. "
        "Do not access credentials, personal files or the user's desktop."
    )

    def turn(label, prompt, interactive=False):
        args = ["run", "--json", "--project", str(workspace), "-m", model,
                "--permission-profile", "allow_all", "--force-tool-set", "all", "--max-iterations", "28"]
        if report["session"]:
            args += ["--session", report["session"]]
        if interactive:
            code, events, answered = run_interactive_tool(args, env, prompt + instruction, report["session"], binary)
        else:
            result = run_cli(args + [prompt + instruction], env, timeout=420, binary=binary)
            code, answered = result.returncode, False
            events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        sessions = [e["session_id"] for e in events if e["type"] == "session_started"]
        starts = {e["call_id"]: e for e in events if e["type"] == "tool_started"}
        calls = []
        for event in events:
            if event["type"] == "tool_finished":
                call = starts.get(event["call_id"], {})
                assert call.get("name") == event["name"], "Result without matching call"
                summary = event["summary"].replace(env["NOLA_E2E_API_KEY"], "[redacted]").replace(str(workspace), ".")
                calls.append({"id": event["call_id"], "tool": event["name"], "ok": not event["is_error"],
                              "action": call["arguments"].get("action"), "summary": summary[:350]})
        final = next((e for e in events if e["type"] == "turn_completed"), {})
        expected_session = report["session"] or next(iter(sessions), None)
        complete = (code == 0 and sessions == [expected_session] and expected_session and final
                    and final.get("stop_reason") is None and len(calls) == len(starts)
                    and len({c["id"] for c in calls}) == len(calls))
        choice_ok = answered and "markdown" in final.get("final_text", "").lower()
        for call in calls:
            if call["ok"] and (call["tool"] != "request_user_input" or choice_ok):
                observed.add(call["tool"])
        report["session"] = expected_session
        record = {"phase": label, "session": expected_session, "calls": calls, "exit_code": code,
                  "completed": bool(complete), "model_steps": final.get("steps"), "stop_reason": final.get("stop_reason"),
                  "compactions": [e for e in events if e["type"] == "compacted"]}
        if not complete:
            record["errors"] = [str(e.get("message") or e.get("error") or e.get("reason") or e.get("code") or "").replace(env["NOLA_E2E_API_KEY"], "[redacted]")[:500]
                                for e in events if e["type"] in {"error", "turn_failed"}]
            if not interactive:
                record["stderr"] = result.stderr.replace(env["NOLA_E2E_API_KEY"], "[redacted]")[-500:]
        if interactive:
            record["answered_and_echoed"] = choice_ok
        report["turns"].append(record)
        report["missing"] = sorted(required - observed)
        report["successful"] = sorted(observed)
        ledger.write_text(json.dumps(report, indent=2, ensure_ascii=False))
        print(f"{label}: {len(calls)} results, {len(observed)}/{len(required)} tools", flush=True)
        if not complete:
            raise AssertionError(f"Incomplete model turn {label}; inspect {ledger}")
        return record, final["final_text"]

    for label, _, prompt in TOOL_PHASES:
        if label == "interaction":
            prompt = "Invoke request_user_input with options Markdown and JSON. Wait for my answer, then echo it verbatim."
        turn(label, prompt, interactive=label == "interaction")

    # Retry gaps only. Dependent actions still use the original business context.
    for label, names, _ in TOOL_PHASES:
        missing = sorted(set(names.split()) - observed)
        if missing:
            prompt = (f"Continue the {label} phase in this conversation. Exercise only the missing "
                      f"standalone tools by their exact names: {', '.join(missing)}. "
                      "Use tool_search if needed. Reuse the files, IDs and state already created. "
                      "Do not repeat completed actions or recreate records.")
            if label == "interaction":
                prompt += " Offer Markdown and JSON, wait for the answer and echo it verbatim."
            turn("retry-" + label, prompt, interactive=label == "interaction")

    verify_device_tools(turn, workspace, report, ledger)
    report["passed"] = not report["missing"] and all(report["device_checks"].values())
    ledger.write_text(json.dumps(report, indent=2, ensure_ascii=False))
    if not report["passed"]:
        raise AssertionError(f"Missing tools or incomplete device checks; inspect {ledger}")


def verify_device_tools(turn, workspace, report, ledger):
    # Serve only a synthetic page. The marker is never in the prompt or on disk.
    marker = "BROWSER_" + uuid.uuid4().hex[:14]

    class FixturePage(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(f"<h1>Release proof</h1><p>{marker}</p>".encode())

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), FixturePage) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            result, text = turn("managed-browser", f"Use only managed browser actions: start headless with a disposable profile, navigate to "
                                f"http://127.0.0.1:{server.server_port}/, snapshot its contents and stop the browser. "
                                "Return the exact proof marker from the visible page. Do not use the attached browser.")
        finally:
            server.shutdown()
            thread.join()
    actions = {c["action"] for c in result["calls"] if c["tool"] == "browser" and c["ok"]}
    browser_missing = any(c["tool"] == "browser" and c["action"] == "start" and not c["ok"]
                          and "no Chrome/Chromium binary" in c["summary"] for c in result["calls"])
    checks = {}
    if not browser_missing:
        checks["managed_browser_read"] = marker in text and {"start", "navigate", "snapshot", "stop"} <= actions
    if shutil.which("clangd"):
        symbol = "missing_" + uuid.uuid4().hex[:12]
        (workspace / "src/check.c").write_text(f"int check(void) {{ return {symbol}; }}\n")
        result, text = turn("lsp-diagnostics", "Run native lsp diagnostics for src/check.c. Retrieve a diagnostic "
                            "from the language server and report the undeclared identifier exactly. Do not use file tools. "
                            "If diagnostics are still empty, request diagnostics again after the server initializes.")
        checks["clangd_diagnostic"] = symbol in text and all(c["tool"] in {"tool_search", "lsp"} for c in result["calls"]) and any(
            c["tool"] == "lsp" and c["action"] == "diagnostics" and c["ok"] for c in result["calls"])
    report["device_checks"] = checks
    report["device_limits"] = {"computer": "status only", "managed_chromium_available": not browser_missing,
                               "clangd_available": bool(shutil.which("clangd"))}
    ledger.write_text(json.dumps(report, indent=2, ensure_ascii=False))


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="Select the endpoint and model with NOLA_REAL_LLM_ENDPOINT and NOLA_REAL_LLM_MODEL. "
               "Use NOLA_REAL_LLM_API_KEY for the selected endpoint or OPENAI_API_KEY for api.openai.com.",
    )
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--long-task", type=int, metavar="BATCHES", help="Run eight record reconciliations per batch")
    modes.add_argument("--all-tools", action="store_true", help="Exercise the built-in tools in one real-model session")
    args = parser.parse_args()
    if not NOLA_BIN.is_file():
        subprocess.run(["cargo", "build", "--locked", "-p", "nola-app", "--bin", "nola"],
                       cwd=REPO_ROOT, check=True)
    evidence_dir = Path(
        os.environ.get("NOLA_E2E_EVIDENCE_DIR", "/tmp/nola-real-e2e-evidence")
    ) / "cli-tui"
    evidence_dir.mkdir(parents=True, exist_ok=True)
    endpoint, model, api_key = resolve_real_llm()

    tmp = Path(tempfile.mkdtemp(prefix="nola-cli-real-e2e-"))
    home = tmp / "home"
    data = tmp / "data"
    ws = tmp / "workspace"
    home.mkdir(parents=True, exist_ok=True)
    data.mkdir(parents=True, exist_ok=True)
    ws.mkdir(parents=True, exist_ok=True)

    # Seed isolated config pointing to the real LAN model via env var (never written in plaintext)
    nola_dir = home / ".nola"
    nola_dir.mkdir(parents=True, exist_ok=True)
    cfg = {
        "llm": {
            "connections": [
                {
                    "id": "lan-e2e",
                    "name": "LAN Real Model",
                    "endpoint": endpoint,
                    "protocol": os.environ.get("NOLA_REAL_LLM_PROTOCOL", "chat_completions"),
                    "api_key_env": "NOLA_E2E_API_KEY",
                    "models": [{"id": model, "name": model, "context_window": 128000 if args.all_tools else 32768}],
                }
            ],
            "default_model": {"connection": "lan-e2e", "model": model},
        }
    }
    (nola_dir / "config.json").write_text(json.dumps(cfg, indent=2), encoding="utf-8")

    env = os.environ.copy()
    env["NOLA_CLI_PROJECT_ROOT"] = str(ws)
    env["NOLA_HOME"] = str(home)
    env["HOME"] = str(home)
    env["NOLA_DATA_DIR"] = str(data)
    env["NOLA_DB_PATH"] = str(data / "nola.db")
    env["NOLA_E2E_API_KEY"] = api_key
    env["OPENAI_API_KEY"] = api_key

    report = {"endpoint": endpoint, "model": model, "checks": []}
    try:
        if args.long_task is not None:
            run_long_task(env, ws, model, evidence_dir, args.long_task)
            return
        if args.all_tools:
            run_all_tools(env, ws, model, evidence_dir)
            return
        # 1. Real model + real write_file tool execution on disk
        marker = "CLI_PROOF_" + uuid.uuid4().hex[:12]
        prompt = (
            f"Use the write_file tool to create a file named proof.txt in the workspace "
            f"containing exactly '{marker}'. After writing it, reply with 'DONE_{marker}'."
        )
        p = run_cli(
            [
                "run",
                "--json",
                "--project",
                str(ws),
                "-m",
                model,
                "--profile",
                "allow_all",
                prompt,
            ],
            env,
            timeout=120,
        )
        proof_file = ws / "proof.txt"
        file_ok = proof_file.is_file() and proof_file.read_text(encoding="utf-8", errors="ignore").strip() == marker
        events = [json.loads(line) for line in p.stdout.splitlines() if line.startswith("{")]
        completed = [e for e in events if e.get("type") == "turn_completed"]
        tool_finished = any(e.get("type") == "tool_finished" and e.get("name") == "write_file" and not e.get("is_error") for e in events)
        report["checks"].append(
            {
                "name": "cli_real_model_write_file_tool",
                "ok": p.returncode == 0 and file_ok and tool_finished and any("DONE_" + marker in str(e.get("final_text", "")) for e in completed),
                "events": [e.get("type") for e in events],
                "returncode": p.returncode,
                "file_exists": proof_file.is_file(),
                "file_content": proof_file.read_text(encoding="utf-8", errors="ignore").strip()[:120]
                if proof_file.is_file()
                else None,
                "stdout_snippet": p.stdout.strip()[:400],
                "stderr_snippet": p.stderr.strip()[:200],
            }
        )

        def check(name, args, verify):
            result = run_cli(args, env)
            try:
                ok = result.returncode == 0 and verify(json.loads(result.stdout))
            except (ValueError, KeyError, TypeError, IndexError):
                ok = False
            report["checks"].append({"name": name, "ok": bool(ok), "returncode": result.returncode})

        def rejects(name, args):
            result = run_cli(args, env)
            report["checks"].append({"name": name, "ok": result.returncode != 0 and bool(result.stderr.strip()),
                                     "returncode": result.returncode})

        check("memory_create", ["memory", "create", "--id", marker, "--title", "Fact", "--content", marker, "--tags", "qa", "--sensitivity", "sensitive"],
              lambda r: r["record"]["id"] == marker and r["record"]["content"] == marker)
        check("memory_revise", ["memory", "revise", marker, "--content", "Updated"],
              lambda r: r["record"]["content"] == "Updated" and r["record"]["tags"] == ["qa"] and marker not in r["record"]["supersedes"])
        check("memory_read_in_new_process", ["memory", "list"], lambda r: any(
            i["id"] == marker and i["content"] == "Updated" for i in r["records"]))
        check("memory_delete", ["memory", "delete", marker], lambda r: r["deleted"] == marker)
        check("memory_absent_after_delete", ["memory", "list"], lambda r: all(i["id"] != marker for i in r["records"]))
        rejects("missing_memory_revision_rejected", ["memory", "revise", marker, "--content", "resurrect"])
        rejects("missing_memory_deletion_reported", ["memory", "delete", marker])
        check("reuse_deleted_id_has_fresh_metadata", ["memory", "create", "--id", marker, "--content", "New"],
              lambda r: r["record"]["sensitivity"] == "normal" and not r["record"]["supersedes"])
        rejects("empty_goal_rejected", ["goal", "create"])
        rejects("missing_goal_cannot_pause", ["goal", "pause", "absent"])
        rejects("missing_session_not_opened", ["sessions", "show", "absent"])
        check("goal_create", ["goal", "create", "--id", marker, "QA goal"], lambda r: r["id"] == marker and r["status"] == "pending")
        check("goal_pause", ["goal", "pause", marker, "--note", "QA paused"], lambda r: r["status"] == "paused")
        check("goal_pause_persisted", ["goal", "status", marker], lambda r: r["status"] == "paused" and "QA paused" in str(r["progress_notes"]))
        check("goal_visible_in_list", ["goal", "list"], lambda rows: any(r["id"] == marker and r["status"] == "paused" for r in rows))
        check("goal_cancelled", ["goal", "cancel", marker], lambda r: r["id"] == marker and r["status"] != "pending" and r["status"] != "paused")
        session_id = next((e.get("session_id") for e in events if e.get("type") == "session_started"), None)
        check("saved_session_list", ["sessions", "list"], lambda rows: session_id and any(r["id"] == session_id for r in rows))
        if session_id:
            check("saved_session_reopened", ["sessions", "show", session_id], lambda r: any(
                m["role"] == "assistant" and "DONE_" + marker in m["content"] for m in r["messages"]))
        (ws / "lib.rs").write_text("pub fn fixture() {}")
        check("wiki_indexes_workspace", ["wiki", str(ws), "--json"],
              lambda r: Path(r["workspace_root"]).resolve() == ws.resolve() and r["total_symbols"] >= 1)

        # 3. Interactive TUI PTY check with real render capture
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 64, 150, 0, 0))
        proc = subprocess.Popen(
            [str(NOLA_BIN), "tui", "--db", str(data / "nola.db"), "--lang", "en", "-m", model, "-y"],
            cwd=ws,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env=env,
            close_fds=True,
        )
        os.close(slave)
        buf = bytearray()

        def drain(sec=0.8):
            end = time.time() + sec
            while time.time() < end:
                r, _, _ = select.select([master], [], [], 0.1)
                if r:
                    try:
                        chunk = os.read(master, 8192)
                        if not chunk:
                            break
                        buf.extend(chunk)
                    except OSError:
                        break

        def send_pty(data):
            try:
                if proc.poll() is None:
                    os.write(master, data)
            except OSError:
                pass

        drain(1.2)
        before_help = len(buf)
        send_pty(b"/help\r")
        drain(0.8)
        help_shown = b"/resume" in buf[before_help:] or b"Slash commands" in buf[before_help:]
        send_pty(b"\x1b")
        drain(0.3)
        send_pty(b"/quit\r")
        drain(0.8)
        if proc.poll() is None:
            send_pty(b"\x03")
            drain(0.5)
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        os.close(master)
        transcript = buf.decode("utf-8", "replace")
        (evidence_dir / "tui-transcript.ansi.txt").write_text(transcript, encoding="utf-8")
        tui_ok = proc.returncode == 0 and help_shown and "panic" not in transcript.lower()
        report["checks"].append(
            {
                "name": "tui_pty_render_and_help",
                "ok": tui_ok,
                "returncode": proc.returncode,
                "bytes": len(transcript),
            }
        )

        report["passed"] = all(c["ok"] for c in report["checks"])
        (evidence_dir / "summary.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8"
        )
        print(json.dumps(report, indent=2, ensure_ascii=False))
        sys.exit(0 if report["passed"] else 1)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
