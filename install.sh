#!/bin/bash
# Install a OneBrain release into /Applications.
# Usage: curl -fsSL https://raw.githubusercontent.com/0xTaoZ/onebrain-rooms/main/install.sh | bash
#
# Options (environment variables):
#   ONEBRAIN_VERSION=v0.2.3     Install this release tag instead of the latest.
#   ONEBRAIN_SHA256=<hex>       Expected SHA-256 of the DMG. Strongest check: get
#                               it from a source you trust, not from the release.
#   ONEBRAIN_ALLOW_UNSIGNED=1   Install even if the app is not signed and
#                               notarized by Apple. This removes the quarantine
#                               flag and re-signs the app locally, which turns
#                               off Gatekeeper's check for it.
set -euo pipefail

REPO="0xTaoZ/onebrain-rooms"
APP="OneBrain.app"

if [[ "$(uname -s)" != "Darwin" || "$(uname -m)" != "arm64" ]]; then
  echo "OneBrain currently runs on Macs with Apple Silicon (M1 or later)." >&2
  exit 1
fi

if [[ -n "${ONEBRAIN_VERSION:-}" ]]; then
  RELEASE_API="https://api.github.com/repos/$REPO/releases/tags/$ONEBRAIN_VERSION"
  echo "Finding release $ONEBRAIN_VERSION..."
else
  RELEASE_API="https://api.github.com/repos/$REPO/releases/latest"
  echo "Finding the latest release..."
fi
RELEASE_JSON=$(curl -fsSL "$RELEASE_API")
ASSET_URLS=$(printf '%s' "$RELEASE_JSON" \
  | grep -o '"browser_download_url": *"[^"]*"' | sed 's/.*"\(https[^"]*\)"/\1/')

DMG_URL=$(printf '%s\n' "$ASSET_URLS" | grep '\.dmg$' | grep -v -- '-unsigned\.dmg$' | head -1 || true)
if [[ -z "$DMG_URL" && "${ONEBRAIN_ALLOW_UNSIGNED:-}" == "1" ]]; then
  # Unsigned builds are published as *-unsigned.dmg; take one only on request.
  # The checksum and Gatekeeper checks below still apply.
  DMG_URL=$(printf '%s\n' "$ASSET_URLS" | grep -- '-unsigned\.dmg$' | head -1 || true)
fi
if [[ -z "$DMG_URL" ]]; then
  echo "Could not find a macOS installer in that release." >&2
  exit 1
fi
DMG_NAME=$(basename "$DMG_URL")

WORK=$(mktemp -d)
MOUNT="$WORK/mount"
trap 'hdiutil detach "$MOUNT" -quiet >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT

echo "Downloading $DMG_NAME..."
curl -fL --progress-bar "$DMG_URL" -o "$WORK/OneBrain.dmg"

# --- Integrity: the DMG must match a known SHA-256 -------------------------
ACTUAL_SHA=$(shasum -a 256 "$WORK/OneBrain.dmg" | awk '{print $1}')
if [[ -n "${ONEBRAIN_SHA256:-}" ]]; then
  EXPECTED_SHA=$(printf '%s' "$ONEBRAIN_SHA256" | tr 'A-F' 'a-f')
  SHA_SOURCE="ONEBRAIN_SHA256"
else
  SUMS_URL=$(printf '%s\n' "$ASSET_URLS" | grep -E '/SHA256SUMS(-macos)?\.txt$' | head -1 || true)
  if [[ -z "$SUMS_URL" ]]; then
    echo "The release has no SHA256SUMS file, so the download cannot be verified." >&2
    echo "Set ONEBRAIN_SHA256 to the expected hash to install anyway." >&2
    exit 1
  fi
  curl -fsSL "$SUMS_URL" -o "$WORK/SHA256SUMS.txt"
  EXPECTED_SHA=$(awk -v name="$DMG_NAME" '$2 == name || $2 == "*" name {print tolower($1)}' "$WORK/SHA256SUMS.txt" | head -1)
  SHA_SOURCE="$(basename "$SUMS_URL") from the same release"
  if [[ -z "$EXPECTED_SHA" ]]; then
    echo "$(basename "$SUMS_URL") does not list $DMG_NAME; refusing to install." >&2
    exit 1
  fi
fi
if [[ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]]; then
  echo "Checksum mismatch for $DMG_NAME; refusing to install." >&2
  echo "  expected: $EXPECTED_SHA ($SHA_SOURCE)" >&2
  echo "  actual:   $ACTUAL_SHA" >&2
  exit 1
fi
echo "Checksum OK ($SHA_SOURCE)."

mkdir -p "$MOUNT"
hdiutil attach "$WORK/OneBrain.dmg" -mountpoint "$MOUNT" -nobrowse -quiet

# --- Authenticity: prefer an Apple-signed, notarized app --------------------
NOTARIZED=0
if spctl --assess --type execute "$MOUNT/$APP" >/dev/null 2>&1; then
  NOTARIZED=1
elif [[ "${ONEBRAIN_ALLOW_UNSIGNED:-}" != "1" ]]; then
  echo "This OneBrain build is not signed and notarized by Apple, so macOS" >&2
  echo "cannot confirm who made it. Nothing was installed." >&2
  echo "To install it anyway, run again with ONEBRAIN_ALLOW_UNSIGNED=1." >&2
  exit 1
fi

echo "Installing to /Applications..."
if pgrep -f "/Applications/$APP/Contents/MacOS" >/dev/null; then
  osascript -e 'tell application "OneBrain" to quit' >/dev/null 2>&1 || true
  sleep 2
fi
rm -rf "/Applications/$APP"
ditto "$MOUNT/$APP" "/Applications/$APP"

if [[ "$NOTARIZED" != "1" ]]; then
  # Explicitly requested: skip Gatekeeper for this unsigned build.
  echo "Warning: installing an app that Apple has not notarized (ONEBRAIN_ALLOW_UNSIGNED=1)." >&2
  xattr -dr com.apple.quarantine "/Applications/$APP" 2>/dev/null || true
  codesign --force --deep --sign - "/Applications/$APP" >/dev/null 2>&1 || true
fi

echo "Done. Opening OneBrain..."
open "/Applications/$APP"
