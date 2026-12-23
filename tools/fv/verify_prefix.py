#!/usr/bin/env python3
"""Conditional proof obligations for advancing a private publication.

The input is a conservative graph of function references and a set of
marked external users. No compiler implementation is assumed verified.
"""
import z3 as z


def check(label, *premises, expect=z.unsat):
    s = z.Solver()
    s.set(timeout=5000)
    s.add(*premises)
    result = s.check()
    if result != expect:
        why = s.model() if result == z.sat else s.reason_unknown()
        raise ValueError(f"{label}: expected {expect}, got {result} ({why})")
    print(result, label)


F, I, B = z.DeclareSort('Function'), z.IntSort(), z.BoolSort()
root = z.Function('init', I, F)
lo = z.Function('earliest_lower_bound', F, I)
refs = [z.Function(name, F, F, B) for name in
        ('FuncObj', 'MakeClosure', 'CallDirect', 'EvalMods')]
marked = z.Function('marked', F, B)
read, write, flag = [z.Function(name, F, B) for name in
                     ('external_read', 'external_write', 'tdz_access')]
i, k = z.Ints('i k')
u, v, f = z.Consts('u v f', F)


def edge(u, v):
    return z.Or(*(ref(u, v) for ref in refs))


def touches(f):
    return z.Or(read(f), write(f), flag(f))


# A path lists all functions after its start. Reachability includes a
# zero-edge chain, e.g. a direct use in an earlier initializer.
P = z.Datatype('Path')
P.declare('nil')
P.declare('step', ('head', F), ('tail', P))
P = P.create()
p = z.Const('p', P)
walk = z.RecFunction('walk', F, P, F, B)
z.RecAddDefinition(walk, [u, p, f], z.If(p == P.nil, u == f,
    z.And(edge(u, P.head(p)), walk(P.head(p), P.tail(p), f))))


def descends(u, p, f):
    return z.Implies(walk(u, p, f), lo(f) <= lo(u))


def before(i, p, f):
    # Include callbacks during k itself. Exclude only the private
    # publisher's own stores, represented separately at the boundary.
    return z.And(0 <= i, i <= k, walk(root(i), p, f))


def excluded(i, p, f):
    return z.Implies(before(i, p, f), z.Not(touches(f)))


def graph():
    # Structural induction on the finite reference chain.
    check('empty path', z.Not(descends(u, P.nil, f)))
    check('extend path', z.Implies(edge(u, v), lo(v) <= lo(u)),
          descends(v, p, f), z.Not(descends(u, P.step(v, p), f)))
    check('no external access from roots through k',
          lo(root(i)) <= i, descends(root(i), p, f),
          z.Implies(touches(f), marked(f)),
          z.Implies(marked(f), lo(f) > k), z.Not(excluded(i, p, f)))


# Public state includes control flow, observable history, pending errors
# and any shared choices. Private state includes every moved slot and
# initialization flag. A non-user's ordinary step cannot depend on it.
Public, Private = z.DeclareSort('Public'), z.DeclareSort('Private')
S = z.Datatype('State')
S.declare('pair', ('pub', Public), ('image', Private))
S = S.create()
ordinary = z.Function('ordinary', F, Public, Public)
arbitrary = z.Function('arbitrary', F, S, S)
s, t = z.Consts('s t', S)
start = z.Const('start', Public)
old, new = z.Consts('old new', Private)


# Dispatch and the decision to attempt a slot access are determined before
# consulting its contents. This is the no-bypass assumption. An attempt can
# be an ordinary read/write, a TDZ check, or fetching a function value.
pc = z.Function('dispatch', Public, F)
probe = z.Function('attempt', F, Public, B)


def tick(f, s):
    return z.If(probe(f, S.pub(s)), arbitrary(f, s),
                S.pair(ordinary(f, S.pub(s)), S.image(s)))


def invariant(s, t):
    return z.And(S.pub(s) == S.pub(t), S.image(s) == old, S.image(t) == new)


