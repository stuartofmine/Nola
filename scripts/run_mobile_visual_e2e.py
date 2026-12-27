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
    if any(line.startswith(serial + "\t") for line in run([ADB, "devices"]).stdout.splitlines()):
        raise RuntimeError(f"Android test port {port} is already in use")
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


def adb_tap_matching(adb, xml_text, keywords, fallback_xy=None, *, exact=False):
    for node in ET.fromstring(xml_text).iter("node"):
        text = (node.attrib.get("text", "") or "").strip().lower()
        desc = (node.attrib.get("content-desc", "") or "").strip().lower()
        if text in keywords or desc in keywords or (not exact and any(k in desc for k in keywords)):
            b = parse_bounds(node.attrib.get("bounds", ""))
            if b:
                cx, cy = (b[0] + b[2]) // 2, (b[1] + b[3]) // 2
                run([*adb, "shell", "input", "tap", str(cx), str(cy)])
                return True
    if fallback_xy:
        run([*adb, "shell", "input", "tap", str(fallback_xy[0]), str(fallback_xy[1])])
        return True
    return False


def check_android_pairing_sheet(adb, out_dir: Path, mode: str):
    # Match the translated controls in the running APK rather than a retired help prompt.
    res = ROOT / "apps/android/app/src/main/res"
    catalogs = [
        {item.attrib["name"]: item.text for item in ET.parse(res / name / "strings.xml").findall("string")}
        for name in ("values", "values-zh")
    ]

    def labels(xml):
        return {node.get("text") or node.get("content-desc") for node in ET.fromstring(xml).iter("node")
                if node.get("package") == "com.nola"}

    entry = ("models_host_direction", "models_web_host_setup_start", "models_host_scan",
             "models_host_photo", "models_web_host_paste_setup", "models_web_host_setup_title")
    deadline = time.monotonic() + 25
    while time.monotonic() < deadline:
        sheet = adb_dump_xml(adb)
        visible = labels(sheet)
        copy = next((d for d in catalogs if all(d[key] in visible for key in entry)), None)
        if copy is not None:
            break
        time.sleep(0.25)
    else:
        raise RuntimeError("The phone control direction, desktop instructions or pairing actions are missing")
    fields = (copy["models_host_url"], copy["models_access_token"])
    if any(label in visible for label in fields):
        raise RuntimeError("Manual credentials were requested before choosing the connection method")
    adb_screencap(adb, out_dir / f"android_connect_host_{mode}.png")
    if not adb_tap_matching(adb, sheet, (copy["models_web_host_setup_title"].lower(),), exact=True):
        raise RuntimeError("Could not open manual connection")
    details = adb_dump_xml(adb)
    if not set(fields).issubset(labels(details)):
        raise RuntimeError("Manual connection is missing the host address or token field")
    adb_screencap(adb, out_dir / f"android_connect_manual_{mode}.png")


def assert_android_composer_width(xml_text, screen_width=1080):
    root = ET.fromstring(xml_text)
    best_width = 0
    best_node = None
    for node in root.iter("node"):
        cls = node.attrib.get("class", "")
        res_id = node.attrib.get("resource-id", "")
        desc = node.attrib.get("content-desc", "")
        b = parse_bounds(node.attrib.get("bounds", ""))
        if not b:
            continue
        if ("EditText" in cls or "chat.composer.input" in res_id or "chat.composer.input" in desc) and b[1] > 1000:
            w = b[2] - b[0]
            if w > best_width:
                best_width = w
                best_node = (cls, res_id, b)
    if best_node is None:
        raise RuntimeError("Android real UI check failed: could not find bottom chat composer EditText (y1 > 1000)")
    ratio = best_width / float(screen_width)
    print(f"  [Android geometry] chat composer input width = {best_width}/{screen_width}px ({ratio*100:.1f}%) bounds={best_node[2]}")
    if ratio < 0.75:
        raise RuntimeError(
            f"Android mobile composer input width too narrow: {best_width}/{screen_width}px ({ratio*100:.1f}% < 75%)"
        )


