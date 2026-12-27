#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Android phone pairing through the real system photo picker and Nola relay.

Run python3 scripts/real_android_pairing_e2e.py with the Nola and relay binaries
built for real_relay_hybrid_e2e, CairoSVG, and a disposable API 35 test AVD
with the visual audit history fixture, no personal data and an empty gallery.
Use --apk to test an already assembled debug APK. No cloud model is required.
With --camera, the emulator's rear virtual scene shows the desktop invitation
to the real CameraX analyzer. Requires grpcio-tools and the SDK's Toren1BD scene.
With --switch-transport, check direct → relay → direct against one desktop.
Requires lsof to verify closure of the isolated relay socket before app restart.
"""

import argparse
from contextlib import ExitStack
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

from real_relay_hybrid_e2e import pick_free_port, real_mobile_pairing_host
from run_mobile_visual_e2e import ANDROID_SDK, ROOT, disposable_android, parse_bounds


ANDROID = ROOT / "apps/android"
PACKAGE = "com.nola"
ZH = {item.attrib["name"]: item.text for item in
      ET.parse(ANDROID / "app/src/main/res/values-zh/strings.xml").findall("string")}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def assemble():
    require(shutil.disk_usage(ANDROID).free >= 5 * 1024**3, "Less than 5 GiB free for Android assembly")
    subprocess.run(["./gradlew", "--max-workers=2", ":app:assembleDebug"], cwd=ANDROID, check=True)
    return ANDROID / "app/build/outputs/apk/debug/app-debug.apk"


def label(node):
    return node.get("text") or node.get("content-desc") or ""


def find(nodes, key):
    return next((node for node in nodes if label(node) == ZH[key] and node.get("package") == PACKAGE), None)


class Phone:
    """All commands use the temporary emulator's serial. Never print raw UI or app data."""

    def __init__(self, adb, evidence):
        self.adb = adb
        self.evidence = evidence
        self.evidence.mkdir(parents=True, exist_ok=True)

    def call(self, *args, timeout=25, check=True):
        result = subprocess.run([*self.adb, *args], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=timeout)
        require(not check or result.returncode == 0, f"Android {args[0]} command failed")
        return result.stdout

    def shell(self, *args):
        return self.call("shell", *args)

    def start(self, dark=False):
        self.shell("am", "force-stop", PACKAGE)
        self.shell("cmd", "uimode", "night", "yes" if dark else "no")
        self.shell("input", "keyevent", "KEYCODE_WAKEUP")
        self.shell("wm", "dismiss-keyguard")
        self.shell("am", "start", "-W", "-n", PACKAGE + "/.MainActivity")

    def nodes(self):
        # uiautomator can truncate large Compose trees on /dev/tty. Immediately consume
        # its private temporary output on the disposable emulator. Never log the XML.
        data = self.call("shell", 'umask 077; f=$(mktemp /data/local/tmp/nola-pair-XXXXXX) || exit 1; '
                         'trap \'rm -f "$f"\' EXIT; uiautomator dump "$f" >/dev/null && cat "$f"', check=False)
        require(b"psk=" not in data and b"#v=1&" not in data, "Pairing secret appeared in the UI")
        first, last = data.find(b"<hierarchy"), data.rfind(b"</hierarchy>")
        if first < 0 or last < 0:
            return []
        return list(ET.fromstring(data[first:last + len(b"</hierarchy>")]).iter("node"))

    def wait(self, description, ready, timeout=30):
        deadline = time.monotonic() + timeout
        nodes = []
        while time.monotonic() < deadline:
            nodes = self.nodes()
            denial = next((n for n in nodes if n.get("resource-id", "").endswith("/permission_deny_button")), None)
            if denial is not None:
                self.tap(denial)
                continue
            if ready(nodes):
                return nodes
            time.sleep(0.25)
        # Expose only known control identifiers. Never dump labels or raw device output.
        hints = [key for key in ("onboarding_guide_action_later", "conversations_empty_message",
                                "conversations_filter", "settings_title", "chat_setup_host", "chat_new_chat", "models_host_photo",
                                "models_host_image_unreadable", "models_host_invite_invalid",
                                "models_host_relay_failed", "models_save_and_verify", "host_add_button",
                                "models_web_host_disconnect") if find(nodes, key) is not None]
        app_nodes = sum(n.get("package") == PACKAGE for n in nodes)
        raise RuntimeError(f"Timed out waiting for {description} ({app_nodes}/{len(nodes)} app nodes, controls={hints})")

    def page(self, *keys, timeout=30):
        return self.wait(", ".join(keys), lambda ns: all(find(ns, k) is not None for k in keys), timeout)

    def tap(self, node):
        require(node is not None, "Expected control was missing")
        rect = parse_bounds(node.get("bounds"))
        require(rect and rect[0] < rect[2] and rect[1] < rect[3], "Expected a visible control")
        self.shell("input", "tap", str((rect[0] + rect[2]) // 2), str((rect[1] + rect[3]) // 2))
        time.sleep(0.35)

    def click(self, key, nodes=None):
        self.tap(find(nodes if nodes is not None else self.page(key), key))

    def capture(self, name):
        # Only called after verifying the requested Nola screen. Never capture the photo picker.
        window = self.shell("dumpsys", "window")
        require(any(b"mCurrentFocus=" in line and b"com.nola/" in line for line in window.splitlines()),
                "Cannot capture evidence outside the Nola app")
        png = self.call("exec-out", "screencap", "-p")
        require(png.startswith(b"\x89PNG"), "Invalid screenshot")
        (self.evidence / f"{name}.png").write_bytes(png)

    def check_storage(self, host, paired, *, relay=True, direct_token=None):
        # Only inspect this test app's isolated preferences, in memory. Do not export their contents.
        prefs = self.call("exec-out", "run-as", PACKAGE, "cat", "files/datastore/nola_preferences.preferences_pb",
                          check=paired)
        secrets_xml = self.call("exec-out", "run-as", PACKAGE, "cat", "shared_prefs/nola_secure_tokens.xml", check=False)
        require(b"psk=" not in prefs + secrets_xml, "A raw invitation was saved outside encrypted storage")
        require((host.host_id.encode() in prefs) == paired, "Saved computer identity does not match pairing state")
        require((b"relay_pairing_url:" in secrets_xml) == (paired and relay), "Relay credential retention is incorrect")
        if direct_token:
            require(direct_token.encode() not in prefs + secrets_xml, "Unencrypted desktop credential in preferences")
            require((b"http://relay-" in prefs) == (paired and relay), "Unexpected saved relay destination")
        for key in (b'name="web_host_token"', b'name="web_host_token:'):
            require((key in secrets_xml) == paired, "The active and saved host credentials must agree")

    def open_paired_chat(self):
        self.start(dark=True)
        toolbar = self.page("chat_new_chat", "settings_title")
        self.tap(min((n for n in toolbar if label(n) == ZH["chat_new_chat"]),
                     key=lambda n: parse_bounds(n.get("bounds"))[1]))
        online = " · " + ZH["host_status_online"]
        nodes = self.wait("the reconnected computer", lambda ns: any(label(n).endswith(online) for n in ns))
        return next(n for n in nodes if label(n).endswith(online))

    def manage_computer_from_chat(self):
        online = self.open_paired_chat()
        host_name = label(online).rsplit(" · ", 1)[0]
        nodes = self.wait("the chat model menu", lambda ns: any(label(n) == host_name for n in ns))
        self.tap(min((n for n in nodes if label(n) == host_name), key=lambda n: parse_bounds(n.get("bounds"))[1]))
        menu = self.page("chat_manage_host_connection", "chat_add_model_cta")
        self.click("chat_manage_host_connection", menu)
        self.page("host_add_button", "models_web_host_disconnect")

    def forget_in_chat(self, host):
        self.open_paired_chat()
        self.click("common_more")
        menu = self.wait("the conversation menu", lambda ns: any(find(ns, key) is not None for key in
                         ("chat_search_loaded_title", "chat_access_title", "inspector_settings")))
        # Each available desktop backend adds a row above the inspector actions.
        # UI Automator exposes only the visible part of the Compose dropdown.
        for _ in range(3):
            if find(menu, "inspector_settings") is not None:
                break
            scroll = next((n for n in menu if n.get("package") == PACKAGE and n.get("scrollable") == "true"), None)
            require(scroll is not None, "Conversation menu is missing its settings action")
            left, top, right, bottom = parse_bounds(scroll.get("bounds"))
            x, inset = str((left + right) // 2), (bottom - top) // 6
            self.shell("input", "swipe", x, str(bottom - inset), x, str(top + inset), "430")
            menu = self.wait("the scrolled conversation menu", lambda ns: any(find(ns, key) is not None for key in
                             ("chat_search_loaded_title", "chat_access_title", "chat_open_context_settings", "inspector_settings")))
        self.click("inspector_settings", menu)
        nodes = self.page("chat_host_pairing_identity", "chat_host_pairing_forget")
        require(any(label(n) == host.host_id[-12:] for n in nodes), "The confirmation targets the wrong computer")
        self.click("chat_host_pairing_forget", nodes)
        self.click("chat_host_pairing_forget_confirm_action")
        nodes = self.wait("the cleared chat pairing", lambda ns:
                          find(ns, "chat_more_settings_title") is not None and find(ns, "chat_host_pairing_forget") is None)
        self.check_storage(host, paired=False)
        self.click("common_back", nodes)
        self.wait("the original chat with an offline execution target", lambda ns:
                  any(label(n).endswith(" · " + ZH["host_status_offline"]) for n in ns) and
                  not any(label(n).endswith(" · " + ZH["host_status_online"]) for n in ns))
        self.capture("pairing-chat-forgotten-dark")
        self.start()
        self.computers()
        self.page("host_add_button", "chat_setup_host")
        self.check_storage(host, paired=False)

    def computers(self):
        # The visual-test AVD can have archived and active conversation fixtures.
        # Use the fixed Settings route, never the transient empty state during startup.
        self.click("settings_title")
        self.click("models_title")
        self.click("models_web_host")

    def check_history_entry(self):
        def loaded(nodes):
            require(find(nodes, "conversations_empty_message") is None and find(nodes, "chat_setup_host") is None,
                    "A first-time setup action appeared while loading the existing directory")
            return find(nodes, "conversations_filter") is not None and find(nodes, "chat_new_chat") is not None

        self.wait("the Core history fixture", loaded, timeout=60)
        print("  Existing history loaded without a first-time pairing prompt", flush=True)

    def check_fresh_entry(self):
        # A new ephemeral Android user provides a fresh app sandbox without clearing
        # the primary user's app data or deleting the visual audit conversation fixture.
        require(self.shell("am", "get-current-user").strip() == b"0", "Expected the test AVD owner")
        result = self.shell("pm", "create-user", "--ephemeral", "NolaPairing-" + secrets.token_hex(4))
        user_id = result.decode().strip().rpartition(" ")[-1]
        require(result.startswith(b"Success:") and user_id.isdecimal() and int(user_id) > 0,
                "The test AVD must support ephemeral users")
        try:
            self.shell("cmd", "package", "install-existing", "--user", user_id, PACKAGE)
            self.shell("settings", "--user", user_id, "put", "secure", "user_setup_complete", "1")
            self.shell("am", "switch-user", user_id)
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline:
                state = self.call("shell", "am", "get-started-user-state", user_id, check=False)
                if self.shell("am", "get-current-user").strip() == user_id.encode() and b"RUNNING_UNLOCKED" in state:
                    break
                time.sleep(0.5)
            else:
                raise RuntimeError("The fresh test user did not unlock")
            self.shell("wm", "dismiss-keyguard")
            # Density is per Android user. Match the owner's phone layout on a new profile.
            self.shell("wm", "density", "420")
            self.shell("cmd", "locale", "set-app-locales", PACKAGE, "--user", user_id, "--locales", "zh-Hans")
            self.shell("am", "start", "-W", "--user", user_id, "-n", PACKAGE + "/.MainActivity")
            # The new user's density and window insets can still change after launch.
            # Wait for a stable hit target and then dismiss onboarding exactly once.
            previous_bounds = None

            def onboarding_ready(nodes):
                nonlocal previous_bounds
                button = find(nodes, "onboarding_guide_action_later")
                bounds = button.get("bounds") if button is not None else None
                stable = bounds and bounds == previous_bounds
                previous_bounds = bounds
                return stable

            onboarding = self.wait("a stable first-run button", onboarding_ready, timeout=60)
            self.click("onboarding_guide_action_later", onboarding)
            empty = self.page("conversations_empty_message", "chat_new_chat", "chat_setup_host", timeout=60)
            require(find(empty, "conversations_filter") is None, "A fresh install unexpectedly displayed history")
            self.capture("pairing-fresh-directory-light")
            self.click("chat_setup_host", empty)
            sheet = self.page("models_host_scan", "models_host_photo", "models_web_host_paste_setup",
                              "models_web_host_setup_title")
            require(not any(n.get("class") == "android.widget.EditText" for n in sheet),
                    "First-time pairing asked for manual credentials before a method was chosen")
            self.capture("pairing-fresh-entry-light")
            print("  Fresh installation opened pairing from the empty conversation list", flush=True)
        finally:
            self.call("shell", "am", "switch-user", "0", check=False)

    def preview(self, host, invitation):
        self.click("host_add_button")
        sheet = self.page("models_host_scan", "models_host_photo")
        self.capture("pairing-form-light")
        self.click("models_host_photo", sheet)

        def thumbnails(nodes):
            for item_id in ("icon_thumbnail", "icon_photo", "photo_grid_item", "image_thumbnail",
                            "icon_thumb", "icon_mime"):
                matches = [n for n in nodes if n.get("resource-id", "").endswith("/" + item_id)]
                if matches:
                    return matches
            return []

        picker = self.wait("the system photo picker", lambda ns: thumbnails(ns) or
                           find(ns, "models_host_photo") is not None)
        if find(picker, "models_host_photo") is not None:
            # A slow first layout may move the sheet between accessibility lookup and the tap.
            self.click("models_host_photo", picker)
            picker = self.wait("photo thumbnails", thumbnails)
        photos = thumbnails(picker)
        require(len(photos) == 1, "Use an isolated test AVD with an empty photo library")
        self.tap(photos[0])
        number = ZH["models_host_invite_number"].replace("%1$s", invitation.number)
        nodes = self.wait("the desktop invitation number", lambda ns:
                          find(ns, "models_save_and_verify") is not None and any(label(n) == number for n in ns))
        require(not host.bound(invitation), "Phone paired without confirmation")
        return nodes

    def pair_direct(self, port, token):
        self.click("host_add_button")
        self.click("models_web_host_setup_title")
        nodes = self.page("models_host_url", "models_access_token")
        fields = [n for n in nodes if n.get("class") == "android.widget.EditText"]
        require(len(fields) == 2 and not any(n.get("text") for n in fields), "Expected empty connection inputs")
        # A Chinese hardware-keyboard layout may compose Latin text and turn
        # punctuation into full-width characters. Verify the exact destination
        # before entering a credential. Never send it to an altered address.
        address = f"127.0.0.1:{port}"
        for toggle in ((), ("keyevent", "KEYCODE_SHIFT_LEFT"), ("keyevent", "KEYCODE_LANGUAGE_SWITCH"),
                       ("keycombination", "KEYCODE_CTRL_LEFT", "KEYCODE_SPACE")):
            self.tap(fields[0])
            if toggle:
                self.shell("input", "keycombination", "KEYCODE_CTRL_LEFT", "KEYCODE_A")
                self.shell("input", "keyevent", "KEYCODE_DEL")
                self.shell("input", *toggle)
            self.shell("input", "text", address)
            self.shell("input", "keyevent", "KEYCODE_TAB")
            nodes = self.wait("the focused password field", lambda ns: any(
                n.get("package") == PACKAGE and n.get("password") == "true" and n.get("focused") == "true" for n in ns))
            fields = [n for n in nodes if n.get("package") == PACKAGE and n.get("class") == "android.widget.EditText"]
            if len(fields) == 2 and fields[0].get("text") == address:
                break
        else:
            raise RuntimeError("The emulator keyboard did not enter the exact loopback address")
        # Feed individual virtual key events over stdin. Never put the credential
        # in process arguments, clipboard, files, screenshots or test diagnostics.
        require(token and all(c in "0123456789abcdef" for c in token), "Expected a temporary hexadecimal credential")
        result = subprocess.run([*self.adb, "shell", "-T",
                                 'while read -r key; do input keyevent "$key" </dev/null || exit 1; done'],
                                input="".join(f"KEYCODE_{c.upper()}\n" for c in token).encode(),
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
        require(result.returncode == 0, "Could not enter the isolated desktop credential")
        self.click("models_save_and_verify")
        self.wait("direct pairing confirmation", lambda ns: find(ns, "models_web_host_disconnect") is not None and
                  find(ns, "models_save_and_verify") is None and any(ZH["host_status_online"] in label(n) for n in ns),
                  timeout=65)

    def check_new_pairing(self):
        self.click("host_add_button")
        sheet = self.page("models_host_scan", "models_host_photo", "models_web_host_setup_title")
        require(not any(n.get("class") == "android.widget.EditText" for n in sheet),
                "A new pairing displayed a previous credential form")
        self.click("models_web_host_setup_title", sheet)
        nodes = self.page("models_host_scan", "models_host_photo", "models_host_url",
                          "models_access_token", "models_save_and_verify")
        fields = [n for n in nodes if n.get("class") == "android.widget.EditText"]
        require(len(fields) == 2 and all(not field.get("text") for field in fields),
                "New pairing reused existing credentials")
        require(not any("relay-" in label(n) or ".localhost" in label(n) for n in nodes),
                "A previous relay address was shown in the new pairing form")
        require(any(n.get("enabled") == "false" and find(n.iter("node"), "models_save_and_verify") is not None
                    for n in nodes), "New pairing allowed submission without an invitation")
        self.capture("pairing-add-empty-dark")
        self.click("common_cancel", nodes)


class VirtualCamera:
    """Control only the SDK scene owned by the emulator process we just started."""

    def __init__(self, invitation):
        self.port = pick_free_port()
        self.emulator_args = [
            "-camera-back", "virtualscene", "-camera-front", "none",
            "-virtualscene-poster", f"wall={invitation.image}",
            "-cores", "4", "-grpc-use-token", "-grpc", str(self.port),
        ]

    def aim(self, pid: int, avd: str, port: int):
        import grpc
        import grpc_tools
        from grpc_tools import protoc

        if sys.platform == "darwin":
            running = Path.home() / "Library/Caches/TemporaryItems/avd/running"
        elif sys.platform == "win32":
            running = Path(os.environ["LOCALAPPDATA"]) / "Temp/avd/running"
        else:
            running = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / "avd/running"
        raw = (running / f"pid_{pid}.ini").read_text()
        props = {k.strip(): v.strip() for line in raw.splitlines() for k, sep, v in [line.partition("=")] if sep}
        require(props.get("avd.name") == avd and props.get("port.serial") == str(port)
                and props.get("grpc.port") == str(self.port) and props.get("grpc.token"),
                "Could not verify the temporary emulator control endpoint")
        # Compile the installed SDK's own client contract in a private temporary directory.
        lib = ANDROID_SDK / "emulator/lib"
        with tempfile.TemporaryDirectory(prefix="nola-virtual-camera-") as tmp:
            rc = protoc.main(["protoc", f"-I{lib}", f"-I{Path(grpc_tools.__file__).parent / '_proto'}",
                              f"--python_out={tmp}", f"--grpc_python_out={tmp}", str(lib / "emulator_controller.proto")])
            require(rc == 0, "Could not compile the local Android emulator control API")
            sys.path.insert(0, tmp)
            try:
                from emulator_controller_pb2 import ParameterValue, PhysicalModelValue
                from emulator_controller_pb2_grpc import EmulatorControllerStub
            finally:
                sys.path.remove(tmp)
        metadata = (("authorization", "Bearer " + props["grpc.token"]),)
        # Face the 2 m wall poster at (-0.807, 0.320, 5.316). At this distance the
        # whole ticket fits the sensor while the table stays out of the way.
        with grpc.insecure_channel(f"127.0.0.1:{self.port}") as channel:
            client = EmulatorControllerStub(channel)
            for target, values in [(PhysicalModelValue.POSITION, [-1.882, 0.32, 3.454045]),
                                   (PhysicalModelValue.ROTATION, [0, -150, 0])]:
                client.setPhysicalModel(PhysicalModelValue(target=target, value=ParameterValue(data=values)),
                                        metadata=metadata, timeout=5)


def exercise_camera(apk, avd, evidence):
    with real_mobile_pairing_host() as host:
        invitation = host.invite("android-camera")
        with disposable_android(avd, camera=VirtualCamera(invitation)) as adb:
            phone = install(adb, apk, evidence)
            phone.shell("pm", "grant", PACKAGE, "android.permission.CAMERA")
            phone.start()
            phone.computers()
            phone.click("host_add_button", phone.page("host_add_button", "chat_setup_host"))
            phone.click("models_host_scan", phone.page("models_host_scan", "models_host_photo"))
            number = ZH["models_host_invite_number"].replace("%1$s", invitation.number)
            review = phone.wait("the rear camera to read the desktop QR code", lambda ns:
                                find(ns, "models_save_and_verify") is not None and any(label(n) == number for n in ns),
                                timeout=80)
            require(not host.bound(invitation), "The camera paired without confirmation")
            phone.check_storage(host, paired=False)
            phone.capture("pairing-camera-review-light")
            port = f"tcp:{host.relay_port}"
            phone.call("reverse", port, port)
            try:
                phone.click("models_save_and_verify", review)
                phone.wait("the camera pairing receipt", lambda ns:
                           find(ns, "models_web_host_disconnect") is not None and host.bound(invitation), timeout=65)
                phone.check_storage(host, paired=True)
                print("[PASS] Virtual rear camera, matching number, user confirmation and desktop receipt")
                phone.forget_in_chat(host)
                print("[PASS] Forgetting in chat kept its original target offline and cleared credentials across restart")
            finally:
                phone.call("shell", "am", "force-stop", PACKAGE, check=False)
                phone.call("reverse", "--remove", port, check=False)


def exercise_switch(phone, host, invitation, cleanup):
    port, token = host.direct_credentials()
    for local_port in (port, host.relay_port):
        route = f"tcp:{local_port}"
        phone.call("reverse", route, route)
        cleanup.callback(phone.call, "reverse", "--remove", route)

    phone.pair_direct(port, token)
    phone.check_storage(host, paired=True, relay=False, direct_token=token)
    baseline = host.relay_connection_count()
    require(baseline > 0, "The desktop is not connected to its isolated relay")
    print("  Direct connection verified", flush=True)
    phone.click("models_save_and_verify", phone.preview(host, invitation))
    phone.wait("the same desktop over relay", lambda ns: find(ns, "models_web_host_disconnect") is not None and
               find(ns, "models_save_and_verify") is None and host.bound(invitation), timeout=65)
    phone.check_storage(host, paired=True, direct_token=token)
    phone.manage_computer_from_chat()
    require(host.relay_connection_count() > baseline, "A live phone relay connection was not observed")
    print("  Relay connection verified for the same desktop", flush=True)
    phone.pair_direct(port, token)
    phone.check_storage(host, paired=True, relay=False, direct_token=token)
    deadline = time.monotonic() + 15
    while host.relay_connection_count() != baseline:
        require(time.monotonic() < deadline, "Retired phone relay remained open after switching to direct")
        time.sleep(0.4)
    print("  Retired relay credential and live connection were removed before restart", flush=True)
    phone.click("common_back")
    phone.wait("the prior chat bound to its original offline address", lambda ns:
               any(label(n).endswith(" · " + ZH["host_status_offline"]) for n in ns) and
               not any(label(n).endswith(" · " + ZH["host_status_online"]) for n in ns))
    phone.capture("pairing-switch-prior-chat-dark")
    phone.start()
    phone.computers()
    phone.click("models_web_host_disconnect")
    phone.click("chat_host_pairing_forget_confirm_action")
    phone.page("host_add_button", "chat_setup_host")
    phone.check_storage(host, paired=False, direct_token=token)
    phone.start()
    phone.computers()
    phone.page("host_add_button", "chat_setup_host")
    phone.check_storage(host, paired=False, direct_token=token)
    print("[PASS] Direct → relay → direct → forget left no credentials after cold restart")


def exercise(phone, host, invitation, *, switch_transport=False):
    port = f"tcp:{host.relay_port}"
    folder = f"/sdcard/Pictures/NolaPairing-{secrets.token_hex(6)}"
    image = folder + "/invitation.png"
    with ExitStack() as cleanup:
        cleanup.callback(phone.call, "shell", "am", "force-stop", PACKAGE, check=False)
        phone.start()
        phone.check_history_entry()
        phone.computers()
        phone.page("host_add_button", "chat_setup_host")
        phone.check_storage(host, paired=False)
        phone.shell("mkdir", "-p", folder)
        cleanup.callback(phone.call, "shell", "rmdir", folder, check=False)
        cleanup.callback(phone.call, "shell", "rm", "-f", image, check=False)
        phone.call("push", str(invitation.image), image)
        phone.shell("am", "broadcast", "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE", "-d", "file://" + image)
        if switch_transport:
            return exercise_switch(phone, host, invitation, cleanup)
        preview = phone.preview(host, invitation)
        phone.capture("pairing-number-light")
        phone.click("common_cancel", preview)
        phone.page("host_add_button", "chat_setup_host")
        require(not host.bound(invitation), "Dismissed invitation was bound to the computer")
        phone.check_storage(host, paired=False)

        # No port forwarding yet. A loopback refusal can arrive before Android draws the cancel button.
        phone.click("models_save_and_verify", phone.preview(host, invitation))
        offline = phone.wait("an offline error or pending verification", lambda ns:
                             find(ns, "models_host_relay_failed") is not None or
                             find(ns, "models_cancel_host_verification") is not None)
        if find(offline, "models_cancel_host_verification") is not None:
            phone.click("models_cancel_host_verification", offline)
        phone.page("models_save_and_verify", "models_web_host_relay_detected")
        phone.check_storage(host, paired=False)
        phone.start()
        phone.check_history_entry()
        phone.computers()
        phone.page("host_add_button", "chat_setup_host")
        require(not host.bound(invitation), "Offline verification was bound to the computer")
        phone.check_storage(host, paired=False)
        print("  The dismissed invitation and offline verification left no saved pairing", flush=True)

        phone.call("reverse", port, port)
        cleanup.callback(phone.call, "reverse", "--remove", port)
        phone.click("models_save_and_verify", phone.preview(host, invitation))
        phone.wait("successful pairing", lambda ns: find(ns, "models_web_host_disconnect") is not None and
                   any(ZH["host_status_online"] in label(n) for n in ns) and host.bound(invitation), timeout=65)
        phone.capture("pairing-connected-light")
        phone.check_storage(host, paired=True)
        print("  Verified the invitation number and received the authenticated desktop receipt", flush=True)

        computer = phone.open_paired_chat()
        phone.capture("pairing-reconnected-dark")
        phone.tap(computer)
        folders = phone.wait("the isolated computer workspace", lambda ns:
                   find(ns, "host_workspace_shared_roots") is not None and
                   any(label(n) == host.workspace.name for n in ns))
        require(find(folders, "chat_choose_conversation") is not None,
                "A new chat did not explain how to choose a workspace")
        require(all(find(folders, key) is None for key in
                    ("host_workspace_use_current", "host_workspace_custom_path", "host_workspace_use_default")),
                "A chat without a saved conversation exposed folder changes")
        phone.capture("pairing-workspace-dark")
        print("  Cold restart reconnected and opened the computer's shared workspace", flush=True)

        phone.shell("input", "keyevent", "KEYCODE_BACK")
        phone.click("common_back")
        phone.computers()
        phone.page("host_add_button", "models_web_host_disconnect")
        phone.check_new_pairing()
        nodes = phone.page("host_add_button", "models_web_host_disconnect")
        phone.check_storage(host, paired=True)
        phone.click("models_web_host_disconnect", nodes)
        phone.click("chat_host_pairing_forget_confirm_action")
        phone.wait("removal from the saved computers", lambda ns:
                   find(ns, "host_add_button") is not None and find(ns, "models_web_host_disconnect") is None)
        phone.start()
        phone.computers()
        phone.page("host_add_button", "chat_setup_host")
        phone.check_storage(host, paired=False)
        phone.capture("pairing-forgotten-light")
        print("  New pairing started empty. Forgetting removed the saved pairing across restart", flush=True)


def install(adb, apk, evidence):
    phone = Phone(adb, evidence)
    require(phone.shell("getprop", "ro.hardware").strip() in (b"ranchu", b"goldfish"),
            "A temporary Android emulator is required")
    phone.call("install", "-r", "-t", str(apk), timeout=120)
    phone.shell("cmd", "locale", "set-app-locales", PACKAGE, "--locales", "zh-Hans")
    return phone


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--avd", default="NolaVisualAudit_API35", help="Test-only emulator with an empty gallery")
    parser.add_argument("--apk", type=Path, help="Existing debug APK. Otherwise assemble the app and current Rust Core.")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--directory-only", action="store_true", help="Only check first launch with and without history")
    mode.add_argument("--camera", action="store_true", help="Use the Android virtual scene and real CameraX scanner")
    mode.add_argument("--switch-transport", action="store_true", help="Switch one desktop between direct and relay")
    args = parser.parse_args()
    apk = args.apk or assemble()
    require(apk.is_file(), "Debug APK not found")
    evidence = Path(os.environ.get("NOLA_E2E_EVIDENCE_DIR", ROOT / "build/e2e-evidence")) / "android-pairing"
    if args.camera:
        exercise_camera(apk, args.avd, evidence)
        return
    with disposable_android(args.avd) as adb:
        phone = install(adb, apk, evidence)
        if args.directory_only:
            phone.start()
            phone.check_history_entry()
            phone.shell("am", "force-stop", PACKAGE)
        else:
            with real_mobile_pairing_host() as host:
                exercise(phone, host, host.invite("android"), switch_transport=args.switch_transport)
            if args.switch_transport:
                return
        phone.check_fresh_entry()
    scenario = "directory" if args.directory_only else "pairing"
    print(f"Android {scenario} passed. Redacted app screenshots in {evidence}")


if __name__ == "__main__":
    main()
