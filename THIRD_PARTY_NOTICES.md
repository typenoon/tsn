# Third-Party Notices

This repository includes or links third-party open-source components in its C runtime (`rt/`), optional static runtime libraries (`icu/`, `net/`), compiler (`Cargo.toml`), and benchmark suites (`bench/`). Their copyright notices and license terms are summarized below.

---

## 1. Vendored C Runtime Components (`rt/`)

### 1.1 QuickJS `libregexp` and `libunicode` (`rt/third_party/libregexp/`)

- **Upstream:** QuickJS JavaScript Engine (`https://github.com/bellard/quickjs`)
- **License:** MIT (`rt/third_party/libregexp/LICENSE`)
- **Copyright:**
  - Copyright (c) 2017–2021 Fabrice Bellard
  - Copyright (c) 2017–2021 Charlie Gordon

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### 1.2 `llhttp` (`rt/third_party/llhttp/`)

- **Upstream:** `https://github.com/nodejs/llhttp`
- **License:** MIT (`rt/third_party/llhttp/LICENSE-MIT`)
- **Copyright:** Copyright Fedor Indutny, 2018.

```text
Permission is hereby granted, free of charge, to any person obtaining a
copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the
following conditions:

The above copyright notice and this permission notice shall be included
in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### 1.3 `fdlibm` Math Routines (`rt/tsn_fdlibm.h`)

- **Upstream:** Adapted from `fdlibm` (`http://www.netlib.org/fdlibm`) via V8 (`src/base/ieee754.cc`).
- **License:** Sun Microsystems permissive notice & V8 BSD-3-Clause license (preserved in header of `rt/tsn_fdlibm.h`).
- **Copyright:**
  - Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
  - Copyright 2016 the V8 project authors. All rights reserved.

### 1.4 Ryū Shortest Round-Trip Double Formatting (`rt/tsn_dtoa.h`)

- **Upstream:** Adapted from Ulf Adams' Ryū algorithm (2018) / LLVM `libc++` (`src/ryu/d2s.cpp`).
- **License:** Boost Software License 1.0 (full text preserved in header of `rt/tsn_dtoa.h`).

---

## 2. Optional Static Runtime Libraries (`icu/`, `net/`)

Programs compiled by `tsn` link `libtsn_icu.a` or `libtsn_net.a` only when they use the corresponding APIs (`tools/v2-libs.sh`).

### 2.1 `icu/` (`libtsn_icu.a` — `Intl` support)

Built from Rust crates declared in `icu/Cargo.toml`:

- **ICU4X** (`icu_segmenter`, `icu_decimal`, `icu_locale`, `icu_collator`, `icu_collections`, `icu_provider`, `icu_properties`, `icu_normalizer`, `fixed_decimal`, `writeable`, `zerovec`, `zerotrie`): **Unicode-3.0** (`https://github.com/unicode-org/icu4x`).
- **`miniz_oxide`**: **MIT OR Zlib OR Apache-2.0**.

### 2.2 `net/` (`libtsn_net.a` — `fetch`, `node:tls`, `node:https`, `node:sqlite`)

Built from Rust crates declared in `net/Cargo.toml`:

- **`tokio`, `hyper`, `hyper-util`, `http-body-util`, `tower-service`, `bytes`, `libc`**: **MIT**.
- **`flate2`, `url`**: **MIT OR Apache-2.0**.
- **`brotli-decompressor`**: **BSD-3-Clause OR MIT**.
- **`rustls`, `rustls-pki-types`, `rustls-webpki`, `tokio-rustls`, `webpki-root-certs`**: **Apache-2.0 OR ISC OR MIT**.
- **`webpki-roots`**: **MPL-2.0** (Mozilla CA root certificate data).
- **`ring`**: **ISC AND MIT AND OpenSSL** (BoringSSL-derived cryptographic primitives).
- **`libsqlite3-sys` (with bundled SQLite)**: `libsqlite3-sys` wrapper under **MIT**; bundled **SQLite** C library is in the **Public Domain** (`https://www.sqlite.org/copyright.html`).

