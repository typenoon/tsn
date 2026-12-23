function check() { return new.target; }
console.log(check() === undefined, typeof module);
