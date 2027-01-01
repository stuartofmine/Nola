#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Build a fully statically linked Linux musl `nola` CLI release archive inside Alpine Docker
# so it runs in any container image (glibc or musl, including Alpine/Debian/Ubuntu sandboxes).
#
# Usage:
#   ./scripts/build_linux_musl_release.sh [--arch x86_64|aarch64] [--out-dir DIR] [--skip-web] [--upload TAG]
#   ./scripts/build_linux_musl_release.sh [OUT_DIR]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"

normalize_arch() {
  case "$1" in
    x86_64|amd64) echo "x86_64" ;;
    aarch64|arm64) echo "aarch64" ;;
    *)
      echo "[nola-musl] ERROR: unsupported arch '$1' (expected x86_64 or aarch64)" >&2
      exit 2
      ;;
  esac
}

ARCH="$(normalize_arch "$(uname -m)")"
OUT_DIR="$ROOT/dist/linux-musl"
SKIP_WEB=0
UPLOAD_TAG=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch)
      ARCH="$(normalize_arch "${2:-}")"
      shift 2
      ;;
    --out-dir|-o)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    --skip-web)
      SKIP_WEB=1
      shift
      ;;
    --upload)
      UPLOAD_TAG="${2:-}"
      shift 2
      ;;
    -h|--help)
      sed -n '2,9p' "$0"
      exit 0
      ;;
    -*)
      echo "[nola-musl] ERROR: unknown option '$1'" >&2
      exit 2
      ;;
    *)
      OUT_DIR="$1"
      shift
      ;;
  esac
done

TARGET="${ARCH}-unknown-linux-musl"
DOCKER_PLATFORM="linux/$( [ "$ARCH" = "x86_64" ] && echo "amd64" || echo "arm64" )"
DOCKER_IMAGE="${NOLA_MUSL_BUILDER_IMAGE:-alpine:3.20}"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

if [[ -n "${NOLA_MUSL_CACHE_DIR:-}" ]]; then
  mkdir -p "$NOLA_MUSL_CACHE_DIR"
  CACHE_MOUNT="$(cd "$NOLA_MUSL_CACHE_DIR" && pwd):/cargo-cache"
elif [[ "$ARCH" == "x86_64" ]]; then
  CACHE_MOUNT="nola-musl-cargo-cache:/cargo-cache"
else
  CACHE_MOUNT="nola-musl-cargo-cache-${ARCH}:/cargo-cache"
fi

echo "[nola-musl] Building static nola v${VERSION} (${TARGET}) via ${DOCKER_IMAGE} (${DOCKER_PLATFORM})..."

docker run --rm \
  --platform "$DOCKER_PLATFORM" \
  -v "$ROOT:/src" \
  -v "$OUT_DIR:/out" \
  -v "$CACHE_MOUNT" \
  -e CARGO_HOME=/cargo-cache/cargo \
  -e RUSTUP_HOME=/cargo-cache/rustup \
  -e CARGO_TARGET_DIR=/cargo-cache/target \
  -e OPENSSL_STATIC=1 \
  -e OPENSSL_LIB_DIR=/usr/lib \
  -e OPENSSL_INCLUDE_DIR=/usr/include \
  -e HOST_UID="$(id -u)" \
  -e HOST_GID="$(id -g)" \
  -e TARGET="$TARGET" \
  -e RUSTFLAGS="-C target-feature=+crt-static" \
  -w /src \
  "$DOCKER_IMAGE" \
  sh -euo pipefail -c '
    apk add --no-cache build-base pkgconfig openssl-dev openssl-libs-static curl perl linux-headers ca-certificates file >/dev/null
    if [ ! -x /cargo-cache/cargo/bin/cargo ]; then
      curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --target "$TARGET"
    fi
    export PATH="/cargo-cache/cargo/bin:$PATH"
    rustup target add "$TARGET" >/dev/null
    cargo build --locked --release --target "$TARGET" -p nola-app --bin nola
    rm -f /out/nola
    cp "/cargo-cache/target/${TARGET}/release/nola" /out/nola
    strip /out/nola || true
    chmod 755 /out/nola
    echo "[nola-musl] Container verification:"
    file /out/nola
    file /out/nola | grep -Eq "statically linked|static-pie linked"
    /out/nola --version
    chown "${HOST_UID}:${HOST_GID}" /out/nola
  '

