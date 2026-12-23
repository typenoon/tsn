// Node's events module for v2: a port of Node's lib/events.js (v24) — the same data layout (`_events` with a null
// prototype holding a function or an array per event, `_eventsCount`, `_maxListeners`, the shapeMode / kCapture symbols),
// so inspect output, ordering and the newListener / removeListener / error semantics are Node's.
import { AbortError, validateAbortSignal, invalidArgInstance, invalidArgType, outOfRange, codedError } from "./internal/errors.ts";
import { kResistStop, EventTarget, countEventTargetListeners } from "./internal/event_target.ts";
import { validateFunction, validateObject } from "./internal/validators.ts";

declare function __tsn2_null_object(): any;
declare function __tsn2_inspect(v: unknown): string;
declare function __tsn2_emit_warning_text(text: string): void;

const kCapture = Symbol("kCapture");
const kShapeMode = Symbol("shapeMode");
const kErrorMonitor = Symbol("events.errorMonitor");
const kRejection = Symbol.for("nodejs.rejection");

type Fn = (...args: any[]) => any;
type Handler = Fn | Fn[];

let defaultMaxListeners = 10;

function checkListener(listener: unknown): void {
  validateFunction(listener, "listener");
}

export class EventEmitter {
  declare _events: any;
  declare _eventsCount: number;
  declare _maxListeners: number | undefined;
  [kShapeMode]: boolean;
  [kCapture]: boolean;

  constructor(opts?: { captureRejections?: boolean }) {
    this._events = __tsn2_null_object();
    this._eventsCount = 0;
    this._maxListeners = undefined;
    this[kShapeMode] = false;
    this[kCapture] = opts !== undefined && opts.captureRejections === true;
  }

  static get defaultMaxListeners(): number {
    return defaultMaxListeners;
  }
  static set defaultMaxListeners(n: number) {
    if (typeof n !== "number" || n < 0 || n !== n) throw outOfRange("defaultMaxListeners", "a non-negative number", n);
    defaultMaxListeners = n;
  }
  static errorMonitor: symbol = kErrorMonitor;
  static captureRejectionSymbol: symbol = kRejection;
  static captureRejections: boolean = false;
  static usingDomains: boolean = false;

  declare static listenerCount: typeof listenerCount;

  setMaxListeners(n: number): this {
    // validateNumber(n, 'setMaxListeners', 0)
    if (typeof n !== "number") throw invalidArgType("setMaxListeners", "number", n);
    if (n < 0 || n !== n) throw outOfRange("setMaxListeners", ">= 0", n);
    this._maxListeners = n;
    return this;
  }

  getMaxListeners(): number {
    return this._maxListeners === undefined ? defaultMaxListeners : this._maxListeners;
  }

  emit(type: string | symbol, ...args: any[]): boolean {
    let doError = type === "error";
    const events = this._events;
    if (events !== undefined) {
      if (doError && events[kErrorMonitor] !== undefined) {
        const n = args.length;
        if (n === 0) this.emit(kErrorMonitor);
        else if (n === 1) this.emit(kErrorMonitor, args[0]);
        else if (n === 2) this.emit(kErrorMonitor, args[0], args[1]);
        else this.emit(kErrorMonitor, ...args.slice());
      }
      doError = doError && events.error === undefined;
    } else if (!doError) {
      return false;
    }
    if (doError) {
      const er = args.length > 0 ? args[0] : undefined;
      if (er instanceof Error) throw er;
      const err = codedError("ERR_UNHANDLED_ERROR", "Unhandled error. (" + __tsn2_inspect(er) + ")");
      (err as unknown as { context: unknown }).context = er;
      throw err;
    }
    const handler: Handler | undefined = events[type];
    if (handler === undefined) return false;
    const len = args.length;
    if (typeof handler === "function") {
      switch (len) {
        case 0: handler.call(this); break;
        case 1: handler.call(this, args[0]); break;
        case 2: handler.call(this, args[0], args[1]); break;
        case 3: handler.call(this, args[0], args[1], args[2]); break;
        default: handler.apply(this, args.slice()); break;
      }
    } else {
      const listeners = handler.slice();
      for (let i = 0; i < listeners.length; ++i) {
        const fn = listeners[i];
        switch (len) {
          case 0: fn.call(this); break;
          case 1: fn.call(this, args[0]); break;
          case 2: fn.call(this, args[0], args[1]); break;
          case 3: fn.call(this, args[0], args[1], args[2]); break;
          default: fn.apply(this, args.slice()); break;
        }
      }
    }
    return true;
  }

