#!/usr/bin/env bash
# Stages what in-process smart-turn needs into src-tauri/smart-turn/ (gitignored): the ONNX
# Runtime dynamic library for TARGET (Microsoft's release build, MIT) and the smart-turn v3.2 CPU
# model (pipecat-ai/smart-turn-v3, BSD-2-Clause), each pinned by version and SHA-256. The Tauri
# bundle config ships them (tauri.conf.json and the per-OS tauri.<os>.conf.json), and
# `cargo test` in src-tauri runs the model from here. The build scripts call this; run it by
# hand before `cargo test` if you build without them.
# Usage: scripts/fetch-smart-turn.sh [TARGET]
set -euo pipefail

TARGET="${1:-${TARGET:-}}"
if [ -z "$TARGET" ]; then
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) TARGET=aarch64-apple-darwin ;;
    Linux-x86_64) TARGET=x86_64-unknown-linux-gnu ;;
    Linux-aarch64) TARGET=aarch64-unknown-linux-gnu ;;
    MINGW*-x86_64 | MSYS*-x86_64) TARGET=x86_64-pc-windows-msvc ;;
    *) echo "cannot guess TARGET on $(uname -s)-$(uname -m); pass it" >&2; exit 2 ;;
  esac
fi

# ort 2.0.0-rc.12 (src-tauri/Cargo.toml) targets the ONNX Runtime 1.24 API.
ORT_VERSION=1.24.4
case "$TARGET" in
  aarch64-apple-darwin)
    asset=osx-arm64 ext=tgz lib="libonnxruntime.$ORT_VERSION.dylib" out=libonnxruntime.dylib
    sha=93787795f47e1eee369182e43ed51b9e5da0878ab0346aecf4258979b8bba989 ;;
  x86_64-unknown-linux-gnu)
    asset=linux-x64 ext=tgz lib="libonnxruntime.so.$ORT_VERSION" out=libonnxruntime.so
    sha=3a211fbea252c1e66290658f1b735b772056149f28321e71c308942cdb54b747 ;;
  aarch64-unknown-linux-gnu)
    asset=linux-aarch64 ext=tgz lib="libonnxruntime.so.$ORT_VERSION" out=libonnxruntime.so
    sha=866109a9248d057671a039b9d725be4bd86888e3754140e6701ec621be9d4d7e ;;
  x86_64-pc-windows-msvc)
    asset=win-x64 ext=zip lib=onnxruntime.dll out=onnxruntime.dll
    sha=d2319fddfb6ea4db99ccc4b60c85c517bcd855721f5daa6a06d40d7cb2ee2357 ;;
  aarch64-pc-windows-msvc)
    asset=win-arm64 ext=zip lib=onnxruntime.dll out=onnxruntime.dll
    sha=47dc80aa39da792271af10be5993919536a4dab0965ec1e6043ef37f1df7a693 ;;
  *) echo "no pinned ONNX Runtime $ORT_VERSION build for $TARGET" >&2; exit 2 ;;
esac

# The same file the quorum sidecar pins (hivecommons/quorum tools/smart-turn/fetch-model.sh),
# at a fixed revision of the model repository.
MODEL=smart-turn-v3.2-cpu.onnx
MODEL_REVISION=f766f81d3cfdf7737ac64aad813d91bbfd56bf93
MODEL_SHA=2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f

sha256() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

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

root="$(cd "$(dirname "$0")/.." && pwd)"
dest="$root/src-tauri/smart-turn"
mkdir -p "$dest"

if [ ! -f "$dest/$MODEL" ] || [ "$(sha256 "$dest/$MODEL")" != "$MODEL_SHA" ]; then
  fetch "https://huggingface.co/pipecat-ai/smart-turn-v3/resolve/$MODEL_REVISION/$MODEL" \
    "$dest/$MODEL" "$MODEL_SHA"
fi

stamp="$dest/.onnxruntime-$asset-$ORT_VERSION"
if [ ! -f "$stamp" ] || [ ! -f "$dest/$out" ]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  name="onnxruntime-$asset-$ORT_VERSION"
  fetch "https://github.com/microsoft/onnxruntime/releases/download/v$ORT_VERSION/$name.$ext" \
    "$tmp/$name.$ext" "$sha"
  members=("$name/lib/$lib" "$name/LICENSE" "$name/ThirdPartyNotices.txt")
  if [ "$ext" = zip ]; then
    if command -v unzip >/dev/null; then
      unzip -q -o "$tmp/$name.$ext" "${members[@]}" -d "$tmp"
    else
      7z x -y -bd -o"$tmp" "$tmp/$name.$ext" "${members[@]}" >/dev/null
    fi
  else
    tar -xzf "$tmp/$name.$ext" -C "$tmp" "${members[@]}"
  fi
  rm -f "$dest"/.onnxruntime-*
  cp "$tmp/$name/lib/$lib" "$dest/$out"
  cp "$tmp/$name/LICENSE" "$dest/onnxruntime-LICENSE.txt"
  cp "$tmp/$name/ThirdPartyNotices.txt" "$dest/onnxruntime-ThirdPartyNotices.txt"
  touch "$stamp"
fi

echo "smart-turn: ONNX Runtime $ORT_VERSION ($asset) and $MODEL staged in $dest"
