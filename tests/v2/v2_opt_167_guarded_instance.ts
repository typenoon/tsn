// tsn-opt: -inline
export {};

class Point {
    x = 1;
    dx = 2;
}
const points: Point[] = [];
for (let i = 0; i < 3; i++) {
    if (i === 1) points.length++;
    else points.push(new Point());
}

// The first read can throw. Later accesses to the same point can use its slots.
function step(i: number) {
    const p = points[i];
    p.x += p.dx;
    if (p.x > 4) p.x = 0;
    return p.x;
}

// Neither a skipped read nor a caught exception establishes that p exists.
function skip(i: number) {
    const p = points[i];
    if (i === 0) p.x += p.dx;
    return p.dx;
}
function recover(i: number) {
    const p = points[i];
    try { p.x; } catch {}
    return p.dx;
}

for (const i of [0, 1, 2, 2, 3, -1]) {
    try { console.log(step(i)); } catch (e) { console.log("step", e instanceof TypeError); }
    try { console.log(skip(i)); } catch (e) { console.log("skip", e instanceof TypeError); }
    try { console.log(recover(i)); } catch (e) { console.log("recover", e instanceof TypeError); }
}