  addListener(type: string | symbol, listener: Fn): this {
    return addListenerImpl(this, type, listener, false);
  }
  on(type: string | symbol, listener: Fn): this {
    return addListenerImpl(this, type, listener, false);
  }
  prependListener(type: string | symbol, listener: Fn): this {
    return addListenerImpl(this, type, listener, true);
  }
  once(type: string | symbol, listener: Fn): this {
    checkListener(listener);
    this.on(type, onceWrap(this, type, listener));
    return this;
  }
  prependOnceListener(type: string | symbol, listener: Fn): this {
    checkListener(listener);
    this.prependListener(type, onceWrap(this, type, listener));
    return this;
  }

  removeListener(type: string | symbol, listener: Fn): this {
    checkListener(listener);
    const events = this._events;
    if (events === undefined) return this;
    const list: any = events[type];
    if (list === undefined) return this;
    if (list === listener || list.listener === listener) {
      this._eventsCount -= 1;
      if (this[kShapeMode]) {
        events[type] = undefined;
      } else if (this._eventsCount === 0) {
        this._events = __tsn2_null_object();
      } else {
        delete events[type];
        if (events.removeListener) this.emit("removeListener", type, list.listener || listener);
      }
    } else if (typeof list !== "function") {
      let position = -1;
      for (let i = list.length - 1; i >= 0; i--) {
        if (list[i] === listener || list[i].listener === listener) {
          position = i;
          break;
        }
      }
      if (position < 0) return this;
      if (position === 0) list.shift();
      else list.splice(position, 1);
      if (list.length === 1) events[type] = list[0];
      if (events.removeListener !== undefined) this.emit("removeListener", type, listener);
    }
    return this;
  }
  off(type: string | symbol, listener: Fn): this {
    return this.removeListener(type, listener);
  }

  // (a rest parameter: no argument at all differs from an explicit undefined, as with Node's arguments.length)
  removeAllListeners(...args: (string | symbol | undefined)[]): this {
    const type = args[0];
    const events = this._events;
    if (events === undefined) return this;
    // not listening for removeListener, no need to emit
    if (events.removeListener === undefined) {
      if (args.length === 0) {
        this._events = __tsn2_null_object();
        this._eventsCount = 0;
      } else if (events[type as string] !== undefined) {
        if (--this._eventsCount === 0) this._events = __tsn2_null_object();
        else delete events[type as string];
      }
      this[kShapeMode] = false;
      return this;
    }
    // emit removeListener for all listeners on all events
    if (args.length === 0) {
      for (const key of Reflect.ownKeys(events)) {
        if (key === "removeListener") continue;
        this.removeAllListeners(key);
      }
      this.removeAllListeners("removeListener");
      this._events = __tsn2_null_object();
      this._eventsCount = 0;
      this[kShapeMode] = false;
      return this;
    }
    const listeners: any = events[type as string];
    if (typeof listeners === "function") {
      this.removeListener(type as string, listeners);
    } else if (listeners !== undefined) {
      // LIFO order
      for (let i = listeners.length - 1; i >= 0; i--) this.removeListener(type as string, listeners[i]);
    }
    return this;
  }

  listeners(type: string | symbol): Fn[] {
    return listenersImpl(this, type, true);
  }
  rawListeners(type: string | symbol): Fn[] {
    return listenersImpl(this, type, false);
  }

