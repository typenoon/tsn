// Static imports from a TypeScript export assignment in a CommonJS caller.
// A marked module already supplies its own default and namespace.
export function importDefault(source: any): any {
  return source && source.__esModule ? source : { default: source };
}

function bind(view: object, source: any, key: string): void {
  const d = Object.getOwnPropertyDescriptor(source, key);
  // A fixed data property can keep its descriptor. Forward a mutable
  // property through the original object, including the getter receiver.
  if (d && ("get" in d ? source.__esModule : !d.writable && !d.configurable)) {
    Object.defineProperty(view, key, d);
  } else {
    Object.defineProperty(view, key, { enumerable: true, get: () => source[key] });
  }
}

export function importStar(source: any): any {
  if (source && source.__esModule) return source;
  const view = {};
  if (source != null) {
    for (const key of Object.getOwnPropertyNames(source)) {
      if (key !== "default") bind(view, source, key);
    }
  }
  Object.defineProperty(view, "default", { enumerable: true, value: source });
  return view;
}
