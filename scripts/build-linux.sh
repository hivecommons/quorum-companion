#!/usr/bin/env bash
# Builds the Linux app: the Rust capture helper (capture/linux), smart-turn's ONNX Runtime and
# model (scripts/fetch-smart-turn.sh), the AppImage bundling tools
# (scripts/fetch-appimage-tools.sh, pinned by SHA-256, with LDAI_RUNTIME_FILE pointing the
# linuxdeploy appimage plugin's appimagetool at the pinned AppImage runtime), the icons, then
# the Tauri bundles (.deb and AppImage).
# Needs the WebKitGTK 4.1 and D-Bus development packages (see the linux job in
# .github/workflows/ci-linux.yml). Unsigned.
set -euo pipefail

TARGET="${TARGET:-x86_64-unknown-linux-gnu}"
case "$TARGET" in
  x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu) ;;
  *) echo "unsupported TARGET $TARGET" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
mkdir -p src-tauri/binaries
cargo build --locked --release --manifest-path capture/linux/Cargo.toml --target "$TARGET"
cp "capture/linux/target/$TARGET/release/quorum-capture" \
  "src-tauri/binaries/quorum-capture-$TARGET"
scripts/fetch-smart-turn.sh "$TARGET"
scripts/fetch-appimage-tools.sh "$TARGET"
# The linuxdeploy appimage plugin's embedded appimagetool would otherwise download the AppImage
# runtime from a mutable `continuous` channel with no digest check (#578): point it at the
# runtime fetch-appimage-tools.sh staged, verified by SHA-256. A missing file fails the build
# rather than falling back to the download.
tools_arch="${TARGET%%-*}"
export LDAI_RUNTIME_FILE="${XDG_CACHE_HOME:-$HOME/.cache}/tauri/type2-runtime-$tools_arch/runtime-$tools_arch"
npx tauri icon app-icon.png --output src-tauri/icons
npx tauri build --target "$TARGET" --bundles deb,appimage
