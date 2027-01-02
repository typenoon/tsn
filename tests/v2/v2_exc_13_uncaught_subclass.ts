export {};
// an uncaught Error subclass: located at the outer `new` (not super(), not a `new` inside the constructor), own fields
// printed after the stack as inspect(err) shows them
class HttpError extends Error {
  status: number;
  url = "/x";
  constructor(status: number, message: string) {
    const extra = new Map<string, number>();
    super(message + extra.size);
    this.name = "HttpError";
    this.status = status;
  }
}
function fail(): never {
  throw new HttpError(503, "upstream");
}
fail();
// tsn-node-source-map
