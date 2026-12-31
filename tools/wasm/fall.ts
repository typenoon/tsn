// SPDX-License-Identifier: MIT
// @dimforge/rapier3d-compat 0.21.0 raw ABI. Supply TSN_V2_WASM=rapier.wasm at build time.
import fs from 'node:fs';
const mod = new WebAssembly.Module(fs.readFileSync('rapier.wasm'));
const bindings = {};
for (const item of WebAssembly.Module.imports(mod)) {
  if (item.kind !== 'function' || item.module !== './rapier_wasm3d_bg.js') throw Error('unexpected ABI');
  bindings[item.name] = () => { throw Error('unexpected callback ' + item.name); };
}
const xyz = new Float32Array(3);
const words = new Uint32Array(xyz.buffer);
let copies = 0;
bindings.__wbg_set_index_3a9fd81ba7ece0c0 = (tag, index, value) => {
  if (tag !== 77 || index < 0 || index > 2) throw Error('bad position buffer');
  xyz[index] = value;
  copies++;
};
// The pipeline queries the host clock for profiling. Use two stable opaque object IDs
// for globalThis and performance and advance a deterministic millisecond counter.
let ticks = 0;
bindings.__wbg_static_accessor_SELF_0b583911f537483a = () => 0;
bindings.__wbg_static_accessor_WINDOW_d7f903d1508cbdc4 = () => 0;
bindings.__wbg_static_accessor_GLOBAL_THIS_10fb7dc1ae063179 = () => 150;
bindings.__wbg_static_accessor_GLOBAL_266715b9d96ba635 = () => 150;
bindings.__wbg_performance_3fcf6e32a7e1ed0a = () => 151;
bindings.__wbg_now_e7c6795a7f81e10f = () => ++ticks;
bindings.__wbindgen_object_drop_ref = () => {};
bindings.__wbindgen_object_clone_ref = (tag) => tag;
bindings.__wbg___wbindgen_is_undefined_8865fb403f8fe9d8 = (tag) => tag === 0;
const w = new WebAssembly.Instance(mod, { './rapier_wasm3d_bg.js': bindings }).exports;
const pipe = w.rawphysicspipeline_new();
const gravity = w.rawvector_new(0, -9.81, 0);
const params = w.rawintegrationparameters_new();
const islands = w.rawislandmanager_new();
const broad = w.rawbroadphase_new();
const narrow = w.rawnarrowphase_new();
const bodies = w.rawrigidbodyset_new();
const colliders = w.rawcolliderset_new();
const soft = w.rawsoftbodyset_new();
const impulses = w.rawimpulsejointset_new();
const multi = w.rawmultibodyjointset_new();
const ccd = w.rawccdsolver_new();
const zero = w.rawvector_new(0, 0, 0);
const rot = w.rawrotation_identity();
function add(x, y, z, fixed) {
  const pos = w.rawvector_new(x, y, z);
  const handle = w.rawrigidbodyset_createRigidBody(bodies, 1, pos, rot, 1, 0, 1, zero,
    zero, zero, zero, rot, 1, 1, 1, 1, 1, 1, 0, 0, fixed ? 1 : 0, 1, 0, 0, 0, 0, 0, 0);
  const side = fixed ? 24 : 0.5;
  const shape = w.rawshape_cuboid(side, 0.5, side);
  const out = w.__wbindgen_add_to_stack_pointer(-16);
  w.rawcolliderset_createCollider(out, colliders, 1, shape, zero, rot, 0, 0, zero, zero, rot,
    1, 0.5, 0, 0, 0, 0, 0xffffffff, 0xffffffff, 15, 0, 0, 0, 0, 1, handle, bodies);
  if (!new DataView(w.memory.buffer).getInt32(out, true)) throw Error('missing collider');
  w.__wbindgen_add_to_stack_pointer(16);
  w.__wbg_rawshape_free(shape, 0);
  w.__wbg_rawvector_free(pos, 0);
  return handle;
}
add(0, -0.5, 0, true);
const handles = [];
for (let i=0; i<200; i++) handles.push(add((i%20)*2-19, 3+(i%11)*0.25, Math.floor(i/20)*2-9, false));
for (let frame=0; frame<=180; frame++) {
  if (frame % 30 === 0) {
    let sum = 0;
    let hash = 5381;
    for (let i=0; i<200; i++) {
      w.rawrigidbodyset_rbTranslation(bodies, handles[i], 77);
      if (!(xyz[1] > 0.4 && xyz[1] <= 5.5) || (frame >= 90 && xyz[1] > 0.51)) throw Error('unexpected fall');
      for (let k=0; k<3; k++) hash = (Math.imul(hash, 33) ^ words[k]) >>> 0;
      sum += Math.round(xyz[1]*100000);
    }
    if (copies !== (1+frame/30)*600) throw Error('incomplete translation');
    console.log(frame, sum, hash, copies);
  }
  if (frame < 180) w.rawphysicspipeline_step(pipe, gravity, params, islands, broad, narrow,
    bodies, colliders, soft, impulses, multi, ccd);
}

w.__wbg_rawvector_free(zero, 0);
w.__wbg_rawrotation_free(rot, 0);
w.__wbg_rawvector_free(gravity, 0);
w.__wbg_rawphysicspipeline_free(pipe, 0);
w.__wbg_rawintegrationparameters_free(params, 0);
w.__wbg_rawislandmanager_free(islands, 0);
w.__wbg_rawbroadphase_free(broad, 0);
w.__wbg_rawnarrowphase_free(narrow, 0);
w.__wbg_rawrigidbodyset_free(bodies, 0);
w.__wbg_rawcolliderset_free(colliders, 0);
w.__wbg_rawsoftbodyset_free(soft, 0);
w.__wbg_rawimpulsejointset_free(impulses, 0);
w.__wbg_rawmultibodyjointset_free(multi, 0);
w.__wbg_rawccdsolver_free(ccd, 0);
