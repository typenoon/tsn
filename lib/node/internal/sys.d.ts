// The bundled @types/node maps process.getBuiltinModule("sys") to util but
// does not declare either spelling for a direct import.
declare module "sys" {
  import * as util from "util";
  export = util;
}
declare module "node:sys" {
  import * as util from "node:util";
  export = util;
}
