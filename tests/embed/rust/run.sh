#!/usr/bin/env bash
# TSN=$PWD/target/release/tsn tests/embed/rust/run.sh [--cc-flag -O0]
set -euo pipefail
src=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tsn-rust.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
tsn=${TSN:-tsn}
tmp=$(cd "$tmp" && pwd)
export TSN_BINDINGS="$tmp/libabi.rs"
build=("$tsn" build --staticlib "$src/abi.ts" -o "$tmp/libabi.a" "$@")

"${build[@]}" --rust-bindings
for ext in a h rs; do cp "$tmp/libabi.$ext" "$tmp/before.$ext"; done

link=(-l m)
if [[ $(uname -s) == Darwin ]]; then
    native=$(bash "$src/../../../tools/v2-libs.sh" /dev/null)
    for arg in $native; do
        if [[ $arg == -Wl,* ]]; then link+=(-C "link-arg=$arg"); fi
    done
else
    link+=(-l dl -C link-arg=-pthread)
fi
for edition in 2021 2024; do
    rustc --edition="$edition" -D warnings "$src/host.rs" -L "native=$tmp" -l static=abi "${link[@]}" -o "$tmp/host"
    for stress in 0 1; do TSN2_GC_STRESS=$stress "$tmp/host"; done
done

reject() {
    local message=$1
    shift
    if "$@" >"$tmp/log" 2>&1; then
        echo "accepted invalid command: $*" >&2
        exit 1
    fi
    grep -Fq -- "$message" "$tmp/log" || { cat "$tmp/log" >&2; exit 1; }
    for ext in a h rs; do cmp "$tmp/before.$ext" "$tmp/libabi.$ext"; done
}

reject 'requires' "$tsn" build --rust-bindings "$src/abi.ts" -o "$tmp/libabi.a"
reject 'requires' "$tsn" check "$src/abi.ts" --rust-bindings
reject 'stale Rust' "${build[@]}"
reject 'unsupported --cc-flag' "${build[@]}" --rust-bindings --cc-flag -bad
rm "$TSN_BINDINGS"
ln -s before.rs "$TSN_BINDINGS"
reject 'refuses to overwrite' "${build[@]}" --rust-bindings
test -L "$TSN_BINDINGS"
rm "$TSN_BINDINGS"
ln "$tmp/before.rs" "$TSN_BINDINGS"
reject 'refuses to overwrite' "${build[@]}" --rust-bindings
rm "$TSN_BINDINGS"
cp "$tmp/before.rs" "$TSN_BINDINGS"
"${build[@]}" --rust-bindings
cmp "$tmp/before.rs" "$TSN_BINDINGS"
cp "$tmp/libabi.a" "$tmp/before.a"
echo '// handwritten Rust' > "$TSN_BINDINGS"
cp "$TSN_BINDINGS" "$tmp/before.rs"
reject 'refuses to overwrite' "${build[@]}" --rust-bindings
# A C-only build still works beside handwritten Rust, even with an inherited switch.
TSN_INTERNAL_RUST_BINDINGS=1 "${build[@]}"
cmp "$tmp/before.rs" "$TSN_BINDINGS"
echo "generated Rust bindings tests passed"
