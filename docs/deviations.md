# Deviations from Node's semantics

This page tracks deliberate differences from Node. The build setting `TSN_V2_MODULE_INIT=strict` disables
static initialization throughout import cycles. See [design-v2-ir.md](design-v2-ir.md) §10.5.

| id | since | what differs | who can observe it |
|---|---|---|---|
| D1 | 2026-12-08 | Pure definitions inside an import cycle can be prepared before their module runs. The compiler now leaves the module dynamic when an earlier initializer may read or write one of the prepared bindings or its initialization flag. | An early lexical read could previously return a value in place of a `ReferenceError`. Report any remaining observable differences as bugs. |

The check uses the earliest initializer that can obtain a function, including callbacks passed on as values.
A local read before the first assignment also stays dynamic if another function could write the binding.
This covers `var x; const y = x` when a cyclic import calls a setter before the declaration runs.
The [proof of the observation rule](../tools/fv/prefix.md) states the assumptions about the graph and the computed image.

D2–D4 (first-use initialization, [design-v2-ir.md](design-v2-ir.md) §10.4) are not implemented.

D5 (a global of Node's that the program replaced kept its built-in value) is fixed. A replacement the compiler cannot
see (a computed property name on an alias of the global object) stops the program with an unsupported error.

## Type checks

`TSN_V2_TYPES=debug|on`, off by default ([design-v2-ir.md](design-v2-ir.md) §3.6): a value that is not what its TypeScript type
says throws a TypeError; Node does not look at types. `TSN_V2_TYPES=report` only writes to stderr. `TSN_V2_TYPES=trust`
(measurements only) makes such a program's behaviour undefined.
