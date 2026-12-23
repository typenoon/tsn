#!/usr/bin/env python3
"""Exhaust the actual mayEmit function for all valid facts and prefix states."""
from itertools import product
from pathlib import Path
import re
import sys

# No expression evaluation or transpiler. Accept only this side-effect-free
# Boolean grammar. Operand names and the whole signature are part of the proof.
def verify(src):
    policy = re.fullmatch(
        r"(?://[ -~]*\n)*export function mayEmit\(runtime: boolean, decorated: boolean\): boolean \{\n"
        r"  return (!?)(runtime|decorated) (\|\||&&) (!?)(runtime|decorated);\n\}\n?", src)
    if not policy:
        raise ValueError("unrecognized mayEmit grammar")
    na, a, op, nb, b = policy.groups()
    # Invariant for a processed prefix: the helper can still accept iff no
    # decorated runtime file was seen. Empty prefix: accepting, no violations.
    for seen, runtime, decorated in product((False, True), repeat=3):
        facts = {"runtime": runtime, "decorated": decorated}
        x, y = facts[a] != bool(na), facts[b] != bool(nb)
        decision = (x or y) if op == "||" else (x and y)
        accepts = not seen and decision
        bad_prefix = seen or (runtime and decorated)
        if accepts == bad_prefix:
            raise ValueError(f"{seen=} {runtime=} {decorated=} {decision=}")


if __name__ == "__main__":
    path = Path(__file__).resolve().parents[2] / "compiler/ts/emit-policy.ts"
    try:
        verify(path.read_text())
    except ValueError as exc:
        sys.exit(str(exc))
    print("PASS mayEmit: 4 file valuations x 2 prefix states")
