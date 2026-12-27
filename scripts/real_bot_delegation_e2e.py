# SPDX-License-Identifier: AGPL-3.0-only
"""Real main Bot → worker delegation, with two isolated Nola installations.

The registration check uses real TLS and no model. --relay routes the Bot
publisher through an isolated encrypted relay as well. --openai additionally
enables billable requests. Each installation has a different connection ID
pointing to the OpenAI API. Never starts a local model. No
key is written to an argument, config file, project, or diagnostic.
"""
import argparse
from contextlib import closing, contextmanager, ExitStack
import json
import os
from pathlib import Path
import platform
import secrets
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request


MODEL = "gpt-4.1-mini"
NOLA = Path(os.getenv("NOLA_BIN", "target/debug/nola")).resolve()
SYSTEM = {"Darwin": "macos", "Linux": "linux"}.get(platform.system())


def installation(root, *, connection=None, key=None):
    root.mkdir()
    project = root / "empty"
    project.mkdir()
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(root), NOLA_HOME=str(root),
               NOLA_DB_PATH=str(root / "nola.db"), NOLA_PROJECT_ROOT=str(project),
               NOLA_CLI_PROJECT_ROOT=str(project), GIT_CONFIG_NOSYSTEM="1",
               GIT_TERMINAL_PROMPT="0")
    for name in ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "TMPDIR"):
        path = root / name
        path.mkdir()
        env[name] = str(path)
    if connection:
        # Reduce sampling variance in exact-value checks on this disposable
        # installation. Production model settings are never modified.
        conn = dict(id=connection, endpoint="https://api.openai.com/v1", protocol="chat_completions",
                    models=[dict(id=MODEL, max_output_tokens=1024, temperature=0.0)])
        if key:
            env["NOLA_E2E_MODEL_KEY"] = key
            conn["api_key_env"] = "NOLA_E2E_MODEL_KEY"
        llm = dict(connections=[conn], default_model=dict(connection=connection, model=MODEL))
        (root / ".nola").mkdir()
        (root / ".nola/config.json").write_text(json.dumps(dict(llm=llm)))
    return env


@contextmanager
def service(args, env, invitation=None):
    proc = subprocess.Popen([NOLA, *args], cwd=env["NOLA_PROJECT_ROOT"], env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            stdin=subprocess.PIPE if invitation else subprocess.DEVNULL, start_new_session=True)
    try:
        if invitation:
            with proc.stdin:
                proc.stdin.write((invitation + "\n").encode())
        yield proc
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(10)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait()


@contextmanager
def server(env, *, token=None, relay=False):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    token = token or secrets.token_hex(24)
    args = ["--db", env["NOLA_DB_PATH"], "--project", env["NOLA_PROJECT_ROOT"],
            "web", "--host", "127.0.0.1", "--port", str(port)]
    with ExitStack() as resources:
        if relay:
            from real_relay_hybrid_e2e import RelayNodeProcess, wait_for
            node = RelayNodeProcess("bot-directory", Path(env["HOME"]) / "blobs", origin)
            resources.callback(node.stop)
            args.extend(["--relay", "--relays", node.start()["ws_url"]])
        host = resources.enter_context(service(args, dict(env, NOLA_WEB_ACCESS_TOKEN=token)))

        def api(path, body=None, *, stream=False, bearer=token):
            data = None if body is None else json.dumps(body).encode()
            req = urllib.request.Request(origin + "/api/" + path, data, {
                "Content-Type": "application/json", "Authorization": "Bearer " + bearer,
                "Origin": origin
            })
            try:
                with urllib.request.urlopen(req, timeout=150 if stream else 10) as resp:
                    if stream:
                        # A bounded read of the real SSE response. Never log model text.
                        return resp.read(4 * 1024 * 1024).decode(errors="replace")
                    return json.load(resp)
            except urllib.error.HTTPError as err:
                raise RuntimeError(f"{path} returned HTTP {err.code}") from None

        for _ in range(150):
            if host.poll() is not None:
                raise RuntimeError("Isolated web host stopped during startup")
            try:
                api("health")
                break
            except OSError:
                time.sleep(.1)
        else:
            raise RuntimeError("Isolated host failed to start")
        if relay:
            wait_for(lambda: api("relay/status")["relay_health"][0]["connected"],
                     desc="local relay connection for Bot delegation")
        yield api, origin


