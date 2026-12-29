#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

EVIDENCE_DIR="${NOLA_E2E_EVIDENCE_DIR:-$ROOT_DIR/build/e2e-evidence}"
mkdir -p "$EVIDENCE_DIR/web" "$EVIDENCE_DIR/macos" "$EVIDENCE_DIR/mobile"
export NOLA_E2E_EVIDENCE_DIR="$EVIDENCE_DIR"

python3 scripts/generate_command_contract.py --check
python3 scripts/generate_document_limits.py --check
python3 scripts/generate_design_tokens.py --check
python3 scripts/generate_external_agents.py --check
python3 scripts/generate_ui_icons.py --check
python3 scripts/check_design_tokens.py

echo "==> [Phase 1/6] Rust Real-Environment Runtime E2E (isolated macOS GUI env + real g++ Seatbelt + SQLite v2 + live nola web + IM gateway)"
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
cargo test --locked -p nola-app --test im_gateway_e2e < /dev/null

echo "==> [Phase 2/6] Web Frontend Build + Real-Browser Chrome CDP E2E + All-Pages Mobile Geometry & Screenshots"
npm --prefix apps/web/frontend run build
node --test apps/web/tests/real_browser_e2e.mjs
if command -v ffmpeg >/dev/null 2>&1 && ls "$EVIDENCE_DIR/web/"*.png >/dev/null 2>&1; then
  ffmpeg -y -framerate 1 -pattern_type glob -i "$EVIDENCE_DIR/web/*.png" \
    -vf "scale=trunc(iw/2)*2:trunc(ih/2)*2" -c:v libx264 -pix_fmt yuv420p \
    "$EVIDENCE_DIR/web/web_e2e_walkthrough.mp4" >/dev/null 2>&1 || true
fi

echo "==> [Phase 3/6] macOS Real Full-App & Full-Page E2E + All-Pages Visual Screenshots (Test configuration)"
TEST_RUNNER_NOLA_MAC_VISUAL_AUDIT_DIR="$EVIDENCE_DIR/macos" \
NOLA_MAC_VISUAL_AUDIT_DIR="$EVIDENCE_DIR/macos" \
python3 - xcodebuild test \
  -project apple/Nola.xcodeproj \
  -scheme NolaMac \
  -configuration Test \
  -destination 'platform=macOS,arch=arm64' \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES \
  -only-testing:NolaMacTests/MacAllPagesFullFeatureWorkflowTests \
  -only-testing:NolaMacTests/MacRealWorkflowExpertsRecoveryLifecycleE2ETests/testStreamingTranscriptScroll \
  CODE_SIGNING_ALLOWED=NO <<'PY'
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, "scripts")
from real_relay_hybrid_e2e import RELAY_NODE_BIN, RelayNodeProcess
from run_mobile_real_scenario_e2e import StrictVisionToolModelServer

with ExitStack() as cleanup:
    server = StrictVisionToolModelServer(0)
    server.start()
    cleanup.callback(server.stop)
    os.environ["TEST_RUNNER_NOLA_SCROLL_PORT"] = str(server.httpd.server_address[1])
    if RELAY_NODE_BIN.is_file():
        root = Path(cleanup.enter_context(TemporaryDirectory(prefix="nola-mac-relay-")))
        relay = RelayNodeProcess("mac", root / "blobs", "https://app.nola.top")
        cleanup.callback(relay.stop)
        relay.start()
        os.environ["TEST_RUNNER_NOLA_MAC_E2E_RELAY_PORT"] = str(relay.port)
        print("  Testing Mac QR codes with a live, isolated relay.", flush=True)
    else:
        print("  Offline Mac pairing only. Build transport/relay first to verify live QR codes.", flush=True)
    subprocess.run(sys.argv[1:], check=True)
PY
if command -v ffmpeg >/dev/null 2>&1 && ls "$EVIDENCE_DIR/macos/"*.png >/dev/null 2>&1; then
  ffmpeg -y -framerate 1 -pattern_type glob -i "$EVIDENCE_DIR/macos/*.png" \
    -vf "scale=1440:900:force_original_aspect_ratio=decrease,pad=1440:900:(ow-iw)/2:(oh-ih)/2" -c:v libx264 -pix_fmt yuv420p \
    "$EVIDENCE_DIR/macos/macos_e2e_walkthrough.mp4" >/dev/null 2>&1 || true
fi

echo "==> [Phase 4/6] iOS Simulator Real-Scenario Live-Host E2E (real HEIC/strict vision + cautious approval + all pages)"
python3 scripts/run_mobile_real_scenario_e2e.py --platform ios

echo "==> [Phase 5/6] Android Real-Scenario Live-Host E2E (real 12-sheet XLSX/6-slide PPTX/zip-bomb + cautious approval + all pages)"
python3 scripts/run_mobile_real_scenario_e2e.py --platform android

echo "==> [Phase 6/6] iOS Simulator & Android Emulator Real-App Visual Screenshots, Composer Geometry & Video Recordings"
python3 scripts/run_mobile_visual_e2e.py --platform all --out "$EVIDENCE_DIR/mobile"

echo "==> ALL 6 REAL-ENVIRONMENT & VISUAL EVIDENCE E2E PHASES PASSED! Evidence: $EVIDENCE_DIR"
