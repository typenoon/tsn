declare module "*.json" with { type: "json" } {
  const data: { count: number };
  export default data;
}

declare module "*.json" with { type: "text" } {
  const source: string;
  export default source;
}

declare module "*.txt" {
  const text: string;
  export default text;
}
