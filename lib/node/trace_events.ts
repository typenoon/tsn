// Port of Node v24.22.2 lib/trace_events.js. tsn has no native CategorySet.
// Allow configuring a disabled controller. Never claim to record a trace.
import { format } from "./util.ts";
import { codedTypeError, invalidArgInstance } from "./internal/errors.ts";
import { validateObject, validateString } from "./internal/validators.ts";

declare function __tsn2_unsupported(what: string): never;

class Tracing {
  #categories: string[];
  constructor(categories: string[]) { this.#categories = categories; }
  get categories(): string { return Array.prototype.join.call(this.#categories, ","); }
  get enabled(): boolean { return false; }
  [Symbol.for("nodejs.util.inspect.custom")](depth: number): unknown {
    if (depth < 0) return this;
    return "Tracing " + format({ enabled: this.enabled, categories: this.categories });
  }
  disable(): void {}
  enable(): never { __tsn2_unsupported("trace_events.Tracing.enable"); }
}

export function createTracing(options: { categories: string[] }): Tracing {
  validateObject(options, "options");
  const names = options.categories;
  if (!Array.isArray(names)) throw invalidArgInstance("options.categories", "Array", names);
  for (let i = 0; i < names.length; i++) validateString(names[i], "options.categories[" + i + "]");
  if (!options.categories.length) {
    throw codedTypeError("ERR_TRACE_EVENTS_CATEGORY_REQUIRED", "At least one category is required");
  }
  return new Tracing(options.categories);
}

export function getEnabledCategories(): string | undefined { return undefined; }
export default { createTracing, getEnabledCategories };
