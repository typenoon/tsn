function entry() { return import /* trivia */ .meta.main; }
console.log(entry(), this === undefined, typeof module);
