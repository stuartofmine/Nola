#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Exercise real Nola TUI turns with keyboard input and isolated SQLite stores.

Explicit paid opt-in with OPENAI_API_KEY already in the environment
    python3 scripts/real_tui_queue_e2e.py --openai --model MODEL_ID --case fifo
Add --case parallel --case cancel-batch for a model supporting batched tool calls.
The offline case uses an unbound loopback port without any credentials.
The separate --port mode uses a pre-existing local server only.
Without either, the scripted model of the browser tests answers.
"""
import argparse
import fcntl
import json
import os
import pty
import re
import select
import socket
import sqlite3
import struct
import subprocess
import tempfile
import termios
import time
from pathlib import Path
from urllib.request import ProxyHandler, build_opener


ROOT = Path(__file__).resolve().parents[1]
OPENAI_ENDPOINT = "https://api.openai.com/v1"
FIRST = "List the numbers 1 to 60, separated by commas. Use no tools."
NEXT = "Reply with only SECOND."
DRAFT = "Draft to keep in the editor"
CSI = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]")
FRAME_END = b"\x1b[?2026l"
ROW = re.compile(rb"\x1b\[(\d+);1H(.*?)\x1b\[(?:0)?K", re.DOTALL)
TOOL_CASES = {"parallel": "read_file", "cancel-batch": "write_file"}


def require_openai(parser, model):
    if not model or model.startswith("sk-") or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}", model):
        parser.error("Choose an OpenAI Responses model with --model MODEL_ID")
    if not os.environ.get("OPENAI_API_KEY", "").strip():
        parser.error("The paid OpenAI scenario requires OPENAI_API_KEY in the environment")


def openai_connection(model, *, tools=True, key_env="NOLA_E2E_OPENAI_KEY"):
    return {
        "id": "openai", "name": "OpenAI", "endpoint": OPENAI_ENDPOINT,
        "protocol": "responses", "api_key_env": key_env,
        "models": [{"id": model, "context_window": 32768, "max_output_tokens": 1536,
                    "capabilities": {"tool_calls": tools, "image_input": False}}],
    }


def isolated_env(root, workspace):
    home = root / "home"
    return dict(PATH=os.environ["PATH"], HOME=str(home), NOLA_HOME=str(home), NOLA_REAL_HOME=str(home),
                TMPDIR=str(root), NOLA_DATA_DIR=str(root), NOLA_DB_PATH=str(root / "test.db"),
                NOLA_CLI_PROJECT_ROOT=str(workspace), NOLA_PROJECT_ROOT=str(workspace),
                LANG="en_US.UTF-8", TERM="xterm-256color", XDG_CONFIG_HOME=str(home / ".config"),
                XDG_CACHE_HOME=str(home / ".cache"), XDG_DATA_HOME=str(home / ".local" / "share"))


def paste(text):
    return b"\x1b[200~" + text.encode() + b"\x1b[201~"


def enter(text):
    return paste(text) + b"\r"


def isolated_tty():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


class Terminal:
    def __init__(self, root, binary, endpoint, model, case):
        home, workspace = root / "home", root / "workspace"
        (home / ".nola").mkdir(parents=True)
        workspace.mkdir()
        self.db = root / "test.db"
        self.session = "queue-" + case
        self.model = model
        self.workspace = workspace
        connection = openai_connection(model, tools=case in TOOL_CASES) if endpoint == OPENAI_ENDPOINT else {
            "id": "loopback", "name": "Loopback", "endpoint": endpoint,
            "protocol": "chat_completions",
            "models": [{"id": model, "context_window": 8192, "max_output_tokens": 512,
                        "capabilities": {"tool_calls": case in TOOL_CASES, "image_input": False}}],
        }
        config = {"llm": {"connections": [connection], "default_model": {"connection": connection["id"], "model": model}}}
        if case in TOOL_CASES:
            tool = TOOL_CASES[case]
            config["max_iterations"] = 1
            config["instructions"] = [
                f"Use only the {tool} tool. Call it twice in one response, once per file, in the requested order."
            ]
        if case == "parallel":
            (workspace / "report.txt").write_text("large report\n" * 850_000)
            (workspace / "code.txt").write_text("small\n")
        elif case == "cancel-batch":
            # Cautious allows creating a new non-sensitive file. Replacing
            # existing files requires an explicit approval, which we cancel.
            for name in ("first.txt", "second.txt"):
                (workspace / name).write_text("original\n")
        (home / ".nola" / "config.json").write_text(json.dumps(config))
        env = isolated_env(root, workspace)
        if endpoint == OPENAI_ENDPOINT:
            # Nola strips NOLA_* before starting commands in the test workspace.
            env["NOLA_E2E_OPENAI_KEY"] = os.environ["OPENAI_API_KEY"]
        self.command = [str(binary), "tui", "--db", str(self.db), "--session", self.session,
                        "--lang", "zh-Hans" if case == "head" else "en", "--permission-profile", "cautious", "-m", model]
        self.env = env
        self.start()

    def start(self):
        self.output = bytearray()
        self.master, slave = pty.openpty()
        try:
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 140, 0, 0))
            self.process = subprocess.Popen(
                self.command, cwd=self.workspace, env=self.env, stdin=slave, stdout=slave, stderr=slave, preexec_fn=isolated_tty,
            )
        finally:
            os.close(slave)

    def close(self):
        # macOS may wait for the controlling terminal to drain before reaping
        # its session leader. Release our PTY endpoint before waitpid.
        if self.process.poll() is None:
            self.process.terminate()
        os.close(self.master)
        try:
            self.process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=4)

    def send(self, data):
        while data:
            data = data[os.write(self.master, data):]

    def drain(self):
        if select.select([self.master], [], [], 0.05)[0]:
            try:
                self.output.extend(os.read(self.master, 65536))
            except OSError:
                if self.process.poll() is None:
                    raise

    def has(self, text):
        return text.encode() in CSI.sub(b"", self.output)

    def frames(self):
        """Read the actual terminal's synchronized updates, including unchanged rows."""
        screen = {}
        for frame in self.output.split(FRAME_END)[:-1]:
            for y, line in ROW.findall(frame):
                screen[int(y)] = CSI.sub(b"", line).decode("utf-8", errors="replace").strip()
            yield [screen[y] for y in sorted(screen)]

    def tool_run(self):
        with sqlite3.connect(self.db.as_uri() + "?mode=ro", uri=True) as conn:
            events = conn.execute(
                "SELECT payload_json FROM events WHERE scope=? AND kind IN ('tool_started','tool_finished','turn_completed') ORDER BY seq",
                (self.session,),
            ).fetchall()
            state = conn.execute("SELECT value_json FROM kv WHERE key=?", ("session_state:" + self.session,)).fetchone()
        history = json.loads(state[0])["history"] if state else []
        calls = [call for message in history for call in message.get("tool_calls", [])]
        return calls, [json.loads(row[0]) for row in events]

    def state(self):
        with sqlite3.connect(self.db.as_uri() + "?mode=ro", uri=True) as conn:
            rows = conn.execute(
                "SELECT kind, payload_json FROM events WHERE scope=? AND kind IN ('chat_user','turn_completed','turn_failed') ORDER BY seq",
                (self.session,),
            ).fetchall()
            editor = conn.execute("SELECT value_json FROM kv WHERE key=?", ("session_draft:" + self.session,)).fetchone()
        prompts = [json.loads(payload)["content"] for kind, payload in rows if kind == "chat_user"]
        outcomes = ["failed" if kind == "turn_failed" else "cancelled" if json.loads(payload).get("cancelled")
                    else "incomplete" if json.loads(payload).get("stop_reason") else "completed"
                    for kind, payload in rows if kind != "chat_user"]
        return prompts, outcomes, json.loads(editor[0]).get("draft_text") if editor else None

    def wait(self, condition, label, timeout=45):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.drain()
            if self.process.poll() is not None:
                raise AssertionError(f"TUI exited during {label}, status {self.process.returncode}")
            if condition():
                return
        prompts, outcomes, draft = self.state()
        raise AssertionError(f"Timeout during {label}: {len(prompts)} user turns, {outcomes}, draft length {len(draft or '')}")

    def verify(self, prompts, outcomes, draft=None):
        self.wait(lambda: len(self.state()[1]) >= len(outcomes), "turn completion")
        if draft is not None:
            self.wait(lambda: self.state()[2] == draft, "Core draft", 5)
        # Let the terminal finish processing the worker event and any accidental handoff.
        end = time.monotonic() + 0.4
        while time.monotonic() < end:
            self.drain()
        actual, status, saved = self.state()
        assert actual == prompts, f"Wrong prompt order or duplicate submission ({len(actual)} user turns)"
        assert status == outcomes, f"Unexpected terminal states: {status}"
        assert draft is None or saved == draft, "A queued turn replaced the pending draft"
        assert not self.has("panicked"), "TUI worker panicked"


