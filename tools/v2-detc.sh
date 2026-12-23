#!/bin/bash
# v2-detc.sh — is the generated C of one tsn binary the same every time it compiles a program? (the predict / solve / LIR
# phases run on rayon threads: the output must not depend on the thread count or the order work finishes in)
#   tools/v2-detc.sh [-n K] [-b tsn binary] [x.ts | test directory ...]    default: tests/v2, K = 3, the worktree's tsn
# Each program is compiled K times (TSN_V2=1, the v2-try setup) on a remote machine; DIFF lists the programs whose C differs
# between two of the runs. DETC_ENV="A=1 B=2" is set for every compile (e.g. RAYON_NUM_THREADS=1 to compare).
# Then once more with the lib directory at another path (a copy; TSN_LIB): the C must not depend on where tsn is installed
# (ids and unit names come from paths under the lib directory and from the project's directory, src/hir.rs `id_file`);
# MOVE lists the programs whose C differs then. DETC_MOVE=0: without this.
set -eu
TSN=$(cd "$(dirname "$0")/.." && pwd); K=3; BIN=$TSN/target/release/tsn
while [ $# -gt 0 ]; do case $1 in -n) K=$2; shift 2;; -b) BIN=$2; shift 2;; *) break;; esac; done
W=$(mktemp -d); trap 'rm -rf $W' EXIT
V2_TRY_PREPARE=$W bash "$TSN/tools/v2-try.sh" "$@" > /dev/null
cp "$BIN" $W/tsn
cat > $W/det.sh <<SH
K=$K; DETC_ENV="${DETC_ENV:-}"; DETC_MOVE=${DETC_MOVE:-1}
SH
cat >> $W/det.sh <<'SH'
if [ -d types ]; then mkdir -p node_modules/@types; ln -sfn $PWD/types/node node_modules/@types/node; [ -d types/undici-types ] && ln -sfn $PWD/types/undici-types node_modules/undici-types; fi
[ "$DETC_MOVE" = 0 ] || { mkdir -p moved/to/another/place && cp -r lib moved/to/another/place/lib; }
one() {
  f=$1; n=$(basename $f .ts); d=w/$n; mkdir -p $d
  if [ -d $f ]; then cp -r $f/. $d/; [ -d $d/node_modules.pkg ] && mv $d/node_modules.pkg $d/node_modules && find $d/node_modules -depth -type d -name node_modules.pkg -execdir mv {} node_modules \;; else cp $f $d/main.ts; fi
  types=""; case $n in *_node_*) types=', "types": ["node"]';; esac
  modres='"module": "es2022"'; case $n in *_npm_*) modres='"module": "esnext", "moduleResolution": "bundler"';; esac
  # Fixtures testing compiler options supply an explicit project.
  if [ -f "$d/tsconfig.v2.json" ]; then
    cp "$d/tsconfig.v2.json" "$d/tsconfig.json"
  else
    echo '{ "compilerOptions": { "strict": true, "target": "es2022", '"$modres"', "noEmit": true, "allowImportingTsExtensions": true'"$types"' }, "files": ["main.ts"] }' > $d/tsconfig.json
  fi
  for k in $(seq 1 $K); do (cd $d && env $DETC_ENV TSN_LIB=$OLDPWD/lib TSN_V2=1 TSN_OUT=o$k.c timeout 300 ../../tsn build tsconfig.json > o$k.log 2>&1); done
  [ -s $d/o1.c ] || { echo "NONE $n"; return; }
  for k in $(seq 2 $K); do if ! cmp -s $d/o1.c $d/o$k.c; then echo "DIFF $n"; diff $d/o1.c $d/o$k.c | head -4 | cut -c1-160; return; fi; done
  if [ "$DETC_MOVE" != 0 ]; then
    (cd $d && env $DETC_ENV TSN_LIB=$OLDPWD/moved/to/another/place/lib TSN_V2=1 TSN_OUT=om.c timeout 300 ../../tsn build tsconfig.json > om.log 2>&1)
    if ! cmp -s $d/o1.c $d/om.c; then echo "MOVE $n"; diff $d/o1.c $d/om.c 2>&1 | head -4 | cut -c1-160; return; fi
  fi
  echo "SAME $n"
}
export -f one; export K DETC_ENV DETC_MOVE
ls -d t/* | xargs -P $(nproc) -I{} bash -c 'one {}' > r.txt
grep -v '^SAME' r.txt; echo "same C in all $K runs: $(grep -c '^SAME' r.txt), different: $(grep -c '^DIFF' r.txt), not compiled: $(grep -c '^NONE' r.txt), other C with the lib directory elsewhere: $(grep -c '^MOVE' r.txt)"
SH
if [ "${LOCAL:-}" = 1 ] || [ ! -f "$TSN/tools/remote-run.sh" ]; then (cd "$W" && bash det.sh); exit $?; fi
TSN_RR_NOLOCK=1 TSN_BENCH_MACHINE=${TSN_BENCH_MACHINE:-$(cd "$TSN/tools" && python3 -c 'import ibx, remote_build; ms = ibx.Client().machines(); print(remote_build.home_machine(remote_build.pool_machines(ms), ibx.TSN)["id"])')} bash "$TSN/tools/remote-run.sh" $W "bash det.sh"