def run_android_visual_e2e(out_dir: Path, avd: str):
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
                # A fresh profile has no search field. Require the empty message
                # and a real new-chat action, or the populated list's search bar.
                deadline = time.monotonic() + 30
                while time.monotonic() < deadline:
                    time.sleep(1)
                    list_xml = adb_dump_xml(adb)
                    nodes = [node for node in ET.fromstring(list_xml).iter("node")
                             if node.get("package") == "com.nola" and node.get("enabled") == "true"]
                    has_search = any(node.get("class") == "android.widget.EditText"
                                     and (bounds := parse_bounds(node.get("bounds"))) and bounds[1] < 1000
                                     for node in nodes)
                    labels = {node.get("text") for node in nodes}
                    has_empty_action = bool(labels & {"Start a new chat to begin", "新建对话即可开始"}
                                            and labels & {"New Chat", "新建对话"})
                    if has_search or has_empty_action:
                        break
                else:
                    raise RuntimeError(f"Neither a conversation list nor a new-chat empty state appeared in {mode} mode")
                adb_screencap(adb, out_dir / f"android_conversations_{mode}.png")

                # 2. Activity tab
                adb_tap_matching(adb, list_xml, ("activity", "活动", "动态"), fallback_xy=(405, 2240))
                time.sleep(1.5)
                adb_screencap(adb, out_dir / f"android_activity_{mode}.png")

                for tab, labels in (("running", ("running", "运行中")), ("automation", ("automation", "自动化")), ("all", ("all", "全部"))):
                    # The calendar button named “Automations” opens a different page.
                    if not adb_tap_matching(adb, adb_dump_xml(adb), labels, exact=True):
                        raise RuntimeError(f"Missing Android activity filter {tab}")
                    current = ET.fromstring(adb_dump_xml(adb))
                    if not any(node.get("selected") == "true" and any(
                            child.get("text", "").lower() in labels or child.get("content-desc", "").lower() in labels
                            for child in node.iter("node")) for node in current.iter("node")):
                        raise RuntimeError(f"Activity filter {tab} did not activate on first tap")
                    if tab == "automation":
                        adb_screencap(adb, out_dir / f"android_automation_filter_{mode}.png")

                activity_xml = adb_dump_xml(adb)
                if not adb_tap_matching(adb, activity_xml, ("view automations", "查看自动化"), exact=True):
                    raise RuntimeError("Missing Android activity guide to automations")
                plans_xml = adb_dump_xml(adb)
                if not any(label in plans_xml.lower() for label in ("new scheduled action", "new automation", "新建定时动作", "新建自动化")):
                    raise RuntimeError("Android activity guide did not open automations")
                adb_screencap(adb, out_dir / f"android_plans_{mode}.png")
                run([*adb, "shell", "input", "keyevent", "KEYCODE_BACK"])
                list_xml = adb_dump_xml(adb)

                # 3. Library tab
                adb_tap_matching(adb, list_xml, ("library", "资料", "资料库"), fallback_xy=(675, 2240))
                time.sleep(1.5)
                adb_screencap(adb, out_dir / f"android_library_{mode}.png")

                # 4. Settings tab
                adb_tap_matching(adb, list_xml, ("settings", "设置"), fallback_xy=(945, 2240))
                time.sleep(1.5)
                adb_screencap(adb, out_dir / f"android_settings_{mode}.png")

                # 5. Back to Chat tab -> open New Chat -> assert full-width composer
                settings_xml = adb_dump_xml(adb)
                adb_tap_matching(adb, settings_xml, ("chat", "对话"), fallback_xy=(135, 2240))
                time.sleep(1.5)
                chat_list_xml = adb_dump_xml(adb)
                adb_tap_matching(adb, chat_list_xml, ("new chat", "new conversation", "新对话", "新建"), fallback_xy=(960, 155))
                time.sleep(2.5)
                chat_xml = adb_dump_xml(adb)
                assert_android_composer_width(chat_xml, screen_width=1080)
                adb_screencap(adb, out_dir / f"android_chat_{mode}.png")
                if not adb_tap_matching(adb, chat_xml, ("connect to nola on your computer", "连接电脑上的 nola")):
                    raise RuntimeError("Missing direct host pairing entry in a new conversation")
                check_android_pairing_sheet(adb, out_dir, mode)
                run([*adb, "shell", "input", "keyevent", "KEYCODE_BACK"])
                if not adb_tap_matching(adb, adb_dump_xml(adb), ("add a model", "添加模型")):
                    raise RuntimeError("Could not open model setup from an empty conversation")
                editor = adb_dump_xml(adb)
                adb_screencap(adb, out_dir / f"android_model_setup_{mode}.png")
                if not adb_tap_matching(adb, editor, ("choose a provider", "选择服务商")):
                    raise RuntimeError("Missing provider selector in the model editor")
                choices = adb_dump_xml(adb)
                adb_screencap(adb, out_dir / f"android_model_choices_{mode}.png")
                if not adb_tap_matching(adb, choices, ("openai",)):
                    raise RuntimeError("Core provider list did not expose OpenAI")
                selected = adb_dump_xml(adb)
                adb_screencap(adb, out_dir / f"android_model_key_{mode}.png")
                if "https://api.openai.com/v1" not in selected:
                    raise RuntimeError("The selected provider did not populate its endpoint")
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
    args = parser.parse_args()

    out_dir = Path(args.out)
    if args.platform in ("ios", "all"):
        run_ios_visual_e2e(out_dir / "ios")
    if args.platform in ("android", "all"):
        run_android_visual_e2e(out_dir / "android", args.avd)


if __name__ == "__main__":
    main()
