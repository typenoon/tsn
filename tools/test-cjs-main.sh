#!/usr/bin/env bash
# Differential with Node 24 for require.main inside CommonJS dependencies.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
echo '{"type":"module"}' > package.json

cat > dep.cjs <<'JS'
const record = require.main;
console.log("child", record === module, record?.id, record?.loaded, record?.exports?.item);
exports.root = () => require.main;
exports.shadow = function(require) { return require.main; };
JS
cat > alias.cjs <<'JS'
const r = require;
console.log("alias", r.main === require.main, r.main?.id);
r.main = 12;
console.log("updated", require.main);
JS
cat > main.cjs <<'JS'
module.exports = { item: 19 };
const entry = module;
module = {exports:{item:100}};
const d = require("./dep.cjs");
console.log("entry", require.main === entry, d.root() === entry, d.shadow({main:13}));
require("./alias.cjs");
console.log("other", d.root() === entry, require.main === entry);
JS
cat > esm.js <<'JS'
import child from "./dep.cjs";
import "./alias.cjs";
console.log("esm", child.root() === undefined);
JS
for x in main.cjs esm.js; do
    echo "$x"
    node "$x" > expected
    cat expected
    tsn check "$x"
    for backend in forge c; do
        tsn build --backend "$backend" --cc-flag -ffp-contract=off "$x" -o test.bin
        ./test.bin > actual
        diff -u expected actual
        TSN2_GC_STRESS=1 ./test.bin > actual
        diff -u expected actual
    done
done
echo 'PASS CommonJS main'
