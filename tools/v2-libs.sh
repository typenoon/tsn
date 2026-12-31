#!/bin/bash
# Usage: tools/v2-libs.sh out.c   Print the C compiler / linker arguments of a v2 program: its link set and the debug
# line tables Error.stack needs.
# The compiler writes one `// tsn2-link: <lib>` line per static library the program needs (src/lir_opt.rs link_set:
# the program calls a native of that library); put these arguments after out.c and before -lm. zlib and http are in link
# sets too but need no arguments (libz / libbrotli are loaded with dlopen, llhttp is compiled into the runtime).
#   icu: Intl / locale-sensitive methods (rt/tsn2_icu.h) — icu/'s libtsn_icu.a (icu4x; the same library v1 links,
#        tools/rt-libs.sh), with --gc-sections so a program carries only the data it uses.
TSN=$(cd "$(dirname "$0")/.." && pwd)
OS=$(uname -s)
A=()
# a cross build (tools/forge: TSN_FORGE_TRIPLE=aarch64-unknown-linux-gnu): the Rust libraries of that target
# (cd icu && cargo build --release --target <triple>; the same for net/)
R=release; [ -n "${TSN_FORGE_TRIPLE:-}" ] && R=$TSN_FORGE_TRIPLE/release
#   icuseg: Intl.Segmenter (rt/tsn2_icuseg.h) — the same library; the program also references its word dictionaries.
if grep -qE '^// tsn2-link: icu(seg)?$' "$1"; then
  L=$TSN/icu/target/$R/libtsn_icu.a
  [[ -f $L ]] || { echo "tsn: missing $L (tools/remote-build.sh --all, or cd icu && cargo build --release)" >&2; exit 1; }
  if [ "$OS" = Darwin ]; then
    A+=("$L" -Wl,-dead_strip)
  else
    A+=("$L" -Wl,--gc-sections)
  fi
fi
#   net: node:tls (rt/tsn2_tls.h) and fetch's transport (rt/tsn2_fetchnet.h) — net/'s libtsn_net.a (v1's Rust client,
#        rustls; the same library v1 links for fetch / tls, tools/rt-libs.sh).
#   sqlite: node:sqlite (rt/tsn2_sqlite.h) — the SQLite in the same library.
if grep -qE '^// tsn2-link: (net|sqlite)$' "$1"; then
  L=$TSN/net/target/$R/libtsn_net.a
  [[ -f $L ]] || { echo "tsn: missing $L (tools/remote-build.sh --all, or cd net && cargo build --release)" >&2; exit 1; }
  # GNU as >= 2.45 marks `push sqlite3_free@GOTPCREL(%rip)` (SQLite's sqlite3_overload_function) relaxable and GNU ld
  # (2.38, 2.44) relaxes that push into a call: sqlite3_open_v2 crashes. net/.cargo/config.toml assembles net's C without
  # relaxable GOT relocations. --no-relax (the whole program without GOT relaxation: opencode 21 MB) stays unless the
  # archive's SQLite object is read in full and has no GOTPCRELX: any failure keeps it (tools/test-sqlite-relax.sh;
  # $AR / $READELF: the tools)
  if [[ $OS == Linux && ${TSN_FORGE_TRIPLE:-$(uname -m)} == x86_64* ]] && grep -qx '// tsn2-link: sqlite' "$1"; then
    if ! (
      export LC_ALL=C
      AR=${AR:-ar} READELF=${READELF:-readelf}
      T=$(mktemp -d) || exit 1
      trap 'rm -rf "$T"' EXIT
      "$AR" t "$L" > "$T/members" 2> /dev/null || exit 1
      M=$(awk '/(^|-)sqlite3\.o$/ { print; exit }' "$T/members") && [[ -n $M ]] || exit 1
      "$AR" p "$L" "$M" > "$T/sq.o" 2> /dev/null && [[ -s $T/sq.o ]] || exit 1
      "$READELF" -rW "$T/sq.o" > "$T/relocs" 2> /dev/null || exit 1
      grep -q '^Relocation section' "$T/relocs" || exit 1
      # (grep: 1 = no GOTPCRELX; 0 = found, 2 = error)
      grep -q 'GOTPCRELX' "$T/relocs"
      [[ $? == 1 ]]
    ); then
      A+=(-Wl,--no-relax)
    fi
  fi
  A+=("$L" -lpthread -ldl)
  # both Rust static libraries carry the same std objects (one toolchain): let the first definition win (tools/rt-libs.sh)
  if [ "$OS" != Darwin ]; then
    grep -qE '^// tsn2-link: icu(seg)?$' "$1" && A+=(-Wl,--allow-multiple-definition)
  fi
fi
#   gpu: tsn:gpu (rt/tsn2_gpu.h) — gpu/'s libtsn_gpu.a and the wgpu-native beside it (gpu/build.sh), plus the system
#        frameworks wgpu's Metal backend needs.
if grep -qE '^// tsn2-link: gpu$' "$1"; then
  L=$TSN/gpu/target/$R/libtsn_gpu.a
  [[ -f $L ]] || { echo "tsn: missing $L (gpu/build.sh)" >&2; exit 1; }
  A+=("$L" "$TSN/gpu/target/$R/libwgpu_native.a")
  if [ "$OS" = Darwin ]; then
    A+=(-framework Metal -framework QuartzCore -framework CoreGraphics -framework Foundation -framework IOKit -framework Cocoa -Wl,-dead_strip)
  fi
fi
#   win: tsn:window and tsn:text (rt/tsn2_win.h) — win/'s libtsn_win.a (win/build.sh; macOS: AppKit and CoreText).
if grep -qE '^// tsn2-link: win$' "$1"; then
  L=$TSN/win/target/$R/libtsn_win.a
  [[ -f $L ]] || { echo "tsn: missing $L (win/build.sh)" >&2; exit 1; }
  A+=("$L" -framework Cocoa -framework QuartzCore -framework CoreText -framework CoreGraphics -framework ImageIO -lobjc)
fi
#   Error.stack (rt/tsn2_stack.h): every program gets gcc's line tables (-g1: no type or variable information; the
#   runtime maps return addresses to source positions through them). TSN_V2_STACKS=full at build time
#   (`// tsn2-link: stacks-full`): no inlining of functions not declared inline and no sibling calls, so frames stay.
A+=(-g1)
grep -qE '^// tsn2-link: stacks-full$' "$1" && A+=(-fno-inline-functions -fno-optimize-sibling-calls)
if [ "$OS" = Darwin ]; then
  # Optional weak-imported runtime tables that may be absent in a given program (rt/tsn2_linkage.h TSN2_WEAK_REF)
  for sym in _tsn2_mod_tab _tsn2_fnsrc_none _tsn2_fnstr_pool _tsn2_srcmap_tab _tsn2_srcmap_n _tsn2_lineov_tab _tsn2_lineov_n _tsn2_lineovz _tsn2_stab_mask _tsn2_stab_tag _tsn2_stab32 _tsn2_stab _tsn2_fns_tab _tsn2_fns_n _tsn2_rxtab _tsn2_rxtab_n _tsn2_rxtab_h; do
    A+=(-Wl,-U,"$sym")
  done
  # Mach-O chained fixups (default on macOS arm64 ld64) truncate 64-bit NaN-boxing tag bits in static pointer-addend initializers
  A+=(-Wl,-no_fixup_chains)
fi
# one line: callers pass it on as one make variable (LIBS=…) as well as unquoted
echo "${A[*]}"
exit 0