def registration(api, name, source, cap, *, relay=False):
    scope = dict(node_id=name, os=SYSTEM, allowed_caps=[cap], model_source=source)
    if relay:
        pair = api("relay/pairings", dict(scope, role="worker"))
        assert pair["worker_model_source"] == source
        return pair
    return api("verify/tokens", dict(scope, runner_protocol=2))


def model_worker(pair, env, args):
    if "pairing_url" in pair:
        variables = dict(env, NOLA_VAULT_PATH=str(Path(env["HOME"]) / "worker-vault.json"))
        return service(["worker", "--relay-stdin", *args], variables, pair["pairing_url"])
    tls = pair["tls"]
    return service(["worker", "--host", "https://127.0.0.1:" + str(tls["port"]),
                    "--trust", tls["certificate"], *args], dict(env, NOLA_WORKER_TOKEN=pair["token"]))


def saved_bot(api, name, duty, **options):
    body = dict(name=name, description=duty, enabled=True, mobile_accessible=True,
                permission_profile="allow_all")
    return api("bots", {**body, **options})["bot"]["id"]


def duty(code):
    # The nodes tool exposes only a 160-character description. A main Bot
    # cannot learn the random code by looking up the public directory.
    return ("I provide a duty code when my coordinator asks. My sole task is to reply "
            "with that exact code, no punctuation or explanation. Do not ask questions, "
            "make file requests, or perform any other work. My duty code is " + code)


def verify_ios_assignment(simulator, token, origin, root, run_id):
    """Use only an explicitly selected iOS Simulator and this disposable host."""
    evidence = Path(os.getenv("NOLA_E2E_EVIDENCE_DIR", str(root))).resolve() / "mobile"
    evidence.mkdir(parents=True, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if k not in ("OPENAI_API_KEY", "DEEPSEEK_API_KEY")}
    env.update(TEST_RUNNER_NOLA_REAL_E2E_HOST_URL=origin, TEST_RUNNER_NOLA_REAL_E2E_TOKEN=token,
               TEST_RUNNER_NOLA_REAL_E2E_FIXTURE_DIR=str(root), TEST_RUNNER_NOLA_E2E_ASSIGNED_RUN=run_id,
               TEST_RUNNER_NOLA_MOBILE_VISUAL_AUDIT_DIR=str(evidence))
    subprocess.run([
        "xcodebuild", "test", "-jobs", "1", "-project", "apple/Nola.xcodeproj", "-scheme", "Nola",
        "-configuration", "Test", "-destination", "platform=iOS Simulator,id=" + simulator,
        "-parallel-testing-enabled", "NO", "-collect-test-diagnostics", "never",
        "-testLanguage", "zh-Hans", "-testRegion", "CN",
        "-only-testing:NolaTests/IOSRealHostComplexScenarioTests/testAssignedBotOnPairedDevice",
        "CODE_SIGN_IDENTITY=-",
    ], env=env, check=True)
    for scheme in ("light", "dark"):
        assert (evidence / f"ios_assigned-bot_{scheme}.png").stat().st_size > 0


