# SPDX-License-Identifier: AGPL-3.0-only
"""Run real worker questions against an isolated MCP coordinator and Web Host.

--openai explicitly enables billable OpenAI requests via the host only. It
never starts a model server or shares the provider key with a worker.
An explicitly supplied GGUF instead tests all supported model sources.
Pass --relay for a loopback NATS relay instead of the direct transport.
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import platform
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def run(root, stack, gguf, *, relay=False, openai_key=None):
    nola = Path(os.getenv("NOLA_BIN", "target/debug/nola")).resolve(strict=True)
    system = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
    env = {"PATH": os.environ["PATH"], "HOME": str(root), "NOLA_HOME": str(root)}
    host_key = secrets.token_hex(24)
    host_env = dict(env, NOLA_WEB_ACCESS_TOKEN=host_key)
    repo = root / "project"
    repo.mkdir()
    (repo / "targets.txt").write_text("The target is chosen by the coordinator.\n")
    for args in (["init", "-q"], ["add", "."],
                 ["-c", "user.name=Nola", "-c", "user.email=e2e@example.org", "commit", "-qm", "snapshot"]):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True)

    def spawn(cmd, name, process_env, ready=None, *, invitation=None):
        log = stack.enter_context((root / name).open("ab"))
        stdin = subprocess.PIPE if invitation else subprocess.DEVNULL
        process = subprocess.Popen(cmd, stdin=stdin, cwd=root, env=process_env, stdout=log, stderr=log)

        def close():
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()

        stack.callback(close)
        if invitation:
            with process.stdin:
                process.stdin.write((invitation + "\n").encode())
        if ready:
            for _ in range(300):
                if process.poll() is not None:
                    raise RuntimeError(f"{name} stopped during startup")
                try:
                    with urllib.request.urlopen(ready, timeout=1):
                        break
                except OSError:
                    time.sleep(.1)
            else:
                raise RuntimeError(f"{name} did not start")
        return process

    if openai_key:
        api_key = openai_key
        host_env["NOLA_E2E_OPENAI_KEY"] = api_key
        sources = ("host",)
        model = "gpt-4.1-mini"
        connection = {"id": "openai", "endpoint": "https://api.openai.com/v1", "api_key_env": "NOLA_E2E_OPENAI_KEY"}
    else:
        if gguf is None:
            raise ValueError("Missing model source")
        sources = ("worker", "host") if relay else ("worker", "host", "delegated")
        port = free_port()
        llm = f"http://127.0.0.1:{port}"
        model = "local"
        api_key = secrets.token_hex(24)
        spawn(["llama-server", "--host", "127.0.0.1", "--port", str(port), "--alias", model,
               "--api-key", api_key, "--parallel", "1", "-m", gguf, "-c", "8192", "--reasoning", "off",
               "--jinja", "--temp", "0", "--seed", "42"], "llama.log", env, llm + "/health")
        connection = {"id": "local", "endpoint": llm + "/v1", "api_key": api_key}
    connection.update(protocol="chat_completions", models=[{"id": model, "max_output_tokens": 320}])
    config = {"llm": {"default_model": {"connection": connection["id"], "model": model},
                      "connections": [connection]}}
    (root / ".nola").mkdir()
    config_path = root / ".nola/config.jsonc"
    config_path.write_text(json.dumps(config))
    port = free_port()
    origin = f"http://127.0.0.1:{port}"
    base = origin + "/api/"
    cli = [nola, "--db", root / "test.db", "--project", repo]
    server = cli + ["web", "--host", "127.0.0.1", "--port", str(port)]
    if relay:
        from real_relay_hybrid_e2e import RelayNodeProcess, wait_for
        node = RelayNodeProcess("worker-questions", root / "blobs", origin)
        stack.callback(node.stop)
        server.extend(["--relay", "--relays", node.start()["ws_url"]])
    spawn(server, "host.log", host_env, base + "health")

    def request(path, body=None, key=host_key, status=200):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(base + path, data, {"Authorization": "Bearer " + key,
                                                         "Content-Type": "application/json"})
        try:
            response = urllib.request.urlopen(req, timeout=10)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            assert response.code == status, (path, response.code, status)
            return json.load(response)

    def tool(action, expected_error=False, **fields):
        # Reopening the actual tool host also checks that clarification survives a coordinator restart.
        message = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "verify_work", "arguments": dict(action=action, **fields)}}
        call = subprocess.run(cli + ["mcp-serve"], cwd=root, env=env, check=True,
                              input=(json.dumps(message) + "\n").encode(), capture_output=True, timeout=45)
        result = json.loads(call.stdout)["result"]
        text = result["content"][0]["text"]
        assert len(text.encode()) < 24 * 1024
        assert result["isError"] == expected_error, action
        return None if expected_error else json.loads(text)

    goal = ("First call ask_coordinator with the question 'Which target label should I use?' exactly once. "
            "After getting the answer, your final reply must be just the exact label in the answer.")
    check = dict(target_os=system, target_cap="default", goal=goal, touch_paths=["targets.txt"], hard_timeout_sec=80)
    if relay:
        wait_for(lambda: request("relay/status")["relay_health"][0]["connected"],
                 desc="local desktop relay connection")
        # Rejected tickets must not create a device or an orphan worker token.
        # Relay tokens are hidden from the LAN list, so check this isolated DB
        # read-only in addition to the public, redacted device inventory.
        with contextlib.closing(sqlite3.connect((root / "test.db").as_uri() + "?mode=ro", uri=True)) as db:
            token_count = "SELECT count(*) FROM module_records WHERE kind='verify_worker_token'"
            assert db.execute(token_count).fetchone()[0] == 0
            for unsupported in ("delegated", "unknown", "", None):
                invalid = dict(role="worker", node_id="unsupported", os=system, model_source=unsupported)
                rejected = request("relay/pairings", invalid, status=400)
                assert "pairing_url" not in rejected and rejected.get("error")
            assert not request("relay/status")["paired_devices"]
            assert db.execute(token_count).fetchone()[0] == 0
        print("Unsupported relay model sources rejected without issuing credentials", flush=True)
    for source in sources:
        pair = dict(node_id="example-" + source, os=system, allowed_caps=["default"])
        home = root / source
        home.mkdir()
        cmd = [nola, "worker", "--work-dir", home / "slots", "--model-source", source, "--once"]
        variables = dict(env, HOME=str(home), NOLA_HOME=str(home))
        invitation = None
        if relay:
            # Older callers omit model_source for the default host mode.
            if source != "host":
                pair["model_source"] = source
            registration = request("relay/pairings", dict(pair, role="worker"))
            assert registration["worker_model_source"] == source
            invitation = registration["pairing_url"]
            token = urllib.parse.parse_qs(urllib.parse.urlsplit(invitation).fragment)["wt"][0]
            # A relay invitation cannot be used as a standalone LAN bearer.
            request("workers/heartbeat", {"capabilities": ["default"]}, key=token, status=403)
            variables["NOLA_VAULT_PATH"] = str(home / "worker-vault.json")
            cmd.extend(["--relay-stdin", "--tasks", "models"])
        else:
            if source == "delegated":
                pair.update(model_source=source, runner_protocol=3)
            registration = request("verify/tokens", pair)
            token = registration["token"]
            variables["NOLA_WORKER_TOKEN"] = token
            if source == "delegated":
                tls = registration["tls"]
                # Even a real direct certificate cannot authorize a delegated
                # relay worker. The CLI must reject before asking for a URI.
                for trust in ([], ["--trust", tls["certificate"]]):
                    rejected = subprocess.run(cmd + ["--relay-stdin", *trust], env=variables, cwd=root,
                                              stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
                    assert rejected.returncode != 0 and b"--model-source delegated" in rejected.stderr
                cmd.extend(["--host", f"https://127.0.0.1:{tls['port']}", "--trust", tls["certificate"]])
            else:
                cmd.extend(["--host", origin])
        if source == "worker":
            cmd.extend(["--config", config_path])
        # Establish the real capability advertisement with an empty queue.
        assert spawn(cmd, source + ".log", variables, invitation=invitation).wait(25) == 0
        assert tool("nodes")["workers"]
        if relay:
            assert any(row["bound"] and row["device_id"] == registration["device_id"]
                       for row in request("relay/status")["paired_devices"])
        run_id = tool("dispatch", checks=[check])["run_id"]
        worker = spawn(cmd, source + ".log", variables, invitation=invitation)
        report = tool("wait", run_id=run_id, timeout_sec=25)
        assert "pending_question" in report, (source, report)
        q = report["pending_question"]
        assert q["question"] and q["node_id"] == pair["node_id"]
        assert q["job_id"] == report["jobs"][0]["job_id"] and report["jobs"][0]["waiting_for_coordinator"]
        if not relay and source == sources[0]:
            # Failure paths use this isolated worker's own live job. None of
            # these requests may alter its pending question or invoke a model.
            path = f"workers/jobs/{q['job_id']}/"
            poll = {"lease_id": "stale", "question_id": "q1"}
            assert request(path + "question", poll, token, 409)["error"] == "stale_lease"
            assert request(path + "question", dict(poll, answer="no"), token, 400)["error"] == "invalid_params"
            arbitrary = {"lease_id": "stale", "model_config": {}, "prompt": "unexpected"}
            assert request(path + "model", arbitrary, token, 400)["error"] == "invalid_params"
        assert tool("status", run_id=run_id)["pending_question"] == q
        inspector = request("verify/runs/" + run_id)
        assert inspector["jobs"][0]["waiting_for_coordinator"]
        assert inspector["jobs"][0]["verify_check_number"] == 1
        assert inspector["jobs"][0]["subtask_id"] == "check-1"
        assert q["question_id"] not in json.dumps(inspector) and api_key not in json.dumps(inspector)
        # The phone reads the compact task projection, not the coordinator's
        # private question. The run can be cancelled, the display row cannot.
        owner = urllib.parse.quote(inspector["run"]["conversation_id"], safe="")
        query = urllib.parse.urlencode({"expected_host_id": request("web/session")["hostId"], "include_tasks": 1})
        path = f"chat/conversations/{owner}/progress?{query}"
        task = request(path)["task_projection"]["tasks"][q["job_id"]]
        assert task["waiting_for_coordinator"] and task["state"] == "running"
        assert task["verify_check_number"] == 1 and task["title"] == "check-1"
        assert not task.get("owner_turn_id") and not task.get("parent_run_id")
        assert q["question_id"] not in json.dumps(task) and q["question"] not in json.dumps(task)
        fields = dict(run_id=run_id, job_id=q["job_id"], question_id=q["question_id"])
        tool("answer", True, **dict(fields, question_id="wrong"), answer="no")
        tool("answer", True, **fields, answer=token)
        label = "JADE-" + str(secrets.randbelow(9000) + 1000)
        receipt = tool("answer", **fields, answer=label)
        assert receipt["answered_question_id"] == q["question_id"]
        assert worker.wait(45) == 0
        finished = tool("wait", run_id=run_id, timeout_sec=3)
        job = finished["jobs"][0]
        assert job["status"] == "completed" and job["model_source"] == source, finished
        assert label in job["summary"] and not job.get("waiting_for_coordinator"), finished
        assert not request(path)["task_projection"]["tasks"][q["job_id"]].get("waiting_for_coordinator")
        tool("answer", True, **fields, answer="late")
        assert api_key not in json.dumps(finished)
        # Interrupt an in-flight question both during worker polling and
        # while a single host model RPC is holding the pending request.
        run_id = tool("dispatch", checks=[check])["run_id"]
        worker = spawn(cmd, source + ".log", variables, invitation=invitation)
        q = tool("wait", run_id=run_id, timeout_sec=25)["pending_question"]
        cancelled = tool("cancel", run_id=run_id)
        assert cancelled["phase"] == "CANCELLED" and "pending_question" not in cancelled
        assert cancelled["jobs"][0]["status"] == "cancelled"
        assert not cancelled["jobs"][0].get("waiting_for_coordinator")
        tool("answer", True, run_id=run_id, job_id=q["job_id"], question_id=q["question_id"], answer="late")
        assert worker.wait(15) == 0, "A confirmed cancellation must stop the worker cleanly"
        settled = tool("status", run_id=run_id)
        assert settled["phase"] == "CANCELLED" and settled["jobs"][0]["status"] == "cancelled"
        if relay:
            request(f"relay/pairings/{registration['device_id']}/revoke", {})
        print(source, "relay" if relay else "direct", "cancellation OK", flush=True)
        print(source, "question, resume and late-answer rejection OK", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    provider = parser.add_mutually_exclusive_group(required=True)
    provider.add_argument("gguf", type=Path, nargs="?")
    provider.add_argument("--openai", action="store_true", help="Use the official OpenAI API (billable, Host mode)")
    parser.add_argument("--relay", action="store_true", help="Use an isolated local NATS relay")
    args = parser.parse_args()
    # Relay launches a separate process using the inherited environment.
    key = os.environ.pop("OPENAI_API_KEY", "").strip()
    if args.openai and not key:
        parser.error("--openai requires OPENAI_API_KEY")
    gguf = args.gguf.resolve(strict=True) if args.gguf else None
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        run(Path(tmp).resolve(), stack, gguf, relay=args.relay, openai_key=key if args.openai else None)
