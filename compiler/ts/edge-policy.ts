// The selected table owns lookup failures too. A missing entry and a failed
// resolution are different. See tools/fv/verify_edge_policy.py.
export function edgeSource(
  required: boolean, cjs: boolean, runtime: boolean,
  builtin: boolean, dynamicNode: boolean, checker: boolean,
) {
  if (required && !cjs) return "skip";
  if (required && runtime) return "runtime";
  if (builtin) return "builtin";
  if (required) return "unresolved";
  if (dynamicNode) return "unknown-builtin";
  if (runtime) return "runtime";
  if (checker) return "checker";
  return "unresolved";
}
