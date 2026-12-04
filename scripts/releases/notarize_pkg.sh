#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Sign an existing unsigned product archive, notarize it, then deliver the stapled copy.
set -euo pipefail
if [[ $# != 2 || ! -f "$1" || -e "$2" ]]; then
    echo "Usage: $0 unsigned.pkg new-output.pkg" >&2
    exit 2
fi
: "${NOLA_INSTALLER_IDENTITY:?Set the full Developer ID Installer identity}"
profile=${NOLA_NOTARY_PROFILE:-Nola-Notary}
work=$(mktemp -d "$(dirname "$2")/.nola-notary.XXXXXXXX")
pkg="$work/$(basename "$2")"
echo "Working directory: $work"
productsign --timestamp --sign "$NOLA_INSTALLER_IDENTITY" "$1" "$pkg"
pkgutil --check-signature "$pkg"
xcrun notarytool submit "$pkg" --keychain-profile "$profile" --wait --output-format json > "$work/submission.json"
python3 - "$work/submission.json" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    result = json.load(stream)
print(result['id'], result['status'])
if result['status'] != 'Accepted':
    sys.exit('Notarization was not accepted')
PY
xcrun stapler staple "$pkg"
xcrun stapler validate "$pkg"
spctl --assess --type install --verbose=4 "$pkg"
ln "$pkg" "$2"
rm "$pkg"
