#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# File Overview:
# - Purpose: Builds the local Svelte client and Rust Host, then serves Web.
# - Interfaces: WEB_HOST, WEB_PORT, and CLI Web arguments.
# - APIs: none
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

(
  cd apps/web/frontend
  # npm ci removes node_modules. Reinstall only when the locked inputs or
  # native toolchain change, then let Vite rebuild from the current sources.
  stamp=node_modules/.nola-install
  install_key=$(
    node -p '[process.platform, process.arch, process.version].join("-")'
    npm --version
    cksum package.json package-lock.json
    if [[ -f .npmrc ]]; then cksum .npmrc; fi
  )
  if [[ ! -x node_modules/.bin/vite || ! -f "$stamp" || "$(cat "$stamp")" != "$install_key" ]]; then
    npm ci --prefer-offline
    printf '%s\n' "$install_key" > "$stamp"
  fi
  npm run build
)
. "$ROOT/scripts/lib/rust_build_cache.sh"
nola_rust_build_cache_init "${CARGO:-cargo}" dev
nola_cargo build --locked -p nola-app --bin nola

exec "${CARGO_TARGET_DIR:-$ROOT/target}/debug/nola" web \
  --host "${WEB_HOST:-127.0.0.1}" --port "${WEB_PORT:-5001}" \
  --web-root "$ROOT/apps/web" "$@"
