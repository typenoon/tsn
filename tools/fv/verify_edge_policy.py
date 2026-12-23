#!/usr/bin/env python3
"""Prove the literal-edge selector by exact sets of Boolean valuations.

Each bit of a Python integer represents a complete assignment. No sampling or
preconditions. The complementary test runs this same source in three engines.
"""
from pathlib import Path
import re
import sys

SOURCE = Path(__file__).resolve().parents[2] / "compiler/ts/edge-policy.ts"
PARAMS = ("required", "cjs", "runtime", "builtin", "dynamicNode", "checker")
COUNT = 1 << len(PARAMS)
ALL = (1 << COUNT) - 1
MASKS = {p: sum(1 << x for x in range(COUNT) if x & (1 << i))
         for i, p in enumerate(PARAMS)}


def contract():
    # src/module_graph.rs::reference (require) and src/compile.rs::import_target.
    # An error in a selected table is terminal. 'runtime' means entry present,
    # including a cached error. 'builtin' means recognized, even if unlinked.
    req, cjs, rt, lib, dyn, chk = (MASKS[p] for p in PARAMS)
    common = req & cjs
    imports = ALL ^ req
    ordinary = imports & ~lib & ~dyn
    return {
        "skip": req & ~cjs,
        "runtime": rt & (common | ordinary),
        "builtin": lib & (imports | (common & ~rt)),
        "unknown-builtin": imports & ~lib & dyn,
        "checker": ordinary & ~rt & chk,
        "unresolved": ~rt & ((common & ~lib) | (ordinary & ~chk)),
    }


def partition(parts):
    seen = 0
    for name, mask in parts.items():
        if not mask or mask & seen:
            raise ValueError(f"unreachable or overlapping class: {name}")
        seen |= mask
    if seen != ALL:
        raise ValueError("incomplete partition")


def extract(source):
    # A deliberately closed grammar. No ASI, line breaks inside a rule, other
    # declarations, implicit conversions, property reads or calls.
    header = ("export function edgeSource( " +
              " ".join(f"{p}: boolean," for p in PARAMS) + " ) {")
    body = re.fullmatch(r"(?://[ -~]*\n)*(export function [ a-zA-Z:,()\n]+\{)\n"
                        r"((?:  if [ -~]+\n)+)  return \"([a-z-]+)\";\n\}\n?", source)
    if not body or " ".join(body[1].split()) != header:
        raise ValueError("unrecognized edgeSource file or signature")
    masks = dict.fromkeys(contract(), 0)
    remaining = ALL
    for line in body[2].splitlines():
        rule = re.fullmatch(r'  if \((!?[a-zA-Z]+(?: && !?[a-zA-Z]+)*)\) return "([a-z-]+)";', line)
        if not rule or rule[2] not in masks:
            raise ValueError(f"unrecognized rule: {line}")
        taken = remaining
        for atom in rule[1].split(" && "):
            name = atom.lstrip("!")
            if name not in MASKS:
                raise ValueError(f"unknown parameter: {name}")
            taken &= ~MASKS[name] if atom.startswith("!") else MASKS[name]
        if not taken:
            raise ValueError(f"unreachable rule: {line}")
        masks[rule[2]] |= taken
        remaining &= ~taken
    if not remaining or body[3] not in masks:
        raise ValueError("invalid or unreachable default")
    masks[body[3]] |= remaining
    return masks


def verify(source):
    expected = contract()
    partition(expected)
    actual = extract(source)
    for name, mask in expected.items():
        diff = mask & ~actual[name]
        if diff:
            bit = diff & -diff
            got = next(k for k, v in actual.items() if v & bit)
            inputs = ", ".join(f"{p}={int(bool(v & bit))}" for p, v in MASKS.items())
            raise ValueError(f"{inputs}: expected {name}, got {got}")
    partition(actual)
    return [next(k for k, v in expected.items() if v & (1 << x)) for x in range(COUNT)]


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--oracle"]):
        sys.exit("usage: verify_edge_policy.py [--oracle]")
    try:
        table = verify(SOURCE.read_text(encoding="utf-8"))
    except ValueError as error:
        sys.exit(str(error))
    if sys.argv[1:]:
        for x, name in enumerate(table):
            print(x, name)
    else:
        print(f"PASS edgeSource: {COUNT} inputs, {len(set(table))} disjoint classes, all rules reachable")
