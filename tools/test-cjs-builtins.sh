#!/usr/bin/env bash
# Run with --backend forge or --release --backend c. Missing built-ins stay
# visible to check, but optional code paths fail only when reached at runtime.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Keep the missing-module case independent of which builtins have been
# ported. Only remove the implementation in a private copy of the library.
lib=${TSN_LIB:-$(cd "$(dirname "$0")/.." && pwd)/lib}
cp -RL "$lib" "$work/lib"
export TSN_LIB="$work/lib"
cd "$work"
echo '{}' > package.json
mkdir -p node_modules/optional node_modules/test node_modules/shell
echo "module.exports = 'package';" > node_modules/test/index.js
cat > node_modules/optional/index.js <<'JS'
exports.open = async () => {
  await Promise.resolve().then(() => require('wasi'));
};
JS
cat > node_modules/shell/index.js <<'JS'
exports.open = async () => {
  const repl = await Promise.resolve().then(() => require('repl'));
  return repl.start();
};
JS
cat > main.cjs <<'JS'
const optional = require('optional');
console.log('loaded');
function local(require) { return require('wasi'); }
console.log(local(x => 'local:' + x), require('test'), require('path') === require('node:path'));
console.log(require.resolve('wasi'), require.resolve('node:wasi'));
try { require('./missing.cjs'); } catch (e) { console.log(e.code); }
try { require('node:wasi'); } catch (e) { console.log(e.code, e.message); }
const repl = require('node:repl');
console.log(repl === require('repl'), typeof repl.start);
try { new repl.REPLServer(); } catch (e) { console.log(e.code, e.message); }
try { repl.isValidSyntax('1'); } catch (e) { console.log(e.code, e.message); }
optional.open().catch(e => console.log('rejected', e.code, e.message));
require('shell').open().catch(e => console.log('rejected', e.code, e.message));
console.log('scheduled');
JS
# A package may depend on the REPL without opening an interactive session.
echo "const shell = require('shell'); console.log(typeof shell.open);" > idle.cjs
tsn check --format json idle.cjs
echo "const optional = require('optional'); console.log(typeof optional.open);" > unused.cjs
tsn check --format json unused.cjs
test -f lib/node/wasi.ts
rm lib/node/wasi.ts
# Only the imported, uncalled function contains an unsupported direct require.
status=0
tsn check --format json unused.cjs > result.json || status=$?
test "$status" = 1
grep -q TSN2099 result.json
grep -q 'built-in module.*wasi' result.json
echo 'check caught the uncalled require'
# Static ESM imports still need an implementation.
echo "import * as wasi from 'node:wasi'; console.log(wasi.WASI);" > static.mjs
status=0
TSN_OUT="$work/static.c" tsn build static.mjs > static.log 2>&1 || status=$?
test "$status" = 1
grep -q 'node:wasi' static.log
echo 'static import refused'
cat > expected <<'TXT'
loaded
local:wasi package true
wasi node:wasi
MODULE_NOT_FOUND
ERR_TSN_UNSUPPORTED v2: require() of the built-in module "node:wasi" not supported yet
true function
ERR_TSN_UNSUPPORTED v2: repl.REPLServer (interactive JavaScript evaluation) not supported yet
ERR_TSN_UNSUPPORTED v2: repl.isValidSyntax (run-time JavaScript parsing) not supported yet
scheduled
rejected ERR_TSN_UNSUPPORTED v2: require() of the built-in module "wasi" not supported yet
rejected ERR_TSN_UNSUPPORTED v2: repl.start (interactive JavaScript evaluation) not supported yet
TXT
tsn build "$@" --cc-flag -ffp-contract=off main.cjs -o main
./main > actual
diff -u expected actual
TSN2_GC_STRESS=1 ./main > actual
diff -u expected actual
echo 'PASS CommonJS deferred built-ins'
