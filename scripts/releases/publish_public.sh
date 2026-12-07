#!/usr/bin/env bash
set -euo pipefail

# Publish a filtered fast-forward commit from the local repo to the public
# repository (https://github.com/stuartofmine/Nola.git, main) using an ephemeral
# temp directory that is automatically removed on exit (no persistent snapshot).
#
# Usage:
#   ./scripts/releases/publish_public.sh [--commit <sha>] [--message <msg>]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
PUBLIC_REMOTE="${NOLA_PUBLIC_REMOTE:-https://github.com/stuartofmine/Nola.git}"
COMMIT="HEAD"
MESSAGE=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --commit) COMMIT="$2"; shift 2 ;;
        --message|-m) MESSAGE="$2"; shift 2 ;;
        *) echo "Unknown argument: $1" >&2; exit 1 ;;
    esac
done

RESOLVED_SHA="$(git -C "$REPO_ROOT" rev-parse "$COMMIT")"
if [[ -z "$MESSAGE" ]]; then
    MESSAGE="$(git -C "$REPO_ROOT" log -1 --pretty=%s "$RESOLVED_SHA")"
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/nola-public-publish.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

export GIT_TERMINAL_PROMPT=0
GIT_AUTH_ARGS=()
TOKEN="${GITHUB_AUTH:-${GITHUB_TOKEN:-${GH_TOKEN:-}}}"
if [[ -n "$TOKEN" ]]; then
    if [[ "$TOKEN" == *:* ]]; then
        BASIC_CRED="$(printf '%s' "$TOKEN" | base64 | tr -d '\n')"
    else
        BASIC_CRED="$(printf 'x-access-token:%s' "$TOKEN" | base64 | tr -d '\n')"
    fi
    GIT_AUTH_ARGS=(-c "credential.helper=" -c "http.https://github.com/.extraheader=AUTHORIZATION: basic $BASIC_CRED")
fi

python3 "$REPO_ROOT/scripts/releases/export_public.py" \
    --commit "$RESOLVED_SHA" \
    --destination "$TMP_DIR/snapshot" >/dev/null

git "${GIT_AUTH_ARGS[@]}" clone --depth 1 --branch main "$PUBLIC_REMOTE" "$TMP_DIR/checkout" >/dev/null 2>&1

rsync -a --delete --exclude='.git' "$TMP_DIR/snapshot/" "$TMP_DIR/checkout/"

# Preserve public-only GitHub Actions release workflows if present on origin/main.
if git -C "$TMP_DIR/checkout" cat-file -e origin/main:.github/workflows/windows-release.yml 2>/dev/null; then
    git -C "$TMP_DIR/checkout" checkout origin/main -- .github/workflows/windows-release.yml
    git -C "$TMP_DIR/checkout" add -f .github/workflows/windows-release.yml
fi

git -C "$TMP_DIR/checkout" add -A

if git -C "$TMP_DIR/checkout" diff --cached --quiet; then
    PUBLIC_COMMIT="$(git -C "$TMP_DIR/checkout" rev-parse HEAD)"
    echo "Public main is already up to date ($PUBLIC_COMMIT)." >&2
    echo "$PUBLIC_COMMIT"
    exit 0
fi

git -C "$TMP_DIR/checkout" commit -m "$MESSAGE" >/dev/null
git "${GIT_AUTH_ARGS[@]}" -C "$TMP_DIR/checkout" push origin main >/dev/null
PUBLIC_COMMIT="$(git -C "$TMP_DIR/checkout" rev-parse HEAD)"
echo "Published $PUBLIC_COMMIT to $PUBLIC_REMOTE (main)." >&2
echo "$PUBLIC_COMMIT"