  listenerCount(type: string | symbol, listener?: Fn): number {
    const events = this._events;
    if (events !== undefined) {
      const evlistener: any = events[type];
      if (typeof evlistener === "function") {
        if (listener !== undefined && listener !== null) return listener === evlistener || listener === evlistener.listener ? 1 : 0;
        return 1;
      } else if (evlistener !== undefined) {
        if (listener !== undefined && listener !== null) {
          let matching = 0;
          for (let i = 0, l = evlistener.length; i < l; i++) {
            if (evlistener[i] === listener || evlistener[i].listener === listener) matching++;
          }
          return matching;
        }
        return evlistener.length;
      }
    }
    return 0;
  }

  eventNames(): (string | symbol)[] {
    if (this._eventsCount === 0) return [];
    // (Reflect.ownKeys: strings then symbols; rt's Reflect.ownKeys leaves the symbols out, so the two lists are joined here)
    const keys: (string | symbol)[] = (Object.getOwnPropertyNames(this._events) as (string | symbol)[]).concat(Object.getOwnPropertySymbols(this._events));
    // shape mode (streams' pre-created slots): an empty slot is not an event name
    return this[kShapeMode] ? keys.filter((k) => this._events[k] !== undefined) : keys;
  }
}

// Node's EventEmitter is a function: `EventEmitter.call(this)` in a constructor function that inherits from it with
// util.inherits (highland, most libraries written before classes) runs EventEmitter.init on that object.
declare function __tsn2_class_call(c: unknown, f: unknown): void;
function emitterInit(this: any, opts?: { captureRejections?: boolean }): void {
  if (this._events === undefined || this._events === Object.getPrototypeOf(this)._events) {
    this._events = __tsn2_null_object();
    this._eventsCount = 0;
  }
  this._maxListeners = this._maxListeners || undefined;
  if (this[kShapeMode] === undefined) this[kShapeMode] = false;
  this[kCapture] = opts !== undefined && opts !== null && opts.captureRejections === true;
}
__tsn2_class_call(EventEmitter, emitterInit);

// streams: Node's `this._events ??= { close: undefined, … }` before EventEmitter.init, which then turns shape mode on.
// Here the constructors run after EventEmitter's, so the slots are put first and any listener already added kept.
export function __streamEventSlots(ee: EventEmitter, names: string[]): void {
  if (ee._eventsCount === 0) {
    if (names.length === 5) {
      if (names[2] === "data") {
        ee._events = { close: undefined, error: undefined, data: undefined, end: undefined, readable: undefined };
        ee[kShapeMode] = true;
        return;
      }
      if (names[2] === "prefinish") {
        ee._events = { close: undefined, error: undefined, prefinish: undefined, finish: undefined, drain: undefined };
        ee[kShapeMode] = true;
        return;
      }
    } else if (names.length === 8 && names[0] === "close" && names[7] === "readable") {
      ee._events = { close: undefined, error: undefined, prefinish: undefined, finish: undefined, drain: undefined, data: undefined, end: undefined, readable: undefined };
      ee[kShapeMode] = true;
      return;
    }
  }
  const old = ee._events;
  const ev: any = {};
  for (const n of names) ev[n] = undefined;
  for (const k of Reflect.ownKeys(old)) ev[k] = old[k];
  ee._events = ev;
  ee[kShapeMode] = true;
}

function addListenerImpl(target: EventEmitter, type: string | symbol, listener: Fn, prepend: boolean): EventEmitter {
  checkListener(listener);
  let events = target._events;
  let existing: any;
  if (events === undefined) {
    events = target._events = __tsn2_null_object();
    target._eventsCount = 0;
  } else {
    // emit newListener before adding it, so a listener for newListener does not see itself
    if (events.newListener !== undefined) {
      target.emit("newListener", type, (listener as any).listener ?? listener);
      events = target._events;
    }
    existing = events[type];
  }
  if (existing === undefined) {
    events[type] = listener;
    ++target._eventsCount;
  } else {
    if (typeof existing === "function") {
      existing = events[type] = prepend ? [listener, existing] : [existing, listener];
    } else if (prepend) {
      existing.unshift(listener);
    } else {
      existing.push(listener);
    }
    const m = target.getMaxListeners();
    if (m > 0 && existing.length > m && !existing.warned) {
      existing.warned = true;
      const name = target.constructor.name;
      __tsn2_emit_warning_text(
        `MaxListenersExceededWarning: Possible EventEmitter memory leak detected. ${existing.length} ${String(type)} listeners added to [${name}]. MaxListeners is ${m}. Use emitter.setMaxListeners() to increase limit`,
      );
    }
  }
  return target;
}

