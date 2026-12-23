#!/bin/bash
# v2-samec.sh — is the generated C of two tsn binaries the same, byte for byte? (an experiment behind a switch, src/types.rs:
# without the switch nothing changes)
#   tools/v2-samec.sh <other tsn binary> [x.ts | test directory ...]     default: tests/v2 and the gate programs
#   SAMEC_ENV='A=1 B=2': environment for both builds (e.g. RAYON_NUM_THREADS=1: the C of some programs differs between two
#   builds by one binary when the predictions run in parallel, REPORT-v2pi §43)
set -eu
TSN=$(cd "$(dirname "$0")/.." && pwd); OTHER=${1:?usage: v2-samec.sh <other tsn> [tests]}; shift
W=$(mktemp -d); trap 'rm -rf $W' EXIT
V2_TRY_PREPARE=$W bash "$TSN/tools/v2-try.sh" "$@" > /dev/null
[ $# -eq 0 ] && for d in "$TSN"/bench/*/; do [ -f $d/main.ts ] && cp $d/main.ts $W/t/bench_$(basename $d).ts; done
cp "$OTHER" $W/tsn-other
cat > $W/same.sh <<'SH'
if [ -d types ]; then mkdir -p node_modules/@types; ln -sfn $PWD/types/node node_modules/@types/node; [ -d types/undici-types ] && ln -sfn $PWD/types/undici-types node_modules/undici-types; fi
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
  for b in tsn tsn-other; do (cd $d && env $SAMEC_ENV TSN_LIB=$OLDPWD/lib TSN_V2=1 TSN_OUT=$b.c timeout 300 ../../$b build tsconfig.json > $b.log 2>&1); done
  if [ ! -s $d/tsn.c ] && [ ! -s $d/tsn-other.c ]; then echo "NONE $n"; elif cmp -s $d/tsn.c $d/tsn-other.c; then echo "SAME $n"; else echo "DIFF $n"; diff $d/tsn.c $d/tsn-other.c | head -6 | cut -c1-200; fi
}
export -f one
ls -d t/* | xargs -P $(nproc) -I{} bash -c 'one {}' > r.txt
grep -v '^SAME' r.txt; echo "same C: $(grep -c '^SAME' r.txt), different: $(grep -c '^DIFF' r.txt), not compiled by either: $(grep -c '^NONE' r.txt)"
SH
if [ "${LOCAL:-}" = 1 ] || [ ! -f "$TSN/tools/remote-run.sh" ]; then (cd "$W" && SAMEC_ENV="${SAMEC_ENV:-}" bash same.sh); exit $?; fi
TSN_RR_NOLOCK=1 TSN_BENCH_MACHINE=${TSN_BENCH_MACHINE:-$(cd "$TSN/tools" && python3 -c 'import ibx, remote_build; ms = ibx.Client().machines(); print(remote_build.home_machine(remote_build.pool_machines(ms), ibx.TSN)["id"])')} bash "$TSN/tools/remote-run.sh" $W "SAMEC_ENV='${SAMEC_ENV:-}' bash same.sh"
