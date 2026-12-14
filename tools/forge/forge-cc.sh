#!/bin/bash
# tools/forge/forge-cc.sh <glue.c> <forge.o> <exe> [gcc flags...] — link a --backend=forge program: the glue unit (the
# program's C without the functions Forge compiled, src/emit_forge.rs `glue`) compiled as one unit of a multi-unit program,
# Forge's object, the glue's hot units (<forge.o>.hot/*.c, below), the regular expression matchers' units (<forge.o>.rx/*.c, compiled
# in parallel with the glue, each cached by content in $TSN_CACHE_DIR/forge-rx), the runtime archive of the program's
# configuration (tools/forge/build-rt.sh) and the program's link set (tools/v2-libs.sh). The glue is compiled to GIMPLE
# (-flto) and optimized at the link in parallel partitions (-flto=<cores>): its gcc time is the C functions Forge does
# not cover, one unit (yaml: 11.6 -> 5.1 s). TSN_FORGE_LTO=0: plain -O2 object. A glue without such functions: -O0.
# tools/forge/forge-cc.sh --glue <glue.c> <forge.o> [gcc flags...]: only the glue's object (src/compile.rs runs it while
# Forge makes its object); a link then takes it while its key (the glue's text, the flags, the archive) still holds.
set -eu
# the C compiler: gcc on Linux, the system's clang on macOS; TSN_FORGE_CC: a cross compiler (aarch64-linux-gnu-gcc) for a
# TSN_FORGE_TRIPLE build
OS=$(uname -s)
if [ "$OS" = Darwin ]; then
  export CC=${TSN_FORGE_CC:-cc}; NCPU=$(sysctl -n hw.ncpu); GC=-Wl,-dead_strip
else
  export CC=${TSN_FORGE_CC:-gcc}; NCPU=$(nproc); GC=-Wl,--gc-sections
fi
sha() { if command -v sha1sum > /dev/null; then sha1sum; else shasum -a 1; fi; }
ONLY=0; if [ "$1" = --glue ]; then ONLY=1; shift; fi
if [ $ONLY = 1 ]; then OUTC=$1; OBJ=$2; EXE=; shift 2; else OUTC=$1; OBJ=$2; EXE=$3; shift 3; fi
TSN=$(cd "$(dirname "$0")/../.." && pwd); RT=$TSN/rt
defs=$(grep -E '^#define TSN2_[A-Z0-9_]+ 1$' "$OUTC" | awk '{ print "-D" $2 "=1" }' | LC_ALL=C sort -u | tr '\n' ' ')
A=$("$TSN/tools/forge/build-rt.sh" $defs)
G=${OBJ%.o}.glue.o
# (clang: ThinLTO, parallel at the link by itself)
LTO=(); [ "${TSN_FORGE_LTO:-1}" = 0 ] || { [ "$OS" = Darwin ] && LTO=(-flto=thin) || LTO=(-flto); }
# (a glue whose code only runs once, src/emit_forge.rs `glue` "tsn-forge-glue: cold": -O0, no LTO, a plain link)
# Its runtime headers come precompiled (most of its compile time, 0.29 -> 0.13 s for marked): the glue's lines up to its last
# runtime #include, built once per those lines, the archive (the runtime's text and compiler), and the flags, in the cache;
# the glue's own #includes are then no-ops (include guards). TSN_FORGE_PCH=0: none.
if [ "$OS" = Darwin ]; then X=pch; else X=gch; fi
# mkpch <opt> <head text> [flags]: the directory of the head's PCH at that level (built once; none: no file in it)
mkpch() {
  local opt=$1 hd=$2 pd; shift 2
  pd=${TSN_FORGE_RTCACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/tsn/forge-rt}/pch-$( (echo "$hd"; basename "$A"; echo "$*"; $CC --version | head -1; [ "$opt" = -O0 ] || echo "$opt") | sha | cut -c1-16)
  # (built from its final path: clang's .pch records the header's path, and checks it and the runtime headers' times —
  # a header touched since fails the compile, which then goes again without the PCH and drops it)
  if [ ! -f "$pd/glue.h.$X" ]; then
    ( mkdir -p "$pd" &&
      if [ ! -f "$pd/glue.h" ]; then echo "$hd" > "$pd/glue.h.$$" && { ln "$pd/glue.h.$$" "$pd/glue.h" 2> /dev/null || true; }; rm -f "$pd/glue.h.$$"; fi &&
      if $CC $opt -ffp-contract=off -g1 -w ${1+"$@"} -DTSN2_MULTI -I "$RT" -x c-header -c -o "$pd/glue.h.$X.$$" "$pd/glue.h"; then
        mv -f "$pd/glue.h.$X.$$" "$pd/glue.h.$X"
      else
        rm -f "$pd/glue.h.$X.$$"
      fi ) || true
  fi
  echo "$pd"
}
OPT=-O2; PCH=()
if grep -q '^// tsn-forge-glue: cold$' "$OUTC"; then
  OPT=-O0; LTO=()
  if [ "${TSN_FORGE_PCH:-1}" != 0 ] && grep -q '^#include "tsn2_node.h"$' "$OUTC"; then
    PD=$(mkpch -O0 "$(awk '{ print } /^#include "tsn2_node.h"$/ { exit }' "$OUTC")" -DTSN2_MULTI_INLINE ${1+"$@"})
    [ -f "$PD/glue.h.$X" ] && PCH=(-include "$PD/glue.h")
  fi
