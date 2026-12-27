#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Local real-environment coverage of six RFC-002 relay and hybrid transport scenarios.

Spins up 3 real official NATS v2.10 + stateless Auth Callout + Encrypted Blob Store relay nodes
(`r1`, `r2`, `r3`), a real `nola server --relay`, a real `nola-tailcat` helper, a real
`nola worker --relay-stdin`, a standalone static PWA server (simulating Cloudflare Pages),
and real Chrome via CDP (capturing Light & Dark screenshots).
"""

import base64
import hashlib
import http.server
import json
import os
import secrets
import shutil
import socket
import socketserver
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import zlib
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]
NOLA_BIN = ROOT / "target/debug/nola"
RELAY_NODE_BIN = ROOT / "transport/relay/build/nola-relay-node"
TAILCAT_BIN = ROOT / "transport/tailcat/build/nola-tailcat"
NATS_PROD_CONF = ROOT / "transport/relay/deploy/nats-server.conf"
PWA_DIST_DIR = ROOT / "apps/web/app/static/ui"
EVIDENCE_DIR = Path(os.environ.get("NOLA_E2E_EVIDENCE_DIR", ROOT / "build/e2e-evidence")) / "relay"


def isolated_nola_environment(root: Path, db: Path, vault: Path):
    # Keep this fixture on the GUI service PATH. Unrelated CLIs on the user's
    # shell PATH can spawn an updater and write to HOME even after host exit.
    env = {name: value for name, value in os.environ.items()
           if name in ("LANG", "LC_ALL", "TZ", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT")}
    env.update(HOME=str(root), NOLA_HOME=str(root / ".nola"), TMPDIR=str(root),
               NOLA_DB_PATH=str(db), NOLA_VAULT_PATH=str(vault),
               XDG_CONFIG_HOME=str(root / ".config"), XDG_DATA_HOME=str(root / ".local/share"),
               XDG_CACHE_HOME=str(root / ".cache"),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin" if os.name == "posix" else os.environ["PATH"])
    return env


def pick_free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(fn, timeout=15.0, desc="condition"):
    deadline = time.monotonic() + timeout
    last_err = None
    while time.monotonic() < deadline:
        try:
            res = fn()
            if res:
                return res
        except Exception as exc:
            last_err = exc
        time.sleep(0.1)
    raise AssertionError(f"Timed out waiting for {desc} (last_err={last_err})")


def http_json(url: str, body=None, method=None, headers=None, timeout=10.0):
    data = json.dumps(body).encode("utf-8") if body is not None else None
    hdrs = {"Content-Type": "application/json"}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.status, json.loads(resp.read().decode("utf-8"))


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(65536):
            h.update(chunk)
    return h.hexdigest()


# Minimal real RFC 6455 WebSocket client for protocol-level NATS ACL & CSWSH probes
class RawWsClient:
    def __init__(self, host: str, port: int, path: str = "/ws", origin: str | None = None, timeout: float = 5.0):
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        req = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: {host}:{port}\r\n"
            f"Upgrade: websocket\r\n"
            f"Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            f"Sec-WebSocket-Version: 13\r\n"
        )
        if origin is not None:
            req += f"Origin: {origin}\r\n"
        req += "\r\n"
        self.sock.sendall(req.encode("ascii"))
        hdr = b""
        while b"\r\n\r\n" not in hdr:
            ch = self.sock.recv(1)
            if not ch:
                raise ConnectionError("EOF during WS handshake")
            hdr += ch
        status_line = hdr.split(b"\r\n", 1)[0].decode("latin1")
        if "101" not in status_line:
            self.sock.close()
            raise PermissionError(f"WS upgrade rejected: {status_line}")
        self.buf = b""

    def send_bin(self, data: bytes):
        self._send_frame(0x82, data)

    def send_text(self, text: str):
        self._send_frame(0x81, text.encode("utf-8"))

    def _send_frame(self, first_byte: int, data: bytes):
        mask = os.urandom(4)
        length = len(data)
        frame = bytearray([first_byte])
        if length < 126:
            frame.append(0x80 | length)
        elif length <= 65535:
            frame.append(0x80 | 126)
            frame.extend(struct.pack("!H", length))
        else:
            frame.append(0x80 | 127)
            frame.extend(struct.pack("!Q", length))
        frame.extend(mask)
        frame.extend(bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
        self.sock.sendall(bytes(frame))

    def _recv_exact(self, n: int) -> bytes:
        out = bytearray()
        while len(out) < n:
            chunk = self.sock.recv(n - len(out))
            if not chunk:
                raise ConnectionError("EOF")
            out.extend(chunk)
        return bytes(out)

    def recv_frame(self) -> bytes:
        while True:
            hdr = self._recv_exact(2)
            opcode = hdr[0] & 0x0F
            masked = (hdr[1] & 0x80) != 0
            length = hdr[1] & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._recv_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._recv_exact(8))[0]
            mask = self._recv_exact(4) if masked else b""
            payload = self._recv_exact(length) if length else b""
            if masked:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x8:
                raise ConnectionError("WS close")
            if opcode == 0x9:
                self.send_bin(b"")
                continue
            return payload

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


class RelayNodeProcess:
    def __init__(self, name: str, blob_dir: Path, allowed_origins: str, port: int = 0,
                 blob_max_file: int = 67108864, blob_max_total: int = 8589934592, validate_prod_conf: bool = False):
        self.name = name
        self.blob_dir = blob_dir
        self.allowed_origins = allowed_origins
        self.port = port
        self.blob_max_file = blob_max_file
        self.blob_max_total = blob_max_total
        self.validate_prod_conf = validate_prod_conf
        self.proc = None
        self.info = None

    def start(self):
        args = [
            str(RELAY_NODE_BIN),
            "--listen", f"127.0.0.1:{self.port}",
            "--blob-dir", str(self.blob_dir),
            "--blob-max-file", str(self.blob_max_file),
            "--blob-max-total", str(self.blob_max_total),
            "--allowed-origins", self.allowed_origins,
        ]
        if self.validate_prod_conf:
            args += ["--nats-conf", str(NATS_PROD_CONF)]
        self.proc = subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line:
            err = self.proc.stderr.read()
            raise RuntimeError(f"{self.name} failed to start: {err}")
        self.info = json.loads(line)
        self.port = int(self.info["http_base"].rsplit(":", 1)[1])
        return self.info

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)
        self.proc = None


def start_static_pwa_server(dist_dir: Path):
    """Serves built static PWA on a separate origin with zero /api/* backend (simulating Cloudflare Pages)."""
    static_root = dist_dir.parent

    class SpaHandler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(static_root), **kwargs)

        def log_message(self, format, *args):
            pass

        def do_GET(self):
            path_only = self.path.split("?", 1)[0]
            if path_only.startswith("/api/"):
                self.send_response(404)
                self.end_headers()
                self.wfile.write(b"static_pages_has_no_api")
                return
            candidate = static_root / path_only.lstrip("/")
            if not path_only or path_only == "/" or not candidate.is_file():
                self.path = "/ui/index.html"
            return super().do_GET()

    httpd = socketserver.TCPServer(("127.0.0.1", 0), SpaHandler)
    port = httpd.server_address[1]
    t = threading.Thread(target=httpd.serve_forever, daemon=True)
    t.start()
    return httpd, port


def find_chrome() -> str | None:
    for candidate in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        shutil.which("google-chrome"),
        shutil.which("chromium"),
    ]:
        if candidate and Path(candidate).is_file():
            return str(candidate)
    return None


def make_png(width: int, height: int, black: bool) -> bytes:
    """Create a valid RGB PNG (pure black or vivid patterned UI image)."""
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack("!I", len(data)) + tag + data + struct.pack("!I", crc)

    raw = bytearray()
    for y in range(height):
        raw.append(0)
        if black:
            raw.extend(b"\x00" * (width * 3))
        else:
            # Structured UI bands so lossless WebP compresses cleanly while testing >1600px downscale.
            r = (y // 64 * 47) % 256
            g = (y // 128 * 91 + 40) % 256
            b = 180 if (y // 32) % 2 == 0 else 60
            row = bytes([r, g, b]) * width
            raw.extend(row)
    ihdr = struct.pack("!IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=1)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def cdp_eval(ws_url: str, js: str):
    """Minimal CDP Runtime.evaluate over RawWsClient."""
    rest = ws_url.replace("ws://", "")
    hostport, path = rest.split("/", 1)
    host, port = hostport.split(":")
    ws = RawWsClient(host, int(port), "/" + path, timeout=15.0)
    try:
        ws.send_text(json.dumps({
            "id": 1,
            "method": "Runtime.evaluate",
            "params": {"expression": js, "awaitPromise": True, "returnByValue": True},
        }))
        while True:
            msg = json.loads(ws.recv_frame().decode("utf-8"))
            if msg.get("id") == 1:
                if "exceptionDetails" in msg.get("result", {}):
                    raise RuntimeError(f"JS exception: {msg}")
                return msg.get("result", {}).get("result", {}).get("value")
    finally:
        ws.close()


def cdp_screenshot(ws_url: str, out_path: Path):
    rest = ws_url.replace("ws://", "")
    hostport, path = rest.split("/", 1)
    host, port = hostport.split(":")
    ws = RawWsClient(host, int(port), "/" + path, timeout=15.0)
    try:
        ws.send_text(json.dumps({"id": 2, "method": "Page.captureScreenshot", "params": {"format": "png"}}))
        while True:
            msg = json.loads(ws.recv_frame().decode("utf-8"))
            if msg.get("id") == 2:
                b64 = msg["result"]["data"]
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(base64.b64decode(b64))
                return
    finally:
        ws.close()


class CdpSession:
    """Persistent CDP WebSocket session so Emulation overrides survive navigation & screenshots."""
    def __init__(self, ws_url: str, timeout: float = 15.0):
        rest = ws_url.replace("ws://", "")
        hostport, path = rest.split("/", 1)
        host, port = hostport.split(":")
        self.ws = RawWsClient(host, int(port), "/" + path, timeout=timeout)
        self._next_id = 1

    def call(self, method: str, params: dict | None = None):
        req_id = self._next_id
        self._next_id += 1
        self.ws.send_text(json.dumps({"id": req_id, "method": method, "params": params or {}}))
        while True:
            msg = json.loads(self.ws.recv_frame().decode("utf-8"))
            if msg.get("id") == req_id:
                return msg.get("result")

    def eval(self, js: str):
        res = self.call("Runtime.evaluate", {"expression": js, "awaitPromise": True, "returnByValue": True}) or {}
        if "exceptionDetails" in res:
            raise RuntimeError(f"JS exception: {res}")
        return res.get("result", {}).get("value")

    def screenshot(self, out_path: Path):
        res = self.call("Page.captureScreenshot", {"format": "png"})
        b64 = res["data"]
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(base64.b64decode(b64))

    def close(self):
        self.ws.close()


def read_pairing_qr(png: bytes) -> str:
    """Decode the displayed pixels offline. Do not write the unclaimed invitation to disk."""
    try:
        import io
        import zxingcpp
        from PIL import Image
    except ImportError:
        if sys.platform != "darwin":
            raise RuntimeError("Install Pillow and zxing-cpp to decode real QR screenshots") from None
        code = """
import Foundation
import Vision
let data = FileHandle.standardInput.readDataToEndOfFile()
let request = VNDetectBarcodesRequest()
request.symbologies = [.qr]
try VNImageRequestHandler(data: data).perform([request])
guard let matches = request.results, matches.count == 1,
      let payload = matches[0].payloadStringValue else { exit(1) }
print(payload, terminator: "")
"""
        # The invitation travels via stdin only.
        with tempfile.TemporaryDirectory(prefix="nola-vision-") as tmp:
            source = Path(tmp) / "scan.swift"
            source.write_text(code, encoding="utf-8")
            return subprocess.run(["xcrun", "swift", str(source)], input=png, capture_output=True,
                                  check=True).stdout.decode("utf-8")
    with Image.open(io.BytesIO(png)) as image:
        found = zxingcpp.read_barcodes(image, formats=zxingcpp.BarcodeFormat.QRCode)
        assert len(found) == 1 and found[0].valid, "Expected one readable pairing QR on screen"
        return found[0].text


@dataclass(frozen=True, repr=False)
class PhoneInvitation:
    image: Path
    device_id: str
    expires_at_sec: int

    @property
    def number(self) -> str:
        return self.device_id[-6:].upper()


class MobilePairingHost:
    """Real isolated host for native scanner tests. Only the client sees the QR."""

    def __init__(self, workspace: Path, relay_port: int, request, *, direct_port: int, direct_token: str):
        self._direct_port = direct_port
        self._direct_token = direct_token
        self.workspace = workspace
        self.relay_port = relay_port
        self._request = request
        self.host_id = request("/api/web/session")["hostId"]
        self._invitations: list[PhoneInvitation] = []

    def relay_connection_count(self) -> int:
        """Count inbound sockets only on this test's private loopback relay."""
        data = subprocess.run(["lsof", "-nP", f"-iTCP:{self.relay_port}", "-sTCP:ESTABLISHED", "-Fn"],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=10, check=True).stdout
        return sum(line.startswith(b"n") and b"->" in line and
                   line.split(b"->", 1)[0].endswith(f":{self.relay_port}".encode()) for line in data.splitlines())

    def direct_credentials(self) -> tuple[int, str]:
        """Loopback only. Pass to the isolated emulator via stdin, never logs or argv."""
        return self._direct_port, self._direct_token

    def invite(self, label: str, *, worker: bool = False, ttl_seconds: int | None = None) -> PhoneInvitation:
        try:
            import cairosvg
        except (ImportError, OSError):
            raise RuntimeError("Native QR tests require Cairo and CairoSVG") from None
        args = {"role": "mobile", "label": label}
        if worker:
            args = {"role": "worker", "node_id": label, "os": "macos", "allowed_caps": ["default"]}
        if ttl_seconds is not None:
            args["ttl_seconds"] = ttl_seconds
        data = self._request("/api/relay/pairings", args)
        # Never keep credentials in the workspace exported to the phone.
        image = self.workspace.parent / f"invitation-{secrets.token_hex(4)}.png"
        invitation = PhoneInvitation(image, data["device_id"], data["expires_at_sec"])
        self._invitations.append(invitation)
        svg = data["qr_svg"]
        size = int(ElementTree.fromstring(svg).attrib["viewBox"].split()[2]) * 7
        png = cairosvg.svg2png(bytestring=svg.encode(), output_width=size, output_height=size)
        if read_pairing_qr(png) != data["pairing_url"]:
            raise AssertionError("The generated QR does not match the issued invitation")
        with image.open("xb") as out:
            if hasattr(os, "fchmod"):
                os.fchmod(out.fileno(), 0o600)
            out.write(png)
        return invitation

    def bound(self, invitation: PhoneInvitation) -> bool:
        rows = self._request("/api/relay/status")["paired_devices"]
        return any(row["device_id"] == invitation.device_id and row["bound"] for row in rows)

    def revoke(self, invitation: PhoneInvitation):
        if invitation not in self._invitations:
            return
        self._request(f"/api/relay/pairings/{invitation.device_id}/revoke", {})
        invitation.image.unlink(missing_ok=True)
        self._invitations.remove(invitation)

    def close(self):
        for invitation in self._invitations.copy():
            self.revoke(invitation)


@contextmanager
def real_mobile_pairing_host():
    """A desktop and a single loopback relay. Each test forwards only the ports it needs."""
    with tempfile.TemporaryDirectory(prefix="nola-mobile-pair-") as tmp:
        root = Path(tmp)
        workspace = root / ("nola-scan-qa-" + secrets.token_hex(4))
        workspace.mkdir()
        port = pick_free_port()
        origin = f"http://127.0.0.1:{port}"
        node = RelayNodeProcess("r1", root / "blobs", f"{origin},https://app.nola.top")
        server = None
        token = secrets.token_hex(24)
        env = isolated_nola_environment(root, root / "test.db", root / "test-vault.json")
        env["NOLA_WEB_ACCESS_TOKEN"] = token

        def request(path, body=None):
            return http_json(origin + path, body, headers={"Authorization": f"Bearer {token}"})[1]

        try:
            relay = node.start()
            server = subprocess.Popen([
                str(NOLA_BIN), "--db", env["NOLA_DB_PATH"], "--project", str(workspace),
                "web", "--host", "127.0.0.1", "--port", str(port), "--web-root", str(ROOT / "apps/web"),
                "--relay", "--relays", relay["ws_url"],
            ], cwd=root, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            wait_for(lambda: request("/api/health").get("ok"), desc="mobile pairing host")
            wait_for(lambda: request("/api/relay/status")["relay_health"][0]["connected"],
                     desc="local desktop relay connection")
            request("/api/relay/config", {"app_url": origin})
            host = MobilePairingHost(workspace, node.port, request, direct_port=port, direct_token=token)
            try:
                yield host
            finally:
                host.close()
        finally:
            if server and server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait(timeout=3)
            node.stop()


def verify_proxy_receipts(web_origin, auth_headers, app_url):
    """Real daemon and SQLite command journal, with a separate client installation."""
    if os.name != "posix":
        return  # The daemon's Unix socket transport is only available on Unix.
    import sqlite3
    from contextlib import closing

    with tempfile.TemporaryDirectory(prefix="nola-phone-", dir="/tmp") as tmp:
        root = Path(tmp)
        sock, db = root / "d.sock", root / "client.db"
        env = isolated_nola_environment(root, db, root / "vault.json")
        process = subprocess.Popen(
            [str(NOLA_BIN), "--db", str(db), "--project", tmp, "daemon", "--socket", str(sock)],
            cwd=tmp, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

        def command(name, request_id, **args):
            envelope = {"protocol_version": 1, "client_id": "pairing-check", "request_id": request_id,
                        "command": {"type": name, "arguments": args}}
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(20)
                client.connect(str(sock))
                client.sendall(json.dumps(envelope).encode() + b"\n")
                with client.makefile("rb") as reader:
                    result = json.loads(reader.readline())
                assert result["request_id"] == request_id
                return result

        invitation = None
        try:
            wait_for(lambda: sock.exists() and command("health", "ready")["result"]["ok"], desc="relay client daemon")
            _, invitation = http_json(f"{web_origin}/api/relay/pairings",
                                      body={"role": "mobile", "app_url": app_url}, headers=auth_headers)
            url = invitation["pairing_url"]

            def start():
                return command("relay_client_start", "open-mobile", pairing_url=url)

            receipt = start()
            assert receipt["status"] == "committed"
            info = receipt["result"]
            _, me = http_json(info["local_origin"] + "/api/mobile/me",
                              headers={"Authorization": "Bearer " + info["local_access_token"]})
            assert me["authenticated"] and me["hostId"] == http_json(
                web_origin + "/api/web/session", headers=auth_headers)[1]["hostId"]
            # A mobile SSE caller may receive a regular JSON reply (including error paths).
            _, fallback = http_json(info["local_origin"] + "/api/mobile/me", timeout=4,
                                    headers={"Authorization": "Bearer " + info["local_access_token"],
                                             "Accept": "text/event-stream"})
            assert fallback["authenticated"] and fallback["hostId"] == me["hostId"]
            for accept in ("application/json", "text/event-stream"):
                _, encrypted = http_json(info["local_origin"] + "/api/mobile/me", timeout=4, headers={
                    "Authorization": "Bearer " + info["local_access_token"],
                    "X-Nola-Mobile-Crypto": "aes-gcm-v1", "Accept": accept,
                })
                assert encrypted["type"] == "encrypted" and "hostId" not in encrypted
            print("[PASS] Regular and encrypted fallback responses preserved for mobile SSE clients")
            mobile_headers = {"Authorization": "Bearer " + info["local_access_token"]}
            _, chat = http_json(info["local_origin"] + "/api/mobile/chat/conversations",
                                body={"title": "Relay phone check"}, headers=mobile_headers)
            conversation = chat.get("id") or chat.get("conversation_id") or chat["conversation"]["id"]
            url_events = (info["local_origin"] + "/api/mobile/chat/conversations/" + conversation
                          + "/tasks/events?afterCursor=0&oneshot=1")
            for encrypted_stream in (False, True):
                headers = {**mobile_headers, "Accept": "text/event-stream"}
                if encrypted_stream:
                    headers["X-Nola-Mobile-Crypto"] = "aes-gcm-v1"
                with urllib.request.urlopen(urllib.request.Request(url_events, headers=headers), timeout=8) as response:
                    assert response.headers.get_content_type() == "text/event-stream"
                    body = response.read().decode()
                assert "data: [DONE]" in body
                payload, = [json.loads(line[6:]) for line in body.splitlines()
                            if line.startswith("data: ") and line != "data: [DONE]"]
                if encrypted_stream:
                    assert payload["type"] == "encrypted" and conversation not in body
                else:
                    assert payload["conversationId"] == conversation
            print("[PASS] Paired phone created a real chat and received plain and encrypted task snapshots")
            if start() != receipt:
                raise AssertionError("A live relay command must resolve to the same local proxy")
            with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
                raw, = conn.execute("SELECT value_json FROM kv WHERE key=?", ("cmd_receipt:open-mobile",)).fetchone()
            if any(value in raw for value in (url, info["local_access_token"], info["local_origin"])):
                raise AssertionError("Saved command receipt included an invitation or proxy credential")
            closed = command("relay_client_stop", "close-mobile", tunnel_id=info["tunnel_id"])
            assert closed["status"] == "committed" and closed["result"]["stopped"]
            retry = start()
            assert retry["status"] == "rejected" and "result" not in retry
            print("[PASS] Live daemon receipt, redacted SQLite record, no tunnel resurrection after closing")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)
            if invitation:
                http_json(f"{web_origin}/api/relay/pairings/{invitation['device_id']}/revoke",
                          body={}, headers=auth_headers)


def verify_qr_workflow(cdp_port, web_origin, pwa_origin, web_token):
    headers = {"Authorization": f"Bearer {web_token}"}

    def state():
        return http_json(f"{web_origin}/api/relay/status", headers=headers)[1]

    def tab():
        _, target = http_json(f"http://127.0.0.1:{cdp_port}/json/new?about:blank", method="PUT")
        session = CdpSession(target["webSocketDebuggerUrl"])
        session.call("Page.enable")
        return session

    def rendered(client, selector, description):
        wait_for(lambda: client.eval(f"!!document.querySelector({json.dumps(selector)})"),
                 timeout=30.0, desc=description)

    def theme(client, name):
        client.eval(f"document.documentElement.dataset.appearance = '{name}'")
        client.eval("document.fonts.ready.then(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r(true)))))")

    http_json(f"{web_origin}/api/relay/config", body={"app_url": pwa_origin}, headers=headers)
    before = {row["device_id"] for row in state()["paired_devices"]}
    host = tab()
    client = None
    try:
        host.call("Page.navigate", {"url": web_origin + "/api/health"})
        wait_for(lambda: host.eval("location.pathname === '/api/health' && document.readyState === 'complete'"),
                 desc="host origin")
        login = host.eval(
            f"fetch('/api/web/login', {{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{token:{json.dumps(web_token)}}})}}).then(r=>r.status)"
        )
        assert login == 200, "Test browser could not sign in"
        host.eval("localStorage.setItem('nola.web.locale', 'zh-Hans')")
        host.call("Page.navigate", {"url": web_origin + "/connections"})
        rendered(host, "[data-testid=create-mobile]:enabled", "ready to generate a mobile invitation")
        host.eval("document.querySelector('[data-testid=create-mobile]').click()")
        rendered(host, "[data-testid=mobile-invite] img", "phone invitation")
        rendered(host, "[data-copy=mobile-link]:enabled", "a ready relay before sharing a pairing link")
        host.eval("document.querySelector('[data-testid=mobile-invite] img').decode().then(() => true)")
        added = [row for row in state()["paired_devices"] if row["device_id"] not in before]
        assert len(added) == 1 and added[0]["role"] == "mobile" and not added[0]["bound"]
        device_id = added[0]["device_id"]
        urls = []
        for name in ("light", "dark"):
            theme(host, name)
            host.eval("document.querySelector('[data-testid=mobile-invite] img').scrollIntoView({block:'center',behavior:'instant'})")
            image = host.call("Page.captureScreenshot", {"format": "png"})
            urls.append(read_pairing_qr(base64.b64decode(image["data"])))
        assert urls[0] == urls[1] and urls[0].startswith(pwa_origin + "/#v="), "Unexpected screen QR payload"

        # A second browser tab uses the actual decoded QR. The static site has no API.
        client = tab()
        client.call("Emulation.setDeviceMetricsOverride", {
            "width": 390, "height": 844, "deviceScaleFactor": 2, "mobile": True,
        })
        # A corrupted or wrong-kind link never gets a connect button, binds the
        # device, or persists its fragment. A review can be cancelled and retried.
        for bad in (urls[0] + "&v=1", urls[0] + "&wt=unexpected"):
            client.call("Page.navigate", {"url": bad})
            rendered(client, '[data-testid=invitation-review] [role=alert]', "reject a malformed invitation")
            assert client.eval("!location.hash && !sessionStorage.getItem('nola.relay.session.v1')"
                               " && !document.querySelector('[data-testid=confirm-invitation]')")
            client.call("Page.navigate", {"url": "about:blank"})
            wait_for(lambda: client.eval("location.href === 'about:blank'"), desc="clear the rejected invitation")

        client.call("Page.navigate", {"url": urls[0]})
        rendered(client, '[data-testid=cancel-invitation]', "allow cancellation before pairing")
        client.eval("document.querySelector('[data-testid=cancel-invitation]').click()")
        rendered(client, '[data-testid=invitation-review] h1[role=status]', "cancel invite")
        assert client.eval("!location.hash && !sessionStorage.getItem('nola.relay.session.v1')"
                           " && !document.querySelector('[data-testid=invitation-id], [data-testid=restore-connection]')")
        assert not any(d["device_id"] == device_id and d["bound"] for d in state()["paired_devices"])
        # Re-opening the very same invite can be a same-document hash change.
        client.call("Page.navigate", {"url": urls[0]})
        wait_for(lambda: client.eval("location.hash === '' && !!document.body && document.body.innerText.length > 10"),
                 timeout=30, desc="PWA fragment scrubbed and rendered")
        rendered(client, '[data-testid=confirm-invitation]', "review invite without establishing a connection")
        assert client.eval("document.querySelector('[data-testid=invitation-id]').innerText").endswith(device_id[-6:].upper())
        assert host.eval("document.querySelector('[data-testid=invitation-number]').innerText").endswith(device_id[-6:].upper())
        assert client.eval("!sessionStorage.getItem('nola.relay.session.v1')")
        for name in ("light", "dark"):
            theme(client, name)
            client.screenshot(EVIDENCE_DIR / f"relay_review_{name}.png")
        assert not any(d["device_id"] == device_id and d["bound"] for d in state()["paired_devices"])
        client.eval("document.querySelector('[data-testid=confirm-invitation]').click()")
        wait_for(lambda: client.eval("!document.querySelector('[data-testid=invitation-review]') && !!sessionStorage.getItem('nola.relay.session.v1')"),
                 timeout=24.0, desc="verified relay session")
        wait_for(lambda: any(d["device_id"] == device_id and d["bound"] for d in state()["paired_devices"]),
                 timeout=30, desc="host receipt for the scanned device")
        client.eval("localStorage.setItem('nola.web.locale', 'zh-Hans')")

        # Scan a different, real invitation in this same paired tab. Cancelling
        # and refreshing may neither bind the new device nor auto-open the old one.
        _, extra = http_json(f"{web_origin}/api/relay/pairings", headers=headers,
                             body={"role": "mobile", "ttl_seconds": 300, "auto_enable": False})
        extra_id = extra["device_id"]
        original_saved = ("JSON.parse(sessionStorage.getItem('nola.relay.session.v1'))?.deviceId === "
                          + json.dumps(device_id))
        try:
            client.call("Page.navigate", {"url": extra["pairing_url"]})
            rendered(client, "[data-testid=cancel-invitation]", "review the second invitation in the same tab")
            assert client.eval("document.querySelector('[data-testid=invitation-id]').innerText").endswith(extra_id[-6:].upper())
            assert client.eval("!location.hash && " + original_saved)
            client.eval("document.querySelector('[data-testid=cancel-invitation]').click()")
            rendered(client, "[data-testid=restore-connection]:enabled", "offer return to the previous pairing")
            old_document = client.eval("performance.timeOrigin")
            client.call("Page.reload")
            wait_for(lambda: client.eval(f"performance.timeOrigin !== {old_document} && "
                                         "!!document.querySelector('[data-testid=restore-connection]:enabled')"),
                     desc="still waiting for an explicit return after reload")
            assert client.eval("!location.hash && !document.querySelector('[data-testid=confirm-invitation]') && " + original_saved)
            assert client.eval("document.querySelector('[data-testid=restore-connection]').innerText").endswith(device_id[-6:].upper())
            for name in ("light", "dark"):
                theme(client, name)
                client.screenshot(EVIDENCE_DIR / f"relay_restore_{name}.png")
            client.eval("document.querySelector('[data-testid=restore-connection]').click()")
            wait_for(lambda: client.eval("!document.querySelector('[data-testid=invitation-review]') && "
                                         "!history.state?.nolaRelayReview && " + original_saved),
                     timeout=24, desc="verified original pairing after cancelling a different invitation")
            bound = {d["device_id"]: d["bound"] for d in state()["paired_devices"]}
            assert bound[device_id] and not bound[extra_id]
        finally:
            http_json(f"{web_origin}/api/relay/pairings/{extra_id}/revoke", body={}, headers=headers)
        print("[PASS] Cancelling a second invitation preserves the first pairing until explicit return")

        # Control a real chat through the browser, then read the same draft
        # directly from the issuing desktop's canonical Core snapshot.
        def host_chat_ids():
            rows = http_json(f"{web_origin}/api/chat/conversations", headers=headers)[1]["conversations"]
            return {row["id"] for row in rows}

        existing_ids = host_chat_ids()
        client.call("Page.navigate", {"url": pwa_origin + "/chat?new=1"})
        rendered(client, "#chat-composer:enabled", "remote chat composer")
        rendered(client, "#chat-sidebar-panel button.new-conversation:enabled", "remote new conversation")
        client.eval("document.querySelector('#chat-sidebar-panel button.new-conversation').click()")
        wait_for(lambda: client.eval("!!new URL(location.href).searchParams.get('conversation')"
                                     " && !!document.querySelector('#chat-composer:enabled')"),
                 timeout=20, desc="remote chat selection")
        conversation = client.eval("new URL(location.href).searchParams.get('conversation')")
        assert conversation and host_chat_ids() - existing_ids == {conversation}
        client.eval("document.querySelector('#chat-composer').focus()")
        draft = "电脑工作区配对验证 · " + secrets.token_hex(3)
        client.call("Input.insertText", {"text": draft})
        snapshot = f"{web_origin}/api/chat/conversations/{conversation}/runtime-snapshot"
        wait_for(lambda: http_json(snapshot, headers=headers)[1]["control"]["draft_text"] == draft,
                 timeout=15, desc="the phone's draft on the issuing computer")
        print("[PASS] Browser pairing created a desktop chat and synchronized its draft")
        client.call("Page.navigate", {"url": pwa_origin + "/connections"})
        rendered(client, "[data-testid=current-connection] code", "authenticated PWA after reload")
        actual = client.eval("document.querySelector('[data-testid=current-connection] code').textContent")
        expected = http_json(f"{web_origin}/api/web/session", headers=headers)[1]["hostId"]
        assert actual == expected, "the scanned link must lead to the issuing host"
        assert client.eval("!location.hash && !document.querySelector('[data-testid=create-mobile]')")
        entry = "[data-testid=connection-computer-chats]"
        rendered(client, entry, "computer chats on the paired phone")
        assert client.eval("""(() => {
            const button = document.querySelector('[data-testid=connection-computer-chats]');
            const rect = button.getBoundingClientRect();
            const bottom = document.querySelector('.mobile-primary-navigation').getBoundingClientRect().top;
            return !!document.querySelector('[data-mobile-root=connections][aria-current=page]') &&
                !!document.querySelector('[data-mobile-section=computer][aria-current=page]') &&
                rect.height >= 44 && rect.top >= 0 && rect.bottom <= bottom &&
                button.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
        })()"""), "Computer chats must be reachable on the paired phone without scrolling"
        # Use the phone's own appearance button so that the preference, icon
        # and CSS palette change together. Check the card on the first paint
        # as well as at rest. Its press feedback used to fade across themes.
        for name in ("light", "dark"):
            assert client.eval("""(async requested => {
                const root = document.documentElement;
                const toggle = document.querySelector('[data-testid=mobile-appearance]');
                const entry = document.querySelector('[data-testid=connection-computer-chats]');
                if (!toggle || !entry) return false;
                const frame = () => new Promise(r => requestAnimationFrame(r));
                for (let i = 0; i < 2; ++i) {
                    toggle.click();
                    await frame();
                    if (getComputedStyle(root).colorScheme === requested) break;
                }
                const palette = () => {
                    const style = getComputedStyle(entry);
                    return [style.backgroundColor, style.color].join('/');
                };
                const firstPaint = palette();
                await Promise.allSettled(document.getAnimations().filter(animation =>
                    animation instanceof CSSTransition).map(animation => animation.finished));
                await frame();
                return root.dataset.appearance === requested && firstPaint === palette();
            })(""" + json.dumps(name) + ")"), "Connection colors must switch together"
            client.screenshot(EVIDENCE_DIR / f"relay_pwa_{name}.png")

        # This runs on the already paired, API-less PWA. Check the issuing
        # computer's lease independently, without reading any browser key.
        handoff = f"{web_origin}/api/chat/conversations/{conversation}/handoff"
        def taken():
            status, value = http_json(handoff, headers=headers)
            assert status == 200 and value["conversation_id"] == conversation
            return value["active"]

        client.call("Page.bringToFront")
        wait_for(lambda: client.eval("!document.hidden"), desc="phone visible during handoff")
        # Exercise both phone entry points in the same relay session. The
        # second acquisition also overlaps reads from the freshly opened list.
        for launcher in (entry, ".page-list [data-testid=computer-chats]"):
            client.eval(f"document.querySelector({json.dumps(launcher)}).click()")
            row = f'[data-testid=handoff-picker][open] [data-handoff-id={json.dumps(conversation)}]:enabled'
            rendered(client, row, "paired phone can choose the actual computer chat")
            client.eval(f"document.querySelector({json.dumps(row)}).click()")
            rendered(client, "[data-testid=handoff-review]", "explicit handoff confirmation")
            assert not taken(), "Review alone must not lock the issuing computer"
            client.eval("""(() => {
                const lock = '.topbar-lock, [data-testid=handoff-lock]';
                window.__unexpectedHandoffLock = false;
                window.__handoffMonitor = new MutationObserver(() => {
                    if (document.querySelector(lock)) window.__unexpectedHandoffLock = true;
                });
                window.__handoffMonitor.observe(document.body, { childList: true, subtree: true });
                document.querySelector('[data-testid=handoff-picker] footer .primary').click();
            })()""")
            release = "[data-testid=handoff-action][aria-pressed=true]:enabled"
            try:
                rendered(client, release, "phone holds the requested conversation")
            except AssertionError:
                # Only public UI state and booleans. Never dump the URL, transport
                # requests, session storage, response payloads or conversation.
                state = client.eval("""(() => {
                    const has = selector => !!document.querySelector(selector);
                    const picker = document.querySelector('[data-testid=handoff-picker][open]');
                    const button = document.querySelector('[data-testid=handoff-action]');
                    return {
                        hidden: document.hidden, chat: location.pathname === '/chat',
                        selected: new URL(location.href).searchParams.has('conversation'),
                        picker: !!picker, busy: picker?.getAttribute('aria-busy') === 'true',
                        review: has('[data-testid=handoff-review]'), alert: has('[role=alert]'),
                        locked: has('[data-testid=handoff-lock]'), loading: has('[data-testid=handoff-loading]'),
                        composer: has('#chat-composer:enabled'),
                        toolbar: !!button, pressed: button?.getAttribute('aria-pressed') === 'true',
                        enabled: !!button && !button.disabled,
                        safe: !location.hash && !!picker &&
                            !has('[data-testid=invitation-review], input[type=password], img, canvas') &&
                            !/(?:https?:|nola[-:]|token|bearer|[A-Za-z0-9_+-]{36,})/i.test(document.body.innerText),
                    };
                })()""")
                state["host_active"] = taken()
                if state.pop("safe", False):
                    client.screenshot(EVIDENCE_DIR / "relay_pwa_handoff_error.png")
                print("[FAIL] Phone handoff state", json.dumps(state, sort_keys=True))
                raise
            wait_for(lambda: client.eval("document.querySelector('#chat-composer')?.value") == draft,
                     timeout=15, desc="existing Core draft restored through the phone lease")
            assert client.eval("window.__handoffMonitor.disconnect(); !window.__unexpectedHandoffLock"), (
                "Restoring the owner's draft must not show another device's lock"
            )
            assert taken(), "The issuing computer must see the phone's lease"
            client.eval(f"document.querySelector({json.dumps(release)}).click()")
            rendered(client, ".page-list [data-testid=computer-chats]", "return to the phone chat list")
            wait_for(lambda: not taken(), timeout=15, desc="lease returned to the issuing computer")
        client.eval("document.querySelector('[data-mobile-root=connections]').click()")
        rendered(client, "[data-testid=current-connection] button.danger", "return to the paired connection")
        print("[PASS] Paired phone could select, confirm and return the issuing computer's chat")

        client.eval("document.querySelector('[data-testid=current-connection] button.danger').click()")
        rendered(client, '[data-testid=invitation-review] h1[role=status]', "close relay session")
        assert client.eval("!location.hash && !sessionStorage.getItem('nola.relay.session.v1')")
        host.call("Page.bringToFront")
        rendered(host, "[data-testid=mobile-invite] .success", "pairing receipt in the Connections page")
        assert host.eval("!document.querySelector('[data-testid=mobile-invite] img, [data-copy=mobile-link]')")
        for name in ("light", "dark"):
            theme(host, name)
            host.screenshot(EVIDENCE_DIR / f"relay_settings_{name}.png")
        def device_row(target_id):
            return ("Array.from(document.querySelectorAll('.records li')).find(row=>row.innerText.includes("
                    + json.dumps(target_id[-6:].upper()) + "))")

        def revoke(page, target_id, expected):
            row = device_row(target_id)
            wait_for(lambda: page.eval(f"!!{row}"), desc="target device in the host window")
            page.eval(f"{row}.querySelector('button').click()")
            rendered(page, "dialog[open] .confirmation .danger", "confirm device revocation")
            page.eval("document.querySelector('dialog[open] .confirmation .danger').click()")
            wait_for(lambda: {d["device_id"] for d in state()["paired_devices"]} == expected,
                     desc="only the selected device revoked")
            wait_for(lambda: page.eval(f"!{row}"), desc="revoked device removed in that window")

        # A sibling invitation must not consume the receipt for the phone we scanned.
        other = tab()
        try:
            other.call("Page.navigate", {"url": web_origin + "/connections"})
            rendered(other, "[data-testid=create-mobile]:enabled", "second host window")
            other.eval("document.querySelector('[data-testid=create-mobile]').click()")
            rendered(other, "[data-testid=pending-mobile]", "second invitation created by the other window")
            sibling_id, = {row["device_id"] for row in state()["paired_devices"]} - before - {device_id}
            host.call("Page.bringToFront")
            revoke(host, sibling_id, before | {device_id})
            rendered(host, "[data-testid=mobile-invite] .success", "original receipt after unrelated revocation")
            # Revoke the paired phone in the other window. The first window must
            # reconcile both the device row and its success banner on return.
            other.call("Page.bringToFront")
            revoke(other, device_id, before)
            host.call("Page.bringToFront")
            wait_for(lambda: host.eval(f"!{device_row(device_id)} && "
                                      "!document.querySelector('[data-testid=mobile-invite] .success') && "
                                      "!!document.querySelector('[data-testid=create-mobile]:enabled')"),
                     desc="pairing receipt reconciled with another window")
            print("[PASS] Device-specific receipts and revocation across two Connections windows")
        finally:
            other.close()
    finally:
        if client:
            client.close()
        host.close()


def main():
    assert NOLA_BIN.is_file(), f"Missing {NOLA_BIN}; run cargo build --locked -p nola-app --bin nola"
    assert RELAY_NODE_BIN.is_file(), f"Missing {RELAY_NODE_BIN}; run ./transport/relay/build-relay.sh"
    assert TAILCAT_BIN.is_file(), f"Missing {TAILCAT_BIN}; run ./transport/tailcat/build-helper.sh"
    assert PWA_DIST_DIR.is_dir(), f"Missing {PWA_DIST_DIR}; run npm --prefix apps/web/frontend run build"

    EVIDENCE_DIR.mkdir(parents=True, exist_ok=True)
    tailcat_sha = sha256_file(TAILCAT_BIN)

    with tempfile.TemporaryDirectory(prefix="nola-rfc002-e2e-") as tmp:
        root = Path(tmp)
        env = isolated_nola_environment(root, root / "client.db", root / "client-vault.json")
        web_token = secrets.token_hex(24)
        env["NOLA_WEB_ACCESS_TOKEN"] = web_token

        # 1. Start standalone static PWA server (simulating Cloudflare Pages app.nola.top).
        pwa_httpd, pwa_port = start_static_pwa_server(PWA_DIST_DIR)
        pwa_origin = f"http://127.0.0.1:{pwa_port}"
        allowed_origins = f"https://app.nola.top,{pwa_origin}"

        # 2. Start 3 REAL official NATS v2.10 + Auth Callout + Blob Store relay nodes (r1, r2, r3).
        r1 = RelayNodeProcess("r1", root / "r1", allowed_origins, blob_max_file=2 * 1024 * 1024, blob_max_total=3 * 1024 * 1024, validate_prod_conf=True)
        r2 = RelayNodeProcess("r2", root / "r2", allowed_origins)
        r3 = RelayNodeProcess("r3", root / "r3", allowed_origins)

        desktop = None
        tunnel1 = None
        tunnel2 = None
        worker_proc = None
        chrome = None
        try:
            r1_info = r1.start()
            r2_info = r2.start()
            r3_info = r3.start()
            relays_csv = f"{r1_info['ws_url']},{r2_info['ws_url']},{r3_info['ws_url']}"
            print(f"[E2E] Started 3 real NATS v2.10 relays: {relays_csv}")

            # Prepare real Git repo for Worker DoD #4 (including test PNG fixtures inside repo so macOS Seatbelt allows reading them)
            repo = root / "repo"
            repo.mkdir()
            (repo / "hello.txt").write_text("hello-rfc002\n", encoding="utf-8")
            (repo / "payload.bin").write_bytes(os.urandom(180 * 1024))
            black_png = make_png(640, 480, black=True)
            vivid_png = make_png(1800, 1000, black=False)
            assert len(vivid_png) > 4096
            (repo / "black_src.png").write_bytes(black_png)
            (repo / "vivid_src.png").write_bytes(vivid_png)
            for gargs in (
                ["init", "-q"],
                ["add", "hello.txt", "payload.bin", "black_src.png", "vivid_src.png"],
                ["-c", "user.name=NolaE2E", "-c", "user.email=e2e@nola.local", "commit", "-qm", "init"],
            ):
                subprocess.run(["git", *gargs], cwd=repo, env=env, check=True)

            # 3. Start REAL Desktop `nola server --relay` connected concurrently to [r1, r2, r3].
            web_port = pick_free_port()
            web_origin = f"http://127.0.0.1:{web_port}"
            desktop_env = dict(env)
            desktop_env["NOLA_DB_PATH"] = str(root / "nola.db")
            desktop_env["NOLA_VAULT_PATH"] = str(root / "host-vault.json")
            desktop_env["NOLA_TAILCAT_HELPER"] = str(TAILCAT_BIN)
            desktop = subprocess.Popen(
                [
                    str(NOLA_BIN), "--db", str(root / "nola.db"), "--project", str(repo),
                    "web", "--host", "127.0.0.1", "--port", str(web_port),
                    "--web-root", str(ROOT / "apps/web"),
                    "--relay", "--relays", relays_csv,
                    "--tailcat-helper", str(TAILCAT_BIN), "--tailcat-helper-sha256", tailcat_sha,
                ],
                cwd=root, env=desktop_env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
            )
            auth_hdr = {"Authorization": f"Bearer {web_token}"}
            wait_for(lambda: http_json(f"{web_origin}/api/health", headers=auth_hdr)[0] == 200, desc="nola web health")

            # Wait until Desktop is concurrently connected to ALL 3 relays (r1, r2, r3).
            def all_three_connected():
                _, st = http_json(f"{web_origin}/api/relay/status", headers=auth_hdr)
                health = st.get("relay_health", [])
                return len(health) == 3 and all(h.get("connected") for h in health)

            wait_for(all_three_connected, timeout=15.0, desc="desktop 3-way multi-homed relay connections")
            _, status = http_json(f"{web_origin}/api/relay/status", headers=auth_hdr)
            room_id = status["room_id"]
            assert len(room_id) == 52, f"unexpected room_id {room_id}"
            print(f"[E2E] Desktop concurrently connected to r1, r2, r3 (room_id={room_id})")

            # =========================================================================
            # DoD 1: Asymmetric Split-Brain Prevention (Desktop on r1/r2/r3, Mobile r1 blocked -> converges on r2)
            # =========================================================================
            _, mob_pair = http_json(
                f"{web_origin}/api/relay/pairings",
                body={"role": "mobile", "label": "e2e-mobile-split", "app_url": pwa_origin},
                method="POST", headers=auth_hdr,
            )
            assert mob_pair["qr_svg"] and "<svg" in mob_pair["qr_svg"]
            dead_port = pick_free_port()
            asymmetric_relays_b64 = base64.urlsafe_b64encode(
                f"ws://127.0.0.1:{dead_port}/ws,{r2_info['ws_url']},{r3_info['ws_url']}".encode()
            ).decode().rstrip("=")
            base_url, frag = mob_pair["pairing_url"].split("#", 1)
            frag_parts = [p for p in frag.split("&") if not p.startswith("relays=")]
            frag_parts.append(f"relays={asymmetric_relays_b64}")
            asym_url = base_url + "#" + "&".join(frag_parts)

            def start_phone(url, phone_env):
                process = subprocess.Popen(
                    [str(NOLA_BIN), "relay", "connect", "--stdin", "--json"],
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=phone_env,
                )
                try:
                    process.stdin.write(url + "\n")
                    process.stdin.close()
                    info = json.loads(process.stdout.readline())
                    assert info["local_origin"].startswith("http://127.0.0.1:") and info["local_access_token"]
                    return process, info
                except BaseException:
                    process.terminate()
                    process.wait(timeout=5)
                    raise

            t0 = time.monotonic()
            tunnel1, t1_info = start_phone(asym_url, env)
            elapsed = time.monotonic() - t0
            assert t1_info["active_relay"] == r2_info["ws_url"], "expected r2 after first relay failed"
            assert elapsed < 5.0, f"failover took {elapsed:.2f}s (>= 5s)"

            t1_hdr = {"Authorization": f"Bearer {t1_info['local_access_token']}"}
            _, sess = http_json(f"{t1_info['local_origin']}/api/web/session", headers=t1_hdr)
            assert sess["authenticated"] is True and sess["localTrust"] is False and sess["transportIngress"] == "relay", sess
            # Verify mobile relay peer cannot mutate host relay config (403 relay_admin_local_only).
            try:
                http_json(f"{t1_info['local_origin']}/api/relay/config", body={"enabled": False}, method="POST", headers=t1_hdr)
                raise AssertionError("Expected 403 on relay admin mutation via relay ingress")
            except urllib.error.HTTPError as e:
                assert e.code == 403, f"expected 403, got {e.code}"
            print(f"[PASS] DoD 1: Asymmetric split-brain prevented (converged to r2 in {elapsed:.2f}s, relay ingress verified)")
            tunnel1.terminate()
            tunnel1.wait(timeout=5)
            tunnel1 = None

            # A phone restart must keep its original enrollment and reach the
            # same desktop without requiring a second QR or disturbing callers.
            tunnel1, restored = start_phone(asym_url, env)
            if restored["local_access_token"] != t1_info["local_access_token"]:
                raise AssertionError("A restart invalidated the saved phone credential")
            restored_hdr = t1_hdr

            def check_restored_phone():
                _, profile = http_json(f"{restored['local_origin']}/api/mobile/me", headers=restored_hdr)
                assert profile["authenticated"] and profile["hostId"] == sess["hostId"]

            def relay_sessions():
                _, status = http_json(f"{web_origin}/api/relay/status", headers=auth_hdr)
                return [h["connected_since_ms"] for h in status["relay_health"] if h["connected"]]

            check_restored_phone()
            existing_sessions = relay_sessions()
            assert len(existing_sessions) == 3

            # =========================================================================
            # DoD 2: Active Failover (kill r1 -> <5s failover to r2) & Smooth Failback (restart r1)
            # =========================================================================
            _, mob_pair2 = http_json(
                f"{web_origin}/api/relay/pairings",
                body={"role": "mobile", "label": "e2e-mobile-failover", "app_url": pwa_origin},
                method="POST", headers=auth_hdr,
            )
            failover_url = mob_pair2["pairing_url"] + "&probe_ms=500"
            second_env = dict(env, NOLA_DB_PATH=str(root / "phone-2.db"),
                              NOLA_VAULT_PATH=str(root / "phone-2-vault.json"))
            tunnel2, t2_info = start_phone(failover_url, second_env)
            assert t2_info["active_relay"] == r1_info["ws_url"], "expected initial r1"
            t2_hdr = {"Authorization": f"Bearer {t2_info['local_access_token']}"}
            assert http_json(f"{t2_info['local_origin']}/api/health", headers=t2_hdr)[0] == 200

            _, second = http_json(f"{t2_info['local_origin']}/api/mobile/me", headers=t2_hdr)
            assert second["authenticated"] and second["hostId"] == sess["hostId"]
            check_restored_phone()
            assert existing_sessions == relay_sessions(), "another QR reset an active connection"
            tunnel1.terminate()
            tunnel1.wait(timeout=5)
            tunnel1 = None
            print("[PASS] Restarted original client, added another phone without restarting the relay")

            # Kill r1 mid-session -> client must fail over to r2 within 5s and continue serving API!
            r1_saved_port = r1.port
            r1.stop()
            t_fail = time.monotonic()
            wait_for(lambda: http_json(f"{t2_info['local_origin']}/api/health", headers=t2_hdr, timeout=2.0)[0] == 200, timeout=6.0, desc="failover to r2")
            failover_sec = time.monotonic() - t_fail
            assert failover_sec < 5.0, f"failover took {failover_sec:.2f}s"

            # Restart r1 on same port and verify desktop reconnects to r1!
            r1.port = r1_saved_port
            r1_info = r1.start()
            wait_for(all_three_connected, timeout=10.0, desc="desktop reconnects to restarted r1")
            assert http_json(f"{t2_info['local_origin']}/api/health", headers=t2_hdr)[0] == 200
            print(f"[PASS] DoD 2: Active failover to r2 in {failover_sec:.2f}s & r1 recovery verified")
            tunnel2.terminate()
            tunnel2.wait(timeout=5)
            tunnel2 = None

            verify_proxy_receipts(web_origin, auth_hdr, pwa_origin)

            # =========================================================================
            # DoD 3: Zero-Knowledge, Proto Version Gate, Anti-MITM & Subject/Blob ACLs
            # =========================================================================
            _, wrk_pair = http_json(
                f"{web_origin}/api/relay/pairings",
                body={"role": "worker", "node_id": "e2e-relay-worker", "os": "macos", "allowed_caps": ["default"]},
                method="POST", headers=auth_hdr,
            )
            wrk_frag = dict(p.split("=", 1) for p in wrk_pair["pairing_url"].split("#", 1)[1].split("&"))
            wrk_ticket = wrk_frag["ct"]
            wrk_device = wrk_pair["device_id"]

            r1_host, r1_port_str = r1_info["http_base"].replace("http://", "").split(":")
            r1_port_int = int(r1_port_str)

            # 3a. proto: 2 must be rejected with protocol_upgrade_required
            ws_bad_proto = RawWsClient(r1_host, r1_port_int, "/ws")
            try:
                _ = ws_bad_proto.recv_frame()  # INFO
                bad_tok = base64.urlsafe_b64encode(json.dumps({
                    "proto": 2, "role": "worker", "room_id": room_id, "device_id": wrk_device, "cap_ticket": wrk_ticket
                }).encode()).decode().rstrip("=")
                ws_bad_proto.send_bin(f'CONNECT {{"verbose":false,"protocol":1,"auth_token":"{bad_tok}"}}\r\nPING\r\n'.encode())
                reply = ws_bad_proto.recv_frame().decode("utf-8", errors="replace")
                assert "-ERR" in reply and "Authorization Violation" in reply, f"expected auth rejection, got {reply}"
            finally:
                ws_bad_proto.close()

            # 3b. worker cap_ticket claiming role=mobile must be rejected
            ws_elev = RawWsClient(r1_host, r1_port_int, "/ws")
            try:
                _ = ws_elev.recv_frame()
                elev_tok = base64.urlsafe_b64encode(json.dumps({
                    "proto": 1, "role": "mobile", "room_id": room_id, "device_id": wrk_device, "cap_ticket": wrk_ticket
                }).encode()).decode().rstrip("=")
                ws_elev.send_bin(f'CONNECT {{"verbose":false,"protocol":1,"auth_token":"{elev_tok}"}}\r\nPING\r\n'.encode())
                reply = ws_elev.recv_frame().decode("utf-8", errors="replace")
                assert "-ERR" in reply, f"expected worker->mobile rejection, got {reply}"
            finally:
                ws_elev.close()

            # 3c. valid worker connection attempting PUB .approve or SUB .state must be denied by NATS ACL
            ws_wrk = RawWsClient(r1_host, r1_port_int, "/ws")
            try:
                _ = ws_wrk.recv_frame()
                good_wrk_tok = base64.urlsafe_b64encode(json.dumps({
                    "proto": 1, "role": "worker", "room_id": room_id, "device_id": wrk_device, "cap_ticket": wrk_ticket
                }).encode()).decode().rstrip("=")
                ws_wrk.send_bin(f'CONNECT {{"verbose":false,"protocol":1,"auth_token":"{good_wrk_tok}"}}\r\nPING\r\n'.encode())
                assert b"PONG" in ws_wrk.recv_frame()
                ws_wrk.send_bin(f"PUB nola.r.{room_id}.approve 2\r\n{{}}\r\n".encode())
                err1 = ws_wrk.recv_frame().decode("utf-8", errors="replace")
                assert "Permissions Violation" in err1, f"expected Permissions Violation on .approve, got {err1}"
                ws_wrk.send_bin(f"SUB nola.r.{room_id}.state 9\r\n".encode())
                err2 = ws_wrk.recv_frame().decode("utf-8", errors="replace")
                assert "Permissions Violation" in err2, f"expected Permissions Violation on .state, got {err2}"
            finally:
                ws_wrk.close()

            # 3d. cross-room /blobs/{other_room}/test must return 403
            other_room = "a" * 52
            try:
                req = urllib.request.Request(
                    f"{r1_info['http_base']}/blobs/{other_room}/secret.bin",
                    headers={"Authorization": f"Bearer {good_wrk_tok}"},
                )
                urllib.request.urlopen(req, timeout=5)
                raise AssertionError("Expected 403 on cross-room blob GET")
            except urllib.error.HTTPError as e:
                assert e.code == 403, f"expected 403, got {e.code}"
            print("[PASS] DoD 3: Proto version gate, worker->mobile elevation block, NATS Subject ACLs & cross-room Blob 403 verified")

            # =========================================================================
            # DoD 4: Hybrid Worker over Relay — 2-Phase nola-tailcat + Lazy Encrypted Blob Fallback + WebP Screenshot + Black-Frame Guard
            # =========================================================================
            worker_cmd_str = (
                "cat hello.txt && mkdir -p \"$HOME/.nola-artifacts\" && "
                "cp black_src.png \"$HOME/.nola-artifacts/dead_black.png\" && "
                "cp vivid_src.png \"$HOME/.nola-artifacts/ui_capture.png\""
            )
            # Launch relay worker with real nola-tailcat helper (exercises 2-phase worker.claim_bundle nodekey exchange,
            # automatically falling back to lazy encrypted HTTP Blob if DERP/P2P is unavailable or degraded).
            worker_proc = subprocess.Popen(
                [
                    str(NOLA_BIN), "worker", "--relay-stdin",
                    "--tailcat-helper", str(TAILCAT_BIN), "--tailcat-helper-sha256", tailcat_sha,
                    "--tasks", "commands", "--poll-ms", "200",
                    "--work-dir", str(root / "worker-work"),
                ],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env,
            )
            worker_proc.stdin.write(wrk_pair["pairing_url"] + "\n")
            worker_proc.stdin.close()

            # Wait for worker node to appear online via Relay heartbeat
            wait_for(
                lambda: any(n["node_id"] == "e2e-relay-worker" and n["online"]
                            for n in http_json(f"{web_origin}/api/verify/nodes", headers=auth_hdr)[1].get("nodes", [])),
                timeout=12.0, desc="relay worker online heartbeat",
            )
            _, run_resp = http_json(
                f"{web_origin}/api/verify/runs",
                body={
                    "repo_root": str(repo),
                    "conversation_id": "relay-e2e-conv",
                    "specs": [{
                        "mode": "deterministic_job",
                        "access": "read_only",
                        "target_os": "macos",
                        "subtask_id": "relay-blob-webp",
                        "command": worker_cmd_str,
                    }],
                },
                method="POST", headers=auth_hdr,
            )
            run_id = run_resp["run"]["run_id"]
            wait_for(
                lambda: http_json(f"{web_origin}/api/verify/runs/{run_id}", headers=auth_hdr)[1]["run"]["phase"] == "AWAITING_APPROVAL",
                timeout=35.0, desc="relay worker run AWAITING_APPROVAL",
            )
            worker_proc.terminate()
            worker_proc.wait(timeout=10)
            _, run_snap = http_json(f"{web_origin}/api/verify/runs/{run_id}", headers=auth_hdr)
            job = run_snap["jobs"][0]
            assert "screenshot_black_frame_rejected" in job["summary"], f"expected black frame rejection in summary: {job['summary']}"
            artifact_names = {a["name"]: a for a in job["artifacts"]}
            assert "dead_black.webp" not in artifact_names, "pure-black frame must not be uploaded"
            assert "ui_capture.webp" in artifact_names, f"expected ui_capture.webp in {artifact_names.keys()}"
            assert artifact_names["ui_capture.webp"]["content_type"] == "image/webp"
            assert artifact_names["ui_capture.webp"]["bytes"] <= 150 * 1024, f"webp too large: {artifact_names['ui_capture.webp']}"
            # The helper above may succeed via P2P. Exercise two real fallback
            # downloads of the same epoch with an unavailable helper as well.
            parallel_id = "e2e-relay-parallel"
            work_dir = root / "parallel-worker"
            _, parallel_pair = http_json(
                f"{web_origin}/api/relay/pairings",
                body={"role": "worker", "node_id": parallel_id, "os": "macos", "allowed_caps": ["default"]},
                method="POST", headers=auth_hdr,
            )
            worker_proc = subprocess.Popen(
                [
                    str(NOLA_BIN), "worker", "--relay-stdin", "--slots", "2", "--tasks", "commands",
                    "--tailcat-helper", str(root / "absent-helper"), "--work-dir", str(work_dir),
                    "--poll-ms", "200",
                ],
                stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, env=env,
            )
            worker_proc.stdin.write(parallel_pair["pairing_url"] + "\n")
            worker_proc.stdin.close()

            def parallel_node():
                nodes = http_json(f"{web_origin}/api/verify/nodes", headers=auth_hdr)[1]["nodes"]
                return next((n for n in nodes if n["node_id"] == parallel_id and n["online"]), {})

            wait_for(lambda: parallel_node().get("max_slots") == 2, timeout=12, desc="two relay slots registered")
            markers = {"relay-work-a", "relay-work-b"}
            _, parallel_run = http_json(
                f"{web_origin}/api/verify/runs",
                body={
                    "repo_root": str(repo), "conversation_id": "relay-e2e-parallel",
                    "specs": [{
                        "mode": "deterministic_job", "access": "read_only", "target_os": "macos",
                        "subtask_id": marker,
                        "command": f'cat hello.txt && echo {marker} && : > "$HOME/{marker}" && sleep 4',
                    } for marker in sorted(markers)],
                },
                method="POST", headers=auth_hdr,
            )
            parallel_run_id = parallel_run["run"]["run_id"]

            def both_runners_active():
                node = parallel_node()
                active = [j for j in node.get("active_jobs", []) if j["run_id"] == parallel_run_id]
                # A lease alone does not show that both sandboxed commands ran together.
                return (node.get("busy_slots") == 2 and {j["slot_id"] for j in active} == {0, 1}
                        and {j["subtask_id"] for j in active} == markers
                        and all(any(work_dir.glob(f'slots/slot-{j["slot_id"]}/*/home/{j["subtask_id"]}'))
                                for j in active))

            wait_for(both_runners_active, timeout=18, desc="two concurrent sandboxed relay commands")

            def finished_parallel_run():
                result = http_json(f"{web_origin}/api/verify/runs/{parallel_run_id}", headers=auth_hdr)[1]
                return result if result["run"]["phase"] != "VERIFYING" else None

            completed = wait_for(finished_parallel_run, timeout=15, desc="parallel worker receipts")
            assert completed["run"]["phase"] == "AWAITING_APPROVAL"
            assert len(completed["jobs"]) == 2 and {j["slot_id"] for j in completed["jobs"]} == {0, 1}
            for result in completed["jobs"]:
                assert result["claimed_by_node_id"] == parallel_id and result["status"] == "completed"
                assert result["exit_code"] == 0 and result["summary"].splitlines() == ["hello-rfc002", result["subtask_id"]]
                assert {a["name"] for a in result["artifacts"]} == {f'macos-{result["slot_id"]}.log'}
            wait_for(lambda: parallel_node().get("busy_slots") == 0, timeout=8, desc="both relay slots released")
            worker_proc.terminate()
            worker_proc.wait(timeout=10)
            assert not list(work_dir.glob("slots/slot-*/nola-attempt-*")), "relay runner scratch retained"
            # Relay objects are stored under their opaque ids without a required extension.
            leftover_blobs = [
                p for d in (r1.blob_dir, r2.blob_dir, r3.blob_dir)
                for p in (d / room_id).glob("*") if p.is_file()
            ]
            assert len(leftover_blobs) == 0, f"expected ephemeral encrypted blob to be deleted after worker download, found {leftover_blobs}"
            print(f"[PASS] DoD 4: Parallel relay slots, encrypted blob cleanup, black-frame rejection & WebP ({artifact_names['ui_capture.webp']['bytes']} B) verified")

            # =========================================================================
            # DoD 5: Real Chrome Static PWA E2E + #fragment Scrubbing + Pre-Safari 17.4 Fallback + Light/Dark Visuals
            # =========================================================================
            chrome_bin = find_chrome()
            assert chrome_bin, "Real Chrome/Chromium is required for DoD 5 visual & PWA E2E"
            cdp_port = pick_free_port()
            chrome_profile = root / "chrome-profile"
            chrome = subprocess.Popen(
                [
                    chrome_bin,
                    "--headless=new",
                    f"--remote-debugging-port={cdp_port}",
                    f"--user-data-dir={chrome_profile}",
                    "--window-size=1280,900",
                    "--no-first-run",
                    "--no-default-browser-check",
                ],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            wait_for(lambda: http_json(f"http://127.0.0.1:{cdp_port}/json/version")[0] == 200, timeout=10.0, desc="Chrome CDP")

            verify_qr_workflow(cdp_port, web_origin, pwa_origin, web_token)

            # 5a-fallback: Verify pre-Safari 17.4 pure-TS RFC 7748 X25519 fallback derives identical K_session over E2EE Relay!
            _, mob_pair_fb = http_json(
                f"{web_origin}/api/relay/pairings",
                body={"role": "mobile", "label": "e2e-x25519-fallback", "app_url": pwa_origin},
                method="POST", headers=auth_hdr,
            )
            _, fb_tab = http_json(f"http://127.0.0.1:{cdp_port}/json/new?about:blank", method="PUT")
            fb_ws = fb_tab["webSocketDebuggerUrl"]
            fb_cdp = CdpSession(fb_ws)
            try:
                fb_cdp.call("Page.enable")
                fb_cdp.call("Page.addScriptToEvaluateOnNewDocument", {
                    "source": "globalThis.__NOLA_FORCE_FALLBACK_X25519 = true;",
                })
                fb_cdp.call("Page.navigate", {"url": mob_pair_fb["pairing_url"]})
                wait_for(
                    lambda: fb_cdp.eval("window.location.hash === '' && document.body && document.body.innerText.length > 10"),
                    timeout=15.0, desc="fallback X25519 PWA fragment scrubbed & booted",
                )
                wait_for(lambda: fb_cdp.eval("!!document.querySelector('[data-testid=confirm-invitation]')"),
                         desc="review fallback invitation")
                fb_cdp.eval("document.querySelector('[data-testid=confirm-invitation]').click()")
                wait_for(lambda: fb_cdp.eval("!!sessionStorage.getItem('nola.relay.session.v1')"),
                         timeout=24.0, desc="fallback relay authentication")
                fb_cdp.eval("window.location.assign('/connections');")
                wait_for(
                    lambda: fb_cdp.eval("document.querySelector('[data-testid=current-connection] code') !== null"),
                    timeout=15.0, desc="fallback X25519 PWA Settings -> Connections loaded over E2EE Relay",
                )
                fb_ok = fb_cdp.eval("globalThis.__NOLA_FORCE_FALLBACK_X25519 === true && window.location.hash === ''")
                assert fb_ok is True, "Pre-Safari 17.4 X25519 fallback check failed"
            finally:
                fb_cdp.close()

            print("[PASS] DoD 5: Light/dark QR scans, host binding, static PWA reload, fallback and revocation")

            # =========================================================================
            # DoD 6: CSWSH Origin Rejection, Blob 413 & LRU Eviction, and 1C1G Memory Check
            # =========================================================================
            # 6a. CSWSH: unauthorized Origin must be rejected by NATS allowed_origins
            try:
                RawWsClient(r1_host, r1_port_int, "/ws", origin="https://evil.example")
                raise AssertionError("CSWSH origin https://evil.example should have been rejected!")
            except PermissionError:
                pass

            # 6b. Blob 413 Payload Too Large (> 2 MiB configured on r1)
            import http.client
            oversized = b"X" * (2 * 1024 * 1024 + 1024)
            conn = http.client.HTTPConnection(r1_host, r1_port_int, timeout=10)
            try:
                conn.putrequest("PUT", f"/blobs/{room_id}/too_big.enc")
                conn.putheader("Authorization", f"Bearer {good_wrk_tok}")
                conn.putheader("Content-Type", "application/octet-stream")
                conn.putheader("Content-Length", str(len(oversized)))
                conn.endheaders()
                try:
                    conn.send(oversized)
                except (BrokenPipeError, ConnectionResetError):
                    pass
                resp = conn.getresponse()
                assert resp.status == 413, f"expected 413, got {resp.status}"
            finally:
                conn.close()

            # 6c. Blob LRU Eviction under 3 MiB total cap (put 3 x 1.2 MiB -> blob_1 evicted, blob_3 present)
            chunk_12 = b"A" * (1200 * 1024)
            for idx in (1, 2, 3):
                req = urllib.request.Request(
                    f"{r1_info['http_base']}/blobs/{room_id}/lru_{idx}.enc",
                    data=chunk_12,
                    headers={"Authorization": f"Bearer {good_wrk_tok}", "Content-Type": "application/octet-stream"},
                    method="PUT",
                )
                with urllib.request.urlopen(req, timeout=10) as r:
                    assert r.status == 201
            try:
                req = urllib.request.Request(
                    f"{r1_info['http_base']}/blobs/{room_id}/lru_1.enc",
                    headers={"Authorization": f"Bearer {good_wrk_tok}"},
                )
                urllib.request.urlopen(req, timeout=5)
                raise AssertionError("Expected lru_1.enc to be evicted by LRU cap")
            except urllib.error.HTTPError as e:
                assert e.code == 404, f"expected 404 for evicted blob, got {e.code}"

            # 6d. Concurrency & Memory Watermark: open 100 concurrent authenticated NATS WS connections on r1
            conns = []
            try:
                for _ in range(100):
                    c = RawWsClient(r1_host, r1_port_int, "/ws")
                    _ = c.recv_frame()
                    c.send_bin(f'CONNECT {{"verbose":false,"protocol":1,"auth_token":"{good_wrk_tok}"}}\r\nPING\r\n'.encode())
                    assert b"PONG" in c.recv_frame()
                    conns.append(c)
                rss_kb = int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(r1.proc.pid)], text=True).strip())
                rss_mib = rss_kb / 1024.0
                assert rss_mib < 350.0, f"r1 RSS {rss_mib:.1f} MiB exceeded 350 MiB cap"
                print(f"[PASS] DoD 6: CSWSH blocked, Blob 413 & LRU eviction verified, 100 concurrent WS conns RSS = {rss_mib:.1f} MiB (< 350 MiB)")
            finally:
                for c in conns:
                    c.close()

            print("\n=== ALL 6 LOCAL RFC-002 RELAY SCENARIOS PASSED ===")
        finally:
            if chrome:
                chrome.terminate()
                try:
                    chrome.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    chrome.kill()
                    chrome.wait(timeout=3)
            for process in (tunnel1, tunnel2, worker_proc, desktop):
                if process is not None and process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=3)
            r1.stop()
            r2.stop()
            r3.stop()
            pwa_httpd.shutdown()
            pwa_httpd.server_close()


if __name__ == "__main__":
    main()