def verify_tool_case(tui, case):
    parallel = case == "parallel"
    prompt = ('请同时调用两次 read_file 工具，参数必须是相对路径，第一次传 {"path":"report.txt"}，'
              '第二次传 {"path":"code.txt"}。请一次返回两个工具调用。不要添加目录前缀。' if parallel else
              '请同时调用两次 write_file 工具，参数必须是相对路径，第一次传 {"path":"first.txt","content":"alpha"}，'
              '第二次传 {"path":"second.txt","content":"beta"}。请一次返回两个工具调用。不要添加目录前缀。')
    paths = ["report.txt", "code.txt"] if parallel else ["first.txt", "second.txt"]
    tool = TOOL_CASES[case]
    tui.send(enter("/verbose on"))
    tui.wait(lambda: tui.has("Reasoning & tool detail display: expanded"), "expanded tool mode", 5)
    tui.send(enter(prompt))
    tui.wait(lambda: bool(tui.state()[0]), "first tool request admitted", 8)
    tui.send(enter(NEXT) + paste(DRAFT))
    if not parallel:
        tui.wait(lambda: tui.has("Permission Approval") or tui.state()[1], "first file approval")
        assert tui.has("Permission Approval"), "No approval for the first write"
        tui.send(b"\x03")
    tui.verify([prompt], ["incomplete" if parallel else "cancelled"], DRAFT)
    assert tui.has("Queue paused (1)"), "Incomplete or cancelled turn did not pause the queue"
    calls, events = tui.tool_run()
    assert [c["name"] for c in calls] == [tool, tool], "Model did not emit the two requested tool calls"
    assert [c["arguments"]["path"] for c in calls] == paths
    ids = [c["call_id"] for c in calls]
    order = [(event["type"], ids.index(event["call_id"])) for event in events if "call_id" in event]
    if parallel:
        assert events[-1]["stop_reason"] == "max_steps"
        assert order == [("tool_started", 0), ("tool_started", 1), ("tool_finished", 1), ("tool_finished", 0)], order
        assert all(not e["is_error"] for e in events if e["type"] == "tool_finished")
    else:
        assert order == [("tool_started", 0), ("tool_finished", 0)], order
        assert all((tui.workspace / path).read_text() == "original\n" for path in paths), "An unapproved change was applied"

    def expanded_paths():
        rows = list(tui.frames())[-1]
        return [json.loads(row[len(tool):].strip())["path"] for row in rows if row.startswith(tool + " {")]

    visible = paths if parallel else paths[:1]
    assert expanded_paths() == visible, "Live tool details do not match admitted calls in start order"
    rows = list(tui.frames())[-1]
    assert rows.count("nola  " + tui.model) == 1, "One reply has one heading, with or without text before its tools"
    outcome = "◼ Not finished · " if parallel else "◼ Stopped · "
    assert any(row.startswith(outcome) and row.endswith("2 tools" if parallel else "1 tool") for row in rows), "Wrong outcome in the status line"
    trace = []
    if parallel:
        for frame in tui.frames():
            rows = [row for row in frame if re.match(r"^\S Read file\s+(report|code)\.txt", row)]
            if len(rows) != 2:
                continue
            assert paths[0] in rows[0] and paths[1] in rows[1], "Rows moved when the second call finished first"
            completed = [row.startswith("✓") for row in rows]
            if not trace or completed != trace[-1]:
                trace.append(completed)
        assert trace and trace[-1] == [True, True], "No completed pair in the rendered terminal"
    tui.close()
    tui.start()
    tui.wait(lambda: FRAME_END in tui.output and tui.has("Loaded recent messages"), "session restore", 15)
    tui.send(b"\x14")
    tui.wait(lambda: bool(expanded_paths()), "restored tool details", 5)
    assert expanded_paths() == visible, "Reopening introduced or reordered tool calls"
    return {"case": case, "order": order, "completedFrames": trace, "visibleTools": len(visible), "passed": True}


