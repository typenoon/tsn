# Dynamic import and Promise statics

Replacing the public `Promise.resolve` or `Promise.reject` method must not
change a dynamic import of a compiled module. The check installs one
throwing replacement at a time and restores it in a `finally` block.

```sh
python3 tools/fv/check_import_statics.py /path/to/tsn --backend forge
python3 tools/fv/check_import_statics.py /path/to/tsn --backend c
```

Use Node 24 and Python 3. The script compares complete stdout from Node
and a fresh native build with GC stress off and on against a Python oracle.
Run with `--generate DIR` alone to inspect the six modules and `expected`.

Each replacement gets a fresh successful module and a fresh throwing module.
Each module is requested twice, once by literal and once by computed path.
The first form varies across cases. The trace checks that the call returns
before evaluation, each body runs once, successful requests share a namespace,
and both rejections carry the exact object thrown by that module.

This finite check uses serial requests for known paths. It leaves
`Promise.prototype.then` intact and excludes missing modules, import
options, concurrent loads and relative microtask order.
