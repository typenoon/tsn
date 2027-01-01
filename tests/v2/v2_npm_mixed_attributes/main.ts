//= object string 7 {"count":7}
//= true true true plain
//= 8 {"count":7}
import data from "./data.json" with { type: "json" };
import raw from "./data.json" with { type: "text" };
import { default as again } from "./data.json" with { type: "json" };
import { source, parsed } from "./reverse.ts";
import plain from "./note.txt";

console.log(typeof data, typeof raw, data.count, raw.trim());
console.log(data === again, data === parsed, raw === source, plain.trim());
parsed.count++;
console.log(data.count, source.trim());
