// Async plugin loaders may receive the promise for a plugin before it resolves.
export {};
const plugin = Promise.resolve().then(() => "ready");
console.log(Object.getPrototypeOf(Promise.prototype) === Object.prototype);
console.log(Object.getPrototypeOf(plugin) === Promise.prototype);
console.log(plugin.toString(), plugin.valueOf() === plugin, plugin.hasOwnProperty("then"));
console.log(plugin.toString === Object.prototype.toString, plugin instanceof Object);
plugin.then(x => console.log(x));