function onceWrapper(this: any, ...args: any[]): any {
  if (!this.fired) {
    this.target.removeListener(this.type, this.wrapFn);
    this.fired = true;
    return this.listener.apply(this.target, args);
  }
}

function onceWrap(target: EventEmitter, type: string | symbol, listener: Fn): Fn {
  const state: any = { fired: false, wrapFn: undefined, target, type, listener };
  const wrapped: any = onceWrapper.bind(state);
  wrapped.listener = listener;
  state.wrapFn = wrapped;
  return wrapped;
}

function listenersImpl(target: EventEmitter, type: string | symbol, unwrap: boolean): Fn[] {
  const events = target._events;
  if (events === undefined) return [];
  const evlistener: any = events[type];
  if (evlistener === undefined) return [];
  if (typeof evlistener === "function") return unwrap ? [evlistener.listener || evlistener] : [evlistener];
  if (!unwrap) return evlistener.slice();
  const ret: Fn[] = new Array(evlistener.length);
  for (let i = 0; i < ret.length; ++i) ret[i] = evlistener[i].listener || evlistener[i];
  return ret;
}

export const errorMonitor = kErrorMonitor;
export const captureRejectionSymbol = kRejection;
export const usingDomains = false;
export const defaultMaxListeners = 10;

// Node v24.22.2 lib/events.js listenerCount. An emitter's own method takes precedence over EventTarget.
export function listenerCount(emitter: EventEmitter | EventTarget, type: string | symbol): number {
  const ee = emitter as EventEmitter;
  if (typeof ee.listenerCount === "function") return ee.listenerCount(type);
  if (emitter instanceof EventTarget) return countEventTargetListeners(emitter, type);
  throw invalidArgInstance("emitter", "EventEmitter or EventTarget", emitter);
}

export function getEventListeners(emitter: EventEmitter, type: string | symbol): Fn[] {
  return emitter.listeners(type);
}

export function getMaxListeners(emitter: EventEmitter): number {
  return emitter.getMaxListeners();
}

// events.setMaxListeners(n, ...targets): an EventEmitter keeps its own limit (`_maxListeners`); an EventTarget keeps the
// number in an internal slot only the max-listener warning reads, and v2's EventTarget warns of no leak, so for one the
// call is a no-op (Node 24 accepts both kinds of target here and rejects anything else)
export function setMaxListeners(n: number = defaultMaxListeners, ...targets: EventEmitter[]): void {
  if (typeof n !== "number") throw invalidArgType("setMaxListeners", "number", n);
  if (n < 0 || n !== n) throw outOfRange("setMaxListeners", ">= 0", n);
  if (targets.length === 0) {
    defaultMaxListeners = n;
    return;
  }
  for (const t of targets) {
    if (typeof (t as any)?.setMaxListeners === "function") (t as any).setMaxListeners(n);
    else if (t instanceof EventTarget) continue;
    else throw invalidArgInstance("eventTargets", "EventEmitter or EventTarget", t);
  }
}

