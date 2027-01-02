#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Pair a dedicated reusable iPhone simulator with a real local Nola host through Photos.

Use the same Nola, relay and web builds as real_relay_hybrid_e2e.py, plus
CairoSVG. With --from-mac, import a real Mac connection window instead of
rendering the server SVG. Reuses a single dedicated simulator (erased before
and after every run) and never imports media into any other simulator or device.
"""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import plistlib
import shutil
import signal
import subprocess
import tempfile
import time
import uuid

from real_relay_hybrid_e2e import ROOT, RelayNodeProcess, real_mobile_pairing_host


TEST = "NolaUITests/IOSRealModelE2ETests/testMobilePairingFromPhotoAndReconnect"
REUSABLE_SIMULATOR_NAME = "Nola-QR-E2E"
PROJECT = ["-project", "apple/Nola.xcodeproj", "-scheme", "Nola", "-configuration", "Test",
           "-destination", "generic/platform=iOS Simulator"]


def build_for_testing() -> Path:
    subprocess.run([
        "xcodebuild", "build-for-testing", *PROJECT, "-jobs", "2", "-parallel-testing-enabled", "NO",
        "-only-testing:" + TEST, "ARCHS=arm64", "ONLY_ACTIVE_ARCH=YES", "CARGO_BUILD_JOBS=2",
        "RAYON_NUM_THREADS=2", "CODE_SIGN_IDENTITY=-",
    ], cwd=ROOT, check=True)
    output = subprocess.check_output(["xcodebuild", *PROJECT, "-showBuildSettings", "-json"], cwd=ROOT)
    settings = next(item["buildSettings"] for item in json.loads(output) if item["target"] == "Nola")
    candidates = list(Path(settings["BUILD_DIR"]).glob("Nola_*iphonesimulator*arm64*.xctestrun"))
    if not candidates:
        raise RuntimeError("The Nola simulator test plan was not built")
    return max(candidates, key=lambda path: path.stat().st_mtime_ns)


def simctl(*args, check=True):
    return subprocess.run(["xcrun", "simctl", *args], check=check, stdout=subprocess.PIPE, text=True).stdout.strip()


def prepare_plan(source: Path, folder: Path, evidence: Path, appearance: str, number: str, *,
                 with_worker: bool, with_expired: bool, direct=None):
    # System screenshots of the picker could contain a usable invitation.
    # Disable XCTest's automatic captures before launching the UI test.
    def relocate(value):
        if isinstance(value, str):
            return value.replace("__TESTROOT__", str(source.parent))
        if isinstance(value, list):
            return [relocate(item) for item in value]
        if isinstance(value, dict):
            return {key: relocate(item) for key, item in value.items()}
        return value

    plan = relocate(plistlib.loads(source.read_bytes()))
    targets = [item for config in plan["TestConfigurations"] for item in config["TestTargets"]
               if item["BlueprintName"] == "NolaUITests"]
    if len(targets) != 1 or not all("Test-iphonesimulator" in targets[0][field]
                                    for field in ("TestHostPath", "UITargetAppPath")):
        raise RuntimeError("Expected the NolaUITests target built for the iOS simulator in Test configuration")
    target = targets[0]
    target.update(SystemAttachmentLifetime="keepNever", UserAttachmentLifetime="keepNever",
                  ParallelizationEnabled=False, TestLanguage="zh-Hans", TestRegion="CN")
    env = dict(NOLA_REAL_MOBILE_QR="1", NOLA_REAL_WORKER_QR="1" if with_worker else "0",
               NOLA_REAL_EXPIRED_QR="1" if with_expired else "0",
               NOLA_REAL_FORGET_IN_CHAT="0" if with_worker else "1",
               NOLA_REAL_MOBILE_SHORT_ID=number, NOLA_REAL_MOBILE_RUN_UUID=str(uuid.uuid4()),
               NOLA_E2E_EVIDENCE_DIR=str(evidence))
    target.setdefault("EnvironmentVariables", {}).update(env)
    if direct:
        # Only the ephemeral runner gets these. Neither xcodebuild argv nor
        # the application launch environment ever receives the bearer.
        port, token = direct
        target["EnvironmentVariables"].update(NOLA_SWITCH_PORT=str(port), NOLA_SWITCH_TOKEN=token)
    target.setdefault("UITargetAppEnvironmentVariables", {})["NOLA_UI_TEST_APPEARANCE"] = appearance
    destination = folder / "Pairing.xctestrun"
    destination.write_bytes(plistlib.dumps(plan))
    return destination, {"TEST_RUNNER_" + key: value for key, value in env.items()}


def expired_sample(folder: Path) -> Path:
    # Use a genuine expired ticket. Do not change the simulator clock, keychain
    # or signed payload. The issuing host is discarded before opening Photos.
    with real_mobile_pairing_host() as host:
        sample = host.invite("ios-expiring", ttl_seconds=300)
        remaining = sample.expires_at_sec - time.time()
        if not 0 < remaining <= 300:
            raise RuntimeError("Unexpected lifetime for the short-lived test invitation")
        print("Waiting for a real five-minute invitation to expire", flush=True)
        time.sleep(remaining + 1)
        if time.time() <= sample.expires_at_sec or host.bound(sample):
            raise RuntimeError("Expected an unused, expired mobile ticket")
        return Path(shutil.copy(sample.image, folder / "expired.png"))


@contextmanager
def hosted_invitation(device: str):
    with real_mobile_pairing_host() as host:
        invite = host.invite("ios")
        simctl("addmedia", device, str(invite.image))
        # Photos orders by creation time, newest first. The wrong-role
        # invite must be the first tile even with whole-second timestamps.
        time.sleep(1.1)
        worker = host.invite("ios-worker", worker=True)
        simctl("addmedia", device, str(worker.image))
        host.revoke(worker)
        if host.bound(invite):
            raise RuntimeError("Invitation bound before the test confirmed it")
        yield invite.number, host
        if not host.bound(invite):
            raise RuntimeError("No matching enrollment on the issuing host")


@contextmanager
def mac_invitation(device: str, folder: Path, plan: Path | None):
    """Transfer the original Mac window pixels through Photos without exporting the QR."""
    exchange = folder / "phone-handoff"
    exchange.mkdir(mode=0o700)
    relay = RelayNodeProcess("mac", folder / "relay", "https://app.nola.top")
    mac = None
    try:
        relay.start()
        env = dict(os.environ, TEST_RUNNER_NOLA_MAC_E2E_RELAY_PORT=str(relay.port),
                   TEST_RUNNER_NOLA_MAC_E2E_PHONE_HANDOFF=str(exchange),
                   TEST_RUNNER_NOLA_MAC_VISUAL_AUDIT_DIR=str(folder / "mac-screens"))
        command = ["test", "-project", "apple/Nola.xcodeproj", "-scheme", "NolaMac",
                   "ARCHS=arm64", "ONLY_ACTIVE_ARCH=YES", "CODE_SIGNING_ALLOWED=NO"]
        if plan is not None:
            targets = [target for config in plistlib.loads(plan.read_bytes())["TestConfigurations"]
                       for target in config["TestTargets"] if target["BlueprintName"] == "NolaMacTests"]
            if len(targets) != 1 or Path(targets[0]["TestHostPath"]).parts[-2:] != ("Test", "Nola.app"):
                raise RuntimeError("Expected the NolaMacTests target built in Test configuration")
            command = ["test-without-building", "-xctestrun", str(plan.resolve())]
        mac = subprocess.Popen([
            "xcodebuild", *command,
            "-configuration", "Test", "-destination", "platform=macOS,arch=arm64",
            "-jobs", "2", "-parallel-testing-enabled", "NO",
            "-only-testing:NolaMacTests/MacAllPagesFullFeatureWorkflowTests/testConnectionsGuideAgainstLocalServer",
            "-collect-test-diagnostics", "never", "-resultBundlePath", str(folder / "Desktop.xcresult"),
        ], cwd=ROOT, env=env)
        deadline = time.monotonic() + 1800
        while mac.poll() is None and time.monotonic() < deadline:
            images = list(exchange.glob("??????.png"))
            if images:
                image, = images
                # The Mac uses the short invitation ID as its handoff filename.
                # Never expose it in simctl arguments, errors or the Photos library.
                photo = image.rename(folder / "desktop.png")
                simctl("addmedia", device, str(photo))
                photo.unlink()
                print("Imported the Mac connection window on the disposable iPhone", flush=True)
                yield image.stem, None
                (exchange / "confirmed").touch()
                if mac.wait(timeout=180) or not (exchange / "bound").is_file():
                    raise RuntimeError("The Mac did not acknowledge and revoke the matching iPhone enrollment")
                print("[PASS] Mac connection window, iOS Photos and receipt in the same Mac host")
                return
            time.sleep(0.5)
        raise RuntimeError("No mobile QR was produced by the Mac test window")
    finally:
        if mac and mac.poll() is None:
            (exchange / "cancel").touch()
            try:
                mac.wait(timeout=40)
            except subprocess.TimeoutExpired:
                mac.terminate()
                try:
                    mac.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    mac.kill()
                    mac.wait()
        relay.stop()


def run_phone_test(command, extra, folder: Path, switch_host=None):
    """Keep UI traces private and check any transport switch before app restart."""
    baseline = switch_host.relay_connection_count() if switch_host else None
    if baseline == 0:
        raise RuntimeError("Missing the isolated desktop relay connection")
    stages = ("reconnected", "direct") if switch_host else ()
    log = folder.parent.parent / "phone.log"
    with log.open("w") as output, subprocess.Popen(command, cwd=ROOT, env={**os.environ, **extra},
                                                  stdout=output, stderr=subprocess.STDOUT) as test:
        for stage in stages:
            marker = folder / f"ios-mobile-qr-{stage}.png"
            while test.poll() is None and not marker.exists():
                time.sleep(0.25)
            while test.poll() is None:
                count = switch_host.relay_connection_count()
                if (count > baseline if stage == "reconnected" else count == baseline):
                    (folder / (stage + ".checked")).touch()
                    print(f"[PASS] Verified live relay connection count at {stage}", flush=True)
                    break
                time.sleep(0.4)
        code = test.wait()
    sensitive = [extra["TEST_RUNNER_NOLA_REAL_MOBILE_SHORT_ID"]]
    if switch_host:
        sensitive.append(switch_host.direct_credentials()[1])
    for line in log.read_text(errors="replace").splitlines():
        if any(key in line for key in ("Test Case ", "error: -", "warning: -", "TEST EXECUTE")):
            for value in sensitive:
                line = line.replace(value, "<redacted>")
            print(line[:360])
    return subprocess.CompletedProcess(command, code)


def reusable_simulator(runtime_identifier: str) -> str:
    """Return the single dedicated Nola-QR-E2E simulator for this runtime, freshly erased."""
    devices_by_runtime = json.loads(simctl("list", "devices", "-j")).get("devices", {})
    for item in devices_by_runtime.get(runtime_identifier, []):
        if item.get("isAvailable") and item.get("name") == REUSABLE_SIMULATOR_NAME:
            device = str(uuid.UUID(item["udid"])).upper()
            simctl("shutdown", device, check=False)
            simctl("erase", device)
            return device
    return str(uuid.UUID(simctl(
        "create",
        REUSABLE_SIMULATOR_NAME,
        "com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro",
        runtime_identifier,
    ))).upper()


def run(source: Path, appearance: str, evidence: Path, *, from_mac: bool,
        expired: Path | None = None, ios_version: str | None = None, mac_plan: Path | None = None,
        switch_transport: bool = False):
    runtimes = [item for item in json.loads(simctl("list", "runtimes", "-j"))["runtimes"]
                if item["isAvailable"] and item["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-")]
    if ios_version is not None:
        runtimes = [item for item in runtimes if item["version"] == ios_version]
        if not runtimes:
            raise RuntimeError(f"iOS {ios_version} is not available in this Xcode installation")
    if not runtimes:
        raise RuntimeError("Install an iOS simulator runtime before running this test")
    runtime = max(runtimes, key=lambda item: tuple(map(int, item["version"].split("."))))
    print(f"Pairing with dedicated reusable simulator {REUSABLE_SIMULATOR_NAME} running iOS {runtime['version']}", flush=True)
    device = reusable_simulator(runtime["identifier"])
    previous_sigterm = signal.getsignal(signal.SIGTERM)
    def _handle_sigterm(signum, _frame):
        raise SystemExit(128 + signum)
    signal.signal(signal.SIGTERM, _handle_sigterm)
    try:
        simctl("boot", device)
        simctl("bootstatus", device, "-b")
        simctl("ui", device, "appearance", appearance)
        if expired:
            simctl("addmedia", device, str(expired))
            time.sleep(1.1)
        with tempfile.TemporaryDirectory(prefix="nola-qr-ios-") as tmp:
            folder = Path(tmp)
            provider = mac_invitation(device, folder, mac_plan) if from_mac else hosted_invitation(device)
            with provider as (number, host):
                # The simulator may lack Desktop/Documents access. Capture only
                # this run's explicit screenshots in the private test directory.
                shots = folder / "evidence"
                plan, extra = prepare_plan(source.resolve(), folder, shots, appearance, number,
                                           with_worker=not from_mac, with_expired=expired is not None,
                                           direct=host.direct_credentials() if switch_transport else None)
                command = [
                    "xcodebuild", "test-without-building", "-xctestrun", str(plan), "-configuration", "Test",
                    "-destination", "platform=iOS Simulator,id=" + device, "-jobs", "2", "-parallel-testing-enabled", "NO",
                    "-collect-test-diagnostics", "never", "-resultBundlePath", str(folder / "Result.xcresult"),
                    "-only-testing:" + TEST,
                ]
                result = run_phone_test(command, extra, shots / "ios", host if switch_transport else None)
                target = evidence / "ios"
                target.mkdir(parents=True, exist_ok=True)
                # Review and verification errors can include an invitation number.
                # Keep those in the disposable runner's private directory only.
                stages = ["start", "verified", "reconnected"]
                if from_mac:
                    stages.extend(["chat", "forgotten"])
                if switch_transport:
                    stages.append("direct")
                for stage in stages:
                    image = shots / "ios" / f"ios-mobile-qr-{stage}.png"
                    if image.is_file() and image.stat().st_size:
                        shutil.copyfile(image, target / image.name)
                    elif result.returncode == 0:
                        raise RuntimeError(f"Missing iOS pairing screenshot for {stage}")
                result.check_returncode()
        if not from_mac:
            rejected = "worker and expired" if expired else "worker"
            print(f"[PASS] iOS Photos, rejection of {rejected} invitations, confirmation, host receipt, restart and removal")
    finally:
        signal.signal(signal.SIGTERM, previous_sigterm)
        simctl("shutdown", device, check=False)
        simctl("erase", device, check=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xctestrun", type=Path, help="Reuse an existing Test-iphonesimulator build")
    parser.add_argument("--mac-xctestrun", type=Path, help="Reuse an existing macOS Test build with --from-mac")
    parser.add_argument("--appearance", choices=("light", "dark"), default="light")
    parser.add_argument("--ios-version", help="Installed iOS simulator version, e.g. 26.5. Defaults to the latest.")
    samples = parser.add_mutually_exclusive_group()
    samples.add_argument("--from-mac", action="store_true", help="Use a live Mac window and check its receipt")
    samples.add_argument("--switch-transport", action="store_true", help="Verify the same computer over relay then direct")
    parser.add_argument("--expired", action="store_true",
                        help="Also reject a genuine expired QR, optionally with --switch-transport (adds five minutes)")
    args = parser.parse_args()
    if args.mac_xctestrun and not args.from_mac:
        parser.error("--mac-xctestrun requires --from-mac")
    if args.from_mac and args.expired:
        parser.error("--expired requires the isolated host's photo library, without --from-mac")
    output = Path(os.getenv("NOLA_E2E_EVIDENCE_DIR") or ROOT / "build/e2e-evidence")
    with tempfile.TemporaryDirectory(prefix="nola-qr-expiry-") as tmp:
        run(args.xctestrun or build_for_testing(), args.appearance, output.resolve() / "pairing" / args.appearance,
            from_mac=args.from_mac, expired=expired_sample(Path(tmp)) if args.expired else None,
            ios_version=args.ios_version, mac_plan=args.mac_xctestrun, switch_transport=args.switch_transport)


if __name__ == "__main__":
    main()
