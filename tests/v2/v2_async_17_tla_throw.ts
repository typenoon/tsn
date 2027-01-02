// a throw after a top-level await: reported like an uncaught exception
export {};
console.log("before");
await new Promise((r) => setTimeout(r, 1));
throw new Error("thrown after await");
// tsn-node-source-map
