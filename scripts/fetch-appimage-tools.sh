#!/usr/bin/env bash
# Pre-seeds the tools tauri-bundler's AppImage path would otherwise download at build time with
# no checksum verification (#578): AppRun, linuxdeploy and the linuxdeploy-plugin-appimage
# plugin — the last from a mutable `continuous` release channel. Each is pinned by SHA-256 and
# installed into the bundler's tools cache (${XDG_CACHE_HOME:-$HOME/.cache}/tauri) under the
# exact filenames its cache-hit path checks, so `npx tauri build` never fetches them itself.
# The plugin's embedded appimagetool would still fetch the AppImage runtime (the bytes at
# offset 0 of the finished AppImage, executed on every launch) from type2-runtime's own mutable
# `continuous` channel, checking only the HTTP status and byte count, so a pinned runtime is
# staged too and scripts/build-linux.sh points appimagetool at it through LDAI_RUNTIME_FILE.
# The cache paths and the linuxdeploy commit hash below mirror tauri-bundler 2.11.1, the
# version the pinned @tauri-apps/cli 2.13.1 (package.json) bundles: bump the CLI and this script, its
# pins and scripts/ci/appimage_tools.test.js move in the same PR. scripts/build-linux.sh calls
# this and exports LDAI_RUNTIME_FILE; run both by hand before `npx tauri build` if you bundle
# without it.
# Usage: scripts/fetch-appimage-tools.sh [TARGET]
set -euo pipefail

TARGET="${1:-${TARGET:-}}"
if [ -z "$TARGET" ]; then
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) TARGET=x86_64-unknown-linux-gnu ;;
    Linux-aarch64) TARGET=aarch64-unknown-linux-gnu ;;
    *) echo "cannot guess TARGET on $(uname -s)-$(uname -m); pass it" >&2; exit 2 ;;
  esac
fi

# The arch the bundler names its cache files with: the target triple's first component
# (tauri-bundler linuxdeploy.rs, tools_arch).
tools_arch="${TARGET%%-*}"
case "$tools_arch" in
  x86_64 | aarch64) ;;
  *) echo "unsupported TARGET $TARGET" >&2; exit 2 ;;
esac

# tauri-bundler's LINUXDEPLOY_COMMIT_HASH (linuxdeploy.rs): the re-host tag its linuxdeploy
# download URL names.
LINUXDEPLOY_COMMIT_HASH=07333c6

case "$tools_arch" in
  x86_64)
    apprun_sha=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f
    linuxdeploy_sha=36a2d7e274d12e1050d0e9ecfe11d339ed54720b2bec464c286d53f8b07f5c62
    plugin_sha=31e9f25d8f6169cd27cf443facf36232f95a47dd890b007adcda375cacc1b098
    runtime_sha=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46
    ;;
  aarch64)
    apprun_sha=072f17c0895a85c490282fe5395c5007e5fc75da727e553b3b8fb680feb11578
    linuxdeploy_sha=556ab80baa98e600aa80f0dcedfb70bca0e1ce7e9f147fb345be3fcc3e91b2b1
    plugin_sha=158b3310cc30fbebd934accc0d14a4975125882ad45a52623b7d8bccb0be7d7d
    runtime_sha=9a72a744d221576c9347ec074243acc5c3c7568896b12714e0e82e9f0bf47900
    ;;
esac

sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Downloads $1 to $2 and checks it against SHA-256 $3.
fetch() {
  curl -fsSL --retry 3 "$1" -o "$2"
  local got
  got="$(sha256 "$2")"
  if [ "$got" != "$3" ]; then
    echo "SHA-256 mismatch for $1: got $got, expected $3" >&2
    rm -f "$2"
    exit 1
  fi
}

# Stages tool $1 (url) as $2 (cache path) when the cache holds no copy matching SHA-256 $3: a
# cached file with the wrong digest is replaced, not trusted.
stage() {
  local url="$1" dest="$2" sha="$3"
  if [ -f "$dest" ] && [ "$(sha256 "$dest")" = "$sha" ]; then
    return 0
  fi
  mkdir -p "$(dirname "$dest")"
  fetch "$url" "$tmp/$(basename "$dest")" "$sha"
  mv "$tmp/$(basename "$dest")" "$dest"
  chmod 0755 "$dest"
}

# The bundler resolves its tools cache through dirs::cache_dir().join("tauri") when no local
# tools directory is set (tauri-bundler bundle/linux/mod.rs, tools_directory): a seed that lands
# anywhere else is never looked at and the bundler fetches unverified anyway.
cache="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"

stage \
  "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$tools_arch" \
  "$cache/AppRun-$tools_arch" \
  "$apprun_sha"
stage \
  "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-$LINUXDEPLOY_COMMIT_HASH/linuxdeploy-$tools_arch.AppImage" \
  "$cache/linuxdeploy-$LINUXDEPLOY_COMMIT_HASH-$tools_arch/linuxdeploy-$LINUXDEPLOY_COMMIT_HASH-$tools_arch.AppImage" \
  "$linuxdeploy_sha"
# The plugin's only upstream release channel is `continuous`, rebuilt on every push: the pin is
# the digest of the exact binary fetched the day it was pinned, so a mismatch means upstream
# rebuilt the channel — re-pin the new digest as a deliberate, reviewed change; never widen the
# check to make a mismatch pass.
stage \
  "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-$tools_arch.AppImage" \
  "$cache/linuxdeploy-plugin-appimage-$tools_arch/linuxdeploy-plugin-appimage.AppImage" \
  "$plugin_sha"
# The plugin's embedded appimagetool, given no runtime file, plain-GETs the AppImage runtime from
# type2-runtime's mutable `continuous` channel and checks only status 200 and the byte count —
# no digest — before writing it at offset 0 of the published AppImage. LDAI_RUNTIME_FILE (which
# scripts/build-linux.sh exports to the path staged here) makes the plugin pass --runtime-file,
# and appimagetool then uses those bytes instead of fetching. The runtime channel is rebuilt on
# every push, so the same re-pin policy as the plugin applies: the pin is the digest of the
# exact binary fetched the day it was pinned, and a mismatch means re-pinning as a deliberate,
# reviewed change; never widen the check to make a mismatch pass.
stage \
  "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$tools_arch" \
  "$cache/type2-runtime-$tools_arch/runtime-$tools_arch" \
  "$runtime_sha"

echo "appimage tools: AppRun, linuxdeploy-$LINUXDEPLOY_COMMIT_HASH, the appimage plugin and the AppImage runtime ($tools_arch) staged in $cache"