fi
KEY=$( (cat "$OUTC"; echo "$*"; echo "$A"; echo "$OPT ${LTO[*]:-}") | sha | cut -c1-40)
cc_glue() { $CC $OPT -ffp-contract=off -g1 ${LTO[@]+"${LTO[@]}"} ${1+"$@"} -DTSN2_MULTI -DTSN2_MULTI_INLINE -I "$RT" -c -o "$G.$$" "$OUTC"; }
glue() {
  if [ ${#PCH[@]} != 0 ]; then
    # (gcc only warns of a PCH it cannot use, then reads the headers: an error instead, so it is dropped as clang's is)
    cc_glue -Winvalid-pch -Werror=invalid-pch ${1+"$@"} "${PCH[@]}" 2> /dev/null || { rm -f "$PD/glue.h.$X"; cc_glue -w ${1+"$@"}; }
  else
    cc_glue -w ${1+"$@"}
  fi
  mv -f "$G.$$" "$G"; echo "$KEY" > "$G.key"
}
# the glue's hot units (<forge.o>.hot/*.c, src/emit_forge_hot.rs: its functions but the run-once ones, each unit with only
# the declarations they name): optimized apart, in parallel with the glue (and Forge: the --glue run), each cached by
# content (with the archive's name: the runtime headers they include). TSN_FORGE_HOTOPT: the level (1: oxipng's units 3.0 s
# on 8 cores, -O2 5.0 s, for 1.5% of its run time).
HOTO=(); HOTJ=
if [ -d "$OBJ.hot" ]; then
  HC=${TSN_CACHE_DIR:-$HOME/.cache/tsn}/forge-hot; mkdir -p "$HC"
  HO=-O${TSN_FORGE_HOTOPT:-1}
  hsalt=$( ($CC --version | head -1; echo "$HO $* -DTSN2_MULTI"; basename "$A") | sha | cut -c1-20)
  htodo=()
  while read -r h f; do
    k=$hsalt${h:0:20}
    HOTO+=("$HC/$k.o")
    [ -f "$HC/$k.o" ] || htodo+=("$f=$HC/$k.o")
  done < <(if command -v sha1sum > /dev/null; then sha1sum "$OBJ.hot"/*.c; else shasum -a 1 "$OBJ.hot"/*.c; fi)
  if [ ${#htodo[@]} -gt 0 ]; then
    # (their head, the glue's lines to its runtime #include, precompiled at their level: 0.19 s of a unit's 1.3 s. Not
    # TSN2_MULTI_INLINE: the runtime's functions called, not inlined — its hot helpers are `static inline` anyway — 18%
    # less compile, oxipng's run the same)
    HP=
    if [ "${TSN_FORGE_PCH:-1}" != 0 ]; then
      f1=${htodo[0]%%=*}
      if grep -q '^#include "tsn2_node.h"$' "$f1"; then
        HP=$(mkpch "$HO" "$(awk '{ print } /^#include "tsn2_node.h"$/ { exit }' "$f1")" ${1+"$@"})
        [ -f "$HP/glue.h.$X" ] || HP=
      fi
    fi
    printf '%s\n' "${htodo[@]}" | xargs -P "$NCPU" -I{} sh -c 'f=${1%%=*}; o=${1#*=}; shift; cc1() { $CC '"$HO"' -ffp-contract=off -g1 -w "$@" -DTSN2_MULTI -I "'"$RT"'" -c -o "$o.$$" "$f"; }
      { [ -n "'"$HP"'" ] && cc1 -Winvalid-pch -Werror=invalid-pch "$@" -include "'"$HP"'/glue.h" 2> /dev/null; } || cc1 "$@" && mv "$o.$$" "$o"' _ {} ${1+"$@"} &
    HOTJ=$!
  fi
fi
if [ -f "$G" ] && [ "$(cat "$G.key" 2> /dev/null)" = "$KEY" ]; then
  if [ $ONLY = 1 ]; then [ -z "$HOTJ" ] || wait $HOTJ; exit 0; fi
  GLUE=
else
  rm -f "$G.key"
  if [ $ONLY = 1 ]; then glue ${1+"$@"}; [ -z "$HOTJ" ] || wait $HOTJ; exit 0; fi
  glue ${1+"$@"} &
  GLUE=$!
fi
LIBS=$(bash "$TSN/tools/v2-libs.sh" "$OUTC")
RXO=()
if [ -d "$OBJ.rx" ]; then
  C=${TSN_CACHE_DIR:-$HOME/.cache/tsn}/forge-rx; mkdir -p "$C"
  # the key: the header the units include, the compiler and the flags (salt), then the unit (all hashed by one process: a
  # process per unit was 0.2 s of a 0.37 s link for marked's 255)
  salt=$( ($CC --version | head -1; echo "$*"; cat "$RT/tsn2_rxm.h") | sha | cut -c1-20)
  todo=()
  while read -r h f; do
    k=$salt${h:0:20}
    RXO+=("$C/$k.o")
    [ -f "$C/$k.o" ] || todo+=("$f=$C/$k.o")
  done < <(if command -v sha1sum > /dev/null; then sha1sum "$OBJ.rx"/*.c; else shasum -a 1 "$OBJ.rx"/*.c; fi)
  if [ ${#todo[@]} -gt 0 ]; then
    printf '%s\n' "${todo[@]}" | xargs -P "$NCPU" -I{} sh -c 'f=${1%%=*}; o=${1#*=}; shift; $CC -O2 -ffp-contract=off -w "$@" -I "'"$RT"'" -c -o "$o.$$" "$f" && mv "$o.$$" "$o"' _ {} ${1+"$@"}
  fi
fi
[ -z "$GLUE" ] || wait $GLUE
[ -z "$HOTJ" ] || wait $HOTJ
if [ ${#LTO[@]} != 0 ]; then
  if [ "$OS" = Darwin ]; then LTO=(-O2 -ffp-contract=off -g1 -w -flto=thin ${1+"$@"}); else LTO=(-O2 -ffp-contract=off -g1 -w -flto="$NCPU" ${1+"$@"}); fi
fi
exec $CC ${LTO[@]+"${LTO[@]}"} -o "$EXE" "$G" "$OBJ" ${HOTO[@]+"${HOTO[@]}"} ${RXO[@]+"${RXO[@]}"} "$A" $LIBS -lm $GC
