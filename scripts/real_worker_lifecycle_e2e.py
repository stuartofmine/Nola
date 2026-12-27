# SPDX-License-Identifier: AGPL-3.0-only
"""Real process-tree and cancellation checks for a Unix worker on an isolated host."""
import json
import os
from pathlib import Path
import platform
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import urllib.request


def wait_for(probe, timeout=12):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = probe()
        if result:
            return result
        time.sleep(.08)
    raise AssertionError(f"Timed out waiting for {probe}")


def tree():
    lines = subprocess.check_output(["ps", "-axo", "pid=,ppid=,pgid=,stat=,comm="], text=True).splitlines()
    rows = [line.split(None, 4) for line in lines]
    return {int(pid): (int(parent), int(group), Path(name).name)
            for pid, parent, group, state, name in rows if not state.startswith("Z")}


def main(root):
    binary = Path(os.getenv("NOLA_BIN", "target/debug/nola")).resolve()
    system = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
    env = {"HOME": str(root), "NOLA_HOME": str(root), "PATH": os.environ["PATH"]}
    repo = root / "repo"
    repo.mkdir()
    (repo / "hello.txt").write_text("hello")
    for args in (["init", "-q"], ["add", "hello.txt"],
                 ["-c", "user.name=Worker", "-c", "user.email=test@example.org", "commit", "-qm", "initial"]):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
    host = "http://127.0.0.1:" + port
    token = secrets.token_hex(24)

    def api(path, body=None, method=None, bearer=token):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(host + "/api/" + path, data, {
            "Authorization": "Bearer " + bearer, "Content-Type": "application/json"}, method=method)
        with urllib.request.urlopen(req, timeout=6) as response:
            return json.load(response)

    def ready():
        try:
            return api("health")
        except OSError:
            return False

    def submit(command, conversation_id="default"):
        return api("verify/runs", {"repo_root": str(repo), "conversation_id": conversation_id, "specs": [{
            "mode": "deterministic_job", "access": "read_only", "target_os": system,
            "subtask_id": "lifecycle", "command": command}]})["run"]["run_id"]

    def active_group(supervisor):
        rows = tree()
        for pid, (parent, group, name) in rows.items():
            if parent == supervisor.pid and pid == group and name == "nola":
                if any(g == pid and cmd == "sleep" for _, g, cmd in rows.values()):
                    return pid

    server = subprocess.Popen([binary, "--db", root / "test.db", "--project", repo, "web",
                               "--host", "127.0.0.1", "--port", port], cwd=root,
                              env=dict(env, NOLA_WEB_ACCESS_TOKEN=token), stdout=subprocess.DEVNULL)
    try:
        wait_for(ready)
        if system == "macos":
            paired = api("verify/tokens", {"node_id": "service", "os": system, "pairing_method": "code_v1",
                         "allowed_caps": ["default"], "runner_protocol": 2, "model_source": "host"})
            tls = paired["tls"]
            assert "token" not in paired and len(paired["code"]) == 8
            payload = {"address": f"127.0.0.1:{tls['port']}", "code":paired["code"], "fingerprint":tls["fingerprint"],
                       "slots": 1, "source": "host", "tasks": "commands"}
            def manage(action, data=None, reject=False):
                args = [binary, "worker", action, "--desktop"] + (["--stdin"] if data else [])
                child = subprocess.run(args, cwd=root, env=env, input=json.dumps(data), text=True,
                                       capture_output=True, timeout=25)
                assert "nola_wrk_" not in child.stdout + child.stderr
                if data:
                    assert data["code"] not in child.stdout + child.stderr
                if reject:
                    assert child.returncode != 0
                    return
                assert child.returncode == 0, child.stderr
                return json.loads(child.stdout)
            assert not manage("status")["installed"]
            preview = manage("preview", payload)
            assert preview["slots"] == 2 and not preview["installed"]
            assert not manage("status")["installed"]
            manage("preview", dict(payload, code=str((int(payload["code"])+1)%100000000).zfill(8)), True)
            manage("preview",dict(payload,address="127.0.0.1:42 ; touch bad"), True)
            manage("install", dict(payload, fingerprint="0"*64), True)
            manage("install", dict(payload, source="delegated"), True)
            try:
                assert manage("install", payload)["slots"] == 1
                plist = next((root / "Library/LaunchAgents").glob("com.nola.worker.*.plist"))
                assert "nola_wrk_" not in plist.read_text()
                manage("preview", payload, True)
                assert manage("start")["enabled"]
                wait_for(lambda: manage("status")["connected"], 20)
                node = next(n for n in api("verify/nodes")["nodes"] if n["node_id"] == "service")
                assert node["task_scope"] == "commands" and node["model_source"] == "host"
                try:
                    api("verify/runs", {"repo_root": str(repo), "specs": [{
                        "mode": "agent_loop", "access": "read_only", "target_os": system,
                        "subtask_id": "review", "goal": "Review hello.txt", "touch_paths": ["hello.txt"]}]})
                    raise AssertionError("Unexpected model dispatch to command-only worker")
                except urllib.error.HTTPError as error:
                    assert b"spawn_gate_rejected" in error.read()
                run_id = submit("cat hello.txt")
                wait_for(lambda: api("verify/runs/" + run_id)["run"]["phase"] == "AWAITING_APPROVAL")
                assert not manage("stop")["running"]
                manage("start")
                wait_for(lambda: manage("status")["connected"], 20)
            finally:
                assert not manage("uninstall")["installed"]
            assert not plist.exists()
            def new_invite():
                invitation = api("verify/tokens", {"node_id": "limits", "os": system,
                    "pairing_method":"code_v1","runner_protocol":2,"model_source":"host"})
                return dict(payload, code=invitation["code"]), invitation["record"]["token_id"]
            limited, replaced_id = new_invite()
            for offset in range(1,6):
                manage("preview", dict(limited, code=str((int(limited["code"])+offset)%100000000).zfill(8)), True)
            manage("preview", limited, True)
            revoked, invitation_id = new_invite()
            records = api("verify/tokens")["pairings"]
            assert [r["token_id"] for r in records if not r["bound"]] == [invitation_id]
            assert any(r["bound"] and r["node_id"] == "service" for r in records)
            assert api("verify/tokens/" + replaced_id + "/revoke", {})["ok"]
            assert manage("preview", revoked)["source"] == "host"
            api("verify/tokens/" + invitation_id + "/revoke", {})
            manage("preview", revoked, True)
            assert api("verify/tokens/" + invitation_id + "/revoke", {})["ok"]
            assert all(row["bound"] for row in api("verify/tokens")["pairings"])
            print("launchd pairing, lifecycle, attempt cap, revocation and real job OK", flush=True)
        worker_token = api("verify/tokens", {"node_id": "runner-test", "os": system,
                                              "allowed_caps": ["default"]})["token"]
        worker = subprocess.Popen([binary, "worker", "--host", host, "--poll-ms", "150",
                                   "--work-dir", root / "slots"], cwd=root,
                                  env=dict(env, NOLA_WORKER_TOKEN=worker_token,
                                           OPENAI_API_KEY="test-do-not-inherit"))
        try:
            wait_for(lambda: any(n["node_id"] == "runner-test" and n["online"] for n in api("verify/nodes")["nodes"]))
            for action in ("kill-runner", "cancel", "delete-conversation", "kill-supervisor"):
                created = api("chat/conversations", {"title": action})
                owner = created.get("id") or created.get("conversation", created.get("session"))["id"]
                run_id = submit("sleep 60 & wait", owner)
                group = wait_for(lambda: active_group(worker))
                path = "verify/runs/" + run_id
                job = api(path)["jobs"][0]
                scoped = api("verify/runs?conversation_id=" + owner)["runs"]
                assert len(scoped) == 1 and scoped[0]["jobs"][0]["job_id"] == job["job_id"]
                nodes = api("verify/nodes")
                executing = next(node for node in nodes["nodes"] if node["node_id"] == "runner-test")
                assert nodes["host"]["active_jobs"] == 1 and executing["active_job_count"] == 1
                assert executing["active_jobs"][0]["run_id"] == run_id
                if action == "kill-runner":
                    os.kill(group, signal.SIGKILL)
                elif action == "cancel":
                    api(path + "/cancel", {})
                    heartbeat = api("workers/heartbeat", {"max_slots": 1, "busy_slots": 1}, bearer=worker_token)
                    assert job["job_id"] in heartbeat["cancel_job_ids"]
                    assert api("verify/nodes")["host"]["active_jobs"] == 0
                elif action == "delete-conversation":
                    queued = submit("cat hello.txt", owner)
                    assert api("verify/runs/" + queued)["jobs"][0]["status"] == "queued"
                    assert api("chat/conversations/" + owner, method="DELETE")["deleted"]
                    assert api("verify/nodes")["host"]["active_jobs"] == 0
                    for record in api("verify/runs?conversation_id=" + owner)["runs"]:
                        assert record["run"]["phase"] == "CANCELLED"
                        assert record["jobs"][0]["status"] == "cancelled"
                    try:
                        submit("cat hello.txt", owner)
                        raise AssertionError("A deleted conversation must not accept new work")
                    except urllib.error.HTTPError as error:
                        assert error.code == 404
                else:
                    worker.kill()
                    worker.wait(6)
                wait_for(lambda: all(g != group for _, g, _ in tree().values()), 8)
                if action == "kill-supervisor":
                    api(path + "/cancel", {})
                    slot = root / "slots" / "slots" / "slot-0"
                    assert list(slot.glob("*/.nola-runner-v1.lock"))
                    untouched = slot / "nola-attempt-v1-abcdefghijklmnop"
                    untouched.mkdir()
                    keep = untouched / "keep"
                    keep.write_text("untouched")
                    subprocess.run([binary, "worker", "--host", host, "--work-dir", root / "slots",
                                    "--once"], cwd=root, env=dict(env, NOLA_WORKER_TOKEN=worker_token),
                                   check=True, timeout=15)
                    assert not list(slot.glob("*/.nola-runner-v1.lock"))
                    assert keep.read_text() == "untouched"
                else:
                    expected = "FAILED" if action == "kill-runner" else "CANCELLED"
                    wait_for(lambda: api(path)["run"]["phase"] == expected)
                    assert worker.poll() is None
                    next_id = submit('test -z "$NOLA_WORKER_TOKEN$OPENAI_API_KEY" && cat hello.txt')
                    wait_for(lambda: api("verify/runs/" + next_id)["run"]["phase"] == "AWAITING_APPROVAL")
                print(action, "OK", flush=True)
        finally:
            if worker.poll() is None:
                worker.terminate()
                worker.wait(10)
    finally:
        server.terminate()
        server.wait(10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        main(Path(tmp).resolve())
