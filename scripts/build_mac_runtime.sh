#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the unified Nola v2 native executable embedded by NolaMac.
set -euo pipefail

ROOT="${NOLA_REPOSITORY_ROOT:-${SRCROOT:?SRCROOT is required}}"
NOLA_RUST_BUILD_CACHE_HELPER="$(cd "$(dirname "$0")" && pwd -P)/lib/rust_build_cache.sh"
. "$NOLA_RUST_BUILD_CACHE_HELPER"
if nola_xcode_indexing_only; then exit 0; fi
NOLA_MAC_INSTALL_HELPER="$(dirname "$NOLA_RUST_BUILD_CACHE_HELPER")/install_mac_executable.sh"
. "$NOLA_MAC_INSTALL_HELPER"
CARGO_BIN="${CARGO:-}"
if [[ -n "$CARGO_BIN" ]]; then
  CARGO_BIN="$(command -v "$CARGO_BIN" 2>/dev/null || printf '%s' "$CARGO_BIN")"
else
  CARGO_BIN="$(command -v cargo 2>/dev/null || true)"
fi
if [[ -z "$CARGO_BIN" && -n "${SHELL:-}" && -x "${SHELL}" ]]; then
  CARGO_BIN="$("${SHELL}" -lc 'command -v cargo' 2>/dev/null || true)"
fi
if [[ -z "$CARGO_BIN" || ! -x "$CARGO_BIN" ]]; then
  echo "error: cargo was not found in the current or login-shell environment. Set CARGO to override it." >&2
  exit 127
fi
nola_rust_build_cache_init "$CARGO_BIN"

export CARGO_TARGET_DIR="${NOLA_AGENT_CARGO_TARGET_DIR:-${CARGO_TARGET_DIR:-${ROOT}/target}}"
BUILD_PROFILE="${NOLA_BUILD_PROFILE:-}"
if [[ -z "$BUILD_PROFILE" ]]; then
  case "${CONFIGURATION:-Debug}" in
    Release) BUILD_PROFILE="release" ;;
    *) BUILD_PROFILE="dev" ;;
  esac
fi
OUTPUT_PROFILE="$BUILD_PROFILE"
[[ "$OUTPUT_PROFILE" == "dev" ]] && OUTPUT_PROFILE="debug"
HOST_ARCH="${ARCHS:-$(uname -m)}"
HOST_ARCH="${HOST_ARCH%% *}"
case "$HOST_ARCH" in
  arm64|aarch64) RUST_TARGET="${NOLA_RUST_TARGET:-aarch64-apple-darwin}" ;;
  x86_64) RUST_TARGET="${NOLA_RUST_TARGET:-x86_64-apple-darwin}" ;;
  *) RUST_TARGET="${NOLA_RUST_TARGET:-aarch64-apple-darwin}" ;;
esac
NOLA_ARTIFACT="${CARGO_TARGET_DIR}/${RUST_TARGET}/${OUTPUT_PROFILE}/nola"

mkdir -p "$CARGO_TARGET_DIR"

escape_dependency_path() {
  printf '%s' "$1" | sed 's/[\\ #]/\\&/g'
}

write_dependency_file() {
  local dependency_file="${NOLA_DEPENDENCY_FILE:-}"
  [[ -z "$dependency_file" ]] && return
  mkdir -p "$(dirname "$dependency_file")"
  {
    printf '%s:' "$(escape_dependency_path "$NOLA_DEST")"
    {
      find \
        "$ROOT/crates" \
        -type d \( -name target -o -name 'target_*' -o -name tests \) -prune -o \
        -type f \( -name '*.rs' -o -name '*.json' -o -name 'Cargo.toml' -o -name 'build.rs' -o -name '*.sql' -o -name '*.h' \) \
        -print
      find "$ROOT/apps/macos/Resources/NolaBuiltInSkills.bundle" \
        -type f ! -name '*.pyc' -print
      printf '%s\n' "$ROOT/apps/web/native_browser/extension/page-state.js" "$ROOT/apps/web/native_browser/extension/scroll.js"
      printf '%s\n' \
        "$ROOT/Cargo.toml" \
        "$ROOT/Cargo.lock" \
        "$ROOT/rust-toolchain.toml" \
        "$ROOT/scripts/build_mac_runtime.sh" \
        "$NOLA_RUST_BUILD_CACHE_HELPER" \
        "$NOLA_MAC_INSTALL_HELPER" \
        "$ROOT/apps/macos/Resources/com.gaojc.Nola.background-scheduler.plist"
    } | LC_ALL=C sort -u | sed 's/[\\ #]/\\&/g' | awk '{ printf " %s", $0 }'
    printf '\n'
  } > "$dependency_file"
}

