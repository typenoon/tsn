export {};
// exceptions raised inside catch and finally blocks, through several frames
function a(): void {
  try {
    throw new Error("from a");
  } catch (e: any) {
    throw new TypeError("catch rethrew: " + e.message);
  }
}
function b(): string {
  try {
    a();
    return "unreachable";
  } finally {
    console.log("b finally");
  }
}
try {
  b();
} catch (e: any) {
  console.log(e.name, e.message);
}
function c(): number {
  let i = 0;
  while (i < 10) {
    try {
      i++;
      if (i % 2 === 0) continue;
      if (i > 6) throw new Error("i=" + i);
    } catch (e: any) {
      console.log("loop caught", e.message);
      break;
    } finally {
      console.log("loop finally", i);
    }
  }
  return i;
}
console.log("c =", c());
const errs: any[] = [];
for (let i = 0; i < 3; i++) {
  try {
    try {
      throw new Error("inner " + i);
    } finally {
      if (i === 1) throw new Error("finally " + i);
    }
  } catch (e: any) {
    errs.push(e.message);
  }
}
console.log(errs);
function thrower(): never {
  throw new SyntaxError("final");
}
try { thrower(); } finally { console.log("last finally"); }
// tsn-node-source-map
