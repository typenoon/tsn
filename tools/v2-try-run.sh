# v2-try-run.sh — the part of tools/v2-try.sh that runs on the remote machine (copied there as run.sh next to tsn, rt/, lib/,
# types/, t/ = the tests, rtt/ = the runtime tests). Shared with tools/v2-gate.sh, which runs several copies in parallel.
#   bash run.sh [name ...]     run every test of t/ and rtt/ (or only the named ones: a test's basename without .ts, or rt_<x>)
# Environment (set by the callers): OPT (TSN_V2_OPT), VFLAG (-DTSN2_VERIFY or empty), STRESS (GC stress interval, 0 = off),
#   KEEP_C, DIFF_LINES; the program is one unit linked against the runtime's own unit rt/tsn2_rt.c (-DTSN2_MULTI,
#   rt/tsn2_linkage.h), compiled once per runtime text + configuration and cached on the machine (tools/v2-rt-obj.sh):
#   ~1 s per small program instead of ~8 s compiling the whole runtime with it. SINGLE=1: the one-file build instead (everything `static`, as
#   `tsn build` makes it); MULTI=1 is the default (kept for the callers); RTPGO=1: compiled by tools/v2-rtpgo-cc.sh, as `tsn run`
#   does (the prebuilt runtime with the shipped profile; with VFLAG=-DTSN2_VERIFY that script builds one file: use V2_VERIFY=0);
#   SPLIT=1 (TSN_V2_SPLIT: one C file per module + the generated Makefile, built with make -j; src/emit_c_split.rs); for parallel runs: CLAIM=<dir> (each test runs in whichever process mkdir's CLAIM/<name> first),
#   CACHE=<dir> (the emission cache, default cache; one per process), SKIP_SETUP=1 (the node_modules links already exist).
# Prints `PASS <name>` / `FAIL <name> (<why>)` + the first lines of the difference or error, then `v2: N passed, M failed`.
export TSN_NO_TELEMETRY=1
NODE=node; [ -x /data/home/node24/bin/node ] && NODE=/data/home/node24/bin/node
OS=$(uname -s)
if [ "$OS" = Darwin ]; then
  CC=${CC:-clang}; CC_EXTRA="-ffp-contract=off"; MD5_CMD="md5 -q"
  sedi() { sed -i '' "$@"; }
  if command -v timeout >/dev/null 2>&1; then TIMEOUT=timeout
  elif command -v gtimeout >/dev/null 2>&1; then TIMEOUT=gtimeout
  else run_no_timeout() { shift; "$@"; }; TIMEOUT=run_no_timeout; fi
else
  CC=gcc; CC_EXTRA=""; MD5_CMD="md5sum"; TIMEOUT=timeout
  sedi() { sed -i "$@"; }
