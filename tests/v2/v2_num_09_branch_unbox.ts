export {};
// The private slot can be boxed in a specialized method. An unbox inside
// the branch must not replace the field read on iterations that skip it.
class Counter {
  #x = 17;
  run() {
    for (let i = 0; i < 4; i++) {
      const x = this.#x;
      if (i % 2 === 0) console.log(Number.isFinite(x));
      console.log(x);
      this.#x = i + 41;
    }
  }
}

const counter = new Counter();
(globalThis as any).keepCounter = counter;
// Keep the call hot enough to generate the specialized method.
for (let i = 0; i < 3; i++) counter.run();
