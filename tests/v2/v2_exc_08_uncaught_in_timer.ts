export {};
// an exception escaping a timer callback is uncaught: Node reports it and exits 1 (later timers never run)
setTimeout(() => console.log("first timer"), 0);
setTimeout(() => {
  const data: any = { items: null };
  console.log("second timer");
  return data.items.length;
}, 5);
setTimeout(() => console.log("never runs"), 50);
console.log("scheduled");
// tsn-node-source-map
