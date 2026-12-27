# SPDX-License-Identifier: AGPL-3.0-only
"""Exercise real Unix daemon writes during Codex and OpenCode takeover and after terminal cleanup."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
import uuid


def main():
    repo = Path(__file__).resolve().parents[1]
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else repo / "target/debug/nola"
    with tempfile.TemporaryDirectory(prefix="nola-terminal-", dir="/tmp") as folder:
        root = Path(folder)
        endpoint = str(root / "service.sock")
        env = dict(HOME=folder, NOLA_HOME=folder, TMPDIR=folder, PATH=os.environ["PATH"])
        server = subprocess.Popen([binary, "server", "--database", root / "isolated.db",
                                   "--socket", endpoint, "--project", root, "--parent-pid", str(os.getpid())],
                                  cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)

        def request(command, *, reject=False, **args):
            envelope = {"protocol_version": 1, "client_id": "terminal-e2e", "request_id": str(uuid.uuid4()),
                        "command": {"type": command, "arguments": args}}
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(6)
                client.connect(endpoint)
                client.sendall(json.dumps(envelope).encode() + b"\n")
                with client.makefile("rb") as reader:
                    reply = json.loads(reader.readline())
            if reject:
                assert reply["status"] == "rejected", command
                return reply["error"]
            assert reply["status"] == "committed", (command, reply.get("error", {}).get("code"))
            return reply["result"]

        def cli_children(name):
            rows = subprocess.check_output(["ps", "-ax", "-o", "pid=,ppid=,comm="], text=True)
            children = set()
            for row in rows.splitlines():
                fields = row.split(None, 2)
                if len(fields) == 3 and fields[1] == str(server.pid) and name in Path(fields[2]).name.lower():
                    children.add(int(fields[0]))
            return children

        def wait_child(name):
            # During fork/exec the same pid may still be named nola or node.
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                children = cli_children(name)
                if children:
                    assert len(children) == 1, f"multiple live {name} terminals"
                    return children.pop()
                time.sleep(.1)
            raise RuntimeError(f"real {name} child process missing")

        try:
            deadline = time.monotonic() + 10
            while not Path(endpoint).exists():
                if server.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("Daemon failed to start")
                time.sleep(0.05)
            cid = request("create_conversation")["id"]
            print("First takeover", flush=True)
            terminal = request("external_terminal_takeover", conversation_id=cid, backend="codex", workspace=folder)
            assert terminal["mode"] == "pty"
            request("external_terminal_stop", conversation_id=cid)
            args = dict(conversation_id=cid, backend="opencode", workspace=folder)
            with ThreadPoolExecutor(max_workers=3) as pool:
                contenders = list(pool.map(lambda _: request("external_terminal_takeover", **args), range(3)))
            terminal = contenders[0]
            assert len({item["pty_session_id"] for item in contenders}) == 1
            assert terminal["mode"] == "pty" and terminal["running"]
            deadline = time.monotonic() + 18
            while time.monotonic() < deadline:
                frame = request("external_terminal_snapshot", conversation_id=cid)
                if frame["screen"].strip() and "Starting background server" not in frame["screen"]:
                    break
                time.sleep(.2)
            else:
                raise RuntimeError("OpenCode did not render")
            marker = "nola" + uuid.uuid4().hex[:8]
            request("external_terminal_input", conversation_id=cid, input=marker)
            while time.monotonic() < deadline:
                result = request("external_terminal_snapshot", conversation_id=cid)
                if marker in result["screen"]:
                    break
                time.sleep(.2)
            assert marker in result["screen"] and result["seq"] > frame["seq"]
            again = request("external_terminal_takeover", **args)
            assert again["pty_session_id"] == terminal["pty_session_id"]
            assert marker in again["screen"]
            size = request("external_terminal_resize", conversation_id=cid, cols=65537, rows=18)
            assert size["cols"] == 300 and size["rows"] == 18 and size["seq"] > again["seq"]
            request("external_terminal_takeover", **{**args, "workspace": str(root.parent)}, reject=True)
            assert request("external_terminal_snapshot", conversation_id=cid)["pty_session_id"] == terminal["pty_session_id"]
            print("OpenCode input, frame update and reattach OK", flush=True)
            for action in ("stop", "resize", "stop"):
                result = request("external_terminal_" + action, conversation_id=cid)
                assert not result["running"]
                start = time.monotonic()
                created = request("create_conversation")
                assert created["created"] and created["id"] != cid
                print(f"Create after {action}: {(time.monotonic()-start)*1000:.1f} ms")
            request("external_terminal_input", conversation_id=cid, input=marker, reject=True)

            # A terminal is independent from all other live conversations. No
            # prompts are submitted and the CLIs have no production credentials.
            other_id = created["id"]
            other = request("external_terminal_takeover", conversation_id=other_id, backend="codex", workspace=folder)
            other_pid = wait_child("codex")
            launched = request("external_terminal_takeover", **args)
            assert launched["pty_session_id"] != other["pty_session_id"]
            owned = wait_child("opencode")
            request("delete_conversation", conversation_id=cid.upper())
            assert owned not in cli_children("opencode"), "orphaned CLI after deletion"
            snapshot = request("external_terminal_snapshot", conversation_id=cid)
            assert snapshot["mode"] == "idle" and not snapshot["screen"] and not snapshot["raw_output"]
            request("external_terminal_takeover", **args, reject=True)
            request("external_terminal_input", conversation_id=cid, input=marker, reject=True)
            surviving = request("external_terminal_snapshot", conversation_id=other_id)
            assert surviving["running"] and surviving["pty_session_id"] == other["pty_session_id"]
            # Exercise an unexpected CLI exit without an explicit stop RPC.
            assert other_pid in cli_children("codex")
            os.kill(other_pid, signal.SIGTERM)
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                last = request("external_terminal_snapshot", conversation_id=other_id)
                if not last["running"]:
                    break
                time.sleep(.1)
            assert not last["running"] and last["finished_at_ms"] and last["seq"] > surviving["seq"]
            request("external_terminal_input", conversation_id=other_id, input=marker, reject=True)
            restarted = request("external_terminal_takeover", conversation_id=other_id, backend="codex", workspace=folder)
            assert restarted["running"] and restarted["pty_session_id"] != other["pty_session_id"]
            request("external_terminal_stop", conversation_id=other_id)
            print("Concurrent takeover, resize, workspace containment, process cleanup and isolation OK")
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(8)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


if __name__ == "__main__":
    main()
