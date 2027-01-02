export {};
// an uncaught Error: Node's report (header at the place the Error was created) and exit code 1
function check(v: number): number {
  if (v > 2) {
    throw new RangeError("value too large: " + v);
  }
  return v * 2;
}
console.log(check(1));
console.log(check(5));
console.log("not reached");
// tsn-node-source-map
