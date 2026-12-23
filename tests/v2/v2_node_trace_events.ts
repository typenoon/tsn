import { inspect } from "node:util";
import trace, { createTracing, getEnabledCategories } from "node:trace_events";

const names = ["node", "v8", "node"];
const t = createTracing({ categories: names });
console.log(trace.createTracing === createTracing, getEnabledCategories(), t.enabled, t.categories);
names.push("custom");
names.join = () => "overridden";
console.log(inspect(t));
console.log(t.disable(), t.disable(), t.enabled, t.categories);
for (const options of [null, [], 4, {}, { categories: "node" }, { categories: [] }, { categories: ["node", 2] }] as any[]) {
  try {
    console.log("unexpected", createTracing(options).categories);
  } catch (e: any) {
    console.log(e.name, e.code, e.message);
  }
}
