// Port of the mock.fn path in Node.js v24.22.2 lib/test.js and internal/test_runner/mock/mock.js.
// Copyright Joyent, Inc. and other Node contributors. See THIRD_PARTY_NOTICES.md for the MIT terms.
// Only the standalone mock tracker is exported. There is no test runner or suite registration.
import { validateFunction, validateNumber, validateObject } from "./internal/validators.ts";
import { outOfRange } from "./internal/errors.ts";

declare function __tsn2_unsupported(what: string): never;

function validateInteger(value: number, name: string, min: number): void {
  validateNumber(value, name);
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < min || value > Number.MAX_SAFE_INTEGER) {
    throw outOfRange(name, ">= " + min + " && <= " + Number.MAX_SAFE_INTEGER, value);
  }
}

interface MockCall {
  arguments: unknown[];
  error: unknown;
  result: unknown;
  stack: Error;
  target: Function | undefined;
  this: unknown;
}

interface State {
  original: Function;
  implementation: Function;
  times: number;
  calls: MockCall[];
  once: Map<number, Function>;
}

class MockFunctionContext {
  #state: State;
  constructor(state: State) { this.#state = state; }

  get calls(): MockCall[] { return this.#state.calls.slice(); }
  callCount(): number { return this.#state.calls.length; }

  mockImplementation(implementation: Function): void {
    validateFunction(implementation, "implementation");
    this.#state.implementation = implementation;
  }

  mockImplementationOnce(implementation: Function, onCall?: number): void {
    validateFunction(implementation, "implementation");
    const next = this.#state.calls.length;
    const index = onCall ?? next;
    validateInteger(index, "onCall", next);
    this.#state.once.set(index, implementation);
  }

  restore(): void { this.#state.implementation = this.#state.original; }
  resetCalls(): void { this.#state.calls = []; }
}

function setupMock(state: State, ctx: MockFunctionContext): any {
  function invoke(receiver: unknown, args: any[], newTarget?: Function): unknown {
    const index = state.calls.length;
    const fn = state.once.get(index) ?? state.implementation;
    // Restore before invoking the last replacement, even on a recursive call or a throw.
    if (index + 1 === state.times) ctx.restore();
    state.once.delete(index);
    let result: unknown;
    let error: unknown;
    try {
      result = newTarget === undefined ? Reflect.apply(fn, receiver, args) : Reflect.construct(fn, args, newTarget);
    } catch (err) {
      error = err;
      throw err;
    } finally {
      const call: MockCall = Object.create(null);
      call.arguments = args;
      call.error = error;
      call.result = result;
      call.stack = new Error();
      call.target = newTarget === undefined ? undefined : state.original;
      call.this = newTarget === undefined ? receiver : result;
      state.calls.push(call);
    }
    return result;
  }

  return new Proxy(state.original, {
    apply(_target, receiver, args) { return invoke(receiver, args); },
    construct(_target, args, newTarget) { return invoke(undefined, args, newTarget) as object; },
    get(target, property, receiver) {
      if (property === "mock") return ctx;
      // tsn exposes function metadata on direct reads, outside the ordinary property slots.
      if (property === "name") return target.name;
      if (property === "length") return target.length;
      if (property === "prototype") return target.prototype;
      return Reflect.get(target, property, receiver);
    },
  });
}

class MockTracker {
  #mocks: MockFunctionContext[] = [];

  fn(original: any = function original() {}, implementation: any = original, options: any = {}): any {
    if (original !== null && typeof original === "object") {
      options = original;
      original = function original() {};
      implementation = original;
    } else if (implementation !== null && typeof implementation === "object") {
      options = implementation;
      implementation = original;
    }
    validateFunction(original, "original");
    validateFunction(implementation, "implementation");
    validateObject(options, "options");
    const { times = Infinity } = options;
    if (times !== Infinity) validateInteger(times, "options.times", 1);
    const state: State = { original, implementation, times, calls: [], once: new Map() };
    const ctx = new MockFunctionContext(state);
    const fn = setupMock(state, ctx);
    this.#mocks.push(ctx);
    return fn;
  }

  restoreAll(): void {
    for (const ctx of this.#mocks) ctx.restore();
  }

  reset(): void {
    this.restoreAll();
    this.#mocks = [];
  }

  get timers(): never { return __tsn2_unsupported("node:test mock.timers"); }
  method(): never { return __tsn2_unsupported("node:test mock.method"); }
  getter(): never { return __tsn2_unsupported("node:test mock.getter"); }
  setter(): never { return __tsn2_unsupported("node:test mock.setter"); }
  property(): never { return __tsn2_unsupported("node:test mock.property"); }
}

export const mock = new MockTracker();
