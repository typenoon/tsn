"use strict";

class Factory {
  static make() {
    const exports = ["first", "second"];
    exports.push("last");
    return { exports };
  }
}

function snapshot(module, require, __filename, __dirname) {
  const { exports } = module;
  return { module, exports, require, __filename, __dirname };
}

exports.describe = () => {
  const items = Factory.make().exports;
  console.log(Array.isArray(items), items.length, items[2], items === module.exports);
  const local = { exports: 17 };
  const names = snapshot(local, 23, "file", "dir");
  console.log(names.module === local, names.exports, names.require, names.__filename, names.__dirname);
  const outer = { exports, module, __filename, __dirname };
  console.log(outer.exports === module.exports, outer.module === module,
              outer.__filename === __filename, outer.__dirname === __dirname);
};
