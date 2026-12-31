#!/bin/bash
# Build win/'s static library: the native half of tsn:window and tsn:text (rt/tsn2_win.h). macOS only for now.
set -euo pipefail
cd "$(dirname "$0")"
[ "$(uname -s)" = Darwin ] || { echo "tsn win: only macOS so far" >&2; exit 1; }
mkdir -p target/release
cc -O2 -fobjc-arc -Wall -c tsn_win.m -o target/release/tsn_win.o
rm -f target/release/libtsn_win.a
ar rcs target/release/libtsn_win.a target/release/tsn_win.o
ls -l target/release/libtsn_win.a