def verify_android_assignment(avd, token, origin, root, run_id):
    """Fetch the live job with Android's Host client in a disposable overlay."""
    from run_mobile_real_scenario_e2e import android_test_overlay
    apk = Path(__file__).resolve().parents[1] / "apps/android/app/build/outputs/apk"
    out = Path(os.getenv("NOLA_E2E_EVIDENCE_DIR", str(root))).resolve() / "mobile"
    out.mkdir(parents=True, exist_ok=True)
    port = urllib.parse.urlsplit(origin).port
    route = f"tcp:{port}"
    with android_test_overlay(apk, avd, "no", 8) as (adb, owner, stage):
        subprocess.run([*adb, "reverse", route, route], check=True, timeout=15)
        try:
            subprocess.run([*adb, "shell", "cmd", "locale", "set-app-locales", "com.nola",
                            "--user", "0", "--locales", "zh-Hans"], check=True, timeout=15)
            stage("nola-host-e2e-token", token)
            result = subprocess.run([
                *adb, "shell", "am", "instrument", "-w", "-r", "-e", "class",
                "com.nola.RealModelE2EAndroidTest#assignedBotOnPairedDevice",
                "-e", "isolatedUserId", "0", "-e", "isolatedAvdRunId", owner, "-e", "isolatedAvdName", avd,
                "-e", "testHostUrl", origin, "-e", "assignedRun", run_id,
                "com.nola.test/androidx.test.runner.AndroidJUnitRunner",
            ], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180)
            if result.returncode or "OK (1 test)" not in result.stdout:
                detail = result.stdout.replace(token, "<redacted>")
                raise RuntimeError("Android assignment failed\n" + detail[:2400])
            for scheme in ("light", "dark"):
                name = f"android-assigned-bot-{scheme}.png"
                data = subprocess.run([
                    *adb, "exec-out", "run-as", "com.nola", "cat", f"files/e2e-screenshots/{name}",
                ], capture_output=True, timeout=15, check=True).stdout
                assert data.startswith(b"\x89PNG"), name
                (out / name).write_bytes(data)
        finally:
            subprocess.run([*adb, "reverse", "--remove", route], check=True, timeout=15)


def verify_desktop_sharing(root, api, tool):
    """Exercise the native stdin contract and a real, isolated launchd service."""
    env = installation(root / "desktop", connection="desktop-api")
    desktop = Path(env["HOME"])
    node = "desktop-consent"
    with server(env) as (device, _):
        first = saved_bot(device, "Proofreader", duty("PRIVATE-BEFORE"), model_override="desktop-api:" + MODEL)
        second = saved_bot(device, "Reviewer", "Check the result.")
        paused = saved_bot(device, "Paused", "Not available", enabled=False)
    invitation = api("verify/tokens", dict(node_id=node, os=SYSTEM, pairing_method="code_v1",
                                           runner_protocol=2, allowed_caps=["default"], model_source="worker"))
    fingerprint = invitation["tls"]["fingerprint"]
    pair = dict(address=f"127.0.0.1:{invitation['tls']['port']}", code=invitation["code"],
                fingerprint=fingerprint, slots=1, source="worker", tasks="models")

    def manage(action, data=None, *, reject=False):
        args = [NOLA, "worker", action, "--desktop"]
        if data is not None:
            args.append("--stdin")
        result = subprocess.run(args, input=json.dumps(data), text=True, capture_output=True,
                                cwd=desktop, env=env, timeout=35)
        assert all(v not in (result.stdout + result.stderr) for v in
                   ("nola_wrk_", invitation["code"], "PRIVATE-BEFORE", "PRIVATE-AFTER", "desktop-api:"))
        assert (result.returncode != 0) == reject, (action, result.returncode)
        return None if reject else json.loads(result.stdout)

    def expect_directory(ids):
        for _ in range(60):
            entry = tool("nodes")
            if (any(w["node_id"] == node for w in entry["workers"]) and
                    {b["bot_id"] for b in entry["node_bots"] if b["target_node_id"] == node} == ids):
                return
            time.sleep(.25)
        raise RuntimeError("Desktop approved directory did not converge")

    def choice(item):
        return dict(id=item["id"], revision=item["revision"])

    assert not manage("status")["installed"]
    preview = manage("preview", pair)
    assert preview["shared_bots"] == []
    available = {item["id"]: item for item in preview["available_bots"]}
    assert set(available) == {first, second} and paused not in available
    assert available[first]["duty"] == duty("PRIVATE-BEFORE")[:160]
    approved = [choice(available[k]) for k in (first, second)]
    manage("install", dict(pair, share_bots=[dict(approved[0], revision=0)]), reject=True)
    manage("install", dict(pair, share_bots=[dict(approved[0], duty="override")]), reject=True)
    assert not manage("status")["installed"]
    try:
        installed = manage("install", dict(pair, share_bots=approved))
        assert [choice(b) for b in installed["shared_bots"]] == approved
        assert not installed["enabled"]
        unit, = (desktop / "Library/LaunchAgents").glob("com.nola.worker.*.plist")
        assert all(text not in unit.read_text() for text in (first, second, "nola_wrk_"))
        manage("start")
        expect_directory({first, second})
        change = dict(fingerprint=fingerprint, share_bots=approved)
        manage("share", change, reject=True)
        assert "available_bots" not in manage("status")
        assert not manage("stop")["running"]
        assert all(w["node_id"] != node for w in tool("nodes")["workers"]), "stopped service still advertised"
        with server(env) as (device, _):
            assert saved_bot(device, "Proofreader", duty("PRIVATE-AFTER"), id=first,
                             model_override="desktop-api:" + MODEL) == first
        status = manage("status")
        assert [b["id"] for b in status["shared_bots"] if b.get("changed")] == [first]
        manage("share", change, reject=True)
        manage("share", dict(change, fingerprint="0"*64, share_bots=[]), reject=True)
        manage("start")
        expect_directory({second})
        stopped = manage("stop")
        current = choice(next(b for b in stopped["available_bots"] if b["id"] == first))
        assert current != approved[0]
        updated = manage("share", dict(change, share_bots=[current]))
        assert not updated["enabled"] and [choice(b) for b in updated["shared_bots"]] == [current]
        manage("start")
        expect_directory({first})
        manage("stop")
        assert manage("share", dict(change, share_bots=[]))["shared_bots"] == []
        manage("start")
        expect_directory(set())
        manage("stop")
    finally:
        assert not manage("uninstall")["installed"]
        assert api("verify/tokens/" + invitation["record"]["token_id"] + "/revoke", {})["ok"]
    print("PASS desktop opt-in, stale revision and fingerprint checks, restart, reapproval and withdrawal")


