#!/usr/bin/env bash
set -euo pipefail

# Reusable macOS release finalizer for Nola.
# Usage:
#   ./scripts/releases/finalize_release.sh <version> [--replace]
# Example:
#   ./scripts/releases/finalize_release.sh 0.0.3 --replace

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <version> [--replace]" >&2
    exit 1
fi

VERSION="$1"
REPLACE=0
if [[ "${2:-}" == "--replace" ]]; then
    REPLACE=1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
RELEASE_DIR="$REPO_ROOT/build/releases/$VERSION"
PACKAGES="$RELEASE_DIR/packages"
NOTARY_PROFILE="${NOLA_NOTARY_PROFILE:-Nola-Notary}"

if [[ ! -d "$RELEASE_DIR" ]]; then
    echo "ERROR: Release staging directory not found: $RELEASE_DIR" >&2
    exit 1
fi

APP_IDENTITY="${NOLA_APPLICATION_IDENTITY:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -n 1)}"
INSTALLER_IDENTITY="${NOLA_INSTALLER_IDENTITY:-$(security find-identity -v | sed -n 's/.*"\(Developer ID Installer: [^"]*\)".*/\1/p' | head -n 1)}"
TEAM_ID="${NOLA_TEAM_ID:-$(echo "$APP_IDENTITY" | sed -n 's/.*(\([A-Z0-9]*\)).*/\1/p')}"

if [[ -z "$APP_IDENTITY" || -z "$INSTALLER_IDENTITY" || -z "$TEAM_ID" ]]; then
    echo "ERROR: Could not detect Developer ID Application / Installer identities from keychain." >&2
    exit 1
fi

echo "==> 1. Verifying keychain & notary access ($NOTARY_PROFILE, team $TEAM_ID)..."
xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" >/dev/null

if [[ "$REPLACE" == "1" ]]; then
    echo "==> 2. Deleting previous GitHub Release v$VERSION and tag v$VERSION (if present)..."
    python3 - <<PY
import sys
sys.path.insert(0, "$REPO_ROOT/scripts/releases")
import github_release

client = github_release.GitHub()
base = "/repos/stuartofmine/Nola"
tag = "v$VERSION"

releases = client.api("GET", base + "/releases?per_page=100")
for rel in releases:
    if rel.get("tag_name") == tag or rel.get("name") == "Nola $VERSION":
        print(f"Deleting old release id={rel['id']} tag={rel.get('tag_name')} draft={rel.get('draft')}")
        client.api("DELETE", f"{base}/releases/{rel['id']}")

refs = client.api("GET", f"{base}/git/matching-refs/tags/{tag}")
if any(r.get("ref") == f"refs/tags/{tag}" for r in refs):
    print(f"Deleting old tag refs/tags/{tag}")
    client.api("DELETE", f"{base}/git/refs/tags/{tag}")
PY
fi

echo "==> 3. Publishing filtered HEAD to stuartofmine/Nola main (ephemeral, no persistent snapshot)..."
PUBLIC_COMMIT="$("$SCRIPT_DIR/publish_public.sh" --commit HEAD --message "release: publish Nola $VERSION")"
echo "PUBLIC_COMMIT=$PUBLIC_COMMIT"

echo "==> 4. Signing & notarizing macOS arm64 CLI..."
CLI_TAR="$PACKAGES/Nola-cli-macos-aarch64-$VERSION.tar.gz"
if [[ -f "$CLI_TAR" && "$REPLACE" != "1" ]]; then
    echo "Skipping macOS CLI (already notarized & packaged: $CLI_TAR)"
else
mkdir -p "$RELEASE_DIR/staging/macos-cli"
CLI_BIN="$RELEASE_DIR/staging/macos-cli/nola"
if [[ ! -f "$CLI_BIN" || "$REPLACE" == "1" ]]; then
    BUILT_CLI="$REPO_ROOT/target/aarch64-apple-darwin/release/nola"
    if [[ ! -f "$BUILT_CLI" ]]; then
        cargo build --locked --release --target aarch64-apple-darwin --manifest-path "$REPO_ROOT/Cargo.toml" -p nola-app --bin nola --lib
    fi
    cp -f "$BUILT_CLI" "$CLI_BIN"
    chmod 755 "$CLI_BIN"
fi
rm -f "$CLI_TAR" "$RELEASE_DIR/staging/cli-notary.zip"
codesign --force --identifier com.nola.cli --sign "$APP_IDENTITY" --options runtime --timestamp "$CLI_BIN"
ditto -c -k "$CLI_BIN" "$RELEASE_DIR/staging/cli-notary.zip"
xcrun notarytool submit "$RELEASE_DIR/staging/cli-notary.zip" --keychain-profile "$NOTARY_PROFILE" --wait
codesign --verify --strict --check-notarization "$CLI_BIN"

python3 - <<PY
import shutil, tarfile, tempfile
from pathlib import Path
root = Path("$REPO_ROOT")
out = Path("$CLI_TAR")
with tempfile.TemporaryDirectory() as tmp:
    stage = Path(tmp) / "nola-$VERSION-macos-aarch64"
    stage.mkdir()
    shutil.copy2("$CLI_BIN", stage / "nola")
    (stage / "nola").chmod(0o755)
    shutil.copytree(root / "apps/web/app/static", stage / "web/app/static",
                    ignore=shutil.ignore_patterns("__pycache__", "agent_artifacts", "*.db", "*.log", ".DS_Store"))
    shutil.copy2(root / "LICENSE", stage / "LICENSE")
    with tarfile.open(out, "w:gz") as tf:
        tf.add(stage, arcname=stage.name)
print("Packaged:", out)
PY
fi

echo "==> 5. Building, exporting Developer ID Nola.app & notarizing PKG (with auto-launch postinstall)..."
MAC_PKG="$PACKAGES/Nola-macos-aarch64-$VERSION.pkg"
rm -f "$MAC_PKG"
ARCHIVE_PATH="$RELEASE_DIR/staging/NolaMac.xcarchive"
EXPORT_DIR="$RELEASE_DIR/staging/NolaMacExport"
EXPORT_PLIST="$RELEASE_DIR/staging/ExportOptions.plist"
rm -rf "$ARCHIVE_PATH" "$EXPORT_DIR"
cat > "$EXPORT_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key>
    <string>developer-id</string>
    <key>teamID</key>
    <string>$TEAM_ID</string>
    <key>signingStyle</key>
    <string>automatic</string>
</dict>
</plist>
PLIST

xcodebuild archive \
    -project "$REPO_ROOT/apple/Nola.xcodeproj" \
    -scheme NolaMac \
    -configuration Release \
    -destination 'platform=macOS,arch=arm64' \
    -archivePath "$ARCHIVE_PATH" \
    -allowProvisioningUpdates \
    ARCHS=arm64 ONLY_ACTIVE_ARCH=YES \
    -quiet

xcodebuild -exportArchive \
    -archivePath "$ARCHIVE_PATH" \
    -exportPath "$EXPORT_DIR" \
    -exportOptionsPlist "$EXPORT_PLIST" \
    -allowProvisioningUpdates \
    -quiet

APP="$EXPORT_DIR/Nola.app"
codesign --verify --deep --strict "$APP"
COMPONENT_PKG="$RELEASE_DIR/staging/Nola-component.pkg"
UNSIGNED_PKG="$RELEASE_DIR/staging/Nola-unsigned.pkg"
rm -f "$COMPONENT_PKG" "$UNSIGNED_PKG"
pkgbuild \
    --component "$APP" \
    --install-location /Applications \
    --scripts "$REPO_ROOT/scripts/releases/pkg_scripts" \
    "$COMPONENT_PKG"
productbuild --package "$COMPONENT_PKG" "$UNSIGNED_PKG"
export NOLA_INSTALLER_IDENTITY="$INSTALLER_IDENTITY"
"$REPO_ROOT/scripts/releases/notarize_pkg.sh" "$UNSIGNED_PKG" "$MAC_PKG"

echo "==> 6. Aligning & signing Android APK..."
BUILD_TOOLS="$(ls -d "$HOME/Library/Android/sdk/build-tools/"* | sort -V | tail -n 1)"
UNSIGNED_APK="$RELEASE_DIR/staging/android/app-release-unsigned.apk"
SIGNED_APK="$PACKAGES/Nola-android-$VERSION.apk"
if [[ -f "$UNSIGNED_APK" ]]; then
    ANDROID_KEYSTORE_PATH="${ANDROID_KEYSTORE_PATH:-$HOME/.config/nola-release/android/nola-release.p12}"
    if [[ ! -f "$ANDROID_KEYSTORE_PATH" ]]; then
        echo "ERROR: Android keystore not found at $ANDROID_KEYSTORE_PATH" >&2
        exit 1
    fi
    if [[ -z "${ANDROID_KEYSTORE_PASSWORD:-}" ]]; then
        ANDROID_KEYSTORE_PASSWORD="$(security find-generic-password -s "Nola Android Release" -a "nola-release" -w)"
        export ANDROID_KEYSTORE_PASSWORD
    fi
    ALIGNED_APK="$RELEASE_DIR/staging/android/app-aligned.apk"
    rm -f "$ALIGNED_APK" "$SIGNED_APK"
    "$BUILD_TOOLS/zipalign" -p -f 4 "$UNSIGNED_APK" "$ALIGNED_APK"
    SIGN_ARGS=(sign --ks "$ANDROID_KEYSTORE_PATH" --ks-pass env:ANDROID_KEYSTORE_PASSWORD --out "$SIGNED_APK")
    if [[ "$ANDROID_KEYSTORE_PATH" == *.p12 || "$ANDROID_KEYSTORE_PATH" == *.pfx ]]; then
        SIGN_ARGS+=(--ks-type PKCS12)
    fi
    if [[ -n "${ANDROID_KEY_ALIAS:-}" ]]; then
        SIGN_ARGS+=(--ks-key-alias "$ANDROID_KEY_ALIAS")
    fi
    "$BUILD_TOOLS/apksigner" "${SIGN_ARGS[@]}" "$ALIGNED_APK"
    "$BUILD_TOOLS/apksigner" verify --verbose --print-certs "$SIGNED_APK"
elif [[ -f "$SIGNED_APK" ]]; then
    echo "Reusing already-signed Android APK: $SIGNED_APK"
    "$BUILD_TOOLS/apksigner" verify --verbose --print-certs "$SIGNED_APK"
else
    echo "ERROR: Neither $UNSIGNED_APK nor $SIGNED_APK exists." >&2
    exit 1
fi

echo "==> 7. Publishing GitHub Release v$VERSION (triggers windows-release.yml automatically)..."
python3 "$REPO_ROOT/scripts/releases/publish_release.py" publish --packages "$PACKAGES" --public-commit "$PUBLIC_COMMIT"
python3 "$REPO_ROOT/scripts/releases/publish_release.py" verify --packages "$PACKAGES" --public-commit "$PUBLIC_COMMIT"

echo "==> DONE! GitHub Release v$VERSION published & verified."
