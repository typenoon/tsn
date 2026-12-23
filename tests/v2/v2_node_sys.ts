import sys, { format } from "node:sys";
import bare from "sys";
import util from "node:util";

console.log(sys === bare, bare === util, format === util.format);
console.log(sys.format("%s=%d", "port", 24), bare.inspect({ count: 42 }));