// events.once(emitter, name): a promise of the arguments of the next emit (rejected by an 'error' emit)
export async function once(emitter: any, name: string | symbol, options: { signal?: AbortSignal } = {}): Promise<any[]> {
  validateObject(options, "options");
  const signal: any = options.signal;
  validateAbortSignal(signal, "options.signal");
  if (signal?.aborted) throw new AbortError(undefined, signal.reason);
  return new Promise<any[]>((resolve, reject) => {
    const errorListener = (err: unknown): void => {
      emitter.removeListener(name, resolver);
      if (signal != null) removeAgnostic(signal, "abort", abortListener);
      reject(err);
    };
    const resolver = (...args: any[]): void => {
      if (typeof emitter.removeListener === "function") emitter.removeListener("error", errorListener);
      if (signal != null) removeAgnostic(signal, "abort", abortListener);
      resolve(args);
    };
    const abortListener = (): void => {
      removeAgnostic(emitter, name, resolver);
      removeAgnostic(emitter, "error", errorListener);
      reject(new AbortError(undefined, signal.reason));
    };
    onceAgnostic(emitter, name, resolver);
    if (name !== "error" && typeof emitter.once === "function") emitter.once("error", errorListener);
    if (signal != null) onceAgnostic(signal, "abort", abortListener);
  });
}
// an EventEmitter or an EventTarget (lib/events.js eventTargetAgnosticAddListener / RemoveListener)
function onceAgnostic(emitter: any, name: string | symbol, listener: Fn): void {
  if (typeof emitter.on === "function") emitter.once(name, listener);
  else if (typeof emitter.addEventListener === "function") emitter.addEventListener(name, listener, { once: true });
  else throw invalidArgInstance("emitter", "EventEmitter", emitter);
}
function removeAgnostic(emitter: any, name: string | symbol, listener: Fn): void {
  if (typeof emitter.removeListener === "function") emitter.removeListener(name, listener);
  else if (typeof emitter.removeEventListener === "function") emitter.removeEventListener(name, listener);
  else throw invalidArgInstance("emitter", "EventEmitter", emitter);
}


// events.on(emitter, event[, options]): an async iterator over the event's argument arrays (lib/events.js `on`): events
// arriving while nobody waits are queued, an 'error' emit rejects the next read and ends the iterator, `close` names end it,
// return() / break removes the listeners. Watermarks pause / resume the emitter; an AbortSignal ends it with an AbortError.
// kFirstEventParam (internal): the events' first arguments instead of the arrays.
export const kFirstEventParam = Symbol("nodejs.kFirstEventParam");
type Waiter = { resolve: (r: IteratorResult<unknown[]>) => void; reject: (e: unknown) => void };
class EventIterator {
  events: unknown[] = [];
  waiters: Waiter[] = [];
  paused = false;
  error: unknown = null;
  finished = false;
  removers: (() => void)[] = [];
  constructor(public emitter: EventEmitter, public highWatermark: number, public lowWatermark: number) {}
  next(): Promise<IteratorResult<unknown[]>> {
    if (this.events.length > 0) {
      const value = this.events.shift() as any;
      if (this.paused && this.events.length < this.lowWatermark) {
        (this.emitter as unknown as { resume(): void }).resume();
        this.paused = false;
      }
      return Promise.resolve({ value, done: false });
    }
    if (this.error) {
      const p = Promise.reject(this.error);
      this.error = null;
      return p;
    }
    if (this.finished) return this.close();
    return new Promise((resolve, reject) => {
      this.waiters.push({ resolve, reject });
    });
  }
  return(): Promise<IteratorResult<unknown[]>> {
    return this.close();
  }
  throw(err: unknown): void {
    if (!err || !(err instanceof Error)) throw invalidArgType("EventEmitter.AsyncIterator", "an instance of Error", err);
    this.onError(err);
  }
  [Symbol.asyncIterator](): EventIterator {
    return this;
  }
  onEvent(value: any): void {
    if (this.waiters.length === 0) {
      this.events.push(value);
      if (!this.paused && this.events.length > this.highWatermark) {
        this.paused = true;
        (this.emitter as unknown as { pause(): void }).pause();
      }
    } else {
      (this.waiters.shift() as Waiter).resolve({ value, done: false });
    }
  }
  onError(err: unknown): void {
    if (this.waiters.length === 0) this.error = err;
    else (this.waiters.shift() as Waiter).reject(err);
    this.close();
  }
  close(): Promise<IteratorResult<unknown[]>> {
    for (const r of this.removers) r();
    this.removers = [];
    this.finished = true;
    this.paused = false;
    const done: IteratorResult<unknown[]> = { value: undefined, done: true };
    while (this.waiters.length > 0) (this.waiters.shift() as Waiter).resolve(done);
    return Promise.resolve(done);
  }
}
export function on(emitter: EventEmitter, event: string | symbol, options?: unknown): AsyncIterableIterator<any[]> {
  if (options !== undefined && (options === null || typeof options !== "object")) throw invalidArgType("options", "object", options);
  const o = (options ?? {}) as { signal?: unknown; highWaterMark?: number; highWatermark?: number; lowWaterMark?: number; lowWatermark?: number; close?: (string | symbol)[] };
  const signal = o.signal as any;
  validateAbortSignal(signal, "options.signal");
  if (signal?.aborted) throw new AbortError(undefined, signal.reason);
  const high = o.highWaterMark ?? o.highWatermark ?? Number.MAX_SAFE_INTEGER;
  const low = o.lowWaterMark ?? o.lowWatermark ?? 1;
  const it = new EventIterator(emitter, high, low);
  const add = (name: string | symbol, fn: Fn) => {
    emitter.on(name, fn);
    it.removers.push(() => emitter.removeListener(name, fn));
  };
  if ((options as any)?.[kFirstEventParam]) add(event, (value: unknown) => it.onEvent(value));
  else add(event, (...args: unknown[]) => it.onEvent(args));
  if (event !== "error") add("error", (err: unknown) => it.onError(err));
  const closeEvents = o.close;
  if (closeEvents && closeEvents.length) {
    for (let i = 0; i < closeEvents.length; i++) add(closeEvents[i], () => {
      it.close();
    });
  }
  if (signal) {
    const d = addAbortListener(signal, () => it.onError(new AbortError(undefined, signal.reason)));
    it.removers.push(() => d[Symbol.dispose]());
  }
  return it as unknown as AsyncIterableIterator<any[]>;
}

