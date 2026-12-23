#!/usr/bin/env bash
# Changing a statically compiled module at a fixed path must invalidate the program.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export TSN_CACHE_DIR="$work/cache" TSN_V2_WASM=":./code.wasm:"
echo '{"type":"module"}' > package.json
cat > main.ts <<'TS'
import { readFileSync } from "node:fs";
const bytes = new Uint8Array(readFileSync("code.wasm"));
const { exports } = new WebAssembly.Instance(new WebAssembly.Module(bytes));
console.log((exports.value as () => number)());
TS

for value in 42 43; do
  node -e 'require("node:fs").writeFileSync("code.wasm", Buffer.from("0061736d010000000105016000017f030201000709010576616c756500000a0601040041" + Number(process.argv[1]).toString(16) + "0b","hex"))' "$value"
  node main.ts > reference
  grep -Fx "$value" reference
  for pass in first repeat; do
    tsn build -v main.ts -o app 2>build.log || { cat build.log; exit 1; }
    cat build.log
    ./app > actual
    cmp reference actual
    if [[ $pass = first ]]; then grep -q 'tsn: compiling' build.log
    elif grep -q 'tsn: compiling' build.log; then exit 1; fi
  done
done
echo PASS_WASM_DEPENDENCY
