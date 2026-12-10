#!/usr/bin/env python3
"""Verify community/nola/manifest.json against official hlb/community.py and run a live
Docker container dry-run exercising the rendered plan + Harbor ATIF-v1.7 validation.
"""

from __future__ import annotations

import http.server
import json
import os
import pathlib
import shlex
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import urllib.request
from typing import Any

NOLA_ROOT = pathlib.Path(__file__).resolve().parents[2]
MANIFEST_DIR = pathlib.Path(__file__).resolve().parent / "community" / "nola"
DEFAULT_HLB_REPO = pathlib.Path(
    os.environ.get(
        "HLB_REPO",
        "/home/gaojc/.gemini/antigravity-cli/brain/7ceb5d22-1aab-4fb2-bb8a-692b422fd1ee/scratch/hlb-repo",
    )
)


class WireCaptureProxy(http.server.BaseHTTPRequestHandler):
    upstream_base: str = ""
    recorded: list[dict[str, Any]] = []
    expected_key: str = ""

    def log_message(self, fmt: str, *args: Any) -> None:
        pass

    def do_POST(self) -> None:
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length)
        payload = json.loads(raw.decode("utf-8"))
        auth = self.headers.get("Authorization", "")
        self.recorded.append(
            {
                "path": self.path,
                "auth_matches": auth == f"Bearer {self.expected_key}",
                "model": payload.get("model"),
                "reasoning_effort": payload.get("reasoning_effort"),
                "thinking": payload.get("thinking"),
                "max_tokens": payload.get("max_tokens"),
                "max_completion_tokens": payload.get("max_completion_tokens"),
                "temperature": payload.get("temperature"),
                "top_p": payload.get("top_p"),
                "n_messages": len(payload.get("messages") or []),
                "has_replayed_reasoning_content": any(
                    isinstance(m, dict)
                    and m.get("role") == "assistant"
                    and bool(m.get("reasoning_content"))
                    for m in (payload.get("messages") or [])
                ),
            }
        )
        # Forward /reasoning-content/v1/chat/completions -> upstream /v1/chat/completions
        fwd_path = self.path.removeprefix("/reasoning-content")
        req_payload = dict(payload)
        # Basalt serves the loaded model regardless of model name; preserve wire capture above.
        req = urllib.request.Request(
            f"{self.upstream_base.rstrip('/')}{fwd_path}",
            data=json.dumps(req_payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=300) as resp:
            self.send_response(resp.status)
            ctype = resp.headers.get("Content-Type", "application/json")
            self.send_header("Content-Type", ctype)
            self.end_headers()
            while True:
                chunk = resp.read(4096)
                if not chunk:
                    break
                self.wfile.write(chunk)
                self.wfile.flush()


class ThreadedServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def verify_schema(hlb_repo: pathlib.Path) -> dict[str, Any]:
    sys.path.insert(0, str(hlb_repo))
    from hlb import community

    manifest = community.load(MANIFEST_DIR)
    problems = community.check_schema(manifest, MANIFEST_DIR)
    errors = [p.message for p in problems if p.level == "error"]
    notes = [p.message for p in problems if p.level != "error"]
    print(f"[schema] errors={len(errors)} notes={len(notes)}")
    for e in errors:
        print(f"  ERROR: {e}")
    for n in notes:
        print(f"  NOTE:  {n}")
    assert not errors, f"hlb schema check failed: {errors}"

    bundled = community.bundle(MANIFEST_DIR)
    cprobs = community.conformity_problems(bundled)
    print(f"[conformity] errors={len(cprobs)}")
    for cp in cprobs:
        print(f"  ERROR: {cp}")
    assert not cprobs, f"hlb conformity check failed: {cprobs}"
    return manifest


def run_live_container_dry_run(
    hlb_repo: pathlib.Path,
    manifest: dict[str, Any],
    binary_path: pathlib.Path,
    upstream_base: str,
    model_id: str,
    effort: str,
    image: str = "alpine:3.23.4",
) -> None:
    sys.path.insert(0, str(hlb_repo))
    from hlb import community

    dummy_key = "hlb-dryrun-dummy-key-12345"
    WireCaptureProxy.upstream_base = upstream_base
    WireCaptureProxy.expected_key = dummy_key
    WireCaptureProxy.recorded = []
    server = ThreadedServer(("127.0.0.1", 0), WireCaptureProxy)
    proxy_port = server.server_address[1]
    t = threading.Thread(target=server.serve_forever, daemon=True)
    t.start()

    try:
        limits = {
            "context_window": 262144,
            "max_output_tokens": 32768,
            "strict_window": False,
            "input_modalities": ["text", "image"],
        }
        plan = community.render(manifest, model_id, effort, limits)
        # Point rendered config at our local capture proxy (same path shape: /reasoning-content/v1)
        for fobj in plan["files"].values():
            if fobj["format"] == "json":
                for conn in fobj["content"]["llm"]["connections"]:
                    conn["endpoint"] = f"http://127.0.0.1:{proxy_port}/reasoning-content/v1"

        with tempfile.TemporaryDirectory(prefix="nola-hlb-dryrun-") as tmp:
            tmp_path = pathlib.Path(tmp)
            ws = tmp_path / "workspace"
            logs = tmp_path / "logs"
            ws.mkdir()
            logs.mkdir()
            (ws / "calc.py").write_text(
                "def fib(n: int) -> int:\n"
                "    if n <= 1:\n"
                "        return n\n"
                "    return fib(n - 1) - fib(n - 2)  # bug: should be +\n"
            )
            (ws / "test_calc.py").write_text(
                "from calc import fib\n"
                "assert [fib(i) for i in range(8)] == [0, 1, 1, 2, 3, 5, 8, 13]\n"
                "print('ALL_TESTS_PASSED')\n"
            )
            instruction = (
                "Fix the bug in calc.py so that `python3 test_calc.py` prints ALL_TESTS_PASSED "
                "and exits 0. Verify by running the test before answering."
            )

            files_sh = community.files_script(plan)
            run_cmd = plan["run"].replace("<task>", shlex.quote(instruction))
            container_script = "\n".join(
                [
                    "set -euo pipefail",
                    f"mkdir -p {plan['install_dir']} /logs/agent",
                    f"cp /bin-src/nola {plan['install_dir']}/nola && chmod +x {plan['install_dir']}/nola",
                    f"echo 'VERSION:' $({plan['version_command']})",
                    f"export {plan['key_env']}={shlex.quote(dummy_key)}",
                    f"(\n{files_sh}\n)",
                    "cd /workspace",
                    run_cmd,
                    "chmod -R a+rwX /logs/agent /workspace 2>/dev/null || true",
                ]
            )
            print(f"[sandbox] Running rendered hlb plan in {image} (model={model_id}, effort={effort})...")
            proc = subprocess.run(
                [
                    "docker",
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "-v",
                    f"{binary_path}:/bin-src/nola:ro",
                    "-v",
                    f"{ws}:/workspace",
                    "-v",
                    f"{logs}:/logs/agent",
                    image,
                    "bash",
                    "-c",
                    container_script,
                ],
                text=True,
                capture_output=True,
                timeout=240,
            )
            print("[sandbox] exit:", proc.returncode)
            if proc.stdout.strip():
                print("[sandbox] stdout:", proc.stdout.strip()[:500])
            if proc.stderr.strip():
                print("[sandbox] stderr:", proc.stderr.strip()[:500])
            assert proc.returncode == 0, f"Container run failed (rc={proc.returncode})"

            # Verify calc.py actually fixed
            test_check = subprocess.run(
                [sys.executable, "-B", str(ws / "test_calc.py")],
                cwd=str(ws),
                text=True,
                capture_output=True,
            )
            assert test_check.returncode == 0 and "ALL_TESTS_PASSED" in test_check.stdout, (
                f"Task verification failed: {test_check.stdout} {test_check.stderr}"
            )
            print("[task] Verification passed: ALL_TESTS_PASSED")

            # Verify wire requests
            print(f"[wire] Captured {len(WireCaptureProxy.recorded)} LLM requests:")
            for idx, r in enumerate(WireCaptureProxy.recorded, 1):
                print(f"  call {idx}: {json.dumps(r)}")
            assert WireCaptureProxy.recorded, "No LLM requests captured!"
            assert all(r["auth_matches"] for r in WireCaptureProxy.recorded), "API key mismatch!"
            assert all(
                r["path"] == "/reasoning-content/v1/chat/completions"
                for r in WireCaptureProxy.recorded
            )
            assert all(r["max_tokens"] == 32768 for r in WireCaptureProxy.recorded)
            assert all(
                r["temperature"] is None and r["top_p"] is None
                for r in WireCaptureProxy.recorded
            )
            if effort != "default":
                assert all(
                    r["reasoning_effort"] == effort for r in WireCaptureProxy.recorded
                )
            else:
                assert all(
                    r["reasoning_effort"] is None for r in WireCaptureProxy.recorded
                )

            # Verify ATIF-v1.7 trajectory via Harbor Pydantic Trajectory.model_validate
            traj_path = logs / "trajectory.json"
            assert traj_path.is_file(), f"Missing {traj_path}"
            traj_data = json.loads(traj_path.read_text())
            harbor_py = pathlib.Path("/home/gaojc/.venvs/harbor/bin/python")
            if harbor_py.exists():
                vproc = subprocess.run(
                    [
                        str(harbor_py),
                        "-c",
                        (
                            "import json, sys; "
                            "from harbor.models.trajectories import Trajectory; "
                            "t = Trajectory.model_validate(json.loads(open(sys.argv[1]).read())); "
                            "print(f'ATIF VALID: schema={t.schema_version} steps={len(t.steps)} "
                            "prompt_tok={t.final_metrics.total_prompt_tokens} "
                            "comp_tok={t.final_metrics.total_completion_tokens} "
                            "cached_tok={t.final_metrics.total_cached_tokens}')"
                        ),
                        str(traj_path),
                    ],
                    text=True,
                    capture_output=True,
                )
                print("[atif]", vproc.stdout.strip() or vproc.stderr.strip())
                assert vproc.returncode == 0, f"Harbor ATIF validation failed: {vproc.stderr}"
            else:
                print(f"[atif] Wrote {traj_path} ({len(traj_data.get('steps', []))} steps)")
    finally:
        server.shutdown()


def main() -> None:
    manifest = verify_schema(DEFAULT_HLB_REPO)
    if "--live" in sys.argv:
        binary = NOLA_ROOT / "dist" / "linux-musl" / "nola"
        upstream = os.environ.get("BASALT_UPSTREAM", "http://127.0.0.1:8088")
        image = os.environ.get("DRY_RUN_IMAGE", "python:3.12-slim-bookworm")
        run_live_container_dry_run(
            DEFAULT_HLB_REPO,
            manifest,
            binary,
            upstream,
            model_id="Qwen/Qwen4-35B-A3B-FP8",
            effort="high",
            image=image,
        )


if __name__ == "__main__":
    main()
