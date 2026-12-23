declare function recordEvent(value: number): void;

// The only persistent reference to this state is the queued closure.
export function fillQueue(seed: number): void {
    const state = { value: seed };
    function next(): void {
        recordEvent(++state.value);
        if (state.value < seed + 1100) queueMicrotask(next);
    }
    queueMicrotask(next);
}

// Allocate in a separate call between turns, including under TSN2_GC_STRESS=1.
let scratch = new Uint8Array(0);
export function pressure(): number {
    for (let i = 1; i <= 32; ++i) {
        scratch = new Uint8Array(65536);
        scratch[65535] = i;
    }
    return scratch[65535];
}

export function microFailure(): void {
    queueMicrotask(() => { throw new Error("micro failure"); });
    queueMicrotask(() => recordEvent(1));
}

export function rejection(): void {
    Promise.reject("handled").catch(() => recordEvent(2));
    Promise.reject("unhandled failure");
}

export function timerFailure(): void {
    setTimeout(() => { throw new Error("timer failure"); }, 1);
    setTimeout(() => recordEvent(3), 1);
}

export function future(): void {
    setTimeout(() => recordEvent(-1), 60000);
}
