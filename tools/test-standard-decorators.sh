#!/usr/bin/env bash
# TSN=/path/to/tsn bash tools/test-standard-decorators.sh
# Build the original ESNext project before generating a TypeScript 5.9 / Node 24 oracle.
set -euo pipefail
compiler=$(realpath "$(command -v "${TSN:-tsn}")")
tsc=$(realpath "$(command -v "${TSC:-tsc}")")
node=$(realpath "$(command -v "${NODE:-node}")")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
export TSN_NO_TELEMETRY=1 TSN_CACHE_DIR=$PWD/cache
unset TSN_NO_TYPECHECK TSN_OUT
cat >tsconfig.json <<'JSON'
{"compilerOptions":{"target":"ESNext","module":"ESNext","moduleResolution":"bundler",
"strict":true,"noEmit":true},"files":["main.ts"]}
JSON
cat >main.ts <<'TS'
// #25: member initializers register routes on the instance's constructor.
type Route = { method: string; path: string; handler: string };
const prefixes = new WeakMap<Function, string>();
const routes = new WeakMap<Function, Route[]>();
function Controller(prefix: string) {
  return (ctor: Function) => { prefixes.set(ctor, prefix); };
}
function Get(path: string) {
  return function (fn: () => string, ctx: ClassMethodDecoratorContext) {
    const handler = String(ctx.name);
    ctx.addInitializer(function () {
      const ctor = (this as object).constructor;
      const list = routes.get(ctor) ?? [];
      if (!list.some(r => r.handler === handler)) {
        list.push({ method: "GET", path, handler });
        routes.set(ctor, list);
      }
    });
    return fn;
  };
}
@Controller("/users")
class UsersController {
  @Get("/me") getMe() { return "ok"; }
}
new UsersController();
const ctrl = new UsersController();
console.log(JSON.stringify({ prefix: prefixes.get(UsersController),
  routes: routes.get(UsersController), result: ctrl.getMe() }));

// Decoration, instance initialization and invocation each have their own order.
const log: string[] = [];
function wrap(label: string) {
  log.push("eval " + label);
  return function (fn: (n: number) => number, ctx: ClassMethodDecoratorContext) {
    log.push("decorate " + label);
    ctx.addInitializer(function () { log.push("init " + label); });
    return function (this: unknown, n: number) {
      log.push("invoke " + label);
      return fn.call(this, n) + 1;
    };
  };
}
function replace<T extends new (...args: any[]) => {}>(Base: T, ctx: ClassDecoratorContext<T>) {
  log.push("class " + ctx.name);
  ctx.addInitializer(function () { log.push("class init " + (this as any).flag); });
  return class extends Base { static flag = 42; extra = 10; };
}
@replace
class Counter {
  @wrap("outer") @wrap("inner") run(n: number) { return this.x + n; }
  x = (log.push("field"), 10);
  constructor() { log.push("ctor"); }
  static { log.push("static"); }
}
const a = new Counter(), b = new Counter();
console.log(a.run(1), b.run(2), (a as any).extra, a instanceof Counter, log.join(","));

log.length = 0;
function plus(_value: undefined, ctx: ClassFieldDecoratorContext) {
  ctx.addInitializer(function () { log.push(String(ctx.name) + "=" + ctx.access.get(this)); });
  return (n: number) => n + 1;
}
function scale<T>(value: ClassAccessorDecoratorTarget<T, number>, ctx: ClassAccessorDecoratorContext<T, number>) {
  ctx.addInitializer(function () { log.push(String(ctx.name) + "=" + ctx.access.get(this)); });
  return {
    init(n: number) { return n + 1; },
    get(this: T) { return value.get.call(this) * 2; },
    set(this: T, n: number) { value.set.call(this, n * 3); }
  };
}
class Fields {
  @plus static count = 7;
  @plus x = 3;
  @plus #y = 4;
  @scale accessor z = 3;
  read() { return this.#y; }
}
const f = new Fields();
console.log(Fields.count, f.x, f.read(), f.z, log.join(","));
f.z = 2;
console.log(f.z);

// The class sees the member's metadata. A retained context cannot add work later.
(Symbol as any).metadata ??= Symbol("metadata");
let late: () => void;
function store(_fn: Function, ctx: ClassMethodDecoratorContext) {
  ctx.metadata!.key = ctx.name;
  late = () => ctx.addInitializer(() => console.log("unexpected"));
}
function read(_ctor: Function, ctx: ClassDecoratorContext) {
  console.log("decorate", ctx.metadata!.key);
}
@read class Tagged { @store run() {} }
console.log("after", (Tagged as any)[(Symbol as any).metadata].key);
try { late!(); console.log("accepted late initializer"); }
catch (e) { console.log((e as Error).name); }
new Tagged();
TS

"$compiler" check tsconfig.json
for backend in forge c; do
  flags=()
  if [[ "$backend" == c ]]; then flags+=(--release); fi
  "$compiler" build --no-cache --backend "$backend" "${flags[@]}" --cc-flag -ffp-contract=off tsconfig.json -o "app-$backend"
done
test ! -e main.js
"$tsc" -p . --target ES2023 --noEmit false --skipLibCheck --outDir oracle
"$node" oracle/main.js >expected
grep -Fxq '{"prefix":"/users","routes":[{"method":"GET","path":"/me","handler":"getMe"}],"result":"ok"}' expected
grep -Fxq 'TypeError' expected
for backend in forge c; do
  for stress in 0 1; do
    TSN2_GC_STRESS=$stress "./app-$backend" >result
    diff -u expected result
    echo "PASS $backend standard decorators (stress=$stress)"
  done
done
