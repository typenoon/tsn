// The frontend reports these facts after all source transforms and discovery.
// A source can be present in the checker only because it supplies a type.
export function mayEmit(runtime: boolean, decorated: boolean): boolean {
  return !runtime || !decorated;
}
