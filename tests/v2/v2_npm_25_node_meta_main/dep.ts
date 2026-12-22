if (!import.meta.main) console.log("dependency");
export function isEntry() { return import.meta.main; }