---

## 3. Compiler & Benchmark Dependencies

### 3.1 Compiler (`Cargo.toml`)

- **`tsrs` (`tsrs_core`, `tsrs_ast`, `tsrs_vfs`, `tsrs_tsoptions`, `tsrs_compiler`, `tsrs_checker`, `tsrs_diagnostics`, `tsrs_parser`)**: **Apache-2.0**. Copyright 2026 Max Schwenk and the tsrs contributors. Based on TypeScript, copyright Microsoft Corporation. The compiler embeds the standard library declarations. See the [upstream notices](https://github.com/oxc-project/tsrs/blob/v7.1.2/NOTICE), included as `NOTICE-tsrs` in prebuilt packages.
- **`rustc-hash`, `rayon`**: **Apache-2.0 OR MIT**.
- **`miniz_oxide`**: **MIT OR Zlib OR Apache-2.0**.
- **`wasmparser`**: **Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT**.

### 3.2 Benchmark & PGO Training Workloads (`bench/`)

- Third-party npm packages under `bench/train/node_modules` are used solely as benchmark and runtime-PGO training inputs and are verified to carry permissive licenses only (`python3 bench/train/licenses.py --check`; full inventory in `bench/train/LICENSES.md`).

---

## 4. Bundled TypeScript Type Definitions (`types/`, prebuilt releases only)

A prebuilt release (`tools/package-release.sh`) carries Node's type declarations so that `tsn run app.ts` / `tsn build app.ts`
type-check `node:fs`, `process`, `Buffer` & co. in a directory with no `package.json`, no `tsconfig.json` and no
`node_modules`. They are not part of the repository (not vendored in git); a release without them (or with
`TSN_NO_BUNDLED_TYPES=1`) simply has no Node types of its own and a project's own `node_modules/@types/node` is used instead.

### 4.1 `@types/node` (`types/node_modules/@types/node`)

- **Upstream:** DefinitelyTyped (`https://github.com/DefinitelyTyped/DefinitelyTyped/tree/master/types/node`)
- **License:** MIT (`types/node_modules/@types/node/LICENSE`)
- **Copyright:** Copyright (c) Microsoft Corporation. Type definitions for Node.js, copyright Joyent, Inc. and other Node
  contributors.

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### 4.2 `undici-types` (`types/node_modules/undici-types`)

- **Upstream:** `https://github.com/nodejs/undici` (the `undici-types` package, a dependency of `@types/node`)
- **License:** MIT (`types/node_modules/undici-types/LICENSE`)
- **Copyright:** Copyright (c) Matteo Collina and Undici contributors.

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## Node.js standard library ports and tests

The standard library ports, tests and dotenv fixture in [the compatibility guide](docs/node-compat.md)
adapt Node.js v24.22.2. The following terms apply to the Node.js sources.

Node.js is licensed for use as follows:

```
Copyright Node.js contributors. All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to
deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or
sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
IN THE SOFTWARE.
```

This license applies to parts of Node.js originating from the
https://github.com/joyent/node repository:

```
Copyright Joyent, Inc. and other Node contributors. All rights reserved.
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to
deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or
sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
IN THE SOFTWARE.
```

## Punycode.js 2.1.0

`lib/node/punycode.ts` adapts [Node.js v24.22.2's bundled Punycode.js](https://github.com/nodejs/node/blob/v24.22.2/lib/punycode.js).
The [upstream MIT license](https://github.com/mathiasbynens/punycode.js/blob/v2.1.0/LICENSE-MIT.txt) follows.

```
Copyright Mathias Bynens <https://mathiasbynens.be/>

Permission is hereby granted, free of charge, to any person obtaining
a copy of this software and associated documentation files (the
"Software"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish,
distribute, sublicense, and/or sell copies of the Software, and to
permit persons to whom the Software is furnished to do so, subject to
the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```