fi
pass=0; fail=0
CACHE=${CACHE:-cache}
case "$CACHE" in /*) ;; *) CACHE=$PWD/$CACHE;; esac
want() {  # want <name>: selected by the arguments (none = all) and not claimed by another process
  if [ -n "$SEL" ]; then case " $SEL " in *" $1 "*) ;; *) return 1;; esac; fi
  [ -z "${CLAIM:-}" ] && return 0
  mkdir -p "$CLAIM" 2>/dev/null; mkdir "$CLAIM/$1" 2>/dev/null
}
SEL="$*"
MFLAG=""; SPLITV=""; [ -n "${SPLIT:-}" ] && SPLITV=split
if [ -z "${SINGLE:-}" ] && [ -z "$SPLITV" ]; then
  MFLAG=-DTSN2_MULTI
  export V2_RTHASH=${V2_RTHASH:-$( (cd rt && find . -type f | LC_ALL=C sort | xargs $MD5_CMD; $CC --version | head -1) | $MD5_CMD | cut -c1-16)}
fi
if [ -z "${SKIP_SETUP:-}" ] && [ -d types ]; then mkdir -p node_modules/@types; ln -sfn $PWD/types/node node_modules/@types/node; [ -d types/undici-types ] && ln -sfn $PWD/types/undici-types node_modules/undici-types; fi
for f in t/*; do
  n=$(basename $f .ts); want $n || continue
  d=w/$n; mkdir -p $d
  if [ -d $f ]; then cp $f/*.ts $d/; cp $f/*.tsn-hints $d/ 2>/dev/null; else cp $f $d/main.ts; fi
  [ -d $f/node_modules.pkg ] && cp -r $f/node_modules.pkg $d/node_modules && find $d/node_modules -depth -type d -name node_modules.pkg -execdir mv {} node_modules \;
  [ -d $f ] && for x in $f/*; do case $x in *.ts|*.tsn-hints|*/node_modules.pkg) ;; *) cp -r $x $d/;; esac; done   # package.json, JSON modules, data
  # `// tsn-types: <mode>` in the source: TSN_V2_TYPES (src/types.rs) of that test; `//= <line>`: its expected output (not Node's)
  ty=$(sed -n 's#^// tsn-types: ##p' $d/main.ts | head -1); export TSN_V2_TYPES=${ty:-${TYPES_MODE=${TSN_V2_TYPES:-}}}
  # `// tsn-regex-c16`: the compiled regular expressions also get their two-byte matchers (src/regex_c.rs; off by default)
  if grep -q '^// tsn-regex-c16' $d/main.ts; then export TSN_V2_REGEX_C16=1; else unset TSN_V2_REGEX_C16; fi
  # `// tsn-rxp-pct: <n>`: the cap of the matchers of predicted init patterns, percent of the program's C (src/re_pred.rs; default 2)
  rp=$(sed -n 's#^// tsn-rxp-pct: ##p' $d/main.ts | head -1); if [ -n "$rp" ]; then export TSN_V2_RXP_PCT=$rp; else unset TSN_V2_RXP_PCT; fi
  export TSN_DEFINE="$(sed -n 's#^// tsn-define: ##p' $d/main.ts | head -1)"   # `// tsn-define: <JSON>`: the test's build-time constants
  # `// tsn-opt: <list>`: added to TSN_V2_OPT for that test (`-seal`: a test that changes built-ins on purpose)
  xo=$(sed -n 's#^// tsn-opt: ##p' $d/main.ts | head -1); TOPT="$OPT${xo:+,$xo}"
  # `// tsn-env: K=V ...`: the environment of that test's runs (TSN2_CLOSED_COUNT=1); `//=exit N`: its expected exit status with `//= ` lines
  xe=$(sed -n 's#^// tsn-env: ##p' $d/main.ts | head -1); xx=$(sed -n 's#^//=exit ##p' $d/main.ts | head -1)
  types=""; case $n in *_node_*) types=', "types": ["node"]';; esac   # the built-in module tests type-check against @types/node
  # npm package tests (v2_npm_*): bundler resolution types the packages through their exports' "types" (main.ts runs as ESM)
  modres='"module": "es2022"'; case $n in *_npm_*) modres='"module": "esnext", "moduleResolution": "bundler"';; esac
  # a directory test may bring declaration files (e.g. the part of @types/node it uses)
  dts=$(cd $d && ls *.d.ts 2>/dev/null | sed 's/.*/, "&"/' | tr -d '\n')
  # Fixtures testing compiler options supply an explicit project.
  if [ -f "$d/tsconfig.v2.json" ]; then
    cp "$d/tsconfig.v2.json" "$d/tsconfig.json"
  else
    echo '{ "compilerOptions": { "strict": true, "target": "es2022", '"$modres"', "noEmit": true, "allowImportingTsExtensions": true'"$types"' }, "files": ["main.ts"'"$dts"'] }' > $d/tsconfig.json
  fi
  if ! (cd $d && TSN_LIB=$OLDPWD/lib TSN_V2=1 TSN_V2_PREDICT_CHECK=1 TSN_V2_OPT="$TOPT" TSN_OUT=out.c TSN_V2_SPLIT=$SPLITV TSN_V2_CACHE=$CACHE $TIMEOUT 300 ../../tsn build tsconfig.json > build.log 2>&1); then echo "FAIL $n (tsn)"; sed -n 1,5p $d/build.log; fail=$((fail+1)); continue; fi
  # the emission cache must not change the output: build again, all functions from the cache
  (cd $d && TSN_LIB=$OLDPWD/lib TSN_V2=1 TSN_V2_OPT="$TOPT" TSN_OUT=out2.c TSN_V2_SPLIT=$SPLITV TSN_V2_CACHE=$CACHE TSN_V2_STATS=1 $TIMEOUT 300 ../../tsn build tsconfig.json > build2.log 2>&1)
  if ! cmp -s $d/out.c $d/out2.c || grep -q ", 0 from cache" $d/build2.log; then echo "FAIL $n (cache)"; cat $d/build2.log; fail=$((fail+1)); continue; fi
  if [ -n "$SPLITV" ]; then
    if ! L=$(bash tools/v2-libs.sh $d/out.c 2> $d/cc.log) || ! make -s -C $d/split -j4 RT=$PWD/rt CFLAGS="-O2 $VFLAG" LIBS="$(echo $L)" > $d/cc.log 2>&1 || ! cp $d/split/prog $d/p || ! { [ ! -f $d/split/prog.debug ] || cp $d/split/prog.debug $d/; }; then echo "FAIL $n (cc, split)"; sed -n 1,15p $d/cc.log; fail=$((fail+1)); continue; fi
  else
    # the runtime's unit is compiled with the program's configuration (link set, elements kinds), once per configuration
    RTX=""; if [ -n "$MFLAG" ] && [ -z "${RTPGO:-}" ]; then
      RTX=$(bash tools/v2-rt-obj.sh $d/out.c -O2 -w $VFLAG 2> rt-cc-$$.log) || { echo "FAIL $n (cc of rt/tsn2_rt.c)"; head -20 rt-cc-$$.log; fail=$((fail+1)); continue; }
    fi
  fi
  if [ -n "$SPLITV" ]; then :
  elif [ -n "${RTPGO:-}" ]; then   # as `tsn run` compiles it: tools/v2-rtpgo-cc.sh (the shipped runtime profile, rt/prof)
    if ! V2_RTCACHE=$PWD/rtpgo-cache bash tools/v2-rtpgo-cc.sh $d/out.c $d/p $VFLAG 2> $d/cc.log; then echo "FAIL $n (cc)"; sed -n 1,15p $d/cc.log; fail=$((fail+1)); continue; fi
  elif ! L=$(bash tools/v2-libs.sh $d/out.c 2> $d/cc.log) || ! $CC $CC_EXTRA -O2 -w $VFLAG $MFLAG -I rt -o $d/p $d/out.c $RTX $L -lm 2> $d/cc.log; then echo "FAIL $n (cc)"; sed -n 1,15p $d/cc.log; [ -n "${KEEP_C:-}" ] && cat $d/out.c; fail=$((fail+1)); continue; fi
  # tests named *_pty_* run under a pseudo-terminal driven by the //@pty lines of their source (tools/v2-pty.py)
  PTY=""; case $n in *_pty_*) PTY="python3 -I $PWD/tools/v2-pty.py main.ts --";; esac
  (cd $d && $TIMEOUT 30 env $xe $PTY ./p > got.txt 2>&1; echo "exit $?" >> got.txt)
  if grep -q '^//= ' $d/main.ts; then
    { sed -n 's#^//= ##p' $d/main.ts; echo "exit ${xx:-0}"; } > $d/exp.txt
  elif grep -qx '// tsn-node-source-map' "$d/main.ts"; then
    # Tests of uncaught error reports compare Node's source-mapped TS
    # filename, excerpt and caret, which are different in strip-only mode.
    (cd $d && $TIMEOUT 120 $PTY $NODE --experimental-transform-types --no-warnings main.ts > exp.txt 2>&1; echo "exit $?" >> exp.txt)
  else
    # Prefer type erasure. Node 24's full TS transform turns an assignment
    # like [,] = it into [] = it, erasing an observable call to next().
    # Decide from syntax before execution. Never retry a failing program in
    # another mode or run a side effect twice to select a reference.
    if ! node_mode=$($TIMEOUT 30 "$NODE" --no-warnings -e '
      const fs = require("node:fs"), {stripTypeScriptTypes} = require("node:module");
      const dir = process.argv[1];
      let mode = "--experimental-strip-types";
      for (const file of fs.readdirSync(dir, {recursive: true})) {
        if (!/\.[cm]?ts$/.test(file) || /\.d\.[cm]?ts$/.test(file)) continue;
        try { stripTypeScriptTypes(fs.readFileSync(dir + "/" + file, "utf8")); }
        catch (error) {
          if (error.code !== "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX") throw error;
          mode = "--experimental-transform-types";
          break;
        }
      }
      console.log(mode);
    ' "$d"); then echo "FAIL $n (Node syntax check)"; fail=$((fail+1)); continue; fi
    (cd $d && $TIMEOUT 120 $PTY $NODE "$node_mode" --no-warnings main.ts > exp.txt 2>&1; echo "exit $?" >> exp.txt)
  fi
  # uncaught errors: Node's stack frames name its own internals (and its version); tsn prints the frame it knows.
  # Compare without the frame lines (docs/REPORT-v2exc.md: stack format)
  sedi -e '/^    at /d' $d/got.txt; sedi -e '/^    at /d' -e '/^Node\.js v[0-9]/d' $d/exp.txt
  if ! cmp -s $d/got.txt $d/exp.txt; then echo "FAIL $n (output)"; diff $d/exp.txt $d/got.txt | head -${DIFF_LINES:-20}; [ -n "${KEEP_C:-}" ] && cat $d/out.c; fail=$((fail+1)); continue; fi
  # GC stress mode: a collection every $STRESS allocations (stale young pointers fault); same output required.
  # (180 s: the heaviest tests — v2_lib_60_bigint_fold, v2_lib_54_bigint_words, v2_compat_18_hole_reads, v2_rt_04_date_fields,
  # v2_compat_29_intl_date_era, v2_re_02_case_fold — make 0.4 .. 1.9 million collections, 25 .. 45 s alone; with one test per
  # core they passed the old 60 s limit now and then: exit 124, cut output, a "flaky" stress failure. REPORT-v2bun round 6)
  if [ "$STRESS" != 0 ]; then
    (cd $d && TSN2_GC_STRESS=$STRESS $TIMEOUT 180 env $xe $PTY ./p > gots.txt 2>&1; echo "exit $?" >> gots.txt); sedi -e '/^    at /d' $d/gots.txt
    if ! cmp -s $d/gots.txt $d/exp.txt; then echo "FAIL $n (gc stress $STRESS)"; diff $d/exp.txt $d/gots.txt | head -${DIFF_LINES:-20}; fail=$((fail+1)); continue; fi
  fi
  echo "PASS $n"; pass=$((pass+1))
done
for c in rtt/*.c; do
  [ -e "$c" ] || continue
  n=rt_$(basename $c .c); want $n || continue
  d=w/$n; mkdir -p $d
  L=""; [ "$OS" = Darwin ] && L=$(bash tools/v2-libs.sh "$c" 2>/dev/null)
  if ! $CC $CC_EXTRA -O2 -w -I rt -o $d/p $c $L -lm 2> $d/cc.log; then echo "FAIL $n (cc)"; sed -n 1,15p $d/cc.log; fail=$((fail+1)); continue; fi
  (cd $d && $TIMEOUT 30 ./p > got.txt 2>&1; echo "exit $?" >> got.txt)
  if cmp -s $d/got.txt ${c%.c}.expected; then echo "PASS $n"; pass=$((pass+1)); else echo "FAIL $n (output)"; diff ${c%.c}.expected $d/got.txt | head -20; fail=$((fail+1)); fi
done
echo "v2: $pass passed, $fail failed"
