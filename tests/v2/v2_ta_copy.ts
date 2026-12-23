// One assignment at a time. Out-of-range reads still store zero at a
// valid destination. High bits, signedness and clamping must survive.
const i8 = new Int8Array([-128, 127, 1]);
const u8 = new Uint8Array([255, 128, 2]);
const clamped = new Uint8ClampedArray([256, 200, 3]);
const i16 = new Int16Array([-32768, 32767, 4]);
const u16 = new Uint16Array([65535, 32768, 5]);
const i32 = new Int32Array([-2147483648, 2147483647, 6]);
const u32 = new Uint32Array([0xffffffff, 0x80000000, 7]);
const f32 = new Float32Array([-0, NaN, 8]);
const f64 = new Float64Array([-0, NaN, 9]);
const keys = [-0, 1, 2, 3, 0.5, -1, NaN, Infinity, 2 ** 64];
for (let n = 0; n < keys.length * 2; n++) {
  const key = Number(keys[n >> 1]);
  const dst = n & 1 ? key : 2;
  const src = n & 1 ? 0 : key;
  i8[dst] = i8[src];
  u8[dst] = u8[src];
  clamped[dst] = clamped[src];
  i16[dst] = i16[src];
  u16[dst] = u16[src];
  i32[dst] = i32[src];
  u32[dst] = u32[src];
  f32[dst] = f32[src];
  f64[dst] = f64[src];
  console.log(i8.join(), u8.join(), clamped.join(), i16.join(), u16.join(),
              i32.join(), u32.join(), 1 / f32[2], 1 / f64[2]);
}

// A later read sees an earlier write through an overlapping view.
const mem = new WebAssembly.Memory({initial: 1, maximum: 2});
const left = new Uint32Array(mem.buffer, 4, 3);
const right = new Uint32Array(mem.buffer, 0, 3);
left.set([0xffffffff, 17, 0x80000000]);
function slide(i: number) {
  left[1] = left[i];
  right[1] = right[i];
}
for (let i = 2; i >= 0; i--) {
  slide(i);
  console.log(right.join(), left.join());
}
mem.grow(1);
slide(0);
console.log(left.length, right.length);

// Evaluating the destination index can replace the field. Read from
// the new view but write into the old one, exactly once.
class ReplaceView {
  buf = new Uint32Array([11, 12]);
  next = new Uint32Array([21, 22]);
  calls = 0;
  swap() {
    if (++this.calls === 2) this.buf = this.next;
    return 0;
  }
  copyTwice() {
    for (let i = 0; i < 2; i++) {
      const before = this.buf;
      before[0] = 11;
      this.buf[this.swap() | 0] = this.buf[1];
      console.log(this.calls, before[0], before[1], this.buf[0], this.buf[1]);
    }
  }
}
new ReplaceView().copyTwice();
export {};