def pairing_check(root, simulator=None, desktop=False, relay=False, android_avd=None):
    """Claiming, approval and cancellation have different owners."""
    home = installation(root / "pair-host")
    device = installation(root / "pair-worker")
    node = "review-device"

    def tool(action, expect_error=False, **kwargs):
        message = dict(jsonrpc="2.0", id=1, method="tools/call",
                       params=dict(name="verify_work", arguments=dict(action=action, **kwargs)))
        proc = subprocess.run([NOLA, "--db", home["NOLA_DB_PATH"], "--project", home["NOLA_PROJECT_ROOT"],
                               "mcp-serve"], input=json.dumps(message) + "\n", text=True,
                              capture_output=True, env=home, cwd=home["NOLA_PROJECT_ROOT"], timeout=30)
        assert proc.returncode == 0, action
        result = json.loads(proc.stdout)["result"]
        assert result["isError"] == expect_error, action
        text = result["content"][0]["text"]
        assert len(text.encode()) < 20 * 1024
        return None if expect_error else json.loads(text)

    token = secrets.token_hex(24)
    with server(home, token=token, relay=relay) as (api, origin):
        def register():
            pair = registration(api, node, "host", "review")
            args = ["--cap", "review", "--model-source", "host", "--tasks", "models",
                    "--work-dir", Path(device["HOME"]) / "work", "--once"]
            with model_worker(pair, device, args) as worker:
                assert worker.wait(30) == 0, "worker registration"
            assert any(w["node_id"] == node and w["target_cap"] == "review" for w in tool("nodes")["workers"])
            return pair["record"]["token_id"]

        token_id = register()
        pinned = dict(goal="Return only the reference number.",
                      assignment=dict(kind="role", name="Verifier", target_node_id=node))
        # The only live route is review. A default capability was never
        # published, and the coordinator supplies only the goal and role.
        auto = dict(goal="Check the approved label.", assignment=dict(kind="role", name="Reviewer"))
        tool("dispatch", expect_error=True, checks=[pinned, dict(auto, target_cap="default")])
        before = tool("dispatch", checks=[pinned, auto])
        assert all(j["status"] == "queued" and j["target_cap"] == "review" for j in before["jobs"])
        pin_id = next(j["job_id"] for j in before["jobs"] if j["assignment"].get("target_node_id"))
        assert tool("status", job_id=pin_id)["run_id"] == before["run_id"]
        assert api("verify/tokens/" + token_id + "/revoke", {})["ok"]
        after = tool("status", run_id=before["run_id"])
        assert {j["job_id"] == pin_id: j["status"] for j in after["jobs"]} == {True: "cancelled", False: "queued"}
        assert not tool("nodes")["workers"]
        assert tool("cancel", run_id=before["run_id"])["phase"] == "CANCELLED"
        replacement = register()
        assert token_id != replacement
        assert all(j["status"] == "cancelled" for j in tool("status", job_id=pin_id)["jobs"])
        fresh = tool("dispatch", checks=[pinned])
        assert api("verify/tokens/" + token_id + "/revoke", {})["ok"]
        assert tool("status", run_id=fresh["run_id"])["jobs"][0]["status"] == "queued"
        assert api("verify/tokens/" + replacement + "/revoke", {})["ok"]
        retired = tool("status", run_id=fresh["run_id"])
        assert retired["batch_finished"] and retired["jobs"][0]["status"] == "cancelled"
        print("PASS real TLS registration, scoped revocation, same-name replacement and receipt lookup")

        # A real worker endpoint may receive an older supervisor's final
        # notification after a replacement has registered on the same pairing.
        identity = api("verify/tokens", dict(node_id="restart", os=SYSTEM, allowed_caps=["default"]))
        def heartbeat(**body):
            return api("workers/heartbeat", body, bearer=identity["token"])
        earlier = heartbeat(assignment_protocol=1, task_scope="models", model_source="host")
        current = heartbeat(assignment_protocol=1, task_scope="models", model_source="host")
        assert earlier["heartbeat_id"] != current["heartbeat_id"]
        assert not heartbeat(withdraw_heartbeat=earlier["heartbeat_id"])["withdrawn"]
        assert any(n["node_id"] == "restart" for n in tool("nodes")["workers"])
        assert heartbeat(withdraw_heartbeat=current["heartbeat_id"])["withdrawn"]
        assert not tool("nodes")["workers"]
        # This isolated legacy bearer is not a LAN pairing. Its lifetime is
        # the temporary v2 store. The LAN revoke API is deliberately scoped.
        print("PASS only the latest heartbeat can withdraw an active worker")

        # The initial protocol probe temporarily advertises an empty directory.
        # It must not erase a valid job. Once this device actually pulls with a
        # changed publication the old job must end without running inference.
        publisher = installation(root / "publisher", connection="device-api")
        with server(publisher) as (device_api, _):
            local = saved_bot(device_api, "Analyst", duty("BEFORE"), model_override="device-api:" + MODEL)
        pair = registration(api, node, "worker", "review", relay=relay)
        path = Path(publisher["HOME"])

        def publication(*bot_ids, once=False):
            args = ["--cap", "review", "--model-source", "worker", "--tasks", "models",
                    "--config", path / ".nola/config.json", "--work-dir", path / "work"]
            for bot_id in bot_ids:
                args += ["--share-bot", bot_id]
            if once:
                args.append("--once")
            return model_worker(pair, publisher, args)

        def publish():
            with publication(local, once=True) as worker:
                assert worker.wait(30) == 0, "shared Bot registration"

        publish()
        published, = tool("nodes")["node_bots"]
        assert published["bot_id"] == local
        check = dict(goal="Return the approved account number.", assignment=published["assignment"])
        if android_avd:
            android = tool("dispatch", checks=[check])
            verify_android_assignment(android_avd, token, origin, root, android["run_id"])
            settled = tool("status", run_id=android["run_id"])
            assert settled["phase"] == "CANCELLED" and settled["jobs"][0]["status"] == "cancelled"
            print("PASS Android shared Bot card, designated device, Light/Dark and cancellation")
            publish()  # The discovery heartbeat may have expired while the emulator booted.
        waiting = tool("dispatch", checks=[check])
        assert waiting["jobs"][0]["status"] == "queued"
        if simulator:
            verify_ios_assignment(simulator, token, origin, root, waiting["run_id"])
        with server(publisher) as (device_api, _):
            assert saved_bot(device_api, "Analyst", duty("AFTER"), id=local,
                             model_override="device-api:" + MODEL) == local
        publish()
        assert tool("nodes")["node_bots"] == [published], "the preview must be unchanged"
        stale = tool("status", run_id=waiting["run_id"])
        job = stale["jobs"][0]
        assert stale["batch_finished"] and job["status"] == "failed" and not job.get("claimed_by_node_id")
        print("PASS stale shared Bot rejected without inference even with an identical public preview")

        with server(publisher) as (device_api, _):
            second = saved_bot(device_api, "Other", "Remain available for reviews.")

            def wait_for_directory(worker, expected):
                for _ in range(60):
                    assert worker.poll() is None, "worker stopped during publication"
                    entries = tool("nodes")["node_bots"]
                    if {b["bot_id"] for b in entries} == expected:
                        return
                    time.sleep(.35)
                raise RuntimeError("shared Bot directory did not converge")

            with publication(local, second) as worker:
                wait_for_directory(worker, {local, second})
                assert saved_bot(device_api, "Analyst", duty("AFTER"), id=local, enabled=False) == local
                wait_for_directory(worker, {second})
                tool("dispatch", checks=[check], expect_error=True)
        if relay:
            api("relay/pairings/" + pair["device_id"] + "/revoke", {})
            assert tool("nodes")["node_bots"] == []
            print("PASS encrypted relay publication, lease fencing and removal")
        else:
            assert api("verify/tokens/" + pair["record"]["token_id"] + "/revoke", {})["ok"]
        print("PASS pausing one Bot leaves other shared Bots available on the running worker")
        if desktop:
            verify_desktop_sharing(root, api, tool)


