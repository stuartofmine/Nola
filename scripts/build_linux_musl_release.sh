#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Build a fully statically linked Linux x86_64 musl `nola` CLI binary inside Alpine Docker
# so it runs in any container image (glibc or musl, including Alpine/Debian/Ubuntu sandboxes).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
OUT_DIR="${1:-$ROOT/dist/linux-musl}"
mkdir -p "$OUT_DIR"

DOCKER_IMAGE="${NOLA_MUSL_BUILDER_IMAGE:-alpine:3.20}"
CACHE_VOL="nola-musl-cargo-cache"

echo "[nola-musl] Building static nola v${VERSION} (x86_64-unknown-linux-musl) via ${DOCKER_IMAGE}..."

docker run --rm \
  -v "$ROOT:/src" \
  -v "${CACHE_VOL}:/cargo-cache" \
  -e CARGO_HOME=/cargo-cache/cargo \
  -e RUSTUP_HOME=/cargo-cache/rustup \
  -e CARGO_TARGET_DIR=/cargo-cache/target \
  -e OPENSSL_STATIC=1 \
  -e OPENSSL_LIB_DIR=/usr/lib \
  -e OPENSSL_INCLUDE_DIR=/usr/include \
  -e HOST_UID="$(id -u)" \
  -e HOST_GID="$(id -g)" \
  -e RUSTFLAGS="-C target-feature=+crt-static" \
  -w /src \
  "$DOCKER_IMAGE" \
  sh -euo pipefail -c '
    apk add --no-cache build-base pkgconfig openssl-dev openssl-libs-static curl perl linux-headers ca-certificates >/dev/null
    if [ ! -x /cargo-cache/cargo/bin/cargo ]; then
      curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --target x86_64-unknown-linux-musl
    fi
    export PATH="/cargo-cache/cargo/bin:$PATH"
    rustup target add x86_64-unknown-linux-musl >/dev/null
    cargo build --locked --release --target x86_64-unknown-linux-musl -p nola-app --bin nola
    rm -f /src/dist/linux-musl/nola
    cp /cargo-cache/target/x86_64-unknown-linux-musl/release/nola /src/dist/linux-musl/nola
    strip /src/dist/linux-musl/nola || true
    chmod 755 /src/dist/linux-musl/nola
    chown "${HOST_UID}:${HOST_GID}" /src/dist/linux-musl/nola
  '

chmod +x "$OUT_DIR/nola"
echo "[nola-musl] Binary info:"
file "$OUT_DIR/nola"
ldd "$OUT_DIR/nola" 2>&1 || true

PKG_NAME="nola-${VERSION}-linux-x86_64"
TARBALL="$OUT_DIR/Nola-cli-linux-x86_64-${VERSION}.tar.gz"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/$PKG_NAME"
cp "$OUT_DIR/nola" "$STAGE/$PKG_NAME/nola"
cp "$ROOT/LICENSE" "$STAGE/$PKG_NAME/LICENSE" 2>/dev/null || true
tar -czf "$TARBALL" -C "$STAGE" "$PKG_NAME"
sha256sum "$TARBALL" | tee "${TARBALL}.sha256"
echo "[nola-musl] Packaged: $TARBALL"
