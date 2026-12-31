// SPDX-License-Identifier: MIT
// Independent package API control using the published CommonJS build and its own embedded Wasm bytes.
const R = require(process.argv[2]);
async function main() {
  await R.init();
  if (R.version() !== "0.21.0") throw Error("unexpected package");
  const world = new R.World({x:0, y:-9.81, z:0});
  const ground = world.createRigidBody(R.RigidBodyDesc.fixed().setTranslation(0,-0.5,0));
  world.createCollider(R.ColliderDesc.cuboid(24,0.5,24),ground);
  const bodies = [];
  for (let i=0; i<200; i++) {
    const body = world.createRigidBody(R.RigidBodyDesc.dynamic().setTranslation(2*(i%20)-19,3+(i%11)/4,2*Math.floor(i/20)-9));
    world.createCollider(R.ColliderDesc.cuboid(0.5,0.5,0.5),body);
    bodies.push(body);
  }
  const bytes = Buffer.alloc(4);
  let values = 0;
  for (let t=0; t<=180;t++) {
    if (t % 30 === 0) {
      let sum=0, hash=5381;
      for (const body of bodies) {
        const {x,y,z} = body.translation();
        sum += Math.round(100000*y);
        for (const axis of [x,y,z]) {
          bytes.writeFloatLE(axis);
          hash = ((33 * hash) ^ bytes.readUInt32LE()) >>> 0;
          values++;
        }
      }
      console.log(t, sum, hash, values);
    }
    if (t<180) world.step();
  }
  world.free();
}
main().catch(e=>{ console.error(String(e)); process.exitCode = 1; });
