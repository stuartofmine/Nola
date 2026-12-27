# SPDX-License-Identifier: AGPL-3.0-only
"""Measure encrypted WebSocket payloads for real Nola handoff reads on loopback."""
import base64
import json
import secrets
import select
import socket
import socketserver
import subprocess
import threading
from real_relay_hybrid_e2e import NOLA_BIN, http_json, isolated_nola_environment, real_mobile_pairing_host, wait_for


class Meter(socketserver.BaseRequestHandler):
    def handle(self):
        with socket.create_connection(("127.0.0.1", self.server.port)) as remote:
            self.server.current = self.request
            while True:
                for src in select.select([self.request, remote], [], [])[0]:
                    data = src.recv(65536)
                    if not data:
                        return
                    self.server.count += len(data)
                    (remote if src is self.request else self.request).sendall(data)


def main():
    with real_mobile_pairing_host() as host, socketserver.ThreadingTCPServer(("127.0.0.1", 0), Meter) as meter:
        meter.daemon_threads = True
        meter.count = 0
        meter.port = host.relay_port
        threading.Thread(target=meter.serve_forever, daemon=True).start()
        origin = f"http://127.0.0.1:{host._direct_port}"
        pair = host._request("/api/relay/pairings", {"role": "mobile", "app_url": origin})
        addr = f"ws://127.0.0.1:{meter.server_address[1]}/ws"
        url, fragment = pair["pairing_url"].split("#", 1)
        parts = [v for v in fragment.split("&") if not v.startswith("relays=")]
        parts.append("relays=" + base64.urlsafe_b64encode(addr.encode()).decode().rstrip("="))
        root = host.workspace
        env = isolated_nola_environment(root, root / "phone.db", root / "phone-vault.json")
        with subprocess.Popen([str(NOLA_BIN), "relay", "connect", "--stdin", "--json"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              text=True, env=env, cwd=root) as tunnel:
            try:
                tunnel.stdin.write(url + "#" + "&".join(parts) + "\n")
                tunnel.stdin.close()
                info = json.loads(tunnel.stdout.readline())
                assert info["active_relay"] == addr
                headers = {"Authorization": "Bearer " + info["local_access_token"]}
                _, chat = http_json(info["local_origin"] + "/api/mobile/chat/conversations",
                                    body={"title": "Relay sync"}, headers=headers)
                cid = chat.get("id") or chat.get("conversation_id") or chat["conversation"]["id"]
                path = "/api/chat/conversations/" + cid
                history = info["local_origin"] + path + "/messages"
                request = {"operation": "history", "expected_host_id": host.host_id}
                _, original = http_json(history, body=request, headers=headers)
                _, compact = http_json(history, body={**request, "messages_only": True}, headers=headers)
                assert compact["source_host_id"] == host.host_id
                assert original["result"]["messages"] == compact["result"]["messages"]
                assert "events" in original["result"] and "events" not in compact["result"]
                draft = secrets.token_hex(28000)

                def read(expected):
                    start = meter.count
                    _, result = http_json(info["local_origin"] + path + "/runtime-snapshot", headers=headers)
                    assert result["control"]["draft_text"] == expected
                    return meter.count - start

                host._request(path + "/runtime-state", {"draft_text": draft})
                first = read(draft)
                again = read(draft)
                updated = draft[:-7] + "changed"
                host._request(path + "/runtime-state", {"draft_text": updated})
                changed = read(updated)
                old = meter.current
                old.shutdown(socket.SHUT_RDWR)
                wait_for(lambda: meter.current is not old, desc="phone WebSocket reconnected")
                wait_for(lambda: http_json(info["local_origin"] + "/api/web/session", headers=headers)[1]["authenticated"],
                         desc="reauthenticated relay")
                resumed = read(updated)
                assert 0 < resumed < first // 3
                print("WS bytes (first, repeat, edited, reconnected):", first, again, changed, resumed)
                assert 0 < again < first // 3 and 0 < changed < first // 2
            finally:
                tunnel.terminate()
                meter.shutdown()


if __name__ == "__main__":
    main()
