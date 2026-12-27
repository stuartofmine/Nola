#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail
. "${SRCROOT}/scripts/lib/install_mac_executable.sh"

work="$(mktemp -d "${TEMP_DIR:-${TMPDIR:-/tmp}}/NolaHelper.XXXXXX")"
trap 'rm -rf "$work"' EXIT
app="$work/NolaHelper.app"
mkdir -p "$app/Contents/MacOS"
services="$SRCROOT/apps/macos/Services"
slices=()
for arch in ${ARCHS:-$(uname -m)}; do
    xcrun --sdk macosx swiftc -parse-as-library -O \
        -target "$arch-apple-macosx${MACOSX_DEPLOYMENT_TARGET:-15.0}" \
        "$SRCROOT/apple/MacHelper/NolaHelper.swift" \
        "$services/MacChromeNativeHostProcess.swift" \
        "$services/MacAppEnvironment.swift" "$services/MacProcessRuntimePolicy.swift" \
        -o "$work/$arch"
    slices+=("$work/$arch")
done
xcrun lipo -create "${slices[@]}" -output "$app/Contents/MacOS/NolaHelper"
info="$app/Contents/Info.plist"
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string "${PRODUCT_BUNDLE_IDENTIFIER:-com.gaojc.Nola.mac}.helper" "$info"
plutil -insert CFBundleExecutable -string NolaHelper "$info"
plutil -insert CFBundleName -string NolaHelper "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert CFBundleVersion -string "${CURRENT_PROJECT_VERSION:-1}" "$info"
plutil -insert CFBundleShortVersionString -string "${MARKETING_VERSION:-1.0}" "$info"
plutil -insert LSBackgroundOnly -bool YES "$info"
nola_sign_embedded_binary "$app"
codesign --verify --strict "$app"
dest="$TARGET_BUILD_DIR/$CONTENTS_FOLDER_PATH/Helpers"
mkdir -p "$dest"
/usr/bin/ditto "$app" "$dest/NolaHelper.app"
codesign --verify --strict "$dest/NolaHelper.app"
