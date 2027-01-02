#!/usr/bin/env python3
"""Regenerate the TypeScript driver's embedded tsn explain entries."""
import argparse
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs/unsupported.md"
CATALOG = ROOT / "compiler/ts/catalog.ts"


def entries(text):
    # Match the section boundaries in src/diag/catalog.rs. The bootstrap
    # additionally compares the generated answers with the Rust executable.
    seen = set()
    for block in re.split(r"(?m)(?=^## )", text):
        if not block.startswith("## TSN"):
            continue
        heading = block.split("\n", 1)[0]
        code, _, title = heading[3:].partition(" ")
        if code in seen:
            sys.exit(f"Duplicate diagnostic heading for {code}")
        seen.add(code)
        yield code, title.lstrip("— "), block.rstrip() + "\n"
    if not seen:
        sys.exit("No diagnostic headings found")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail on drift without writing")
    args = parser.parse_args()
    old = CATALOG.read_text(encoding="utf-8")
    prefix, start, body = old.partition("const catalog: Entry[] = [\n")
    _, end, suffix = body.partition("\n];\n")
    if not start or not end:
        sys.exit("Missing catalog array boundaries")
    lines = []
    for row in entries(DOCS.read_text(encoding="utf-8")):
        lines.append("  {")
        for key, value in zip(("code", "title", "documentation"), row):
            lines.append(f"    {key}: {json.dumps(value, ensure_ascii=False)},")
        lines.append("  },")
    new = prefix + start + "\n".join(lines) + end + suffix
    if old != new:
        if args.check:
            sys.exit("Stale compiler/ts/catalog.ts. Run python3 tools/sync-diagnostics.py")
        CATALOG.write_text(new, encoding="utf-8")


if __name__ == "__main__":
    main()
