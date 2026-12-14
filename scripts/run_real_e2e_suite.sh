#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
python3 scripts/generate_command_contract.py --check

echo "==> [Phase 1/5] Rust Real-Environment Runtime E2E (isolated macOS GUI env + real g++ Seatbelt + SQLite v2 + live nola web)"
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null

echo "==> [Phase 2/5] Web Frontend Build + Real-Browser Chrome CDP E2E (all pages + IME + drafts + external agents + mobile)"
npm --prefix apps/web/frontend run build
node --test apps/web/tests/real_browser_e2e.mjs

echo "==> [Phase 3/5] macOS Real Full-App & Full-Page E2E XCTests (Test configuration)"
xcodebuild test \
  -project apple/Nola.xcodeproj \
  -scheme NolaMac \
  -configuration Test \
  -destination 'platform=macOS,arch=arm64' \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES \
  -only-testing:NolaMacTests/MacAllPagesFullFeatureWorkflowTests \
  CODE_SIGNING_ALLOWED=NO

echo "==> [Phase 4/5] iOS Simulator Real-Scenario Live-Host E2E (real HEIC/strict vision + cautious approval + all pages)"
python3 scripts/run_mobile_real_scenario_e2e.py --platform ios

echo "==> [Phase 5/5] Android Real-Scenario Live-Host E2E (real 12-sheet XLSX/6-slide PPTX/zip-bomb + cautious approval + all pages)"
python3 scripts/run_mobile_real_scenario_e2e.py --platform android

echo "==> ALL 5 REAL-ENVIRONMENT E2E PHASES PASSED!"
