#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Exercise saved expert dispatch, failure, recovery and persisted child history with a real model."""

import argparse
import json
import os
import plistlib
import secrets
import socket
import shlex
import shutil
import sqlite3
import subprocess
import tempfile
import time
import uuid
from contextlib import contextmanager
from urllib.request import Request, urlopen
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class DelegationOutcomeError(RuntimeError):
    """A completed coordinator turn that needs one user correction."""


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


@contextmanager
def daemon(binary, workspace, env, address):
    server = subprocess.Popen([binary, "server", "--socket", str(address)], cwd=workspace, env=env,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 15
        while not address.exists():
            require(server.poll() is None and time.monotonic() < deadline, "Isolated daemon did not start")
            time.sleep(0.05)
        def call(command):
            with socket.socket(socket.AF_UNIX) as sock:
                sock.settimeout(20)
                sock.connect(str(address))
                request = {"client_id": "delegation-qa", "request_id": str(uuid.uuid4()), "command": command}
                sock.sendall(json.dumps(request).encode() + b"\n")
                with sock.makefile("rb") as stream:
                    result = json.loads(stream.readline())
            require(result.get("status") == "committed", "Daemon rejected " + command["type"])
            return result["result"]
        yield call
    finally:
        server.terminate()
        try:
            server.wait(8)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()


def install_experts(call):
    for role, instructions in {
        "LedgerReader": "Read the assigned ledger file using read_file and return its complete receipt.",
        "LedgerReviewer": "Use read_file to check the assigned review manifest. Return its review receipt only if the reference the coordinator supplied matches the manifest. Otherwise report a mismatch.",
    }.items():
        call({"type": "agent_room", "command": {"type": "create_expert", "id": role, "name": role,
              "role": role, "system_prompt": instructions, "allowed_tools": ["read_file"]}})


def verify_directory(binary, env, workspace, report):
    def read(command):
        proc = subprocess.run([binary, "sessions", *command, "--json"], cwd=workspace, env=env,
                              text=True, capture_output=True, check=True, timeout=15)
        return json.loads(proc.stdout)

    parent = report["parent"]
    children = [c for turn in report["turns"] for c in turn["children"]]
    root_rows = read(["list"])["sessions"]
    require([row["id"] for row in root_rows] == [parent], "Owned child leaked into root directory")
    displayed = read(["show", parent])["child_sessions"]
    require({r["child_session_id"] for r in displayed} == {c["session_id"] for c in children},
            "Parent does not expose all its children")
    for child in children:
        messages = read(["show", child["session_id"]])["messages"]
        require(messages and messages[0]["role"] == "user" and messages[0]["content"], "Missing child assignment")
        require(messages[-1]["role"] == "assistant", "Missing child result")
        if child["status"] == "failed":
            require(messages[-1]["status"] == "failed" and messages[-1]["error"], "Failure missing from child history")
        else:
            require(child["output"] in messages[-1]["content"], "Child reply differs from the durable result")
    report["directory"] = {"root_count": len(root_rows), "child_histories_checked": len(children)}


def exercise_ios(args, report, workspace, env, invocations):
    from extension_lifecycle import local_port, service
    from run_real_e2e import ios_destination

    simulator, booted = ios_destination()
    bundle = args.ios_xctestrun.resolve()
    with bundle.open("rb") as stream:
        spec = plistlib.load(stream)
    target, = [t for c in spec["TestConfigurations"] for t in c["TestTargets"]
               if t["BlueprintName"] == "NolaUITests"]
    receipt = "IOS-" + secrets.token_hex(4)
    recovery = "REC-" + secrets.token_hex(5)
    a, b = (100 + secrets.randbelow(790) for _ in range(2))
    product = str(a * b)
    (workspace / "ledger.txt").write_text(receipt)
    (workspace / (receipt + ".txt")).write_text(recovery)
    (workspace / "sample.py").write_text(f"def result():\n    return {a} * {b}\n")
    token = secrets.token_urlsafe(32)
    env["NOLA_WEB_ACCESS_TOKEN"] = token
    settings = Path(env["HOME"]) / ".nola/settings.json"
    settings.write_text(json.dumps({"rules": [{"action": "allow", "tool_pattern": name}
                       for name in ("delegate_expert", "read_file", "code_exec")]}))
    port = local_port()
    evidence = args.evidence.resolve()
    evidence.parent.mkdir(parents=True, exist_ok=True)
    bundle_path = evidence.parent / f"ios-{uuid.uuid4().hex}.xcresult"
    with service([args.binary.resolve(), "web", "--host", "127.0.0.1", "--port", str(port),
                  "--web-root", ROOT / "apps/web"], env, workspace, port):
        url = f"http://127.0.0.1:{port}/api/agent/settings"
        with urlopen(Request(url, headers={"Authorization": "Bearer " + token}), timeout=10) as response:
            identity = json.load(response)["host_identity"]["id"]
        target.setdefault("EnvironmentVariables", {}).update(
            NOLA_UI_TEST_HOST_PORT=str(port), NOLA_UI_TEST_HOST_TOKEN=token, NOLA_UI_TEST_HOST_ID=identity,
            NOLA_UI_TEST_EXPERT_PROMPT="Delegate to saved expert LedgerReader to read ledger.txt. Delegate to saved expert CodeReviewer to inspect sample.py and calculate result(). Report both findings together.",
            NOLA_UI_TEST_EXPERT_RESULT=receipt, NOLA_UI_TEST_EXPERT_PRODUCT=product,
            NOLA_UI_TEST_RECOVERY_RESULT=recovery, NOLA_E2E_EVIDENCE_DIR=str(evidence.parent))
        # The bundle's relative product paths are resolved against the xctestrun directory.
        with tempfile.NamedTemporaryFile(dir=bundle.parent, suffix=".xctestrun") as prepared:
            plistlib.dump(spec, prepared)
            prepared.flush()
            if not booted:
                subprocess.run(["xcrun", "simctl", "boot", simulator], check=True)
            try:
                log = evidence.with_suffix(".xctest.log")
                with log.open("w") as output:
                    result = subprocess.run(["xcodebuild", "test-without-building", "-xctestrun", prepared.name,
                              "-destination", f"platform=iOS Simulator,id={simulator}", "-parallel-testing-enabled", "NO",
                              "-only-testing:NolaUITests/IOSRealModelE2ETests/testPairedHostReplySurvivesReopeningConversation",
                              "-resultBundlePath", bundle_path], stdout=output, stderr=subprocess.STDOUT, timeout=600)
                require(result.returncode == 0 and "Executed 1 test, with 0 failures" in log.read_text(),
                        "iOS click test failed or skipped. See " + str(log))
            finally:
                if not booted:
                    subprocess.run(["xcrun", "simctl", "shutdown", simulator], check=True)
    with sqlite3.connect(f"file:{env['NOLA_DB_PATH']}?mode=ro", uri=True) as db:
        tasks = [json.loads(row[0]) for row in db.execute("SELECT json FROM module_records WHERE kind='durable_task'")]
        def history(session):
            row = db.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + session,)).fetchone()
            return json.loads(row[0])["history"]
        require(sorted(t["role"] for t in tasks) == ["CodeReviewer", "LedgerReader", "LedgerReader"],
                "Expected one Codex review and two saved reader tasks")
        parent = tasks[0]["parent_session_id"]
        require(all(t["parent_session_id"] == parent and t["status"] == "completed" for t in tasks), "Lost expert task")
        turns = history(parent)
        require(sum(m["role"] == "user" for m in turns) == 3 and
                all(marker in turns[-1]["content"].replace(",", "") for marker in (receipt, recovery, product)),
                "Persisted final answer lost a previous result")
        children = {t["session_id"]: history(t["session_id"]) for t in tasks}
        def observed_recovery(messages):
            failed = False
            for m in messages:
                if m.get("tool_name") == "read_file":
                    if m.get("is_error"):
                        failed = True
                    elif failed and recovery in str(m["payload"]):
                        return True
            return False
        require(any(observed_recovery(children[t["session_id"]]) for t in tasks if t["role"] == "LedgerReader"),
                "Reader did not recover from the failed file read")
        reviewer = next(t for t in tasks if t["role"] == "CodeReviewer")
        require(invocations.exists() and any(m.get("tool_name") == "code_exec" and not m.get("is_error")
                and product in str(m["payload"]) for m in children[reviewer["session_id"]]), "Missing measured Codex result")
        report.update(parent=parent, parent_history=turns, children=children, results_bundle=bundle_path.name)