def run(root, key, relay=False, selection_only=False):
    host_env = installation(root / "main", connection="main-api", key=key)
    desk_a = installation(root / "a")
    desk_b = installation(root / "b", connection="device-api", key=key)
    marker_a, marker_b = (prefix + "-" + str(100000 + secrets.randbelow(900000)) for prefix in ("HARBOR", "ISLAND"))
    with server(desk_b) as (device, _):
        island = saved_bot(device, "Island", duty(marker_b), model_override="device-api:" + MODEL)
        hidden = saved_bot(device, "Unlisted", "Do not share this Bot.")

    with ExitStack() as stack:
        api, _ = stack.enter_context(server(host_env, relay=relay))
        captain = saved_bot(api, "Captain", "Coordinate independent tasks on paired devices. "
                            "Give exact results from verified completed receipts only.")
        harbor = saved_bot(api, "Harbor", duty(marker_a), model_override="main-api:" + MODEL)
        paused = saved_bot(api, "Off duty", "Unavailable", enabled=False)
        session = api(f"bots/{captain}/conversations", {})["conversation_id"]
        chat = "chat/conversations/" + session
        workers = []
        for name, source, env in [("desk-a", "host", desk_a), ("desk-b", "worker", desk_b)]:
            pair = registration(api, name, source, "default", relay=relay and source == "worker")
            home = Path(env["HOME"])
            args = ["--tasks", "models", "--model-source", source,
                    "--work-dir", home / "work", "--poll-ms", "250"]
            if source == "worker":
                args += ["--config", home / ".nola/config.json", "--share-bot", island]
            workers.append(stack.enter_context(model_worker(pair, env, args)))
        # A relay can be visible after its protocol probe before it publishes
        # any Bot. Wait for both live routes and the actual scoped publication.
        db = Path(host_env["NOLA_DB_PATH"]).as_uri() + "?mode=ro"
        with closing(sqlite3.connect(db, uri=True)) as catalog:
            for _ in range(250):
                if any(p.poll() is not None for p in workers):
                    raise RuntimeError(f"Worker startup failed with {[p.poll() for p in workers]}")
                nodes = api("verify/nodes")
                routes = {n["node_id"]: n["model_source"] for n in nodes["nodes"] if n["online"]}
                if routes == {"desk-a": "host", "desk-b": "worker"}:
                    (raw,) = catalog.execute(
                        "SELECT json FROM module_records WHERE kind='verify_node' AND id=?", ("desk-b",)
                    ).fetchone()
                    shared = json.loads(raw)["directory"].get("bots")
                    if shared:
                        break
                time.sleep(.1)
            else:
                raise RuntimeError("The two workers and published Bot were not registered")
        assert all(s not in json.dumps(nodes) for s in (key, marker_a, marker_b, hidden))
        # An API projection alone cannot prove that the device kept its private data.
        publication, = shared
        assert set(publication) == {"id", "name", "revision", "duty"}
        assert publication["id"] == island and publication["name"] == "Island"
        assert publication["duty"] == duty(marker_b)[:160]
        assert all(secret not in raw for secret in (key, marker_b, hidden, "device-api:"))
        print("PASS two real workers with independent backends and a minimal shared directory")
        if selection_only:
            return verify_choice(api, captain, session, harbor, island, marker_a, marker_b)

        prompt = ("请你使用已配对设备并行委派同一批 3 项任务。先查看可用的设备和 Bot，自行选择正确的身份和设备。"
                  "第一项交给主机保存的 Harbor，锁定在 desk-a 执行，要求只回复它职责里的 duty code。"
                  "第二项用 desk-b 共享出来的 Bot，只回复它自己职责里的 duty code。"
                  "第三项你自己设一个临时计算角色算 128 + 75，自动匹配任意合适的设备，不要锁定设备。"
                  "三项都是纯文字，不发送文件。等真实回执都完成后，只汇总两个原样的 duty code 和一个计算结果。")
        events = api(chat + "/messages", dict(content=prompt, permission_profile="allow_all"), stream=True)
        history = api(chat + "/messages?window_only=true")
        reports = api("verify/runs?conversation_id=" + session)["runs"]
        if len(reports) != 1:
            flags = [s for s in ("verify_work", "invalid_params", "spawn_gate_rejected", "tool_error",
                                 "tool_search", "permission_denied", "request_user_input") if s in events]
            for message in history.get("messages", []):
                for tc in message.get("toolCalls") or []:
                    if tc.get("name") != "verify_work":
                        continue
                    fields = tc.get("arguments") or {}
                    if isinstance(fields, str):
                        try:
                            fields = json.loads(fields)
                        except ValueError:
                            continue
                    if not isinstance(fields, dict):
                        continue
                    print("Tool", tc.get("status"), fields.get("action"),
                          [(c.get("target_os"), c.get("target_cap"),
                            (c.get("assignment") or {}).get("kind"))
                           for c in fields.get("checks", []) if isinstance(c, dict)])
            raise RuntimeError(f"Expected one real batch, got {len(reports)}. SSE markers: {flags}")
        run, jobs = reports[0]["run"], reports[0]["jobs"]
        print("Receipts", [(j.get("assignment", {}).get("kind"), j["status"],
                            j.get("assignment", {}).get("target_node_id"), j.get("claimed_by_node_id"),
                            j.get("model_source")) for j in jobs])
        print("Verified duty, arithmetic and final response",
              [any(answer in j["summary"] for j in jobs) for answer in (marker_a, marker_b, "203")],
              [any(answer in (m.get("content") or "") for m in history["messages"] if m["role"] == "assistant")
               for answer in (marker_a, marker_b, "203")])
        assert not run.get("snapshot_oid") and not run.get("bundle_path")
        assert run["phase"] == "CODING" and len(jobs) == 3
        assert all(j["status"] == "completed" and j["claimed_by_node_id"] for j in jobs)
        by_kind = {j["assignment"]["kind"]: j for j in jobs}
        assert set(by_kind) == {"bot", "node_bot", "role"}
        for kind, name, bot, node, source, marker in [
            ("bot", "Harbor", harbor, "desk-a", "host", marker_a),
            ("node_bot", "Island", island, "desk-b", "worker", marker_b),
        ]:
            job = by_kind[kind]
            assert job["assignment"] == dict(kind=kind, bot_id=bot, name=name, target_node_id=node)
            assert job["claimed_by_node_id"] == node and job["model_source"] == source
            assert marker in job["summary"]
        role = by_kind["role"]
        assert role["assignment"]["name"] and not role["assignment"].get("target_node_id")
        assert role["claimed_by_node_id"] in ("desk-a", "desk-b") and "203" in role["summary"]
        snapshot = api(chat + "/runtime-snapshot")
        query = urllib.parse.urlencode(dict(expected_host_id=api("web/session")["hostId"], include_tasks=1))
        projected = api(chat + "/progress?" + query)["task_projection"]["tasks"]
        background = {t["id"]: t for t in snapshot["background_tasks"]}
        task_list = {t["id"]: t for t in api(chat + "/tasks")["tasks"]}
        for job in jobs:
            assert projected[job["job_id"]]["display_only"]
            for items in (projected, background, task_list):
                task = items[job["job_id"]]
                for field in ("assignment", "claimed_by_node_id", "model_source"):
                    assert task[field] == job[field], field
        for job in jobs:
            assert "verify_check_number" not in job
            assert not {"lease_id", "claimed_token_id"} & job.keys()
            assert not {"profile", "registration", "mobile", "default_connection"} & job["assignment"].keys()
        for out in (reports, projected, background, task_list):
            assert all(value not in json.dumps(out) for value in (key, hidden, paused, duty(marker_a), duty(marker_b)))
        replies = [m for m in history["messages"] if m["role"] == "assistant"]
        assert replies and all(answer in replies[-1]["content"] for answer in (marker_a, marker_b, "203")), (
            replies[-1].get("status") if replies else "missing", len(replies[-1]["content"]) if replies else 0
        )
        print("PASS saved Bot, published Bot and automatic temporary role, zero Git transfer, "
              "runtime receipts and main Bot final answer")

        verify_choice(api, captain, session, harbor, island, marker_a, marker_b)