def run_case(tui, case):
    tui.wait(lambda: FRAME_END in tui.output, "interactive terminal startup", 15)
    if case in TOOL_CASES:
        return verify_tool_case(tui, case)
    initial = enter(FIRST) + enter(NEXT)
    if case == "fifo":
        tail = "Reply with only THIRD."
        tui.send(initial + enter(tail) + paste(DRAFT))
        tui.wait(lambda: tui.has("Queued (2)"), "queue acknowledgment", 8)
        tui.verify([FIRST, NEXT, tail], ["completed"] * 3, DRAFT)
    elif case == "stop":
        tui.send(initial + paste(DRAFT) + b"\x03")
        tui.wait(lambda: tui.has("Queue paused (1)"), "Ctrl+C", 15)
        tui.verify([FIRST], ["cancelled"], DRAFT)
        manual = "Reply with only MANUAL."
        tui.send(b"\x15" + enter(manual))
        tui.verify([FIRST, manual], ["cancelled", "completed"])
        tui.send(enter("/now"))
        tui.verify([FIRST, manual, NEXT], ["cancelled", "completed", "completed"])
    elif case == "now":
        priority = "Reply with only PRIORITY."
        tui.send(initial + enter("/now " + priority))
        tui.wait(lambda: tui.has("Interrupting the reply"), "/now interrupt", 8)
        tui.verify([FIRST, priority], ["cancelled", "completed"])
        tui.send(enter("/now"))
        tui.verify([FIRST, priority, NEXT], ["cancelled", "completed", "completed"])
    elif case == "head":
        tui.send(enter("/now"))
        tui.wait(lambda: tui.has("队列为空"), "Chinese empty-queue help", 5)
        tail = "Reply with only TAIL."
        tui.send(initial + enter(tail) + enter("/now"))
        tui.wait(lambda: tui.has("正在中断回复"), "interrupt for the first queue item", 8)
        tui.verify([FIRST, NEXT], ["cancelled", "completed"])
        tui.send(enter("/status"))
        tui.wait(lambda: tui.has("队列已暂停"), "Chinese paused-queue guidance", 5)
        tui.verify([FIRST, NEXT], ["cancelled", "completed"])
        tui.send(enter("/now"))
        tui.verify([FIRST, NEXT, tail], ["cancelled", "completed", "completed"])
    elif case == "full":
        tui.send(enter(FIRST) + b"".join(enter(f"Queued text {i}") for i in range(20)) + enter(DRAFT) + b"\x03")
        tui.wait(lambda: tui.has("Queue full."), "queue overflow", 8)
        tui.verify([FIRST], ["cancelled"], DRAFT)
    elif case == "offline":
        tui.send(initial + paste(DRAFT))
        tui.wait(lambda: tui.has("Queue paused (1)"), "offline failure", 55)
        tui.verify([FIRST], ["failed"], DRAFT)
    return {"case": case, "outcomes": tui.state()[1], "passed": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=Path(os.environ.get("NOLA_BIN", ROOT / "target/debug/nola")))
    route = parser.add_mutually_exclusive_group()
    route.add_argument("--openai", action="store_true", help="Use the official OpenAI Responses API (billable)")
    route.add_argument("--port", type=int)
    parser.add_argument("--model")
    cases = ["fifo", "stop", "now", "head", "full", "offline"]
    parser.add_argument("--case", choices=[*cases, *TOOL_CASES], action="append")
    args = parser.parse_args()
    if args.openai:
        require_openai(parser, args.model)
        endpoint = OPENAI_ENDPOINT
    else:
        port = args.port if args.port is not None else int(os.environ.get("NOLA_E2E_LLAMA_PORT", "0"))
        if not port:
            # It ends with this process, when its input closes.
            scripted = subprocess.Popen(["node", ROOT / "apps/web/tests/scripted_model.mjs"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            port, args.model = int(scripted.stdout.readline()), "scripted-model"
        if not 1 <= port <= 65535:
            parser.error("Select --openai --model MODEL_ID or provide a local server port via --port")
        args.model = args.model or "nola-local"
        endpoint = f"http://127.0.0.1:{port}/v1"
        with build_opener(ProxyHandler({})).open(endpoint + "/models", timeout=8) as response:
            assert any(row["id"] == args.model for row in json.load(response)["data"]), "Local model unavailable"
    report = []
    for case in args.case or ([*cases, *TOOL_CASES] if args.model == "scripted-model" else cases):
        with tempfile.TemporaryDirectory(prefix="nola-real-tui-") as isolated, socket.socket() as offline:
            # An unused, non-listening local port exercises a real connection refusal.
            offline.bind(("127.0.0.1", 0))
            route = f"http://127.0.0.1:{offline.getsockname()[1]}/v1" if case == "offline" else endpoint
            tui = Terminal(Path(isolated).resolve(), args.bin.resolve(), route, args.model, case)
            try:
                report.append(run_case(tui, case))
            finally:
                tui.close()
        print(json.dumps(report[-1]), flush=True)
    if evidence := os.environ.get("NOLA_E2E_EVIDENCE_DIR"):
        folder = Path(evidence) / "tui"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "queue.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
