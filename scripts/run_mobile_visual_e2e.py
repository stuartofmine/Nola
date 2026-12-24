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
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ANDROID_SDK = Path.home() / "Library/Android/sdk"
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


def wait_for_adb_boot(timeout_sec=150):
    deadline = time.time() + timeout_sec
    while time.time() < deadline:
        r = run([ADB, "shell", "getprop", "sys.boot_completed"], check=False)
        if r.returncode == 0 and (r.stdout or "").strip() == "1":
            return True
        time.sleep(2)
    raise RuntimeError("Android emulator did not finish booting in time")


def parse_bounds(bounds_str):
    m = re.match(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", bounds_str or "")
    if not m:
        return None
    x1, y1, x2, y2 = map(int, m.groups())
    return (x1, y1, x2, y2)


def adb_screencap(dest: Path):
    with open(dest, "wb") as f:
        subprocess.run([ADB, "exec-out", "screencap", "-p"], stdout=f, check=True)
    print(f"  Captured {dest.name}")


def adb_dump_xml():
    run([ADB, "shell", "uiautomator", "dump", "/sdcard/nola_ui.xml"])
    return run([ADB, "shell", "cat", "/sdcard/nola_ui.xml"]).stdout


def adb_tap_matching(xml_text, keywords, fallback_xy=None):
    for node in ET.fromstring(xml_text).iter("node"):
        text = (node.attrib.get("text", "") or "").strip().lower()
        desc = (node.attrib.get("content-desc", "") or "").strip().lower()
        if any(k == text or k in desc for k in keywords):
            b = parse_bounds(node.attrib.get("bounds", ""))
            if b:
                cx, cy = (b[0] + b[2]) // 2, (b[1] + b[3]) // 2
                run([ADB, "shell", "input", "tap", str(cx), str(cy)])
                return True
    if fallback_xy:
        run([ADB, "shell", "input", "tap", str(fallback_xy[0]), str(fallback_xy[1])])
        return True
    return False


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
    run(["./gradlew", "assembleDebug", "-x", "buildRustCore"], cwd=ROOT / "apps/android", timeout=300)
    apk = ROOT / "apps/android/app/build/outputs/apk/debug/app-debug.apk"
    if not apk.exists():
        raise RuntimeError(f"APK not found at {apk}")

    run([ADB, "start-server"], check=False)
    existing = run([ADB, "devices"], check=False).stdout or ""
    started_emu = None
    if "emulator-" not in existing:
        print(f"  Booting Android Emulator ({avd})...")
        started_emu = subprocess.Popen(
            [EMULATOR, "-avd", avd, "-no-window", "-no-audio", "-no-boot-anim", "-gpu", "swiftshader_indirect", "-skin", "1080x2400"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
    try:
        wait_for_adb_boot(150)
        run([ADB, "shell", "wm", "density", "420"], check=False)
        for scale in ("window_animation_scale", "transition_animation_scale", "animator_duration_scale"):
            run([ADB, "shell", "settings", "put", "global", scale, "0"], check=False)

        print("  Installing com.nola...")
        run([ADB, "install", "-r", str(apk)], timeout=120)

        rec_proc = subprocess.Popen(
            [ADB, "shell", "screenrecord", "--time-limit", "120", "/sdcard/nola_e2e.mp4"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            for mode, night_val in (("light", "no"), ("dark", "yes")):
                run([ADB, "shell", "cmd", "uimode", "night", night_val], check=False)
                run([ADB, "shell", "am", "force-stop", "com.nola"], check=False)
                run([ADB, "shell", "am", "start", "-n", "com.nola/.MainActivity"])
                # Wait for the conversations search field before capturing a cold launch.
                deadline = time.monotonic() + 30
                while time.monotonic() < deadline:
                    time.sleep(1)
                    list_xml = adb_dump_xml()
                    if any(node.get("package") == "com.nola" and node.get("class") == "android.widget.EditText"
                           and (bounds := parse_bounds(node.get("bounds"))) and bounds[1] < 1000
                           for node in ET.fromstring(list_xml).iter("node")):
                        break
                else:
                    raise RuntimeError(f"Conversations search field did not appear in {mode} mode")
                adb_screencap(out_dir / f"android_conversations_{mode}.png")

                # 2. Activity tab
                adb_tap_matching(list_xml, ("activity", "活动", "动态"), fallback_xy=(405, 2240))
                time.sleep(1.5)
                adb_screencap(out_dir / f"android_activity_{mode}.png")

                for tab, labels in (("running", ("running", "运行中")), ("automation", ("automation", "自动化")), ("all", ("all", "全部"))):
                    if not adb_tap_matching(adb_dump_xml(), labels):
                        raise RuntimeError(f"Missing Android activity filter {tab}")
                    current = ET.fromstring(adb_dump_xml())
                    if not any(node.get("selected") == "true" and any(
                            child.get("text", "").lower() in labels or child.get("content-desc", "").lower() in labels
                            for child in node.iter("node")) for node in current.iter("node")):
                        raise RuntimeError(f"Activity filter {tab} did not activate on first tap")
                    if tab == "automation":
                        adb_screencap(out_dir / f"android_automation_filter_{mode}.png")

                # 3. Library tab
                adb_tap_matching(list_xml, ("library", "资料", "资料库"), fallback_xy=(675, 2240))
                time.sleep(1.5)
                adb_screencap(out_dir / f"android_library_{mode}.png")

                # 4. Settings tab
                adb_tap_matching(list_xml, ("settings", "设置"), fallback_xy=(945, 2240))
                time.sleep(1.5)
                adb_screencap(out_dir / f"android_settings_{mode}.png")

                # 5. Back to Chat tab -> open New Chat -> assert full-width composer
                settings_xml = adb_dump_xml()
                adb_tap_matching(settings_xml, ("chat", "对话"), fallback_xy=(135, 2240))
                time.sleep(1.5)
                chat_list_xml = adb_dump_xml()
                adb_tap_matching(chat_list_xml, ("new chat", "new conversation", "新对话", "新建"), fallback_xy=(960, 155))
                time.sleep(2.5)
                chat_xml = adb_dump_xml()
                assert_android_composer_width(chat_xml, screen_width=1080)
                adb_screencap(out_dir / f"android_chat_{mode}.png")
        finally:
            run([ADB, "shell", "pkill", "-INT", "screenrecord"], check=False)
            time.sleep(2)
            rec_proc.terminate()
            try:
                rec_proc.wait(timeout=5)
            except Exception:
                rec_proc.kill()
            mp4 = out_dir / "android_e2e_recording.mp4"
            pull_res = run([ADB, "pull", "/sdcard/nola_e2e.mp4", str(mp4)], check=False)
            if pull_res.returncode == 0 and mp4.exists():
                print(f"  Saved screen recording: {mp4} ({mp4.stat().st_size} bytes)")
    finally:
        if started_emu is not None:
            run([ADB, "emu", "kill"], check=False)
            try:
                started_emu.wait(timeout=15)
            except Exception:
                started_emu.kill()
    print("==> [Android All-Pages Real Visual E2E] PASSED")


def find_or_create_ios_simulator():
    out = run(["xcrun", "simctl", "list", "devices", "-j"]).stdout
    data = json.loads(out)
    for runtime_id, devices in data.get("devices", {}).items():
        if "iOS" not in runtime_id:
            continue
        for dev in devices:
            if dev.get("isAvailable") and "iPhone" in dev.get("name", ""):
                return dev["udid"], dev["name"]
    runtimes_out = run(["xcrun", "simctl", "list", "runtimes", "-j"]).stdout
    runtimes = [r for r in json.loads(runtimes_out).get("runtimes", []) if r.get("isAvailable") and "iOS" in r.get("identifier", "")]
    if not runtimes:
        raise RuntimeError("No available iOS Simulator runtime found")
    runtime_id = runtimes[-1]["identifier"]
    udid = run([
        "xcrun", "simctl", "create", "Nola-Visual-iPhone16Pro",
        "com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro", runtime_id
    ]).stdout.strip()
    return udid, "Nola-Visual-iPhone16Pro"


def run_ios_visual_e2e(out_dir: Path):
    print(f"\n==> [iOS Simulator All-Pages Real Visual E2E] out={out_dir}")
    out_dir.mkdir(parents=True, exist_ok=True)

    udid, name = find_or_create_ios_simulator()
    print(f"  Using iOS Simulator: {name} ({udid})")
    run(["xcrun", "simctl", "boot", udid], check=False)
    run(["xcrun", "simctl", "bootstatus", udid, "-b"], timeout=120)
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
                        "-configuration", "Debug",
                        "-destination", f"platform=iOS Simulator,id={udid}",
                        "-parallel-testing-enabled", "NO",
                        "ARCHS=arm64", "ONLY_ACTIVE_ARCH=YES", "CODE_SIGNING_ALLOWED=NO",
                        "-only-testing:NolaUITests/IOSRealModelE2ETests/testAllPagesVisualWalkthroughAndComposerGeometry",
                    ],
                    env={
                        "TEST_RUNNER_NOLA_IOS_VISUAL_AUDIT_DIR": str(out_dir),
                        "TEST_RUNNER_NOLA_IOS_VISUAL_APPEARANCE": mode,
                    },
                    timeout=360,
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
