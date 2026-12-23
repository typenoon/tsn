// Strict equality observes one UTF-16 code unit. Off either string, both
// property reads (including inherited getters) still have to run in order.
export {};

function compare(a: string, b: string) {
  let bits = "";
  for (let i = 0; i <= a.length; i++) {
    const j = +i;
    bits += a[j] === b[j] ? "1" : "0";
    if (a[j] !== b[0]) bits += ".";
  }
  console.log(bits);
}

const latin = "éA\0abcdefghijklmnop01234";
const wide = "éA中😀abcdefghijklmnop01234";
const view = ("pref" + wide.repeat(8)).slice(4, 4 + wide.length);
compare(latin, wide);
compare("😀", "😁");
compare(wide, view);
compare(view, ("extra" + wide).slice(5));
compare(("skip" + latin.repeat(4)).slice(4, 4 + latin.length), latin);
compare(latin + view, latin + wide);
let growing = latin;
for (let i = 0; i < 4; i++) growing += "!";
const old = growing;
growing += "!";
compare(old, growing);

let log = "";
function mixed(a: string, b: any, i: number, j: number) {
  const x = +i, y = +j;
  log = "";
  try {
    let bits = "";
    for (let n = 0; n < 2; n++) {
      bits += a[x] === b[y] ? "T" : "F";
      bits += b[y] !== a[x] ? "N" : "E";
    }
    console.log(bits, log);
  } catch (e) {
    console.log("throw", e, log);
  }
}

const other = {
  get 0() { log += "R"; return "a"; },
  get 1(): string { log += "X"; throw "right"; }
};
for (const k of [-0, 0.5, -0.5, -1, 1, NaN, Infinity, -Infinity, 2 ** 32, 1e30]) {
  mixed("a", "a", k, 0);
  mixed("a", "a", 0, k);
}
mixed("a", other, 0, 0);
mixed("a", other, 0, 1);
mixed("a", ["a"], 0, 0);
mixed("a", Object("a"), 0, 0);
Object.defineProperty(String.prototype, 7, {
  configurable: true, get() { log += "L"; return "a"; }
});
Object.defineProperty(String.prototype, 8, {
  configurable: true, get() { log += "Y"; throw "left"; }
});
mixed("a", other, 7, 0);
mixed("a", other, 7, 1);
mixed("a", other, 8, 1);
mixed("a", "a", 0, 8);
delete (String.prototype as any)[7];
delete (String.prototype as any)[8];

// Neither an intervening effect nor another use may disappear.
function key() { log += "K"; return 0; }
log = "";
for (let i = 0; i < 2; i++) {
  const unit = wide[i];
  console.log(unit === latin[i], unit, wide[i] === latin[key()], log);
}
compare(view, wide);
