#!/usr/bin/env bash
# Builds and runs the tests of the macOS capture helper's platform-independent logic
# (capture/macos/core.swift with capture/macos/tests/main.swift). Needs only swiftc: the Xcode
# command line tools on a Mac (CI runs this in the macos job), or a Swift toolchain on Linux,
# since core.swift uses Foundation alone. The test binary goes to a temporary directory.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
swiftc -swift-version 5 \
  "$root/capture/macos/core.swift" "$root/capture/macos/tests/main.swift" \
  -o "$out/macos-core-tests"
"$out/macos-core-tests"
