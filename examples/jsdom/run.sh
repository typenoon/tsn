#!/bin/bash
# examples/jsdom/run.sh: install jsdom 31.0.1 (package-lock.json), build main.ts with this checkout's tsn, and check that the
# executable prints what Node prints (expect.out). Building jsdom takes several minutes (one large C unit).
#   examples/jsdom/run.sh            npm ci, tsn build, run, compare with expect.out; then time both
#   TSN_BIN=<path>                   another tsn binary than target/release/tsn
#   NODE_CHECK=1                     also run main.ts under Node (Node 22.22+ / 24.15+, jsdom's engines) and compare
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
TSN=$(cd "$HERE/../.." && pwd)
BIN=${TSN_BIN:-$TSN/target/release/tsn}
cd "$HERE"
[ -d node_modules/jsdom ] || npm ci --ignore-scripts --no-audit --no-fund
export TSN_HOME=$TSN TSN_LIB=$TSN/lib TSN_NO_TELEMETRY=1
start=$(date +%s)
"$BIN" build main.ts -o prog-jsdom
echo "tsn build: $(( $(date +%s) - start ))s, $(du -h prog-jsdom | cut -f1)"
./prog-jsdom > prog-jsdom.out
# (each comparison is a command of its own: set -e does not stop at a failure on the left of &&)
diff -u expect.out prog-jsdom.out
echo "tsn: same output as Node ($(wc -l < expect.out | tr -d ' ') lines)"
if [ -n "${NODE_CHECK:-}" ]; then
  node --experimental-strip-types --no-warnings main.ts > prog-node.out
  diff -u expect.out prog-node.out
  echo "node: same as expect.out"
fi
if command -v hyperfine > /dev/null; then
  hyperfine -N --warmup 1 "./prog-jsdom" "node --experimental-strip-types --no-warnings main.ts"
fi
