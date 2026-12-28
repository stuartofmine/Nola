#!/usr/bin/env python3
"""
Real-environment all-pages visual & interaction E2E runner for Nola (iOS Simulator + Android Emulator).
Boots real emulators/simulators, runs real apps across ALL root tabs + Chat screen in Light & Dark modes,
records real screen videos (.mp4), captures real PNG screenshots of every page, and asserts real rendered
layout geometry (mobile chat composer input width >= 75% of screen width).
"""

import argparse
import json
import os
import re
import signal
import subprocess
import time
import xml.etree.ElementTree as ET
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ANDROID_SDK = Path(os.getenv("ANDROID_HOME") or os.getenv("ANDROID_SDK_ROOT") or Path.home() / "Library/Android/sdk")
ADB = str(ANDROID_SDK / "platform-tools/adb")
EMULATOR = str(ANDROID_SDK / "emulator/emulator")


def run(cmd, cwd=ROOT, check=True, capture=True, timeout=300, env=None):
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    res = subprocess.run(
        cmd,
        cwd=str(cwd),
        check=False,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.STDOUT if capture else None,
        text=True,
        timeout=timeout,
        env=merged_env,
    )
    if check and res.returncode != 0:
        out = (res.stdout or "")[-2500:]
        raise RuntimeError(f"Command failed ({res.returncode}): {' '.join(cmd)}\n{out}")
    return res


