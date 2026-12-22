// With no static imports, import.meta still makes this an ESM entry.
if (import.meta.main) {
    process.nextTick(() => console.log("tick"));
    Promise.resolve().then(() => console.log("micro"));
}