chmod +x "$OUT_DIR/nola"

if [[ "$SKIP_WEB" == "0" && ! -d "$ROOT/apps/web/app/static/ui" && -f "$ROOT/apps/web/frontend/package.json" ]]; then
  if command -v npm >/dev/null 2>&1; then
    echo "[nola-musl] Building web static assets..."
    (cd "$ROOT/apps/web/frontend" && npm ci && npm run build)
  else
    echo "[nola-musl] WARN: apps/web/app/static/ui not found and npm is unavailable; packaging CLI without built web UI." >&2
  fi
fi

PKG_NAME="nola-${VERSION}-linux-${ARCH}-musl"
TARBALL="$OUT_DIR/Nola-cli-linux-${ARCH}-musl-${VERSION}.tar.gz"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/$PKG_NAME"
cp "$OUT_DIR/nola" "$STAGE/$PKG_NAME/nola"
chmod 755 "$STAGE/$PKG_NAME/nola"
if [[ -f "$ROOT/LICENSE" ]]; then
  cp "$ROOT/LICENSE" "$STAGE/$PKG_NAME/LICENSE"
fi
cp -R "$ROOT/LICENSES" "$STAGE/$PKG_NAME/"
if [[ "$SKIP_WEB" == "0" && -d "$ROOT/apps/web/app/static" ]]; then
  python3 - "$ROOT/apps/web/app/static" "$STAGE/$PKG_NAME/web/app/static" <<'PY'
import shutil, sys
from pathlib import Path
src, dst = Path(sys.argv[1]), Path(sys.argv[2])
shutil.copytree(
    src,
    dst,
    ignore=shutil.ignore_patterns("__pycache__", "agent_artifacts", "*.db", "*.log", ".DS_Store"),
)
PY
fi

tar -czf "$TARBALL" -C "$STAGE" "$PKG_NAME"
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$TARBALL" | tee "${TARBALL}.sha256"
else
  shasum -a 256 "$TARBALL" | tee "${TARBALL}.sha256"
fi
echo "[nola-musl] Packaged: $TARBALL"

if [[ -n "$UPLOAD_TAG" ]]; then
  echo "[nola-musl] Uploading $TARBALL to GitHub Release $UPLOAD_TAG..."
  if command -v gh >/dev/null 2>&1; then
    gh release upload "$UPLOAD_TAG" "$TARBALL" --clobber
  else
    python3 - "$UPLOAD_TAG" "$TARBALL" "${NOLA_GITHUB_REPO:-stuartofmine/Nola}" <<'PY'
import json, os, sys, urllib.error, urllib.parse, urllib.request
from pathlib import Path

tag, tarball_path, repo = sys.argv[1], Path(sys.argv[2]), sys.argv[3]
token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_AUTH")
if not token:
    sys.exit("[nola-musl] ERROR: gh CLI not found and GITHUB_TOKEN/GH_TOKEN/GITHUB_AUTH not set")

headers = {
    "Authorization": f"Bearer {token}",
    "Accept": "application/vnd.github+json",
    "User-Agent": "nola-musl-release",
}
rel_url = f"https://api.github.com/repos/{repo}/releases/tags/{urllib.parse.quote(tag)}"
req = urllib.request.Request(rel_url, headers=headers)
with urllib.request.urlopen(req) as resp:
    rel = json.loads(resp.read())

asset_name = tarball_path.name
for existing in rel.get("assets", []):
    if existing.get("name") == asset_name:
        del_req = urllib.request.Request(existing["url"], headers=headers, method="DELETE")
        urllib.request.urlopen(del_req).read()

upload_base = rel["upload_url"].split("{", 1)[0]
upload_url = f"{upload_base}?name={urllib.parse.quote(asset_name)}"
data = tarball_path.read_bytes()
up_headers = dict(headers)
up_headers["Content-Type"] = "application/gzip"
up_headers["Content-Length"] = str(len(data))
up_req = urllib.request.Request(upload_url, data=data, headers=up_headers, method="POST")
with urllib.request.urlopen(up_req) as resp:
    uploaded = json.loads(resp.read())
print(f"[nola-musl] Uploaded: {uploaded.get('browser_download_url')} ({uploaded.get('size')} bytes)")
PY
  fi
fi
