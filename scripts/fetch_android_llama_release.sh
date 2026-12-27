#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Fetch pinned official ggml-org/llama.cpp Android prebuilt release libraries
# and public C headers with SHA-256 verification and local cache reuse.
set -euo pipefail

OUT_DIR="${1:?usage: fetch_android_llama_release.sh <output_dir>}"
LLAMA_TAG="b13024"
TARBALL_NAME="llama-${LLAMA_TAG}-bin-android-arm64.tar.gz"
TARBALL_URL="https://github.com/ggml-org/llama.cpp/releases/download/${LLAMA_TAG}/${TARBALL_NAME}"
TARBALL_SHA256="2574238ef5ed5bf9039e3761631de84568cb3b6f06d1165933c206ced095dbf7"

CACHE_DIR="${NOLA_LLAMA_CACHE_DIR:-${HOME}/.cache/nola/llama-cpp-${LLAMA_TAG}}"
INCLUDE_OUT="${OUT_DIR}/include"
JNILIBS_ARM64="${OUT_DIR}/jniLibs/arm64-v8a"
STAMP_FILE="${OUT_DIR}/.stamp-${LLAMA_TAG}"

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

download_verified() {
    local url="$1"
    local dest="$2"
    local expected_sha="$3"
    mkdir -p "$(dirname "$dest")"
    if [ -f "$dest" ]; then
        local actual
        actual="$(sha256_file "$dest")"
        if [ "$actual" = "$expected_sha" ]; then
            return 0
        fi
        rm -f "$dest"
    fi
    local tmp="${dest}.tmp.$$"
    curl -fsSL --retry 3 --retry-delay 2 -A "Nola-Builder" "$url" -o "$tmp"
    local actual
    actual="$(sha256_file "$tmp")"
    if [ "$actual" != "$expected_sha" ]; then
        rm -f "$tmp"
        echo "SHA-256 mismatch for ${url}: expected ${expected_sha}, got ${actual}" >&2
        exit 1
    fi
    mv "$tmp" "$dest"
}

if [ -f "$STAMP_FILE" ] \
    && [ -f "${JNILIBS_ARM64}/libllama.so" ] \
    && [ -f "${JNILIBS_ARM64}/libggml.so" ] \
    && [ -f "${JNILIBS_ARM64}/libggml-base.so" ] \
    && compgen -G "${JNILIBS_ARM64}/libggml-cpu-android_*.so" >/dev/null \
    && [ -f "${INCLUDE_OUT}/llama.h" ]; then
    exit 0
fi

mkdir -p "$CACHE_DIR" "$INCLUDE_OUT" "$JNILIBS_ARM64"

TARBALL_CACHE="${CACHE_DIR}/${TARBALL_NAME}"
download_verified "$TARBALL_URL" "$TARBALL_CACHE" "$TARBALL_SHA256"

# Extract only the lean runtime shared libraries needed for on-device inference
# (skipping CLI tools, server, and 97MB libllama-common.so).
EXTRACT_TMP="${OUT_DIR}/.extract.$$"
rm -rf "$EXTRACT_TMP"
mkdir -p "$EXTRACT_TMP"
trap 'rm -rf "$EXTRACT_TMP"' EXIT

TAR_ARGS=(-xzf "$TARBALL_CACHE" -C "$EXTRACT_TMP")
if tar --version 2>/dev/null | grep -qi gnu; then
    TAR_ARGS+=(--wildcards)
fi
tar "${TAR_ARGS[@]}" \
    "llama-${LLAMA_TAG}/libllama.so" \
    "llama-${LLAMA_TAG}/libggml.so" \
    "llama-${LLAMA_TAG}/libggml-base.so" \
    "llama-${LLAMA_TAG}/libggml-cpu-android_*.so"

rm -f "${JNILIBS_ARM64}"/libllama.so "${JNILIBS_ARM64}"/libggml*.so
cp "${EXTRACT_TMP}/llama-${LLAMA_TAG}"/lib*.so "${JNILIBS_ARM64}/"

# Fetch pinned public C headers matching release tag b13024.
HEADER_SPECS=(
    "include/llama.h:c959c06ffe64453f92101420bcd152dae5874a7751232b84679bb637322580a0"
    "ggml/include/ggml.h:b9d78326a718c78caadb2d64663026853f3995587bbce6faf1a35baf1057cbc1"
    "ggml/include/ggml-alloc.h:d114067f9099c4a0e2bbc0625c676d4894d9cf0ea27168ee072c7de0e71bb51d"
    "ggml/include/ggml-backend.h:31879e16308b7894f2156d34d0fb4fbf62e919c11799ebe656e5f9b2d2415052"
    "ggml/include/ggml-cpu.h:316279e004cdeb8e6ef78599acb602bf79a8abdf897fed9fd1914808c1518c6e"
    "ggml/include/ggml-opt.h:3586de1bc8a934b5c72339e2b6937b0641e8f149b512231e666f67de0736eea2"
    "ggml/include/gguf.h:108cb431b4e2c04e1ff1f1f21a8588a019da7d1f24ceca610d0d1ff0e24769fa"
)

for spec in "${HEADER_SPECS[@]}"; do
    rel_path="${spec%%:*}"
    sha="${spec##*:}"
    base_name="$(basename "$rel_path")"
    cached_hdr="${CACHE_DIR}/include/${base_name}"
    download_verified \
        "https://raw.githubusercontent.com/ggml-org/llama.cpp/${LLAMA_TAG}/${rel_path}" \
        "$cached_hdr" \
        "$sha"
    cp "$cached_hdr" "${INCLUDE_OUT}/${base_name}"
done

printf '%s\n' "$LLAMA_TAG" > "$STAMP_FILE"
