#!/usr/bin/env bash
# Build a self-contained prebuilt release tarball for install.sh:
#   tools/package-release.sh <version> [output-tarball]
# Example:
#   tools/package-release.sh v0.1.0 dist/tsn-linux-x86_64.tar.gz
set -euo pipefail

VER="${1:?usage: $0 <version> [output-tarball]}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RAW_ARCH="$(uname -m)"
case "$RAW_ARCH" in
  x86_64|amd64)  ARCH="x86_64" ;;
  arm64|aarch64) ARCH="aarch64" ;;
  *)             ARCH="$RAW_ARCH" ;;
esac
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
TARGET="${OS}-${ARCH}"
OUT="${2:-$ROOT/dist/tsn-${TARGET}.tar.gz}"

mkdir -p "$(dirname "$OUT")"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

PKG="$STAGE/tsn-${VER}-${TARGET}"
mkdir -p "$PKG/bin" "$PKG/tools" "$PKG/icu/target/release" "$PKG/net/target/release"

# (with the Forge backend, the default of `tsn build` / `tsn run`; a no-op when it is built)
echo "[package-release] Building tsn (--release --features forge) ..."
(cd "$ROOT" && cargo build --release --features forge)
if [ ! -f "$ROOT/icu/target/release/libtsn_icu.a" ]; then
  echo "[package-release] Building icu (--release) ..."
  (cd "$ROOT/icu" && cargo build --release)
fi
if [ ! -f "$ROOT/net/target/release/libtsn_net.a" ]; then
  echo "[package-release] Building net (--release) ..."
  (cd "$ROOT/net" && cargo build --release)
fi

cp "$ROOT/target/release/tsn" "$PKG/bin/tsn"
strip "$PKG/bin/tsn" || true
if [ "$OS" = "darwin" ] && command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$PKG/bin/tsn"
fi
cp -a "$ROOT/rt" "$PKG/rt"
cp -a "$ROOT/lib" "$PKG/lib"
cp "$ROOT/tools/v2-rtpgo-cc.sh" "$ROOT/tools/v2-libs.sh" "$PKG/tools/"
# the Forge backend's scripts, and the runtime archive of the default configuration prebuilt (tools/forge/build-rt.sh
# finds it by the runtime's text: no C compile of the runtime and no python3 on the user's machine)
mkdir -p "$PKG/tools/forge"
cp "$ROOT/tools/forge/build-rt.sh" "$ROOT/tools/forge/forge-cc.sh" "$ROOT/tools/forge/gen_shim.py" "$PKG/tools/forge/"
TSN_FORGE_PREBUILT="$PKG/forge-rt" bash "$ROOT/tools/forge/build-rt.sh" -DTSN2_CTR=1 -DTSN2_GETM_PROTO=1 > /dev/null
[ -f "$ROOT/tools/v2-pcloc.py" ] && cp "$ROOT/tools/v2-pcloc.py" "$PKG/tools/" || true
[ -f "$ROOT/tools/v2-pack.py" ] && cp "$ROOT/tools/v2-pack.py" "$PKG/tools/" || true
cp "$ROOT/icu/target/release/libtsn_icu.a" "$PKG/icu/target/release/"
cp "$ROOT/net/target/release/libtsn_net.a" "$PKG/net/target/release/"
cp "$ROOT/LICENSE-MIT" "$ROOT/LICENSE-APACHE" "$ROOT/THIRD_PARTY_NOTICES.md" "$ROOT/README.md" "$PKG/"
# Ship the notice from the same checkout Cargo used for the embedded TypeScript libraries.
host=$(rustc -vV | sed -n 's/^host: //p')
(cd "$ROOT" && cargo metadata --format-version 1 --locked --offline --features forge --filter-platform "$host") |
  python3 -c '