@contextmanager
def disposable_android(avd: str, *, port_offset: int = 0, camera=None):
    """Every operation targets our process's temporary overlay, including when other devices are present."""
    port = int(os.getenv("NOLA_E2E_EMULATOR_PORT", "5582")) + port_offset
    serial = f"emulator-{port}"
    adb = [ADB, "-s", serial]
    # An exited emulator can remain in the ADB roster briefly. Consecutive
    # light/dark runs must never attach to an existing device or kill it.
    disconnect_deadline = time.monotonic() + 5
    while any(line.startswith(serial + "\t") for line in run([ADB, "devices"], timeout=10).stdout.splitlines()):
        if time.monotonic() >= disconnect_deadline:
            raise RuntimeError(f"Android test port {port} is already in use")
        time.sleep(0.25)
    print(f"  Booting temporary {avd} on {serial}...")
    emulator = subprocess.Popen(
        [EMULATOR, "-avd", avd, "-port", str(port), "-read-only", "-no-snapshot", "-no-window",
         "-no-audio", "-no-boot-anim", "-gpu", "swiftshader_indirect", "-skin", "1080x2400",
         *(camera.emulator_args if camera else [])],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            if emulator.poll() is not None:
                raise RuntimeError(f"Unable to start {avd} on {serial}")
            boot = run([*adb, "shell", "getprop", "sys.boot_completed"], check=False, timeout=15)
            if boot.returncode == 0 and boot.stdout.strip() == "1":
                break
            time.sleep(2)
        else:
            raise RuntimeError("Android test emulator did not finish booting")
        names = run([*adb, "emu", "avd", "name"], timeout=15).stdout.splitlines()
        if emulator.poll() is not None or avd not in names:
            raise RuntimeError(f"Unexpected emulator on {serial}")
        run([*adb, "shell", "wm", "density", "420"])
        for scale in ("window_animation_scale", "transition_animation_scale", "animator_duration_scale"):
            run([*adb, "shell", "settings", "put", "global", scale, "0"])
        if camera:
            camera.aim(emulator.pid, avd, port)
        yield adb
    finally:
        if emulator.poll() is None:
            emulator.terminate()
            try:
                emulator.wait(timeout=20)
            except subprocess.TimeoutExpired:
                emulator.kill()
                emulator.wait()


def parse_bounds(bounds_str):
    m = re.match(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", bounds_str or "")
    if not m:
        return None
    x1, y1, x2, y2 = map(int, m.groups())
    return (x1, y1, x2, y2)


def adb_screencap(adb, dest: Path):
    with open(dest, "wb") as f:
        subprocess.run([*adb, "exec-out", "screencap", "-p"], stdout=f, check=True)
    print(f"  Captured {dest.name}")


def adb_dump_xml(adb):
    for attempt in range(4):
        try:
            result = run([*adb, "shell", "uiautomator", "dump", "/sdcard/nola_ui.xml"], check=False, timeout=20)
            if result.returncode == 0 and "dumped to" in result.stdout:
                return run([*adb, "shell", "cat", "/sdcard/nola_ui.xml"], timeout=20).stdout
            failure = result.stdout.strip()
        except subprocess.TimeoutExpired:
            # A newly booted device can stall during the first accessibility snapshot.
            # Only use a file produced by a completed dump, never a previous screen.
            failure = "UI Automator timed out"
        if attempt < 3:
            time.sleep(0.5)
    raise RuntimeError(f"Android view hierarchy unavailable: {failure}")


def android_catalogs():
    # Read the same translations as the app. The conversation search string
    # and the tab names live in different resource files.
    res = ROOT / "apps/android/app/src/main/res"
    for folder in sorted(res.glob("values*")):
        if not (folder / "strings.xml").exists():
            continue
        yield {
            item.attrib["name"]: "".join(item.itertext()).strip().replace("\\'", "'").replace('\\"', '"')
            for file in folder.glob("*.xml") for item in ET.parse(file).findall("string")
        }


def android_labels(root):
    return {value for node in root.iter("node") if node.get("package") == "com.nola"
            for attr in ("text", "content-desc") if (value := node.get(attr))}


def wait_for_android(adb, check, description):
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        root = ET.fromstring(adb_dump_xml(adb))
        if check(root, android_labels(root)):
            return root
        time.sleep(0.25)
    visible = android_labels(root)
    keys = sorted({key for catalog in android_catalogs() for key, value in catalog.items() if value in visible})
    raise RuntimeError(f"Android did not show {description}. Visible resource keys: {', '.join(keys[:32])}")


def android_selected(root, label):
    return any(node.get("selected") == "true" and label in android_labels(node) for node in root.iter("node"))


def tap_android(adb, root, label):
    # Compose omits the accessibility click action on an already selected tab.
    if android_selected(root, label):
        return
    # Tap a visible enabled control in the app. Text may be a child of the
    # clickable element, and the same label can also be a static page title.
    for node in reversed(list(root.iter("node"))):
        if node.get("clickable") != "true" or node.get("enabled") != "true" or label not in android_labels(node):
            continue
        bounds = parse_bounds(node.get("bounds", ""))
        if bounds and bounds[0] < bounds[2] and bounds[1] < bounds[3]:
            left, top, right, bottom = bounds
            run([*adb, "shell", "input", "tap", str((left + right) // 2), str((top + bottom) // 2)])
            return
    raise RuntimeError(f"Missing Android action: {label}")


def android_page(adb, copy, *keys, selected=None):
    expected = {copy[key] for key in keys}

    def ready(root, visible):
        return expected <= visible and (not selected or android_selected(root, copy[selected]))

    return wait_for_android(adb, ready, ", ".join(keys + ((selected,) if selected else ())))


def check_android_pairing_sheet(adb, out_dir: Path, mode: str, copy):
    sheet = android_page(adb, copy, "models_host_direction", "models_web_host_setup_start", "models_host_scan",
                         "models_host_photo", "models_web_host_paste_setup", "models_web_host_setup_title")
    fields = ("models_host_url", "models_access_token")
    if android_labels(sheet).intersection(copy[key] for key in fields):
        raise RuntimeError("Manual credentials were requested before choosing the connection method")
    adb_screencap(adb, out_dir / f"android_connect_host_{mode}.png")
    tap_android(adb, sheet, copy["models_web_host_setup_title"])
    manual = android_page(adb, copy, *fields, "models_web_host_setup_lan", "models_save_and_verify")
    if copy["models_web_host_setup_start"] in android_labels(manual):
        raise RuntimeError("Manual entry still shows QR setup instructions above the credential fields")
    adb_screencap(adb, out_dir / f"android_connect_manual_{mode}.png")


def assert_android_composer_width(root, *, tablet_action=None):
    # The root is the UI Automator hierarchy. Measure in the app window,
    # regardless of the AVD resolution, orientation or system insets.
    frames = [(node, bounds) for node in root.iter("node") if node.get("package") == "com.nola"
              and (bounds := parse_bounds(node.get("bounds", "")))]
    width = max((b[2] - b[0] for _, b in frames), default=0)
    height = max((b[3] for _, b in frames), default=0)
    inputs = [b for node, b in frames if node.get("class") == "android.widget.EditText" and b[1] > height / 2]
    if not width or not inputs:
        raise RuntimeError("Android did not display a bottom chat composer")
    left, _, right, _ = max(inputs, key=lambda b: b[2] - b[0])
    field = right - left
    print(f"  [Android geometry] chat composer input width = {field}/{width}px ({field / width:.1%})")
    if tablet_action is not None:
        # At 160 dpi the 760 dp reading column has 20 dp text insets.
        # Check both edges against the visible setup row, not the rail or
        # the physical display, which can extend far past the chat column.
        rows = [b for node, b in frames if node.get("clickable") == "true" and tablet_action in android_labels(node)]
        if width < 1000 or field < 720 or not any(abs(b[0] - left) <= 12 and abs(b[2] - right) <= 12 for b in rows):
            raise RuntimeError(f"Tablet chat columns do not align: input [{left}, {right}], setup {rows}")
    elif field < width * 0.75:
        raise RuntimeError(f"Android mobile composer input width too narrow: {field}/{width}px")


def run_android_visual_e2e(out_dir: Path, avd: str, *, tablet=False):
    print(f"\n==> [Android All-Pages Real Visual E2E] AVD={avd}, out={out_dir}")
    out_dir.mkdir(parents=True, exist_ok=True)

    print("  Building Android debug APK...")
    # Let the app's normal Cargo dependency check refresh both ABI archives.
    # Skipping it can package a stale Core or fail on a clean checkout.
    run(["./gradlew", "assembleDebug"], cwd=ROOT / "apps/android", timeout=1800)
    apk = ROOT / "apps/android/app/build/outputs/apk/debug/app-debug.apk"
    if not apk.exists():
        raise RuntimeError(f"APK not found at {apk}")

    with disposable_android(avd) as adb:
        if tablet:
            run([*adb, "shell", "wm", "size", "1200x1920"])
            run([*adb, "shell", "wm", "density", "160"])
        print("  Installing com.nola...")
        run([*adb, "install", "-r", str(apk)], timeout=120)

        rec_proc = subprocess.Popen(
            [*adb, "shell", "screenrecord", "--time-limit", "120", "/sdcard/nola_e2e.mp4"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            for mode, night_val in (("light", "no"), ("dark", "yes")):
                run([*adb, "shell", "cmd", "uimode", "night", night_val], check=False)
                run([*adb, "shell", "am", "force-stop", "com.nola"], check=False)
                run([*adb, "shell", "am", "start", "-n", "com.nola/.MainActivity"])
                # A fresh profile has no search field. Match the active resource
                # locale and wait for a usable empty action or a populated list.
                catalogs = list(android_catalogs())
                tabs = ("tab_chat", "tab_connections", "tab_workbench", "tab_settings")

                def matches(catalog, visible):
                    return (all(catalog[key] in visible for key in (*tabs, "chat_new_chat"))
                            and any(catalog[key] in visible for key in ("conversations_empty_message", "conversations_search_title")))

                def welcome(catalog, visible):
                    return all(catalog[key] in visible for key in ("onboarding_guide_action_later", "chat_setup_host",
                                                                  "models_service_tab", "models_local_models"))

                entry = wait_for_android(adb, lambda _, labels: any(matches(c, labels) or welcome(c, labels)
                                                                   for c in catalogs), "onboarding or the chat list")
                labels = android_labels(entry)
                choice = next((c for c in catalogs if welcome(c, labels)), None)
                if choice:
                    adb_screencap(adb, out_dir / f"android_welcome_{mode}.png")
                    # Start with the non-default section. A tap that merely closes
                    # onboarding must not pass as a successful setup route.
                    tap_android(adb, entry, choice["models_service_tab"])
                    android_page(adb, choice, "models_connections_api_title", "models_chatgpt_sign_in_button", selected="models_service_tab")
                    adb_screencap(adb, out_dir / f"android_welcome_providers_{mode}.png")
                    run([*adb, "shell", "input", "keyevent", "KEYCODE_BACK"])
                    directory = wait_for_android(adb, lambda _, visible: matches(choice, visible), "the chat list")
                    copy = choice
                else:
                    directory = entry
                    copy = next(c for c in catalogs if matches(c, labels))
                adb_screencap(adb, out_dir / f"android_conversations_{mode}.png")

                # Navigate by the actual controls, including the shared Workspace
                # segments. A stale tab order must not produce mislabeled evidence.
                tap_android(adb, directory, copy["tab_connections"])
                connections = android_page(adb, copy, "models_web_host", "models_service_tab", "models_local_models")
                tap_android(adb, connections, copy["models_web_host"])
                computer = android_page(adb, copy, "chat_setup_host", selected="models_web_host")
                adb_screencap(adb, out_dir / f"android_connections_{mode}.png")
                # Discovery is an explicit action. It must end when this section
                # is left, even when the tab retains its original ViewModel.
                tap_android(adb, computer, copy["host_lan_discover_button"])
                searching = android_page(adb, copy, "host_lan_discovering", "models_stop")
                adb_screencap(adb, out_dir / f"android_lan_search_{mode}.png")
                tap_android(adb, searching, copy["models_service_tab"])
                providers = android_page(adb, copy, "models_connections_api_title", "models_chatgpt_sign_in_button", selected="models_service_tab")
                if copy["models_provider_presets"] in android_labels(providers):
                    raise RuntimeError("The API editor opened without a provider choice")
                adb_screencap(adb, out_dir / f"android_providers_{mode}.png")
                tap_android(adb, providers, copy["models_web_host"])
                idle = android_page(adb, copy, "host_lan_discover_button", selected="models_web_host")
                tap_android(adb, idle, copy["host_lan_discover_button"])
                searching = android_page(adb, copy, "host_lan_discovering", "models_stop")
                tap_android(adb, searching, copy["models_stop"])
                idle = android_page(adb, copy, "host_lan_discover_button")
                tap_android(adb, idle, copy["host_lan_discover_button"])
                android_page(adb, copy, "host_lan_discovering", "models_stop")
                # Returning from Home must not leave the multicast lock held.
                run([*adb, "shell", "input", "keyevent", "KEYCODE_HOME"])
                run([*adb, "shell", "am", "start", "-W", "-n", "com.nola/.MainActivity"])
                idle = android_page(adb, copy, "host_lan_discover_button", selected="models_web_host")
                tap_android(adb, idle, copy["models_service_tab"])
                providers = android_page(adb, copy, "models_connections_api_title", selected="models_service_tab")

                tap_android(adb, providers, copy["tab_workbench"])
                workspace = android_page(adb, copy, "tab_activity", "tab_information")
                tap_android(adb, workspace, copy["tab_activity"])
                activity = android_page(adb, copy, "activity_tab_running", "activity_tab_automation", selected="tab_activity")
                adb_screencap(adb, out_dir / f"android_activity_{mode}.png")
                for key in ("activity_tab_running", "activity_tab_automation"):
                    tap_android(adb, activity, copy[key])
                    activity = android_page(adb, copy, selected=key)
                automation = android_page(adb, copy, "activity_view_automations")
                adb_screencap(adb, out_dir / f"android_automation_filter_{mode}.png")
                tap_android(adb, automation, copy["activity_view_automations"])
                android_page(adb, copy, "scheduled_action_editor_new")
                adb_screencap(adb, out_dir / f"android_plans_{mode}.png")
                run([*adb, "shell", "input", "keyevent", "KEYCODE_BACK"])

                workspace = android_page(adb, copy, "tab_information", "tab_activity")
                tap_android(adb, workspace, copy["tab_information"])
                library = android_page(adb, copy, "information_search_placeholder", selected="tab_information")
                adb_screencap(adb, out_dir / f"android_library_{mode}.png")
                tap_android(adb, library, copy["tab_settings"])
                settings = android_page(adb, copy, "settings_general")
                if copy["models_service_tab"] in android_labels(settings):
                    raise RuntimeError("Settings still contains a duplicate model provider entry")
                adb_screencap(adb, out_dir / f"android_settings_{mode}.png")

                tap_android(adb, settings, copy["tab_chat"])
                directory = android_page(adb, copy, "chat_new_chat")
                tap_android(adb, directory, copy["chat_new_chat"])
                chat = android_page(adb, copy, "chat_setup_host", "chat_add_model_cta")
                adb_screencap(adb, out_dir / f"android_chat_{mode}.png")
                assert_android_composer_width(chat, tablet_action=copy["chat_add_model_cta"] if tablet else None)
                tap_android(adb, chat, copy["chat_setup_host"])
                check_android_pairing_sheet(adb, out_dir, mode, copy)
                run([*adb, "shell", "input", "keyevent", "KEYCODE_BACK"])
                chat = android_page(adb, copy, "chat_add_model_cta")
                tap_android(adb, chat, copy["chat_add_model_cta"])
                choices = android_page(adb, copy, "models_connections_api_title", selected="models_service_tab")
                tap_android(adb, choices, copy["models_connections_api_title"])
                editor = android_page(adb, copy, "models_provider_presets", selected="models_service_tab")
                adb_screencap(adb, out_dir / f"android_model_setup_{mode}.png")
                tap_android(adb, editor, copy["models_provider_presets"])
                choices = wait_for_android(adb, lambda _, labels: "OpenAI" in labels, "the OpenAI provider")
                adb_screencap(adb, out_dir / f"android_model_choices_{mode}.png")
                tap_android(adb, choices, "OpenAI")
                wait_for_android(adb, lambda _, labels: "https://api.openai.com/v1" in labels, "the selected endpoint")
                adb_screencap(adb, out_dir / f"android_model_key_{mode}.png")
        finally:
            run([*adb, "shell", "pkill", "-INT", "screenrecord"], check=False)
            time.sleep(2)
            rec_proc.terminate()
            try:
                rec_proc.wait(timeout=5)
            except Exception:
                rec_proc.kill()
            mp4 = out_dir / "android_e2e_recording.mp4"
            pull_res = run([*adb, "pull", "/sdcard/nola_e2e.mp4", str(mp4)], check=False)
            if pull_res.returncode == 0 and mp4.exists():
                print(f"  Saved screen recording: {mp4} ({mp4.stat().st_size} bytes)")
    print("==> [Android All-Pages Real Visual E2E] PASSED")


def find_or_create_ios_simulator():
    out = run(["xcrun", "simctl", "list", "devices", "-j"]).stdout
    data = json.loads(out)
    for runtime_id, devices in data.get("devices", {}).items():
        if "iOS" not in runtime_id:
            continue
        for dev in devices:
            if dev.get("isAvailable") and dev.get("name") == "Nola-Visual-iPhone16Pro":
                return dev["udid"], dev["name"], dev.get("state") == "Booted"
    runtimes_out = run(["xcrun", "simctl", "list", "runtimes", "-j"]).stdout
    runtimes = [r for r in json.loads(runtimes_out).get("runtimes", []) if r.get("isAvailable") and "iOS" in r.get("identifier", "")]
    if not runtimes:
        raise RuntimeError("No available iOS Simulator runtime found")
    runtime_id = runtimes[-1]["identifier"]
    udid = run([
        "xcrun", "simctl", "create", "Nola-Visual-iPhone16Pro",
        "com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro", runtime_id
    ]).stdout.strip()
    return udid, "Nola-Visual-iPhone16Pro", False


def run_ios_visual_e2e(out_dir: Path):
    print(f"\n==> [iOS Simulator All-Pages Real Visual E2E] out={out_dir}")
    out_dir.mkdir(parents=True, exist_ok=True)

    udid, name, was_booted = find_or_create_ios_simulator()
    print(f"  Using iOS Simulator: {name} ({udid})")
    run(["xcrun", "simctl", "boot", udid], check=False)
    run(["xcrun", "simctl", "bootstatus", udid, "-b"], timeout=120)
    appearance = run(["xcrun", "simctl", "ui", udid, "appearance"], check=False).stdout.strip().lower()
    try:
        mp4 = out_dir / "ios_e2e_recording.mp4"
        rec_proc = subprocess.Popen(
            ["xcrun", "simctl", "io", udid, "recordVideo", "--codec=h264", "--force", str(mp4)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            for mode in ("light", "dark"):
                print(f"  Running iOS all-pages XCUITest walkthrough ({mode})...")
                run(["xcrun", "simctl", "ui", udid, "appearance", mode], check=False)
                run(
                    [
                        "xcodebuild", "test",
                        "-project", "apple/Nola.xcodeproj",
                        "-scheme", "Nola",
                        "-configuration", "Test",
                        "-destination", f"platform=iOS Simulator,id={udid}",
                        "-parallel-testing-enabled", "NO",
                        "ARCHS=arm64", "ONLY_ACTIVE_ARCH=YES", "CODE_SIGN_IDENTITY=-",
                        "-only-testing:NolaUITests/IOSRealModelE2ETests/testAllPagesVisualWalkthroughAndComposerGeometry",
                    ],
                    env={
                        "TEST_RUNNER_NOLA_IOS_VISUAL_AUDIT_DIR": str(out_dir),
                        "TEST_RUNNER_NOLA_IOS_VISUAL_APPEARANCE": mode,
                    },
                    timeout=1200,
                )
        finally:
            rec_proc.send_signal(signal.SIGINT)
            try:
                rec_proc.wait(timeout=10)
            except Exception:
                rec_proc.kill()
            if mp4.exists():
                print(f"  Saved screen recording: {mp4} ({mp4.stat().st_size} bytes)")
        pngs = sorted(out_dir.glob("ios_*.png"))
        print(f"  Captured {len(pngs)} iOS screenshots: {[p.name for p in pngs]}")
        if len(pngs) < 10:
            raise RuntimeError(f"Expected >= 10 iOS all-pages screenshots (5 pages x Light/Dark), got {len(pngs)}")
    finally:
        if appearance in ("light", "dark"):
            run(["xcrun", "simctl", "ui", udid, "appearance", appearance], check=False)
        if not was_booted:
            run(["xcrun", "simctl", "shutdown", udid], check=False)
    print("==> [iOS Simulator All-Pages Real Visual E2E] PASSED")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--platform", choices=["ios", "android", "all"], default="all")
    parser.add_argument("--out", default=str(ROOT / "build/e2e-evidence/mobile"))
    parser.add_argument("--avd", default="NolaVisualAudit_API35")
    parser.add_argument("--android-tablet", action="store_true", help="Exercise a 1200×1920 tablet at 160 dpi")
    args = parser.parse_args()

    out_dir = Path(args.out)
    if args.platform in ("ios", "all"):
        run_ios_visual_e2e(out_dir / "ios")
    if args.platform in ("android", "all"):
        run_android_visual_e2e(out_dir / ("android-tablet" if args.android_tablet else "android"), args.avd,
                               tablet=args.android_tablet)


if __name__ == "__main__":
    main()
