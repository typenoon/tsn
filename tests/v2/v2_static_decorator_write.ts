// A legacy decorator helper may install a new method even if the callee
// only sees an unknown target and a computed property name.
export {};
class Writer {
  static emitLine() { return 'plain'; }
  static fixedLine() { return 'fixed'; }
}
const helpers = {
  __decorate(_ds: unknown[], target: any, key: string, _d: null) {
    Object.defineProperty(target, key, {
      value: () => 'wrapped',
    });
  },
};
function send<T>(x: T) { try { throw x; } catch (e) { return e as T; } }
helpers.__decorate([], send(Writer), "emitLine", null);
console.log(Writer.emitLine(), Writer.fixedLine());
