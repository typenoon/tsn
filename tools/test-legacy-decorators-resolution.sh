#!/usr/bin/env bash
# Keep the TypeScript checker's local targets across legacy decorator lowering.
set -euo pipefail
compiler=$(realpath "$(command -v "${1:-tsn}")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export TSN_NO_TELEMETRY=1 TSN_CACHE_DIR=$work/cache
unset TSN_NO_TYPECHECK

mkdir -p alias/node_modules/service esm
cat >alias/tsconfig.json <<'JSON'
{"compilerOptions":{"module":"commonjs","target":"es2021","strict":true,"noEmit":true,
"experimentalDecorators":true,"paths":{"service":["./service.ts"]}},"files":["main.ts"]}
JSON
echo 'module.exports = { value: "npm" };' >alias/node_modules/service/index.js
echo 'import { value } from "service";' >alias/main.ts

cat >esm/tsconfig.json <<'JSON'
{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","target":"es2021",
"strict":true,"noEmit":true,"experimentalDecorators":true},"files":["main.ts"]}
JSON
echo '{"type":"module"}' >esm/package.json
echo 'import { value } from "./service";' >esm/main.ts

for project in alias esm; do
  (
    cd "$project"
    echo 'export const value = "local";' >service.ts
    cat >>main.ts <<'TS'
let calls = 0;
function mark(target: object): void { calls++; }
@mark
class Controller { get() { return value; } }
console.log(new Controller().get(), calls);
TS
    "$compiler" check main.ts
    "$compiler" build --backend forge --no-cache --cc-flag -ffp-contract=off main.ts -o app
    echo 'local 1' >expected
    ./app >result
    diff -u expected result
    echo "PASS legacy decorators resolve $project to local TypeScript"
  )
done

# This ES module already has the exact JavaScript emit beside its source.
# Replacing it after a cached build must be diagnosed, never overwritten.
(
  cd esm
  cp service.ts service.js
  "$compiler" check tsconfig.json
  "$compiler" build --backend forge --cc-flag -ffp-contract=off main.ts -o app
  ./app >result
  diff -u expected result
  cmp service.ts service.js
  # Retarget the path without changing size, contents or modification time.
  mv service.js saved.js
  ln -s saved.js service.js
  if "$compiler" build --backend forge --cc-flag -ffp-contract=off main.ts -o app >error 2>&1; then
    echo 'cached build missed the conflicting service.js symlink' >&2
    exit 1
  fi
  grep -q TSN2002 error && grep -q service.js error || { cat error; exit 1; }
  test -L service.js
  rm service.js
  mv saved.js service.js
  echo 'PASS identical JavaScript replaced by a symlink'
  echo 'export const value = "different";' >service.js
  if "$compiler" build --backend forge --cc-flag -ffp-contract=off main.ts -o app >error 2>&1; then
    echo 'expected TSN2002 in service.js' >&2
    exit 1
  fi
  grep -q TSN2002 error && grep -q service.js error || { cat error; exit 1; }
  grep -q different service.js
  rm service.js
  echo 'PASS identical JavaScript beside TypeScript and subsequent conflict'
)

# A source package linked into node_modules can live outside the app root.
# Only the emit pass may promote its real sources to project roots.
mkdir -p linked/{node_modules,service,src}
ln -s ../service linked/node_modules/service
cp alias/main.ts linked/src/main.ts
cp alias/service.ts linked/service/index.ts
echo '{"name":"service","type":"module","main":"./index.ts","types":"./index.ts"}' >linked/service/package.json
cat >linked/tsconfig.json <<'JSON'
{"compilerOptions":{"module":"NodeNext","moduleResolution":"NodeNext","target":"es2022",
"strict":true,"rootDir":"src","outDir":"dist","experimentalDecorators":true},"files":["src/main.ts"]}
JSON
(
  cd linked
  "$compiler" check tsconfig.json
  "$compiler" check src/main.ts
  "$compiler" build --backend forge --cc-flag -ffp-contract=off src/main.ts -o app
  ./app >result
  diff -u ../alias/expected result
  test ! -e dist && test ! -e service/index.js
  echo 'const problem: string = 42;' >>service/index.ts
  if "$compiler" check src/main.ts >error 2>&1; then
    echo 'expected TS2322 in the linked TypeScript package' >&2
    exit 1
  fi
  grep -q TS2322 error && grep -q service/index.ts error || { cat error; exit 1; }
  echo 'PASS linked package outside rootDir with its own source diagnostics'
)

# --watch gets its dependency list from the inner compiler, even on failure.
# Invoke that compiler directly: the outer build -o driver owns its own depfile.
cd esm
echo 'const problem: string = 42;' >>service.ts
if TSN_DEPFILE="$PWD/watch.deps" TSN_OUT="$PWD/unused.c" "$compiler" build main.ts >error 2>&1; then
  echo 'expected TS2322 in service.ts' >&2
  exit 1
fi
grep -q TS2322 error && grep -q service.ts error || { cat error; exit 1; }
grep -Fxq "$(realpath service.ts)" watch.deps || { cat watch.deps; exit 1; }
echo 'PASS legacy decorators retain the failing TypeScript dependency for --watch'
