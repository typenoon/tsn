# jsdom under tsn

[jsdom](https://github.com/jsdom/jsdom) 31.0.1, unmodified from npm, compiled by tsn into one executable that prints what
Node prints. `main.ts` does three things:

1. It parses a page and queries it: `querySelectorAll`, form elements, `closest` / `matches`, and `location` from a URL.
2. It changes the DOM, dispatches `MouseEvent` and `CustomEvent` (bubbling, `preventDefault`), and serializes the page.
3. It runs scripts in a window made with `runScripts: "outside-only"`:
   - jsdom creates that window with `vm.createContext(vm.constants.DONT_CONTEXTIFY)` and reads each JavaScript global into
     it with `vm.runInContext(globalName, window)`;
   - `main.ts` then defines `var`s and functions in the window, calls them from outside, and handles clicks with listeners
     the window's code added.

```sh
examples/jsdom/run.sh             # npm ci, tsn build, run, diff against expect.out (Node's output); hyperfine if installed
NODE_CHECK=1 examples/jsdom/run.sh   # also re-run main.ts under Node (jsdom needs Node 22.22+ / 24.15+)
```

`expect.out` is the output of `node --experimental-strip-types --no-warnings main.ts` (Node 24.20).

## What tsn does not run

tsn has no JavaScript engine, so `node:vm` runs only code the compiler can see. That code can be:

- a string literal, or a template literal without substitutions, written directly in the
  `vm.runInContext` / `new vm.Script` / … call;
- code that is only `this` or one identifier, which is what jsdom runs while it creates a window.

Anything else throws `ERR_TSN_UNSUPPORTED` when it runs. With `runScripts: "dangerously"` the window is created, but
the page's own `<script>` elements fail and jsdom reports this to the virtual console. See
[docs/unsupported.md](../../docs/unsupported.md) and [docs/known-differences.md](../../docs/known-differences.md),
including `ctx.Array === Array`: tsn has one realm.

## Numbers

One run of `main.ts` (whole process: start, the three parts, exit), median of 10 after one warm-up. Apple M1 Ultra,
macOS, Node 24.20.0, tsn C backend (default build, not `--release`).

| | wall time | peak RSS |
| --- | --- | --- |
| tsn executable (64 MB) | 131 ms | 253 MB |
| `node --experimental-strip-types main.ts` | 376 ms | 158 MB |

`tsn build` of this example takes about 8.5 minutes, most of it the C compiler working through jsdom's single C unit.
