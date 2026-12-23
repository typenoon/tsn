import "./probe.js";
import "./plain.js";
import { isEntry } from "./dep.ts";

if (import.meta.main) console.log("entry");
console.log(import.meta.main, isEntry());
