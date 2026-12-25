#!/usr/bin/env bash
# ./run.sh                        # DDWWDAS, ending at (96, 40)
# TSN=/path/to/tsn ./run.sh wasd --cc-flag -O0
# The final frame.ppm goes in the current directory. Build products are temporary.
set -euo pipefail

src=$(cd "$(dirname "$0")" && pwd)
keys=()
flags=()
while (($#)); do
    case "$1" in
        --cc-flag)
            flags+=("$1" "${2:?--cc-flag needs a C compiler option}")
            shift 2 ;;
        *)
            if (("${#keys[@]}" > 0)) || [[ ! $1 =~ ^[WwAaSsDd]+$ ]]; then
                echo "usage: $0 [WASD...] [--cc-flag OPTION]..." >&2
                exit 2
            fi
            keys+=("$1")
            shift ;;
    esac
done

tmp=$(mktemp -d "${TMPDIR:-/tmp}/tsn-frame.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
"${TSN:-tsn}" build --staticlib --rust-bindings "$src/frame.ts" -o "$tmp/libframe.a" ${flags[@]+"${flags[@]}"}

link=(-l m)
if [[ $(uname -s) == Darwin ]]; then
    # Match the runtime's optional symbols and tagged pointer relocations.
    native=$(bash "$src/../../tools/v2-libs.sh" /dev/null)
    for arg in $native; do
        if [[ $arg == -Wl,* ]]; then link+=(-C "link-arg=$arg"); fi
    done
else
    link+=(-l dl -C link-arg=-pthread)
fi
TSN_BINDINGS="$(cd "$tmp" && pwd)/libframe.rs" \
    rustc --edition=2021 "$src/host.rs" -L "native=$tmp" -l static=frame "${link[@]}" -o "$tmp/host"
"$tmp/host" ${keys[@]+"${keys[@]}"}
