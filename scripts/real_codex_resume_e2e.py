#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Opt-in, billable Nola Web → codex exec → Nola TUI /resume regression.

Requires Python 3.10+, a POSIX PTY, git, pgrep, a built nola, a current Codex CLI
on PATH, and OPENAI_API_KEY in the environment. Choose a Responses model that
supports tools. Only the official OpenAI endpoint is configured. All test data,
including the git workspace, HOME, CODEX_HOME and SQLite store, is disposable.

    python3 scripts/real_codex_resume_e2e.py --openai --model MODEL_ID --case mixed

Choose one or more cases explicitly. Each turn can make multiple API requests.
The mixed case first reads a file using Nola, then runs Codex in the same chat.
The failure case checks a failed command despite a successful CLI turn. The
cancel case stops a running command via the actual Nola cancel endpoint.
"""

import argparse
import json
import os
import secrets
import shutil
import socket
import subprocess
import tempfile
import threading
import time
from contextlib import contextmanager
from http.client import HTTPConnection
from pathlib import Path

from real_tui_queue_e2e import (
    FRAME_END, OPENAI_ENDPOINT, ROOT, Terminal, enter, isolated_env,
    openai_connection, require_openai,
)


COMMANDS = {
    "mixed": "cat sample.txt",
    "read": "cat sample.txt",
    "failure": "cat absent.txt",
    "cancel": "sleep 15",
}

# Only expose known Core codes. Provider messages and debugging details can
# include prompts, private paths, credentials or other account information.
REPORTABLE_CODES = (
    "unauthorized", "forbidden", "model_not_found", "invalid_request", "context_overflow",
    "network_timeout", "network_error", "rate_limited", "upstream_error", "upstream_wire_error",
    "upstream_invalid_json", "network_io_error", "cancelled", "conversation_busy",
)


def prepare(root, repo, model):
    home = root / "home"
    codex = home / ".codex"
    for directory in (repo, codex, home / ".nola"):
        directory.mkdir(parents=True)
    env = isolated_env(root, repo)
    env.update(CODEX_HOME=str(codex), GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0",
               NOLA_DISABLE_EXTERNAL_MCP_BRIDGE="1", NOLA_LONG_TERM_MEMORY_ENABLED="0")
    subprocess.run(["git", "init", "-q", "."], cwd=repo, env=env, check=True)
    (repo / "native.txt").write_text("NATIVE_FIXTURE\n")
    (repo / "sample.txt").write_text("CODEX_FIXTURE\n")
    config = {"llm": {"connections": [openai_connection(model, key_env="OPENAI_API_KEY")],
                      "default_model": {"connection": "openai", "model": model}}}
    (home / ".nola/config.json").write_text(json.dumps(config))
    # Never copy a login, auth.json, .env, user profile, provider URL or API key
    # into this workspace. Even read-only commands must not inherit host secrets.
    (codex / "config.toml").write_text(f'''model_provider = "direct_openai"
model = {json.dumps(model)}
cli_auth_credentials_store = "ephemeral"
check_for_update_on_startup = false
web_search = "disabled"
[history]
persistence = "none"
[analytics]
enabled = false
[shell_environment_policy]
inherit = "none"
ignore_default_excludes = false
[shell_environment_policy.set]
HOME = {json.dumps(str(home))}
PATH = "/usr/bin:/bin:/usr/sbin:/sbin"
[model_providers.direct_openai]
name = "OpenAI Responses"
base_url = "{OPENAI_ENDPOINT}"
wire_api = "responses"
env_key = "OPENAI_API_KEY"
requires_openai_auth = false
request_max_retries = 0
stream_max_retries = 0
''')
    return env


@contextmanager
def real_host(binary, repo, env):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(24)

    def request(path, body=None, *, method=None, stream=False):
        # http.client does not follow redirects or consult HTTP proxy variables.
        client = HTTPConnection("127.0.0.1", port, timeout=120)
        headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json",
                   "Accept": "text/event-stream" if stream else "application/json"}
        data = json.dumps(body).encode() if body is not None else None
        client.request(method or ("POST" if data else "GET"), "/api/" + path, data, headers)
        response = client.getresponse()
        if response.status != 200:
            response.close()
            raise RuntimeError(f"Nola HTTP {response.status} during {path.split('/')[0]}")
        if stream:
            return response
        with response:
            return json.load(response)

    command = [binary, "--db", env["NOLA_DB_PATH"], "--project", repo, "web",
               "--host", "127.0.0.1", "--port", str(port)]
    # Supply the key only to the isolated host and its Codex provider. The Git,
    # process-observation and TUI replay processes receive the clean environment.
    host_env = dict(env, NOLA_WEB_ACCESS_TOKEN=token)
    if key := os.environ.get("OPENAI_API_KEY"):
        host_env["OPENAI_API_KEY"] = key
    process = subprocess.Popen(
        command, cwd=repo, env=host_env,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        for _ in range(100):
            if process.poll() is not None:
                raise RuntimeError("Nola exited before startup")
            try:
                request("health")
                break
            except OSError:
                time.sleep(.1)
        else:
            raise TimeoutError("Nola Web did not start")
        # Exec-only flags select the real CLI path instead of app-server.
        flags = ["--ephemeral", "--ignore-rules", "--sandbox", "read-only"]
        path = "execution-backends/codex/profile"
        request(path, {"extra_args": flags}, method="PATCH")
        assert request(path)["profile"]["extra_args"] == flags, "Codex profile did not apply"
        yield request, process.pid
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


@contextmanager
def observe_exec(pid, repo, env):
    seen, done = threading.Event(), threading.Event()

    def observe():
        while not done.wait(.10):
            # Match only the isolated host's direct child. Never print command
            # lines, prompts, environment entries, output, or response bodies.
            found = subprocess.run(
                ["pgrep", "-P", str(pid), "-f", "codex.*exec --json.*--ephemeral.*--sandbox read-only"],
                cwd=repo, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            if found.returncode == 0:
                seen.set()
                return

    thread = threading.Thread(target=observe)
    thread.start()
    try:
        yield
    finally:
        done.set()
        thread.join()
    assert seen.is_set(), "No read-only codex exec child observed"


def stream_turn(request, path, body, cancel=False):
    started, finished = [], []
    terminal = stopped = False
    try:
        with request(path + "messages", body, stream=True) as stream:
            assert "text/event-stream" in stream.getheader("Content-Type", "")
            for line in stream:
                if not line.startswith(b"data:") or line[5:].strip() == b"[DONE]":
                    continue
                event = json.loads(line[5:].strip())
                kind = event.get("type")
                if kind == "tool_started":
                    started.append(event["call_id"])
                    if cancel and not stopped:
                        request(path + "cancel", {})
                        stopped = True
                elif kind == "tool_finished":
                    finished.append((event["call_id"], event["is_error"], bool(event.get("cancelled"))))
                elif kind == "turn_completed":
                    terminal = True
                elif kind in ("error", "turn_failed"):
                    terminal = True
                    code = event.get("code")
                    if code not in REPORTABLE_CODES:
                        code = "unclassified"
                    backend = "Codex" if body.get("execution_backend") == "codex" else "Nola"
                    hint = ""
                    if backend == "Codex" and code in (
                        "unauthorized", "forbidden", "invalid_request", "upstream_wire_error",
                    ):
                        hint = " Check the CLI configuration and the organization's access to Codex."
                    raise RuntimeError(f"{backend} turn failed ({code}).{hint}")
    finally:
        if not terminal:
            # Only this temporary chat can be running. Ask Core to stop its
            # process group before tearing down the host on a broken stream.
            request(path + "cancel", {})
    assert terminal, "SSE stream closed without a terminal event"
    assert stopped == cancel, "The tool never started, so cancellation was not sent"
    assert len(started) == 1 and len(finished) == 1 and started[0] == finished[0][0], "Tool event IDs differ"
    return finished[0]


def run_chat(request, pid, repo, env, model, case):
    sid = request("chat/conversations", {
        "title": "Isolated CLI history", "workspaceRoot": str(repo), "permissionProfile": "cautious",
    })["conversationId"]
    path = "chat/conversations/" + sid + "/"
    if case == "mixed":
        toolset = request("toolsets", {
            "name": "Read a file", "builtin_tools": ["read_file"], "activation_mode": "on_demand", "enabled": True,
        })["toolset"]
        request(path + "runtime-state", {"active_toolset_ids": [toolset["id"]]}, method="PATCH")
        native_id, failed, stopped = stream_turn(request, path, {
            "content": "Use read_file once on native.txt and return its contents. No other tools.",
            "execution_backend": "nola",
        })
        assert not failed and not stopped, "Native read did not succeed"
    prompt = (f"Run exactly one shell command via exec_command with cmd set to `{COMMANDS[case]}`. "
              "Use no other tools. Report the result briefly, even if the command failed. Do not retry.")
    with observe_exec(pid, repo, env):
        call_id, failed, cancelled = stream_turn(request, path, {
            "execution_backend": "codex", "execution_model": model, "content": prompt,
        }, cancel=case == "cancel")
    assert failed == (case in ("cancel", "failure")) and cancelled == (case == "cancel"), "Wrong live outcome"
    rows = request(path + "messages?window_only=true")["messages"]
    replies = [row for row in rows if row["role"] == "assistant"]
    assert len(replies) == (2 if case == "mixed" else 1), "Unexpected assistant history length"
    if case == "mixed":
        native, = replies[0]["toolCalls"]
        assert native["name"] == "read_file" and native["status"] == "completed"
        assert (native.get("callId") or native.get("call_id")) == native_id
    last = replies[-1]
    assert last.get("execution_backend") == "codex" and last.get("model_id") == model
    assert last.get("status") == ("cancelled" if cancelled else "completed"), "Unexpected external turn outcome"
    tool, = last["toolCalls"]
    assert tool["name"] == "bash" and (tool.get("callId") or tool.get("call_id")) == call_id
    assert COMMANDS[case] in tool["arguments"]["command"], "Model did not execute the requested command"
    assert tool["status"] == ("failed" if failed else "completed") and bool(tool.get("cancelled")) == cancelled
    if not failed:
        assert "CODEX_FIXTURE" in tool["summary"], "Missing real command output"
    return sid


class ResumeTerminal(Terminal):
    def __init__(self, binary, env, repo, sid, model, lang):
        self.session, self.db = sid, Path(env["NOLA_DB_PATH"])
        self.env, self.workspace = env, repo
        self.command = [binary, "tui", "--session", "fresh-" + lang, "--lang", lang, "-m", model]
        self.start()


def check_replay(binary, env, repo, sid, model, case):
    for lang, loaded, label, stopped in (
        ("en", "Loaded recent messages", "Run command", "Cancelled"),
        ("zh-Hans", "已加载最近消息", "运行命令", "已取消"),
    ):
        tui = ResumeTerminal(binary, env, repo, sid, model, lang)
        try:
            tui.wait(lambda: FRAME_END in tui.output, "PTY startup", 15)
            tui.send(enter("/resume " + sid))
            tui.wait(lambda: tui.has(loaded), "explicit /resume", 15)
            if case == "cancel":
                assert tui.has(label + " · " + stopped), "Cancellation lost on /resume"
            elif case == "failure":
                assert tui.has("✗ " + label), "Failure lost on /resume"
            elif case != "mixed":
                assert tui.has("✓ " + label), "Completion lost on /resume"
            tui.send(b"\x14")
            tui.wait(lambda: tui.has("bash {"), "expand restored command", 8)
            rows = list(tui.frames())[-1]
            details = [row.split(" ", 1)[0] for row in rows if row.startswith(("read_file {", "bash {"))]
            assert details == (["read_file", "bash"] if case == "mixed" else ["bash"]), "Replay order or count differs"
            assert any(COMMANDS[case] in row for row in rows if row.startswith("bash {")), "Restored command differs"
        finally:
            tui.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--openai", action="store_true", required=True, help="Use the billable OpenAI Responses API")
    parser.add_argument("--model", required=True)
    parser.add_argument("--case", action="append", choices=COMMANDS, required=True)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/debug/nola")
    args = parser.parse_args()
    require_openai(parser, args.model)
    for program in ("codex", "git", "pgrep"):
        if not shutil.which(program):
            parser.error(f"Missing executable on PATH: {program}")
    binary = args.bin.resolve(strict=True)
    report = []
    for case in dict.fromkeys(args.case):
        with tempfile.TemporaryDirectory(prefix="nola-codex-resume-") as tmp:
            root = Path(tmp).resolve()
            repo = root / "workspace"
            env = prepare(root, repo, args.model)
            with real_host(binary, repo, env) as (request, pid):
                sid = run_chat(request, pid, repo, env, args.model, case)
            check_replay(binary, env, repo, sid, args.model, case)
        report.append({"case": case, "passed": True, "replayed": ["en", "zh-Hans"]})
        print(json.dumps(report[-1]), flush=True)
    if evidence := os.environ.get("NOLA_E2E_EVIDENCE_DIR"):
        folder = Path(evidence) / "tui"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "codex-resume.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
