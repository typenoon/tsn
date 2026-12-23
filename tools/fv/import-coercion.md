# Dynamic import argument conversion

Evaluate the argument expression once. If it throws, the call throws
synchronously. Otherwise convert its result to a string before returning
the promise. Conversion failures reject that promise with the original
reason. Changing the object after the call cannot change the path.

Run with Python 3, Node 24 and a tsn build that supports the chosen backend.

```sh
python3 tools/fv/check_import_coercion.py /path/to/tsn --backend forge
python3 tools/fv/check_import_coercion.py /path/to/tsn --backend c
```

The Python oracle predicts a trace and outcome for each request. The script
compares complete stdout from Node and from a fresh native build with GC
stress off and on. Use `--generate DIR` alone to inspect the three modules
and `expected` in an empty directory.

The 41 cases each run three times at two call sites. They observe the
string hint, ordinary method order, return timing, unexpected reads of
`then`, and thrown values including falsy primitives. Thrown values are
compared with `===`. Built-in conversion failures are checked by error type.

Both modules are preloaded by literal imports. This finite check does not
cover resolution failures, concurrent requests, import options or relative
microtask order.