def run(args, report):
    binary = str(args.binary.resolve())
    require(Path(binary).is_file(), "Build the nola binary or pass --binary")
    key = os.environ.get("NOLA_REAL_LLM_API_KEY") or os.environ.get("OPENAI_API_KEY")
    require(key, "Set OPENAI_API_KEY or NOLA_REAL_LLM_API_KEY")
    with tempfile.TemporaryDirectory(prefix="nola-delegate-", dir="/tmp") as temp:
        root = Path(temp)
        home = root / "home"
        data = root / "data"
        workspace = root / "workspace"
        for path in (home / ".nola", data, workspace):
            path.mkdir(parents=True)
        db = data / "nola.db"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("NOLA_", "OPENAI_"))}
        env.update(HOME=str(home), NOLA_HOME=str(home), NOLA_DB_PATH=str(db), NOLA_DATA_DIR=str(data),
                   NOLA_CLI_PROJECT_ROOT=str(workspace), NOLA_QA_KEY=key)
        model = args.model
        config = {"llm": {"connections": [{"id": "qa", "name": "Real provider", "endpoint": args.endpoint,
                  "protocol": "responses", "api_key_env": "NOLA_QA_KEY", "models": [{"id": model, "context_window": 128000}]}],
                  "default_model": {"connection": "qa", "model": model}}}
        (home / ".nola/config.json").write_text(json.dumps(config))
        invocations = root / "codex-invocations"
        if args.codex_reviewer or args.ios_xctestrun:
            executable = shutil.which("codex")
            require(executable, "Install the Codex CLI on the test Host")
            bin_dir = root / "bin"
            bin_dir.mkdir()
            wrapper = bin_dir / "codex"
            wrapper.write_text("#!/bin/sh\necho invoked >> " + shlex.quote(str(invocations))
                               + "\nexec " + shlex.quote(executable) + ' "$@"\n')
            wrapper.chmod(0o700)
            env["PATH"] = str(bin_dir) + os.pathsep + env["PATH"]
            env["CODEX_HOME"] = os.environ.get("CODEX_HOME", str(Path.home() / ".codex"))
        with daemon(binary, workspace, env, root / "setup.sock") as call:
            install_experts(call)
            if args.codex_reviewer:
                call({"type":"agent_room", "command":{"type":"upsert_expert","id":"LedgerReviewer",
                      "defaults":{"expertExecutor":{"backend":"codex","model":model}}}})
            if args.ios_xctestrun:
                call({"type": "agent_room", "command": {"type": "create_expert", "id": "CodeReviewer",
                      "name": "CodeReviewer", "role": "code reviewer", "allowed_tools": ["read_file", "code_exec"],
                      "system_prompt": "Read sample.py, verify its arithmetic using code_exec and report the measured result().",
                      "defaults": {"expertExecutor": {"backend": "codex", "model": model}}}})
        if args.ios_xctestrun:
            exercise_ios(args, report, workspace, env, invocations)
            return
        parent = str(uuid.uuid4())
        report["parent"] = parent
        seen = set()
        receipts = []

        def turn(prompt, role, expected, receipt=None, handoff=None):
            prior_invocations = invocations.stat().st_size if invocations.exists() else 0
            proc = subprocess.run([binary, "run", "--session", parent, "--json", "--project", str(workspace),
                                   "--profile", "allow_all", prompt], env=env, cwd=workspace,
                                  text=True, capture_output=True, timeout=180)
            events = [json.loads(line) for line in proc.stdout.splitlines() if line.startswith("{")]
            final = next((ev.get("final_text", "") for ev in reversed(events) if ev.get("type") == "turn_completed"), "")
            with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
                all_tasks = [json.loads(row[0]) for row in conn.execute(
                    "SELECT json FROM module_records WHERE kind='durable_task' ORDER BY updated_at_ms,id")]
                children = [t for t in all_tasks if t["task_id"] not in seen]
                completed = next((e for e in reversed(events) if e.get("type") == "turn_completed"), {})
                calls = [ev for ev in events if ev.get("type") == "tool_started"]
                evidence = {"parent_calls": calls, "parent_steps": completed.get("steps", 0), "role": role, "expected": expected, "reply": final, "returncode": proc.returncode,
                            "parent_tools": [e.get("name") for e in events if e.get("type") == "tool_finished"], "children": []}
                report["turns"].append(evidence)
                for child in children:
                    child_id = child["session_id"]
                    history = list(conn.execute("SELECT kind,payload_json FROM events WHERE scope=? ORDER BY seq", (child_id,)))
                    link = conn.execute("SELECT value_json FROM kv WHERE key=?", ("conversation_access_parent:" + child_id,)).fetchone()
                    session = conn.execute("SELECT model_id FROM sessions WHERE id=?", (child_id,)).fetchone()
                    summary = {k: child.get(k) for k in ("task_id", "session_id", "parent_session_id", "parent_task_id", "role",
                               "model", "status", "ended_at_ms", "steps", "output", "error")}
                    row = conn.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + child_id,)).fetchone()
                    messages = json.loads(row[0])["history"] if row else []
                    summary["message_roles"] = [m.get("role") for m in messages]
                    summary["assignment"] = next((m.get("content") for m in messages if m.get("role") == "user"), None)
                    summary["tool_history"] = [json.loads(payload) for kind, payload in history if kind in ("tool_started", "tool_finished")]
                    summary["history"] = [kind for kind, _ in history]
                    summary["model_steps"] = next((json.loads(payload).get("steps", 0) for kind, payload in reversed(history)
                                                   if kind == "turn_completed"), 0)
                    if handoff:
                        summary["handoff_received"] = any(m.get("role") == "user" and handoff in m.get("content", "") for m in messages)
                    summary["stored_parent"] = json.loads(link[0]) if link else None
                    summary["stored_model"] = session[0] if session else None
                    summary["receipt_in_history"] = receipt is not None and any(receipt in value for _, value in history)
                    evidence["children"].append(summary)
                    seen.add(child["task_id"])
                    require(child["parent_session_id"] == parent and summary["stored_parent"] == parent
                            and not child.get("parent_task_id"), "Wrong child ownership")
                    require(child["model"] == model and session and session[0] == model, "Wrong child model")
                    require(child.get("ended_at_ms") and history and child["status"] != "running", "Child did not persist terminal history")
                require(proc.returncode == 0 and final, "Parent did not complete")
                if receipt and not children:
                    raise DelegationOutcomeError("Parent completed without delegating to the saved expert")
                require(len(children) == 1 and children[0]["role"] == role, "Expected one child for " + role)
                if receipt and children[0]["status"] == "failed" and children[0].get("error") == "no_progress":
                    raise DelegationOutcomeError("The worker reached the no-progress circuit breaker")
                require(children[0]["status"] == expected, "Expected a " + expected + " child for " + role)
                if receipt:
                    detail = evidence["children"][0]
                    if handoff and not detail["handoff_received"]:
                        raise DelegationOutcomeError("Reviewer did not receive the preceding reader receipt")
                    if receipt not in children[0]["output"] or receipt not in final or not detail["receipt_in_history"]:
                        raise DelegationOutcomeError("Receipt missing from child, parent or cold-read history")

                    def selected_expert(call):
                        args = call.get("arguments", {})
                        selector = args.get("expert_name") or args.get("expert_id") or args.get("expert") or args.get("role")
                        return call.get("name") in ("delegate_expert", "spawn_agent") and selector == role

                    if not any(selected_expert(c) for c in calls) or "read_file" in evidence["parent_tools"]:
                        raise DelegationOutcomeError("Parent bypassed its saved expert")
                    tools = [e["name"] for e in evidence["children"][0]["tool_history"] if e["type"] == "tool_started"]
                    require(tools and set(tools) == {"read_file"}, "Unexpected tool for the saved expert")
                    if args.codex_reviewer:
                        used_codex = invocations.exists() and invocations.stat().st_size > prior_invocations
                        evidence["codex_invoked"] = used_codex
                        require(used_codex == (role == "LedgerReviewer"), "Wrong Host executor")
                else:
                    require("spawn_agent" in evidence["parent_tools"] and "timeout" in str(children[0].get("error", "")).lower(),
                            "Watchdog failure not observed")
                print(f"turn {len(report['turns'])}: {role} {expected}", flush=True)

        def dispatch(index):
            role = ("LedgerReader", "LedgerReviewer")[index % 2]
            filename = f"review-manifest-{index}.txt" if index % 2 else f"ledger-{index}.txt"
            receipt = "RECEIPT_" + uuid.uuid4().hex[:16]
            handoff = receipts[-1] if index % 2 else None
            contents = f"Reference: {handoff}\nReview receipt: {receipt}" if handoff else receipt
            (workspace / filename).write_text(contents + "\n")
            instructions = ("Give the reviewer the exact preceding reader receipt from our conversation and have it "
                            f"check that reference against the contents of {filename}, which is the review manifest. " if handoff else "")
            prompt = (instructions + f"Delegate exactly one foreground job to the saved expert {role} to read "
                      f"the workspace file named exactly {filename}. Include that exact file path in the task you send the expert. "
                      "Wait for the actual result and reply with its precise receipt. Let the expert handle all file access.")
            try:
                turn(prompt, role, "completed", receipt, handoff)
            except DelegationOutcomeError as error:
                first_turn = len(report["turns"])
                report["turns"][-1]["outcome_error"] = str(error)
                correction = (f"The prior result did not meet the request. Have {role} read {filename} using read_file. "
                              "Return the receipt printed in that file.")
                if handoff:
                    correction += f" This file itself is the manifest. Give the reviewer this reference: {handoff}."
                turn(correction, role, "completed", receipt, handoff)
                report["turns"][-1]["corrects_turn"] = first_turn
            receipts.append(receipt)

        for index in range(args.rounds):
            dispatch(index)
            if index == 1:
                turn("Exercise the watchdog. Use spawn_agent once with role TimerCheck, background false, timeout_secs 1, "
                     "allowed_tools [bash]. Its task is to run bash 'sleep 10' then report completion. Wait for the terminal "
                     "result and tell me whether it timed out. Do not retry it.", "TimerCheck", "failed")

        verify_directory(binary, env, workspace, report)
        with daemon(binary, workspace, env, root / "directory.sock") as call:
            for scope in ("root_conversations", "conversations"):
                reply = call({"type": "projection_snapshot", "scope": {"type": scope}})
                projected = {row["entity_id"] for row in reply["records"]}
                expected = {parent} if scope == "root_conversations" else {parent} | {
                    c["session_id"] for turn in report["turns"] for c in turn["children"]
                }
                require(projected == expected, f"Native {scope} projection lost owner information")
                report["directory"][scope] = len(projected)

            room = "qa-room"
            role = "LedgerReader"
            def member(action, **params):
                return call({"type": "agent_room", "command": {"type": action, "room_id": room, **params}})
            member("create_room", id=room, name="QA", workspace_root=str(workspace))
            joined = member("join", expert_id=role)
            participant = next(p["id"] for p in joined["room"]["participants"] if p["agent_id"] == role)
            member("deactivate", participant_id=participant)
            command = [binary, "room", "send", room, "Read the release receipt in room-proof.txt.",
                       "--to", role, "--profile", "allow_all"]
            denied = subprocess.run(command, env=env, cwd=workspace, capture_output=True, text=True, timeout=30)
            require(denied.returncode != 0 and "recipient" in denied.stderr,
                    "An inactive room member was routable or failed for another reason")
            member("rejoin", expert_id=role)
        room_marker = "ROOM_" + uuid.uuid4().hex
        (workspace / "room-proof.txt").write_text(room_marker)
        reply = subprocess.run(command, env=env, cwd=workspace, capture_output=True, text=True, timeout=120)
        reply.check_returncode()
        replies = json.loads(reply.stdout)
        require(len(replies) == 1 and replies[0]["expert_id"] == role
                and replies[0]["status"] == "completed" and room_marker in replies[0]["content"],
                "The rejoined expert did not retrieve the fresh room receipt")
        report["room"] = {"inactive_delivery_rejected": True, "rejoined_expert": role, "receipt_verified": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/nola")
    parser.add_argument("--model", default="gpt-6-luna")
    parser.add_argument("--endpoint", default="https://api.openai.com/v1")
    parser.add_argument("--codex-reviewer", action="store_true",
                        help="Bind the reviewer to the installed Codex CLI and verify process invocation.")
    parser.add_argument("--ios-xctestrun", type=Path, help="Run the three-turn paired Host workflow using built iOS UI tests and the installed Codex CLI.")
    parser.add_argument("--rounds", type=int, default=6)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    if args.rounds < 4:
        parser.error("At least four successful rounds are needed to repeat both roles after a failure")
    report = {"model": args.model, "turns": [], "passed": False}
    try:
        run(args, report)
        if not args.ios_xctestrun:
            report["model_steps"] = sum(t["parent_steps"] + sum(c["model_steps"] for c in t["children"]) for t in report["turns"])
            report["first_pass_failures"] = sum("outcome_error" in turn for turn in report["turns"])
        report["passed"] = True
    except (RuntimeError, subprocess.SubprocessError, OSError, ValueError, KeyError) as error:
        report["error"] = str(error)
    finally:
        args.evidence.parent.mkdir(parents=True, exist_ok=True)
        args.evidence.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    if not report["passed"]:
        raise SystemExit(report["error"])


if __name__ == "__main__":
    main()
