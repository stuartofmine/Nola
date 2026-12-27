# SPDX-License-Identifier: AGPL-3.0-only
"""Run two real llama.cpp endpoints and a real Nola host/worker. Pass a local GGUF path."""
import base64
import contextlib
import http.client
import hashlib
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
import ssl
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
import json
import os
from pathlib import Path
import platform
import secrets
import resource
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def main(root, processes):
    binary = Path(os.getenv("NOLA_BIN", "target/debug/nola")).resolve()
    model = Path(sys.argv[1]).resolve(strict=True)
    env = {"PATH": os.environ["PATH"], "HOME": str(root), "NOLA_HOME": str(root)}
    token = secrets.token_hex(24)
    api_key = secrets.token_hex(16)
    system = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
    repo = root / "repo"
    repo.mkdir()
    (root / ".nola").mkdir()
    (repo / "test.txt").write_text("The marker is ORANGE.\n")
    for args in (["init", "-q"], ["add", "test.txt"],
                 ["-c", "user.name=Worker", "-c", "user.email=test@example.org", "commit", "-qm", "initial"]):
        subprocess.run(["git", *args], cwd=repo, env=env, check=True)

    def launch(args, log, process_env):
        output = processes.enter_context(log.open("w"))
        proc = subprocess.Popen(args, cwd=root, env=process_env, stdout=output, stderr=output)

        def stop():
            proc.terminate()
            try:
                proc.wait(8)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        processes.callback(stop)
        for _ in range(200):
            if proc.poll() is not None:
                raise RuntimeError(log.read_text()[-600:])
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{args[args.index('--port')+1]}/health"
                                            if args[0] == "llama-server" else f"http://127.0.0.1:{args[args.index('--port')+1]}/api/health", timeout=1):
                    return proc
            except OSError:
                time.sleep(.15)
        raise RuntimeError("Server startup failed")

    for source in ("host", "worker"):
        number = str(port())
        launch(["llama-server", "--host", "127.0.0.1", "--port", number, "-m", str(model),
                "--api-key", api_key, "--alias", source, "-c", "4096", "--parallel", "1", "--reasoning", "off"],
               root / (source + ".log"), env)
        config = {"network_policy": "deny", "llm": {
            "default_model": {"connection": source, "model": source},
            "connections": [{"id": source, "endpoint": f"http://127.0.0.1:{number}/v1",
                             "protocol": "chat_completions", "api_key": api_key, "models": [{"id": source, "max_output_tokens": 100}]}]}}
        file = root / (".nola/config.jsonc" if source == "host" else "worker.jsonc")
        file.write_text("// isolated real endpoint\n" + json.dumps(config))
    number = str(port())
    host = "http://127.0.0.1:" + number
    def launch_host():
        return launch([binary, "--db", root / "host.db", "--project", repo, "web", "--host", "127.0.0.1",
                       "--port", number], root / "server.log", dict(env, NOLA_WEB_ACCESS_TOKEN=token))
    controller = launch_host()

    def request(path, body=None, key=token, origin=host):
        headers = {"Authorization": "Bearer " + key, "Content-Type": "application/json"}
        data = json.dumps(body).encode() if body is not None else None
        with urllib.request.urlopen(urllib.request.Request(origin + "/api/" + path, data, headers), timeout=40) as resp:
            return json.load(resp)

    pairing = request("verify/tokens", {"node_id": "node", "os": system, "allowed_caps": ["default"]})
    worker = pairing["token"]
    request("workers/heartbeat", {"capabilities": ["default"], "max_slots": 1}, worker)
    base = [binary, "worker", "--host", host, "--work-dir", root / "slots", "--once"]
    env["NOLA_WORKER_TOKEN"] = worker
    for flags in (["--model-source", "unknown"], ["--model-source", "host", "--config", "worker.jsonc"],
                  ["--model-source", "worker", "--config", "missing.json"]):
        assert subprocess.run(base + flags, env=env, cwd=root, capture_output=True).returncode != 0
    for source in ("worker", "host"):
        result = request("verify/runs", {"repo_root": str(repo), "conversation_id": "model-test", "specs": [{
            "mode": "agent_loop", "access": "read_only", "target_os": system, "subtask_id": "review",
            "goal": "What marker does test.txt contain? Reply with only the marker.", "touch_paths": ["test.txt"]}]})
        flags = ["--config", "worker.jsonc"] if source == "worker" else []
        subprocess.run(base + ["--model-source", source] + flags, cwd=root, env=env, check=True, timeout=90)
        report = request("verify/runs/" + result["run"]["run_id"])
        job = report["jobs"][0]
        assert job["status"] == "completed", job["summary"]
        assert job["summary"].startswith(source + " · " + source + " · "), job["summary"]
        assert "ORANGE" in job["summary"].upper(), job["summary"]
        assert report["run"]["phase"] != "AWAITING_APPROVAL"
        assert (root / (source + ".log")).read_text().count("stop processing: n_tokens") == 1
        if source == "worker":
            assert "stop processing: n_tokens" not in (root / "host.log").read_text()
        print(source, "OK", flush=True)
    # A legacy token cannot opt into key delivery.
    try:
        request("workers/jobs/pull", {"lease_protocol": 2, "runner_protocol": 3,
                                      "model_source": "delegated"}, worker)
        raise AssertionError("Legacy token elevated to delegated")
    except urllib.error.HTTPError as exc:
        assert exc.code == 403
    paired = request("verify/tokens", {"node_id": "trusted", "os": system, "allowed_caps": ["default"],
                                      "runner_protocol": 3, "model_source": "delegated"})
    tls = paired["tls"]
    assert api_key not in json.dumps(paired)
    trusted = dict(env, NOLA_WORKER_TOKEN=paired["token"], NOLA_HOME=str(root / "trusted"), HOME=str(root / "trusted"))
    secure = [binary, "worker", "--host", f"https://127.0.0.1:{tls['port']}", "--once", "--work-dir",
              root / "slots", "--model-source", "delegated", "--trust", tls["certificate"]]
    def rejected(args, variables):
        res = subprocess.run(args, env=variables, cwd=root, capture_output=True, timeout=15)
        assert res.returncode != 0 and api_key.encode() not in res.stderr
    rejected(secure[:-2], trusted)
    rejected(secure[:-1] + ["bad-pin"], trusted)
    rejected(secure, dict(trusted, NOLA_WORKER_TOKEN=worker))
    # A real second host uses the same service name and a different, valid certificate.
    other = root / "other"
    other.mkdir()
    other_port = str(port())
    other_env = dict(env, HOME=str(other), NOLA_HOME=str(other), NOLA_WEB_ACCESS_TOKEN=token)
    launch([binary, "--db", other / "other.db", "--project", repo, "web", "--host", "127.0.0.1",
            "--port", other_port], other / "host.log", other_env)
    second = request("verify/tokens", {"node_id": "second", "os": system, "runner_protocol": 3,
                     "model_source": "delegated"}, origin="http://127.0.0.1:" + other_port)
    assert second["tls"]["certificate"] != tls["certificate"]
    redirected = secure.copy()
    redirected[3] = f"https://127.0.0.1:{second['tls']['port']}"
    rejected(redirected, dict(trusted, NOLA_WORKER_TOKEN=second["token"]))
    print("Wrong live TLS peer rejected", flush=True)
    for case in ("first", "restart"):
        if case == "restart":
            controller.terminate()
            controller.wait(12)
            controller = launch_host()
        result = request("verify/runs", {"repo_root": str(repo), "conversation_id": "delegated", "specs": [{
            "mode": "agent_loop", "access": "read_only", "target_os": system, "subtask_id": "review",
            "goal": "What marker does test.txt contain? Reply with only the marker.", "touch_paths": ["test.txt"]}]})
        res = subprocess.run(secure, cwd=root, env=trusted, capture_output=True, timeout=60)
        assert res.returncode == 0, res.stderr.decode()[:400]
        assert api_key.encode() not in res.stdout + res.stderr
        report = request("verify/runs/" + result["run"]["run_id"])
        job = report["jobs"][0]
        assert api_key not in json.dumps(report)
        assert job["status"] == "completed", (case,job["summary"])
        assert "ORANGE" in job["summary"].upper() and job["summary"].startswith("delegated · host")
        for directory in ("trusted", "slots"):
            for file in (root / directory).rglob("*"):
                if file.is_file():
                    assert api_key.encode() not in file.read_bytes()
        rejected(secure, dict(trusted, NOLA_HOME=str(root / "impostor"), HOME=str(root / "impostor")))
        rejected(secure[:-1] + [second["tls"]["certificate"]], trusted)
        print("delegated",case,"OK",flush=True)

    # Limit only this real worker process tree; no unsecured fallback is allowed.
    def disable_page_locking():
        resource.setrlimit(resource.RLIMIT_MEMLOCK, (0, 0))
    denied_run = request("verify/runs", {"repo_root": str(repo), "specs": [{
        "mode": "agent_loop", "access": "read_only", "target_os": system,
        "subtask_id": "no-lock", "goal": "Return OK."}]})["run"]
    res = subprocess.run(secure, cwd=root, env=trusted, capture_output=True, timeout=30,
                         preexec_fn=disable_page_locking)
    locked_job = request("verify/runs/" + denied_run["run_id"])["jobs"][0]
    assert locked_job["status"] == "failed" and "bind trusted runner" in locked_job["summary"]
    assert api_key.encode() not in res.stdout + res.stderr
    print("Memory lock unavailable: delegation refused", flush=True)

    # Exercise the wire protocol over the real pinned listener, including replay and cancellation.
    pair = request("verify/tokens", {"node_id": "wire", "os": system, "runner_protocol": 3,
                                     "model_source": "delegated"})
    assert tls == pair["tls"]
    der = base64.urlsafe_b64decode(tls["certificate"] + "===")
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.load_verify_locations(cadata=ssl.DER_cert_to_PEM_cert(der))
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3

    def post(path, body, bearer, status=200):
        with socket.create_connection(("127.0.0.1", tls["port"]), timeout=10) as tcp:
            with ctx.wrap_socket(tcp, server_hostname="worker.nola.invalid") as sock:
                assert sock.version() == "TLSv1.3"
                conn = http.client.HTTPConnection("worker.nola.invalid")
                conn.sock = sock
                conn.request("POST", "/api/workers/" + path, json.dumps(body), {
                    "Authorization": "Bearer " + bearer, "Content-Type": "application/json"})
                response = conn.getresponse()
                raw = response.read()
                assert response.status == status, (path, response.status, status)
                if status != 200:
                    assert api_key.encode() not in raw
                return json.loads(raw)

    device = Ed25519PrivateKey.generate()
    auth = {"source": "delegated", "key": device.public_key().public_bytes_raw().hex()}
    challenge = post("session", auth, pair["token"])["challenge"]
    token_hash = hashlib.sha256(pair["token"].encode()).hexdigest()
    fingerprint = hashlib.sha256(der).hexdigest()
    auth["signature"] = device.sign(("nola-worker-v1/" + challenge).encode()).hex()
    post("session", auth, pair["token"], 403)
    auth["signature"] = device.sign(f"nola-worker-v3/delegated/{token_hash}/{fingerprint}/{challenge}".encode()).hex()
    bearer = pair["token"] + "." + post("session", auth, pair["token"])["session"]
    post("session", auth, pair["token"], 403)
    post("heartbeat", {"capabilities": ["outside-the-pairing"], "max_slots": 1}, bearer, 403)
    post("heartbeat", {"capabilities": ["default"], "max_slots": 1}, bearer)
    # A stale invitation with the same node name does not own this registration.
    unused = request("verify/tokens", {"node_id": "wire", "os": system, "runner_protocol": 3,
                                       "model_source": "delegated"})
    request("verify/tokens/" + unused["record"]["token_id"] + "/revoke", {})
    assert any(n["node_id"] == "wire" and n["online"] for n in request("verify/nodes")["nodes"])
    pull = {"slot_id": 0, "runner_protocol": 3, "lease_protocol": 2, "model_source": "delegated"}
    post("jobs/pull", dict(pull, model_source="host"), bearer, 403)
    post("jobs/pull", dict(pull, runner_protocol=2), bearer, 403)
    for cancelled in (False, True):
        run = request("verify/runs", {"repo_root": str(repo), "specs": [{
            "mode": "agent_loop", "access": "read_only", "target_os": system,
            "subtask_id": "ticket", "goal": "Return OK."}]})["run"]
        task = post("jobs/pull", pull, bearer)["job"]
        ticket = task["runner_ticket"]
        assert api_key not in json.dumps(task)
        runner = Ed25519PrivateKey.generate()
        job_id = task["job_id"]
        path = f"jobs/{job_id}/"
        binding = {"key": runner.public_key().public_bytes_raw().hex(), "ticket": ticket}
        post(path + "runner", {}, ticket, 403)
        post(path + "bind", binding, bearer, 403)
        recipient = X25519PrivateKey.generate().public_key().public_bytes_raw().hex()
        binding["recipient"] = recipient
        post(path + "bind", binding, bearer)
        post(path + "bind", binding, bearer, 403)
        post(path + "runner", {"proof": "00" * 64}, ticket, 403)
        wrong = X25519PrivateKey.generate().public_key().public_bytes_raw().hex()
        post(path + "runner", {"proof": runner.sign(f"nola-runner-v3/{job_id}/{ticket}/{wrong}".encode()).hex()}, ticket, 403)
        proof = {"proof": runner.sign(f"nola-runner-v3/{job_id}/{ticket}/{recipient}".encode()).hex()}
        if cancelled:
            request("verify/runs/" + run["run_id"] + "/cancel", {})
            post(path + "runner", proof, ticket, 409)
        else:
            grant = post(path + "runner", proof, ticket)["grant"]
            assert api_key not in json.dumps(grant) and "api_key" not in grant
            assert len(grant["enc"]) == 64 and len(grant["tag"]) == 32
            assert bytes.fromhex(grant["ciphertext"]) != api_key.encode()
            post(path + "runner", proof, ticket, 403)
            request("verify/runs/" + run["run_id"] + "/cancel", {})
    pair_id = pair["record"]["token_id"]
    assert any(row["token_id"] == pair_id and row["bound"] for row in request("verify/tokens")["pairings"])
    retiring = request("verify/runs", {"repo_root": str(repo), "specs": [{
        "mode": "agent_loop", "access": "read_only", "target_os": system,
        "subtask_id": "retire", "goal": "Return OK."}]})["run"]
    acquired = post("jobs/pull", pull, bearer)["job"]
    assert acquired["run_id"] == retiring["run_id"]
    request("verify/tokens/" + pair_id + "/revoke", {})
    post("jobs/pull", pull, bearer, 401)
    post("heartbeat", {"max_slots": 1}, bearer, 401)
    assert not any(n["node_id"] == "wire" for n in request("verify/nodes")["nodes"])
    retired = request("verify/runs/" + retiring["run_id"])
    assert retired["run"]["phase"] == "FAILED" and retired["jobs"][0]["status"] == "cancelled"
    request("verify/tokens/" + pair_id + "/revoke", {})
    print("TLS identity, runner binding, cancellation, replay and revocation OK", flush=True)

    # A fresh lease gets only a non-secret model selection. Reject changed selections and replay.
    request("verify/runs", {"repo_root": str(repo), "specs": [{
        "mode": "agent_loop", "access": "read_only", "target_os": system, "subtask_id": "check-selection",
        "goal": "Return OK."}]})
    claimed = request("workers/jobs/pull", {"slot_id": 0, "lease_protocol": 2, "model_source": "host"}, worker)["job"]
    assert api_key not in json.dumps(claimed)
    selection = claimed["model_config"]
    assert set(selection) == {"model", "protocol", "max_output_tokens"}
    path = "workers/jobs/" + claimed["job_id"] + "/model"
    for changed in ({"model_config": dict(selection, model="worker")}, {"lease_id": "expired"}):
        body = {"lease_id": claimed["lease_id"], "model_config": selection, **changed}
        try:
            request(path, body, worker)
        except urllib.error.HTTPError as error:
            assert error.code == 409
        else:
            raise AssertionError("Changed model or lease was accepted")
    body = {"lease_id": claimed["lease_id"], "model_config": selection}
    assert request(path, body, worker)["ok"]
    try:
        request(path, body, worker)
    except urllib.error.HTTPError as error:
        assert error.code == 409
    else:
        raise AssertionError("Lease replay was accepted")
    for source in ("worker", "host"):
        log = (root / (source + ".log")).read_text()
        assert log.count("stop processing: n_tokens") == (4 if source == "host" else 1), log[-400:]


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack:
        main(Path(tmp).resolve(), stack)