import json, pathlib, shutil, sys
core, = [pkg for pkg in json.load(sys.stdin)["packages"] if pkg["name"] == "tsrs_core"]
shutil.copyfile(pathlib.Path(core["manifest_path"]).with_name("NOTICE"), sys.argv[1])
' "$PKG/NOTICE-tsrs"
# Node's type definitions, for `tsn run app.ts` in a fresh directory (no node_modules, no tsconfig.json): src/driver.rs adds
# <tsn home>/types/node_modules/@types/node to the generated tsconfig when the program brings no @types/node of its own (its own
# always wins). They are bundled here rather than vendored in git; skip with TSN_NO_BUNDLED_TYPES=1.
NODE_TYPES_VERSION="${TSN_NODE_TYPES_VERSION:-22}"
if [ "${TSN_NO_BUNDLED_TYPES:-0}" != "1" ]; then
  TYPES_NM="$PKG/types/node_modules"
  mkdir -p "$TYPES_NM/@types"
  TYPES_SRC=""
  LOCAL="$ROOT/node_modules"
  if [ -d "$LOCAL/@types/node" ]; then
    # a checkout that already has the pinned major installed (`npm i`): copy it, no network needed
    local_major="$(sed -n 's/^ *"version": *"\([0-9]*\)\..*/\1/p' "$LOCAL/@types/node/package.json" 2>/dev/null | head -1)"
    [ "$local_major" = "$NODE_TYPES_VERSION" ] && TYPES_SRC="$LOCAL"
  fi
  if [ -z "$TYPES_SRC" ] && command -v npm >/dev/null 2>&1; then
    echo "[package-release] Installing @types/node@$NODE_TYPES_VERSION ..."
    (cd "$STAGE" && npm install --no-save --ignore-scripts --no-audit --no-fund --no-package-lock \
      --prefix "$STAGE/npm-types" "@types/node@$NODE_TYPES_VERSION" > /dev/null) || true
    [ -d "$STAGE/npm-types/node_modules/@types/node" ] && TYPES_SRC="$STAGE/npm-types/node_modules"
  fi
  # no npm, and the checkout has another major: better than no Node types at all (the version is printed below)
  if [ -z "$TYPES_SRC" ] && [ -d "$LOCAL/@types/node" ]; then TYPES_SRC="$LOCAL"; fi
  if [ -n "$TYPES_SRC" ]; then
    cp -a "$TYPES_SRC/@types/node" "$TYPES_NM/@types/node"
    # @types/node's declarations import "undici-types" (web fetch): a sibling of @types/ in node_modules, as npm installs it
    if [ -d "$TYPES_SRC/undici-types" ]; then cp -a "$TYPES_SRC/undici-types" "$TYPES_NM/undici-types"; fi
    # the READMEs and source maps are not needed by the compiler; the LICENSE files stay
    rm -f "$TYPES_NM/@types/node/README.md" "$TYPES_NM/undici-types/README.md"
    find "$TYPES_NM" -name '*.map' -delete
    echo "[package-release] Bundled @types/node $(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$TYPES_NM/@types/node/package.json" | head -1) in types/"
  else
    echo "[package-release] WARNING: no @types/node: neither $ROOT/node_modules/@types/node nor npm is available, so the release cannot type-check node's built-in modules in a fresh directory (set TSN_NO_BUNDLED_TYPES=1 to silence this)" >&2
  fi
  # both are MIT: the notices the tarball ships have to say so
  for p in "@types/node" "undici-types"; do
    grep -q "$p" "$ROOT/THIRD_PARTY_NOTICES.md" || { echo "[package-release] THIRD_PARTY_NOTICES.md does not mention $p" >&2; exit 1; }
  done
fi
printf '%s\n' "$VER" > "$PKG/VERSION"

tar -czf "$OUT" -C "$STAGE" "tsn-${VER}-${TARGET}"
echo "[package-release] Created $OUT ($(du -h "$OUT" | cut -f1))"
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$OUT"
else
  shasum -a 256 "$OUT"
fi