def verify_choice(api, captain, session, harbor, island, marker_a, marker_b):
    # A new conversation with neither a tool name, a Bot ID nor a target.
    # Both valid choices must be accepted. A locally fabricated answer fails.
    automatic = api(f"bots/{captain}/conversations", {})["conversation_id"]
    assert automatic != session
    thread = "chat/conversations/" + automatic
    prompt = ("请在已配对的设备上找一位职责是提供 duty code 的子 Bot，向它核实它自己的 duty code。"
              "具体选谁、在哪台设备上执行都由你决定。只委派一次，不传文件。请把它实际返回的 code 原样告诉我。")
    api(thread + "/messages", dict(content=prompt, permission_profile="allow_all"), stream=True)
    report, = api("verify/runs?conversation_id=" + automatic)["runs"]
    selected, = report["jobs"]
    kind = selected["assignment"]["kind"]
    print("Automatic receipt", kind, selected["status"], selected.get("claimed_by_node_id"),
          selected.get("model_source"), "clarification", bool(selected.get("waiting_for_coordinator")),
          "phase", report["run"]["phase"])
    assert kind in ("bot", "node_bot")
    assert selected["status"] == "completed"
    bot, device_id, code = ((harbor, "desk-a", marker_a) if kind == "bot"
                            else (island, "desk-b", marker_b))
    assert selected["assignment"]["bot_id"] == bot
    assert selected["claimed_by_node_id"] == device_id and code in selected["summary"]
    assert not report["run"].get("snapshot_oid") and not report["run"].get("bundle_path")
    history = api(thread + "/messages?window_only=true")
    replies = [m for m in history["messages"] if m["role"] == "assistant"]
    assert replies and code in replies[-1]["content"]
    print("PASS main Bot chose independently, confirmed by one real receipt", kind, device_id)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--relay", action="store_true", help="Use a local encrypted relay for the device Bot")
    parser.add_argument("--selection-only", action="store_true", help="Run only the single autonomous OpenAI assignment")
    parser.add_argument("--openai", action="store_true", help="Allow billable OpenAI requests")
    parser.add_argument("--android-avd", metavar="NAME", help="Show and cancel a real queued task in a disposable AVD")
    parser.add_argument("--ios-simulator", metavar="UDID", help="Also check the live assignment on an iOS Simulator")
    parser.add_argument("--desktop", action="store_true", help="Check the real macOS launchd service with an isolated home")
    args = parser.parse_args()
    if (args.desktop or args.ios_simulator) and SYSTEM != "macos":
        parser.error("Native checks require macOS")
    key = os.environ.pop("OPENAI_API_KEY", "").strip()
    os.environ.pop("DEEPSEEK_API_KEY", None)
    if args.selection_only and (not args.openai or args.desktop or args.ios_simulator or args.android_avd):
        parser.error("--selection-only requires --openai without native UI checks")
    if args.openai and not key:
        parser.error("--openai requires OPENAI_API_KEY")
    if not SYSTEM:
        parser.error("Requires a macOS or Linux worker host")
    with tempfile.TemporaryDirectory(prefix="nola-delegation-") as tmp:
        root = Path(tmp).resolve()
        if not args.selection_only:
            pairing_check(root, args.ios_simulator, args.desktop, args.relay, args.android_avd)
        if args.openai:
            run(root, key, args.relay, args.selection_only)
