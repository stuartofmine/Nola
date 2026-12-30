#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the Nola v2 Rust Core static library (`libnola_app.a`) for Apple platforms
# (macOS, iOS, iOS Simulator) and installs it where NolaCore.xcodeproj expects `libnola_core.a`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
. "$ROOT/scripts/lib/rust_build_cache.sh"
if nola_xcode_indexing_only; then exit 0; fi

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
  echo "error: cargo not found; install rustup or set CARGO" >&2
  exit 127
fi

export CARGO_TARGET_DIR="${NOLA_CORE_CARGO_TARGET_DIR:-${CARGO_TARGET_DIR:-$ROOT/target}}"
PROFILE="${NOLA_CARGO_PROFILE:-}"
if [[ -z "$PROFILE" ]]; then
  case "${CONFIGURATION:-Debug}" in
    Release) PROFILE="release" ;;
    *) PROFILE="dev" ;;
  esac
fi
nola_rust_build_cache_init "$CARGO_BIN" "$PROFILE"
OUTPUT_PROFILE="$PROFILE"
[[ "$OUTPUT_PROFILE" == "dev" ]] && OUTPUT_PROFILE="debug"

resolve_target_triple() {
  local sdk="${PLATFORM_NAME:-macosx}"
  local arch="${1:-$(uname -m 2>/dev/null || /usr/bin/uname -m)}"
  case "$sdk:$arch" in
    iphoneos:arm64) echo "aarch64-apple-ios" ;;
    iphonesimulator:arm64) echo "aarch64-apple-ios-sim" ;;
    iphonesimulator:x86_64) echo "x86_64-apple-ios" ;;
    macosx:arm64) echo "aarch64-apple-darwin" ;;
    macosx:x86_64) echo "x86_64-apple-darwin" ;;
    *) echo "error: unsupported Apple target $sdk:$arch" >&2; exit 1 ;;
  esac
}

OUT_DIR="${DERIVED_FILE_DIR:-$CARGO_TARGET_DIR/apple}/nola_core"
mkdir -p "$OUT_DIR"
OUT_LIB="$OUT_DIR/libnola_core.a"

ARCH_LIST="${ARCHS:-$(uname -m 2>/dev/null || /usr/bin/uname -m)}"
BUILT_LIBS=()
DEP_INFO=()
# macOS also builds the nola executable. Keep its library invocation identical
# to Cargo's --bin path so both targets can share a single nola-app build.
# iOS never builds the nola executable or links cdylib; build staticlib only
# across both dev and release to skip an unused Thin-LTO dylib link.
CARGO_ARGS=(build --lib)
if [[ "${PLATFORM_NAME:-macosx}" == iphone* ]]; then
  CARGO_ARGS=(rustc --lib --crate-type=staticlib)
fi
for arch in $ARCH_LIST; do
  TRIPLE="$(resolve_target_triple "$arch")"
  nola_apple_darwin_env_init "$TRIPLE" "$PROFILE"
  nola_cargo "${CARGO_ARGS[@]}" \
    --locked \
    --manifest-path "$ROOT/Cargo.toml" \
    --profile "$PROFILE" \
    --target "$TRIPLE" \
    -p nola-app
  LIB_PATH="$CARGO_TARGET_DIR/$TRIPLE/$OUTPUT_PROFILE/libnola_app.a"
  [[ -f "$LIB_PATH" ]] || { echo "error: missing $LIB_PATH" >&2; exit 2; }
  BUILT_LIBS+=("$LIB_PATH")
  DEP_INFO+=("${LIB_PATH%.a}.d")
done

if [[ "${#BUILT_LIBS[@]}" -eq 1 ]]; then
  nola_install_rust_archive "${BUILT_LIBS[0]}" "$OUT_LIB"
else
  TMP_LIB="$OUT_DIR/libnola_core.a.tmp"
  lipo -create "${BUILT_LIBS[@]}" -output "$TMP_LIB"
  if [[ ! -f "$OUT_LIB" ]] || ! cmp -s "$TMP_LIB" "$OUT_LIB"; then
    mv -f "$TMP_LIB" "$OUT_LIB"
  else
    rm -f "$TMP_LIB"
  fi
fi
if [[ ! -f "$OUT_DIR/cargo-profile" || "$(cat "$OUT_DIR/cargo-profile")" != "$PROFILE" ]]; then
  printf '%s\n' "$PROFILE" > "$OUT_DIR/cargo-profile"
fi
nola_write_apple_rust_dependencies "$ROOT" "$OUT_LIB" "${DEP_INFO[@]}"