def simulation():
    # Induction on the length of the synchronous external prefix. Take
    # any one enabled step f, with a chain from some root i <= k.
    check('publication is initially private',
          z.Not(invariant(S.pair(start, old), S.pair(start, new))))
    # The next function is chosen separately in each run, not supplied
    # as a common trace. Only the original execution s needs provenance.
    left, right = pc(S.pub(s)), pc(S.pub(t))
    first = probe(left, S.pub(s))
    after = invariant(tick(left, s), tick(right, t))
    check('same dispatch and same first attempt', invariant(s, t),
          z.Or(left != right, first != probe(right, S.pub(t))))
    check('a first difference requires an original access attempt',
          invariant(s, t), z.Not(after), z.Not(first))
    check('all prefixes agree by original provenance alone',
          invariant(s, t), before(i, p, left), excluded(i, p, left),
          z.Implies(first, touches(left)), z.Not(after))
    # A hidden pointer cannot pick a different callback before its fetch.
    # Bypassing the slot interface would invalidate the induction.
    bypass = z.Function('dispatch_from_hidden_pointer', S, F)
    check('hidden callback bypass', invariant(s, t), old != new,
          z.Not(first), bypass(s) != bypass(t), expect=z.sat)
    # Extra hypothesis for the join: the owner would silently publish
    # exactly new, once. This is separate from early-read exclusion.
    check('states coincide at silent publication of the same image',
          invariant(s, t), S.pair(S.pub(s), new) != t)


def controls():
    # Concrete one-edge graph: k=1, root i references one reader.
    # Dropping any one check permits an early read of an unready slot.
    # Root i=1 witnesses a reentrant callback during initialization.
    # Root i=2 witnesses execution out of order.
    origin, user = lo(root(i)), lo(f)
    has_edge = edge(root(i), f)
    checks = {
        'ordered execution': i <= 1,
        'complete reference chain': has_edge,
        'root bound': origin <= i,
        'edge propagation': z.Implies(has_edge, user <= origin),
        'complete use marking': z.Implies(touches(f), marked(f)),
        'strict cutoff': z.Implies(marked(f), user > k),
    }
    # Also admit a genuine late reader with all graph checks in place.
    check('late use is allowed', k == 1, i == 2, origin == i,
          has_edge, read(f), marked(f), user == 2,
          checks['root bound'], checks['edge propagation'], checks['strict cutoff'],
          expect=z.sat)
    for drop in checks:
        when = {'ordered execution': 2, 'strict cutoff': 1}.get(drop, 0)
        lower = {'strict cutoff': 1, 'complete use marking': 0}.get(drop, 2)
        check('counterexample without ' + drop,
              *(term for name, term in checks.items() if name != drop),
              k == 1, i == when, user == lower, root(i) != f,
              old != new, read(f), probe(f, start),
              S.pub(tick(f, S.pair(start, old))) != S.pub(tick(f, S.pair(start, new))),
              expect=z.sat)
    # A missing TDZ probe can turn a throw into a value. A missing store
    # can survive only in the eager version, even with no earlier reader.
    ready, early_ready = z.Bools('ready early_ready')
    check('unmarked TDZ flag', flag(f), z.Not(marked(f)), z.Not(ready), early_ready,
          z.If(ready, 42, -1) != z.If(early_ready, 42, -1), expect=z.sat)
    def store(image, value):
        return S.pair(S.pub(image), value)
    check('unmarked write changes later value', write(f), z.Not(marked(f)), old != new,
          store(store(S.pair(start, old), old), new) != store(S.pair(start, new), old),
          expect=z.sat)
    check('different computed image', invariant(s, t),
          old != new, S.pair(S.pub(s), old) != t, expect=z.sat)
    # Even perfect use marking says nothing about dropping an observable
    # effect of the publisher, e.g. a log message.
    emit = z.Function('emit', Public, Public)
    check('observable publisher', invariant(s, t),
          S.pair(emit(S.pub(s)), new) != t, expect=z.sat)


if __name__ == '__main__':
    print('Z3', z.get_version_string())
    graph()
    simulation()
    controls()
    print('EARLIEST_PROOF_OK')
