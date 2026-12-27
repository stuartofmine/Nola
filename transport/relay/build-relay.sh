#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build the RFC-002 stateless relay Auth Callout + Blob Store binaries.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$SCRIPT_DIR"

GO_BIN="${GO:-go}"
if ! command -v "$GO_BIN" >/dev/null 2>&1; then
  echo "go toolchain not found; install Go or set GO=/absolute/path/to/go" >&2
  exit 1
fi

EXT=""
case "$(uname -s 2>/dev/null || echo unknown)" in
  MINGW*|MSYS*|CYGWIN*) EXT=".exe" ;;
esac

mkdir -p "$SCRIPT_DIR/build"

export GOENV=off
export GOTOOLCHAIN=local
"$GO_BIN" build -trimpath -o "$SCRIPT_DIR/build/nola-relay-auth${EXT}" ./cmd/nola-relay-auth
"$GO_BIN" build -trimpath -o "$SCRIPT_DIR/build/nola-relay-node${EXT}" ./cmd/nola-relay-node

echo "Built relay binaries:"
echo "  auth: $SCRIPT_DIR/build/nola-relay-auth${EXT}"
echo "  node: $SCRIPT_DIR/build/nola-relay-node${EXT}"
