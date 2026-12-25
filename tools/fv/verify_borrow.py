"""One-step invariants and missing-premise witnesses for lir_borrow.rs.
This checks a model. Transfer from emitted code to the model is separately tested."""
import z3 as z
def prove(label,*facts,expected=z.unsat):
    s=z.Solver();s.set(timeout=5000);s.add(*facts);got=s.check()
    if got!=expected:raise AssertionError((label,got))
    print(got,label)
n,k,minimum=z.Ints('n k minimum')
dense=z.Bool('dense')
getter=z.Or(z.Not(dense),k>=n,k<0)
prove('no prototype receiver through value reads',dense,0<=k,k<minimum,minimum<=n,getter)
prove('no bound is unsafe',dense,0<=k,k<minimum,n>0,getter,expected=z.sat)
prove('a hole is unsafe',0<=k,k<minimum,minimum<=n,getter,expected=z.sat)
# The reverse walk uses a union at branches and includes handler entries.
normal,handler,used,defined=z.Bools('normal handler used defined')
before=z.Or(used,z.And(z.Not(defined),z.Or(normal,handler)))
prove('a surviving use across one non-definition propagates',z.Or(normal,handler),z.Not(defined),z.Not(before))
prove('missing an exceptional edge loses a live array',handler,z.Not(defined),z.Not(used),z.Not(normal),expected=z.sat)
# Induction at a storage write. A live previous owner must keep its epoch.
current,slot,epoch,new=z.Ints('current slot epoch new')
same=slot==current
live=z.Or(normal,handler)
after=z.If(same,new,epoch)
conflict=z.And(live,same)
prove('slot reuse preserves every live earlier array',live,z.Not(conflict),after!=epoch)
prove('overlap loses the previous owner',live,after!=epoch,expected=z.sat)
# A repeated miss could re-materialize a different identity. Reaching the
# next occurrence without a definition implies live-in at the first successor.
repeats,lookup_throws,exact,borrow,heap,called=z.Bools('repeats lookup_throws exact borrow heap called')
rule=[called==z.Not(lookup_throws),borrow==z.And(called,exact),heap==z.And(called,z.Not(exact))]
prove('a different target gets a fresh heap copy',*rule,called,z.Not(exact),z.Or(borrow,z.Not(heap)))
prove('throwing getter performs neither call nor allocation',*rule,lookup_throws,z.Or(called,heap,borrow))
prove('a miss cannot repeat for the same allocation',*rule,heap,z.Implies(repeats,live),z.Not(live),repeats)
prove('unique static use is insufficient',*rule,heap,z.Implies(repeats,live),repeats,expected=z.sat)
