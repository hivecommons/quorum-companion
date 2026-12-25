#!/usr/bin/env bash
# Builds the macOS app: the Swift capture helper, smart-turn's ONNX Runtime and model
# (scripts/fetch-smart-turn.sh), the icons, then the Tauri bundle (.app + .dmg).
# Signing: ad-hoc (`codesign -s -`) unless APPLE_CERTIFICATE / APPLE_SIGNING_IDENTITY are set
# (a stable self-signed identity keeps macOS privacy grants across updates; see docs/design.md).
set -euo pipefail

TARGET="${TARGET:-aarch64-apple-darwin}"
case "$TARGET" in
  aarch64-apple-darwin) SWIFT_TARGET="arm64-apple-macos14.2" ;;
  x86_64-apple-darwin) SWIFT_TARGET="x86_64-apple-macos14.2" ;;
  *) echo "unsupported TARGET $TARGET" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
mkdir -p src-tauri/binaries
swiftc -O -swift-version 5 -target "$SWIFT_TARGET" \
  capture/macos/main.swift capture/macos/core.swift -o "src-tauri/binaries/quorum-capture-$TARGET"
scripts/fetch-smart-turn.sh "$TARGET"
npx tauri icon app-icon.png --output src-tauri/icons

# The .dmg step can fail on GitHub's macOS runners with `hdiutil: create failed - Resource
# busy` — a transient host error in disk arbitration, the same class of hosted-runner flake
# whose artifact-upload cousin ci.yml already tolerates (nothing of this repo is at fault:
# the app, the helper and their signatures are complete by then). A retry is cheap (the
# compile is cached), and three attempts still fail the job on a real error, but a flaky
# runner can no longer fail a PR check, the weekly main check or a release cut (release.yml
# runs this script too).
attempt=1
until npx tauri build --target "$TARGET" --bundles app,dmg; do
  if [ "$attempt" -ge 3 ]; then
    echo "tauri build failed on attempt $attempt of 3" >&2
    exit 1
  fi
  echo "tauri build failed on attempt $attempt of 3 - hdiutil answers 'Resource busy' only transiently on hosted macOS runners; retrying in 15s" >&2
  attempt=$((attempt + 1))
  sleep 15
done
