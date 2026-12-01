#!/usr/bin/env python3
"""Open the shared Svelte workbench on an isolated loopback Nola Host."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import webbrowser


def main():
    root = Path(__file__).resolve().parents[3]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-open", action="store_true")
    parser.add_argument("--stop-on-stdin-close", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--binary", type=Path, default=root / "target/debug" / ("nola.exe" if os.name == "nt" else "nola"))
    args = parser.parse_args()
    if not args.binary.is_file():
        parser.error("Build the Host with cargo build --locked -p nola-app --bin nola")
    if not (root / "apps/web/app/static/ui/index.html").is_file():
        parser.error("Build the UI with npm --prefix apps/web/frontend run build")

    with tempfile.TemporaryDirectory(prefix="nola-design-") as directory:
        temp = Path(directory)
        home, data, workspace = (temp / name for name in ("home", "data", "workspace"))
        for path in (home, data, workspace):
            path.mkdir()
        # Pass only process essentials. Neither model credentials nor the user's profile is inherited.
        env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "LANG") if k in os.environ}
        env.update({key: str(home) for key in ("HOME", "USERPROFILE", "XDG_CONFIG_HOME", "APPDATA", "LOCALAPPDATA")})
        env.update(NOLA_DATA_DIR=str(data), NOLA_DB_PATH=str(data / "design.db"), TMPDIR=directory, TEMP=directory, TMP=directory)
        sys.stdout.reconfigure(line_buffering=True)
        process = subprocess.Popen(
            [str(args.binary.resolve()), "web", "--host", "127.0.0.1", "--port", "0",
             "--web-root", str(root / "apps/web"), "--db", str(data / "design.db")],
            cwd=workspace, env=env, stdout=subprocess.PIPE, stderr=sys.stderr,
            text=True, encoding="utf-8", errors="replace",
        )
        if args.stop_on_stdin_close:
            def stop_on_eof():
                sys.stdin.buffer.read()
                if process.poll() is None:
                    process.terminate()
            threading.Thread(target=stop_on_eof, daemon=True).start()
        try:
            for line in process.stdout:
                match = re.search(r"listening on (http://127\.0\.0\.1:[0-9]+)", line)
                if match:
                    url = match.group(1) + "/chat"
                    print(url, flush=True)
                    if not args.no_open:
                        webbrowser.open(url)
            return process.wait()
        except KeyboardInterrupt:
            return 0
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    sys.exit(main())
