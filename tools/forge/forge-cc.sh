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
# (TSN_FORGE_JOBS: the parallel compiles; opencode on 8 cores / 16 threads: 4 95 -> 106 s, 8 the same as 16)
JOBS=${TSN_FORGE_JOBS:-$NCPU}
sha() { if command -v sha1sum > /dev/null; then sha1sum; else shasum -a 1; fi; }
ONLY=0; if [ "$1" = --glue ]; then ONLY=1; shift; fi
if [ $ONLY = 1 ]; then OUTC=$1; OBJ=$2; EXE=; shift 2; else OUTC=$1; OBJ=$2; EXE=$3; shift 3; fi
# (the --glue run's compiles yield to Forge, mostly one thread then: opencode's optimizer pass 12 s alone, 30 s beside
# them at the same priority)
[ $ONLY = 0 ] || renice -n 10 -p $$ > /dev/null 2>&1 || true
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
  # (a large cold glue's units, cold<k>.c, src/emit_forge_hot.rs `split_cold`: its data and run-once code, -O0)
  HO=-O${TSN_FORGE_HOTOPT:-1}
  hsalt=$( ($CC --version | head -1; echo "$HO $* -DTSN2_MULTI"; basename "$A") | sha | cut -c1-20)
  csalt=$( ($CC --version | head -1; echo "-O0 $* -DTSN2_MULTI"; basename "$A") | sha | cut -c1-20)
  htodo=(); ctodo=()
  while read -r h f; do
    case ${f##*/} in
      cold*) k=c$csalt${h:0:20}; [ -f "$HC/$k.o" ] || ctodo+=("$f=$HC/$k.o") ;;
      *) k=$hsalt${h:0:20}; [ -f "$HC/$k.o" ] || htodo+=("$f=$HC/$k.o") ;;
    esac
    HOTO+=("$HC/$k.o")
  done < <(if command -v sha1sum > /dev/null; then sha1sum "$OBJ.hot"/*.c; else shasum -a 1 "$OBJ.hot"/*.c; fi)
  # (the cache keeps what a build used in the last week: opencode's units are 400 MB a build)
  touch -c "${HOTO[@]}" 2> /dev/null || true
  find "$HC" -name '*.o' -mtime +7 -delete 2> /dev/null || true
  # (their head, the glue's lines to its runtime #include, precompiled at their level: 0.19 s of a hot unit's 1.3 s. Not
  # TSN2_MULTI_INLINE: the runtime's functions called, not inlined — its hot helpers are `static inline` anyway — 18%
  # less compile, oxipng's run the same)
  hpch() {
    [ "${TSN_FORGE_PCH:-1}" != 0 ] && grep -q '^#include "tsn2_node.h"$' "$2" || return 0
    local d; d=$(mkpch "$1" "$(awk '{ print } /^#include "tsn2_node.h"$/ { exit }' "$2")" ${3+"${@:3}"})
    [ -f "$d/glue.h.$X" ] && echo "$d"
  }
  HP=; CP=
  [ ${#htodo[@]} = 0 ] || HP=$(hpch "$HO" "${htodo[0]%%=*}" ${1+"$@"})
  [ ${#ctodo[@]} = 0 ] || CP=$(hpch -O0 "${ctodo[0]%%=*}" ${1+"$@"})
  if [ ${#htodo[@]} -gt 0 ] || [ ${#ctodo[@]} -gt 0 ]; then
    # (the largest first: the cold units, then the hot ones)
    { for t in ${ctodo[@]+"${ctodo[@]}"}; do echo "-O0|$CP|$t"; done; for t in ${htodo[@]+"${htodo[@]}"}; do echo "$HO|$HP|$t"; done; } |
      xargs -P "$JOBS" -I{} sh -c 'lv=${1%%|*}; r=${1#*|}; hp=${r%%|*}; t=${r#*|}; f=${t%%=*}; o=${t#*=}; shift
        cc1() { $CC $lv -ffp-contract=off -g1 -w "$@" -DTSN2_MULTI -I "'"$RT"'" -c -o "$o.$$" "$f"; }
        { [ -n "$hp" ] && cc1 -Winvalid-pch -Werror=invalid-pch "$@" -include "$hp/glue.h" 2> /dev/null; } || cc1 "$@" && mv "$o.$$" "$o"' _ {} ${1+"$@"} &
    HOTJ=$!
  fi
fi
# the regular expression matchers' units (src/compile.rs writes them before Forge works: the --glue run compiles them
# while Forge makes its object; opencode's 4052 were 6.6 s after its glue)
RXO=(); RXJ=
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
    printf '%s\n' "${todo[@]}" | xargs -P "$JOBS" -I{} sh -c 'f=${1%%=*}; o=${1#*=}; shift; $CC -O2 -ffp-contract=off -w "$@" -I "'"$RT"'" -c -o "$o.$$" "$f" && mv "$o.$$" "$o"' _ {} ${1+"$@"} &
    RXJ=$!
  fi
fi
if [ -f "$G" ] && [ "$(cat "$G.key" 2> /dev/null)" = "$KEY" ]; then
  if [ $ONLY = 1 ]; then [ -z "$HOTJ" ] || wait $HOTJ; [ -z "$RXJ" ] || wait $RXJ; exit 0; fi
  GLUE=
else
  rm -f "$G.key"
  if [ $ONLY = 1 ]; then glue ${1+"$@"}; [ -z "$HOTJ" ] || wait $HOTJ; [ -z "$RXJ" ] || wait $RXJ; exit 0; fi
  glue ${1+"$@"} &
  GLUE=$!
fi
LIBS=$(bash "$TSN/tools/v2-libs.sh" "$OUTC")
[ -z "$GLUE" ] || wait $GLUE
[ -z "$HOTJ" ] || wait $HOTJ
[ -z "$RXJ" ] || wait $RXJ
if [ ${#LTO[@]} != 0 ]; then
  if [ "$OS" = Darwin ]; then LTO=(-O2 -ffp-contract=off -g1 -w -flto=thin ${1+"$@"}); else LTO=(-O2 -ffp-contract=off -g1 -w -flto="$NCPU" ${1+"$@"}); fi
fi
exec $CC ${LTO[@]+"${LTO[@]}"} -o "$EXE" "$G" "$OBJ" ${HOTO[@]+"${HOTO[@]}"} ${RXO[@]+"${RXO[@]}"} "$A" $LIBS -lm $GC
