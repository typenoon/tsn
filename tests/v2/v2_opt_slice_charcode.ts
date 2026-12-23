// Inline charCodeAt reads use the view's bounds, including when its backing
// string is wider, starts earlier or has spare room for the next append.
export {};

const weight = new Uint16Array(65536);
for (let i = 0; i < weight.length; i++) weight[i] = i ^ 0x5a5a;

function scan(s: string, codes: Uint16Array): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + codes[s.charCodeAt(i)]) | 0;
  return h;
}

// Exercise a checked lookup where the integer key may be boxed again.
function checked(s: string, codes: number[]): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i) | 0;
    h = (h * 31 + (c < codes.length ? codes[c] : -1)) | 0;
  }
  return h;
}

const small: number[] = [];
for (let i = 0; i < 128; i++) small.push(i ^ 42);

function edges(s: string) {
  let h = 0;
  for (let i = -1; i <= s.length; i++) {
    const c = s.charCodeAt(i);
    h = (h * 31 + (c === c ? weight[c] : -1)) | 0;
  }
  console.log(s.length, scan(s, weight), checked(s, small), h, s.charCodeAt(-1), s.charCodeAt(s.length));
}

function sample(s: string, start: number, step: number) {
  let sum = 0;
  for (let i = 0; i < 6; i++) {
    const c = s.charCodeAt(start + step * i);
    sum += c === c ? weight[c] : -1;
  }
  console.log(sum);
}

const latin = "àéÿ0123456789ABCDEFGHIJKLMN";
const wide = "Ω漢😀0123456789ABCDEFGHIJKLMN";
edges("");
edges(latin);
edges(wide);
for (const text of [latin.repeat(4), wide.repeat(4)]) {
  const part = text.slice(7, -4);
  const nested = part.substring(3, 70);
  edges(part);
  edges(nested);
  edges(nested + part);
  sample(nested, -1.5, 1);
  sample(nested, nested.length - 1.5, 0.5);
  sample(nested, NaN, 0);
  sample(nested, Infinity, 1);
}
edges(wide.slice(4)); // a Latin-1 range of a two-byte string

let append = latin;
for (let i = 0; i < 5; i++) append += "x";
const prefix = append;
append += "!";
edges(prefix);
edges(append);

// A collection in the callback can copy this small view out of its parent.
// The rope may still carry the old offset when the same loop reads it again.
function around(read: typeof scan, s: string, codes: Uint16Array, callback: () => void) {
  const first = read(s, codes);
  callback();
  console.log(first, read(s, codes));
}
function allocate() {
  const words: string[] = [];
  for (let i = 0; i < 32; i++) words.push("word" + i);
  console.log(words[31]);
}
around(scan, latin.repeat(10).slice(13, 54), weight, allocate);
around(scan, wide.repeat(10).slice(13, 54), weight, allocate);
let calls = 0;
try {
  around(scan, wide.repeat(10).slice(13, 54), weight, () => { calls++; throw "stop"; });
} catch (e) {
  console.log(e, calls);
}
