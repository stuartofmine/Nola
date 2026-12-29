#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail
. "$(cd "$(dirname "$0")" && pwd -P)/lib/rust_build_cache.sh"

ROOT="${NOLA_REPOSITORY_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
PROFILE="${NOLA_BUILD_PROFILE:-release}"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
RUST_TARGET="${NOLA_RUST_TARGET:-}"

nola_rust_build_cache_init "${CARGO:-cargo}" "$PROFILE"
case "$PROFILE" in
  dev) OUTPUT_PROFILE=debug ;;
  *) OUTPUT_PROFILE="$PROFILE" ;;
esac

if [[ -n "$RUST_TARGET" ]]; then
  ARTIFACT_DIR="$CARGO_TARGET_DIR/$RUST_TARGET/$OUTPUT_PROFILE"
else
  ARTIFACT_DIR="$CARGO_TARGET_DIR/$OUTPUT_PROFILE"
fi
OUTPUT_DIR="${NOLA_RUNTIME_OUTPUT_DIR:-$ARTIFACT_DIR}"
mkdir -p "$OUTPUT_DIR"

CARGO_ARGS=(
  build
  --locked
  --manifest-path "$ROOT/Cargo.toml"
  --profile "$PROFILE"
  -p nola-app
  --bin nola
)
if [[ -n "$RUST_TARGET" ]]; then
  CARGO_ARGS+=(--target "$RUST_TARGET")
fi

CARGO_TARGET_DIR="$CARGO_TARGET_DIR" nola_cargo "${CARGO_ARGS[@]}"

if [[ "$OUTPUT_DIR" != "$ARTIFACT_DIR" ]]; then
  install -m 755 "$ARTIFACT_DIR/nola" "$OUTPUT_DIR/nola"
fi

[[ -f "$OUTPUT_DIR/nola" ]] || { echo "error: incomplete Nola runtime: $OUTPUT_DIR/nola" >&2; exit 3; }

printf 'Nola CLI/Web runtime: %s\n' "$OUTPUT_DIR"