// events.addAbortListener(signal, listener): runs listener once when the signal aborts (a microtask later when it already
// has), whatever its other listeners do; the result's [Symbol.dispose]() removes it
export function addAbortListener(signal: AbortSignal, listener: (event: Event) => void): Disposable {
  if (signal === undefined) throw invalidArgInstance("signal", "AbortSignal", signal);
  validateAbortSignal(signal, "signal");
  validateFunction(listener, "listener");
  let remove: (() => void) | undefined = undefined;
  if (signal.aborted) queueMicrotask(() => (listener as () => void)());
  else {
    signal.addEventListener("abort", listener, { once: true, [kResistStop]: true } as AddEventListenerOptions);
    remove = () => signal.removeEventListener("abort", listener);
  }
  const d = Object.create(null) as Record<symbol, unknown>;
  d[Symbol.dispose] = () => { remove?.(); };
  return d as unknown as Disposable;
}

// the CommonJS shape: require("events") is EventEmitter, with the module functions as its own properties
const statics = EventEmitter as unknown as Record<string, unknown>;
statics.listenerCount = listenerCount;
statics.once = once;
statics.on = on;
statics.getEventListeners = getEventListeners;
statics.getMaxListeners = getMaxListeners;
statics.addAbortListener = addAbortListener;
statics.EventEmitter = EventEmitter;
statics.setMaxListeners = setMaxListeners;
export default EventEmitter;
// the web platform event globals (EventTarget, Event, AbortController, ...: nodelib::GLOBALS) live next to EventEmitter
export { Event, CustomEvent, EventTarget, DOMException, AbortController, AbortSignal } from "./internal/event_target.ts";
export { structuredClone } from "./internal/structured_clone.ts";
export { Navigator, navigator } from "./internal/navigator.ts";
export { Atomics } from "./internal/atomics.ts";
