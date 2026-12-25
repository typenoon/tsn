// The producer and update return the same fresh array. Even after inlining
// all four functions, each write must round to binary32 before the next read.
function makePair(x: number) {
    const pair = new Float32Array(2);
    pair[0] = x;
    pair[1] = 16777216;
    return pair;
}
function update(pair: Float32Array) {
    for (let i = 0; i < 2; i++) pair[1] += 1;
    pair[0] -= pair[1];
    return pair;
}
function readPair(pair: Float32Array) {
    return pair[0] + (pair[1] - 16777216) * 10;
}
function residual(x: number) {
    return readPair(update(makePair(x)));
}

// The value of an assignment is the original RHS, even if the store rounds.
function assigned(x: number) {
    const a = new Float32Array(1);
    const rhs = (a[0] = x);
    return rhs - a[0];
}

// Each trip starts with positive zero, including on the branch that skips
// the writes. Observe the sign of zero without relying on NaN payload bits.
function reset(n: number) {
    let signs = 0, nans = 0;
    for (let i = 0; i < n; i++) {
        const a = new Float64Array(2);
        if ((i & 1) === 0) {
            a[0] = -0;
            a[1] = 0 / 0;
        }
        signs = 2 * signs + (1 / a[0] === -Infinity ? 1 : 0);
        nans = 2 * nans + (Number.isNaN(a[1]) ? 1 : 0);
    }
    return signs * 1000 + nans;
}

// A caller's local must survive reentry, and the two mutable literals
// must stay independent of it and of one another.
function nested(n: number): number {
    const a = new Float64Array(1);
    a[0] = n + 0.25;
    const xs = [n, n + 1];
    const p = { x: n, y: n + 2 };
    xs[0] += p.y;
    const key = "x";
    p[key] -= xs[1];
    const child = n > 0 ? nested(n - 1) : 0;
    return child + a[0] + xs[0] * p.x + xs[1] * p.y;
}

// The last two iterations must hold distinct objects. Mutating the newest
// one leaves the object returned from the preceding iteration intact.
function previous(n: number) {
    let last = new Float32Array(2);
    let old = last;
    for (let i = 1; i <= n; i++) {
        const current = new Float32Array(2);
        current[0] = i;
        old = last;
        last = current;
    }
    last[0] += 100;
    return old;
}

// Closures from different calls retain independent mutable aggregates.
function counter(n: number) {
    const a = [n, n + 1];
    const p = { count: n };
    return () => {
        p.count += a[0]++;
        return p.count + a[1];
    };
}

// A thrown object is still live while finally runs and in the handler.
function fail(x: number): never {
    const a = new Float64Array(1);
    a[0] = x;
    try {
        throw a;
    } finally {
        a[0] += 3;
    }
}

function exercise(n: number) {
    for (let i = 0; i < n; i++) console.log(residual(16777216 + i));
    console.log(assigned(16777217), assigned(16777219));
    console.log(reset(8));
    console.log(nested(0), nested(6));

    const first = previous(4);
    const second = previous(7);
    first.subarray(0, 1)[0] += 10;
    console.log(first === second, first[0], second[0]);

    const counters = [counter(2), counter(4)];
    for (let i = 0; i < n; i++) console.log(counters[i & 1]());

    try {
        fail(4.5);
    } catch (e) {
        console.log(e instanceof Float64Array, (e as Float64Array)[0]);
    }
}
exercise(5);
export {};
