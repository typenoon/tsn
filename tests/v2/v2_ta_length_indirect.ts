export {};

// A prototype can flow to a helper that installs a computed property.
// The getter need not return a number and can observe the receiver.
let seen = 0;
function read() {
  const view = new Float32Array(2);
  return view.length + 1;
}
function patch(target: object, key: string) {
  Object.defineProperty(target, key, {
    get() { seen++; return "val"; },
    configurable: true
  });
}
console.log(read(), seen);
patch(Float32Array.prototype, ["le", "ngth"].join(""));
console.log(read(), seen);
