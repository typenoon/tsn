export {};
// an uncaught runtime TypeError: the header points at the property read
interface Box { inner?: { value: number } }
const boxes: any[] = [{ inner: { value: 1 } }, {}];
function read(b: any): number {
  return b.inner.value;
}
console.log(read(boxes[0]));
console.log(read(boxes[1]));
// tsn-node-source-map