{
  if [[ "$BUILD_PROFILE" == "release" ]]; then
    export CARGO_INCREMENTAL=0
  fi
  CARGO_ARGS=(
    build
    --locked
    --profile "$BUILD_PROFILE"
    --target "$RUST_TARGET"
    --manifest-path "$ROOT/Cargo.toml"
    -p nola-app
    --bin nola
  )
  set -m
  "$BASH" -c '
    . "$1"
    NOLA_RUST_CARGO_COMMAND=$2
    NOLA_RUST_CACHE_BACKEND=$3
    NOLA_RUST_CACHE_MBX=$4
    shift 4
    nola_cargo_exec_owned_group "$@"
  ' nola-rust-build "$NOLA_RUST_BUILD_CACHE_HELPER" "$NOLA_RUST_CARGO_COMMAND" \
    "$NOLA_RUST_CACHE_BACKEND" "$NOLA_RUST_CACHE_MBX" "${CARGO_ARGS[@]}" &
  CARGO_PID=$!
  set +m
  cleanup_cargo() {
    if kill -0 "$CARGO_PID" 2>/dev/null; then
      local owned_group
      owned_group="$(nola_rust_process_group "$CARGO_PID" 2>/dev/null)" || owned_group=""
      if [[ "$owned_group" == "$CARGO_PID" ]]; then
        kill -TERM -- "-$CARGO_PID" 2>/dev/null || true
      else
        kill -TERM "$CARGO_PID" 2>/dev/null || true
      fi
      wait "$CARGO_PID" 2>/dev/null || true
    fi
  }
  trap cleanup_cargo EXIT INT TERM
  wait "$CARGO_PID"
  trap - EXIT INT TERM
}

RUNTIME_OUTPUT_DIR="${NOLA_RUNTIME_OUTPUT_DIR:-${TARGET_BUILD_DIR}/${CONTENTS_FOLDER_PATH}/MacOS}"
# In Contents/MacOS, "nola" collides with the GUI executable on default APFS.
NOLA_DEST="${RUNTIME_OUTPUT_DIR}/nola-runtime"
if [[ -n "${NOLA_RUNTIME_OUTPUT_DIR:-}" ]]; then
  NOLA_DEST="${RUNTIME_OUTPUT_DIR}/nola"
fi
mkdir -p "$(dirname "$NOLA_DEST")"
INSTALL_SIGN=NO
if [[ -z "${NOLA_RUNTIME_OUTPUT_DIR:-}" && "${CODE_SIGNING_ALLOWED:-NO}" == "YES" ]]; then
  INSTALL_SIGN=YES
fi
nola_install_mac_executable "$NOLA_ARTIFACT" "$NOLA_DEST" "$INSTALL_SIGN"

AGENT_PLIST_SOURCE="$ROOT/apps/macos/Resources/com.gaojc.Nola.background-scheduler.plist"
if [[ -n "${NOLA_RUNTIME_OUTPUT_DIR:-}" ]]; then
  AGENT_PLIST_DEST="${RUNTIME_OUTPUT_DIR}/com.gaojc.Nola.background-scheduler.plist"
else
  SRCROOT="$ROOT" /bin/bash "$ROOT/scripts/embed_mac_helper.sh"
  AGENT_PLIST_DEST="${TARGET_BUILD_DIR}/${CONTENTS_FOLDER_PATH}/Library/LaunchAgents/com.gaojc.Nola.background-scheduler.plist"
fi
mkdir -p "$(dirname "$AGENT_PLIST_DEST")"
cp "$AGENT_PLIST_SOURCE" "$AGENT_PLIST_DEST"
chmod 644 "$AGENT_PLIST_DEST"
write_dependency_file
