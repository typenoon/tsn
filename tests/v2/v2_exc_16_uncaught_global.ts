// the uncaught ReferenceError of a missing global points at the name, not at the member read around it
// (cases-reject/lru_r05)
declare const hostEnv: { name: string };
console.log("before");
console.log(hostEnv.name);
// tsn-node-source-map
