#!/bin/bash
# Build gpu/'s static library: the native half of tsn:gpu (rt/tsn2_gpu.h), over wgpu-native (webgpu.h).
# wgpu-native is not vendored: point WGPU_NATIVE at an unpacked release (include/, lib/libwgpu_native.a), or let this
# script fetch the pinned one into gpu/vendor/.
set -euo pipefail
cd "$(dirname "$0")"
VER=v29.0.1.1
W=${WGPU_NATIVE:-$PWD/vendor/wgpu-native}
if [[ ! -f $W/lib/libwgpu_native.a ]]; then
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) ASSET=wgpu-macos-aarch64-release.zip ;;
    Darwin-x86_64) ASSET=wgpu-macos-x86_64-release.zip ;;
    *) echo "tsn gpu: no build for $(uname -s)-$(uname -m) yet" >&2; exit 1 ;;
  esac
  mkdir -p "$W"
  curl -fsSL "https://github.com/gfx-rs/wgpu-native/releases/download/$VER/$ASSET" -o "$W/wgpu.zip"
  (cd "$W" && unzip -qo wgpu.zip && rm wgpu.zip)
fi
mkdir -p target/release
cc -O2 -c -I "$W/include" tsn_gpu.c -o target/release/tsn_gpu.o
rm -f target/release/libtsn_gpu.a
ar rcs target/release/libtsn_gpu.a target/release/tsn_gpu.o
cp "$W/lib/libwgpu_native.a" target/release/libwgpu_native.a
ls -l target/release/*.a
