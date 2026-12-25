"""Small independent path check for the dataflow in mir_pea::plan.
Distinct nodes suffice for parallel edges because all edges of a node carry
the same outgoing token. This checks an abstract graph, independent of
the instruction matcher, cost filters and terminal-block duplication.
"""
from collections import Counter
from itertools import combinations, product

V, R = 1, 2


def planned(edges, uses, d):
    """Transcribed abstract summary. A read flag means a pre-force read."""
    if uses[d] & R or not any(u & R for u in uses):
        return
    live = {b for b, u in enumerate(uses) if u}
    work = list(live)
    while work:
        b = work.pop()
        if b == d:
            continue
        if b == 0:
            return
        preds = [p for p, ts in enumerate(edges) if b in ts]
        if not preds:
            return
        for p in preds:
            if p not in live:
                live.add(p)
                work.append(p)
    mask = [0] * len(edges)
    mask[d] = V
    bypass = False
    work = [d]
    while work:
        b = work.pop()
        out = R if uses[b] & R else mask[b]
        if out & V and (not edges[b] or any(t == d or t not in live for t in edges[b])):
            bypass = True
        for t in edges[b]:
            if t != d and t in live and mask[t] | out != mask[t]:
                mask[t] |= out
                work.append(t)
    if not bypass or any(not mask[b] for b in live):
        return
    if not any(u & V and m & V for u, m in zip(uses, mask)):
        return
    if not any(u & R and m & V for u, m in zip(uses, mask)):
        return
    return mask


def walk(edges, uses, d, mask, counts):
    # Independently follow every path from entry as a finite product graph.
    # The reference bit tracks whether a real identity has been exposed.
    # Actual token states are absent, undefined or a real object.
    seen = set()
    todo = [(0, None, None)]
    while todo:
        b, real, token = todo.pop()
        if (b, real, token) in seen:
            continue
        seen.add((b, real, token))
        if b == d:
            if real:
                counts["resets_after_exposure"] += 1
            real = False
            token = V
        if uses[b]:
            if real is None:
                raise ValueError("use before definition")
            virtual = mask[b] == V or (mask[b] == (V | R) and token == V)
            if virtual == real or (real and token != R):
                raise ValueError(("bad dispatch", edges, uses, d, b, mask))
            if uses[b] & V:
                counts["heap_read" if real else "direct_read"] += 1
            if uses[b] & R:
                counts["repeated" if real else "first_exposure"] += 1
                token, real = R, True
        for t in edges[b]:
            # Only REAL or MIXED target blocks receive an extra token.
            todo.append((t, real, token if mask[t] & R else V))


def main(n):
    counts = Counter()
    choices = [ts for size in range(3) for ts in combinations(range(n), size)]
    for edges in product(choices, repeat=n):
        reachable = {0}
        for _ in range(n):
            reachable |= {t for b in reachable for t in edges[b]}
        for uses in product(range(4), repeat=n):
            for d in range(n):
                counts["cases"] += 1
                mask = planned(edges, uses, d)
                if mask is None:
                    continue
                if d not in reachable:
                    counts["excluded_unreachable_def"] += 1
                    continue
                counts["accepted"] += 1
                walk(edges, uses, d, mask, counts)
    if not all(counts[k] for k in ("first_exposure", "repeated", "direct_read",
                                  "heap_read", "resets_after_exposure")):
        raise ValueError("the graph search omitted a transition")
    print(n, dict(sorted(counts.items())))


if __name__ == "__main__":
    main(3)
